use std::collections::HashSet;
use std::ffi::{c_int, c_long};
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::EncryptedHome;
use crate::home::{DeviceNumber, Mount, parse_mounts, parse_number};

// Each holder keeps a file descriptor, and a service may have 1024 of them.
const MAX_HOLDER_COUNT: usize = 256;
const TERMINATION_TIMEOUT: Duration = Duration::from_secs(5);
const KILL_TIMEOUT: Duration = Duration::from_secs(20);
const KERNEL_THREAD_FLAG: u64 = 0x0020_0000;
const KCMP_FILES: c_int = 2;
const KCMP_FS: c_int = 3;

pub trait HolderTerminator {
    /// Returns whether any process that held the home was signaled.
    fn end_holders(&mut self, home: &EncryptedHome) -> io::Result<bool>;
}

pub struct SystemHolderTerminator<'a> {
    on_message: &'a dyn Fn(&str),
    deadline: Instant,
    signaled_holders: Vec<Holder>,
}

impl<'a> SystemHolderTerminator<'a> {
    pub fn new(on_message: &'a dyn Fn(&str), deadline: Instant) -> Self {
        Self {
            on_message,
            deadline,
            signaled_holders: Vec::new(),
        }
    }

    fn end(&mut self, holders: Vec<Holder>, termination_timeout: Duration) -> bool {
        self.signaled_holders.retain(|holder| !holder.has_exited());
        let mut new_holders = Vec::new();
        let mut stubborn_holders = Vec::new();
        for holder in holders {
            let mut signaled_holders = self.signaled_holders.iter_mut();
            match signaled_holders.find(|signaled_holder| signaled_holder.pid == holder.pid) {
                None => new_holders.push(holder),
                Some(signaled_holder) if !signaled_holder.is_killed => {
                    signaled_holder.is_killed = true;
                    stubborn_holders.push(holder);
                }
                Some(_) => {}
            }
        }
        for holder in &stubborn_holders {
            self.signal(holder, libc::SIGKILL, "killed");
        }
        for holder in &new_holders {
            self.signal(holder, libc::SIGTERM, "ended");
            // A stopped process acts on SIGTERM only once it goes on.
            holder.send(libc::SIGCONT);
        }
        let start_time = Instant::now();
        let termination_deadline = start_time + termination_timeout;
        wait_for_exit(&new_holders, self.deadline.min(termination_deadline));
        let kill_deadline = start_time + KILL_TIMEOUT;
        wait_for_exit(&stubborn_holders, self.deadline.min(kill_deadline));
        let has_signaled = !new_holders.is_empty() || !stubborn_holders.is_empty();
        self.signaled_holders.extend(new_holders);
        has_signaled
    }

    fn signal(&self, holder: &Holder, signal: c_int, verb: &str) {
        if holder.send(signal) {
            (self.on_message)(&format!(
                "To close the encrypted home, {} (PID {}) is {verb}.",
                holder.name, holder.pid
            ));
        }
    }
}

impl HolderTerminator for SystemHolderTerminator<'_> {
    fn end_holders(&mut self, home: &EncryptedHome) -> io::Result<bool> {
        let mapping = home.find_mapping()?;
        let read_mounts = || HomeMounts::read(&|mount| mapping.contains(mount));
        let holders = find_holders(&read_mounts, self.deadline).inspect_err(|error| {
            (self.on_message)(&format!(
                "The programs that hold the encrypted home could not be found: {error}"
            ));
        })?;
        Ok(self.end(holders, TERMINATION_TIMEOUT))
    }
}

#[derive(Default, Clone)]
struct HomeMounts {
    ids: HashSet<u64>,
    devices: HashSet<DeviceNumber>,
    submount_devices: HashSet<DeviceNumber>,
    namespaces: HashSet<PathBuf>,
}

impl HomeMounts {
    fn read(is_home: &dyn Fn(&Mount) -> bool) -> io::Result<Self> {
        let mut mounts = Self::default();
        let is_mounted_here = mounts.add_table(&fs::read("/proc/self/mountinfo")?, is_home);
        for pid in list_processes()? {
            for task in list_tasks(pid).iter().filter(|task| task.has_own_root) {
                if let Ok(table) = fs::read(task.path.join("mountinfo"))
                    && mounts.add_table(&table, is_home)
                    && let Ok(namespace) = fs::read_link(task.path.join("ns/mnt"))
                {
                    mounts.namespaces.insert(namespace);
                }
            }
        }
        // While the home is mounted here, unmounting it also removes the copies that other
        // namespaces received. Only the copies that stay after that keep the partition busy.
        if is_mounted_here {
            mounts.namespaces.clear();
        }
        for process in ["self", "1"] {
            if let Ok(namespace) = fs::read_link(format!("/proc/{process}/ns/mnt")) {
                mounts.namespaces.remove(&namespace);
            }
        }
        Ok(mounts)
    }

    fn add_table(&mut self, table: &[u8], is_home: &dyn Fn(&Mount) -> bool) -> bool {
        let mut ids = HashSet::new();
        let mut other_mounts = Vec::new();
        for mount in parse_mounts(table) {
            if is_home(&mount) {
                ids.insert(mount.id);
                self.devices.insert(mount.device);
            } else {
                other_mounts.push(mount);
            }
        }
        let has_home = !ids.is_empty();
        loop {
            let previous_count = ids.len();
            for mount in &other_mounts {
                if ids.contains(&mount.parent_id) && ids.insert(mount.id) {
                    self.submount_devices.insert(mount.device);
                }
            }
            if ids.len() == previous_count {
                break;
            }
        }
        self.ids.extend(ids);
        has_home
    }

    fn contains_file(&self, link: &Path) -> bool {
        // O_PATH follows the link without asking the file's own file system, which may hang.
        File::options()
            .read(true)
            .custom_flags(libc::O_PATH)
            .open(link)
            .is_ok_and(|file| {
                self.contains_descriptor(&PathBuf::from(format!(
                    "/proc/self/fdinfo/{}",
                    file.as_raw_fd()
                )))
            })
    }

    fn contains_descriptor(&self, information: &Path) -> bool {
        fs::read(information)
            .ok()
            .and_then(|text| {
                let line = text
                    .split(|byte| *byte == b'\n')
                    .find_map(|line| line.strip_prefix(b"mnt_id:"))?;
                parse_number(line.trim_ascii())
            })
            .is_some_and(|id| self.ids.contains(&id))
    }

    fn contains_mapped_file(&self, maps: &Path, pid: u32) -> bool {
        let Ok(file) = File::open(maps) else {
            return false;
        };
        BufReader::new(file)
            .split(b'\n')
            .map_while(Result::ok)
            .any(|line| self.contains_mapping(pid, &line).unwrap_or(false))
    }

    fn contains_mapping(&self, pid: u32, line: &[u8]) -> Option<bool> {
        let mut fields = line.split(|byte| *byte == b' ');
        let range = std::str::from_utf8(fields.next()?).ok()?;
        let device = DeviceNumber::parse(fields.nth(2)?, 16)?;
        if self.devices.contains(&device) {
            return Some(true);
        }
        if !self.submount_devices.contains(&device) {
            return Some(false);
        }
        // The same file system can be mounted elsewhere too, so the device does not decide here.
        let link = format_map_link(range)?;
        Some(self.contains_file(&PathBuf::from(format!("/proc/{pid}/map_files/{link}"))))
    }

    fn is_held_by_task(&self, task: &Task) -> bool {
        let path = &task.path;
        let is_held_by_root = || {
            self.contains_file(&path.join("cwd"))
                || self.contains_file(&path.join("root"))
                || (!self.namespaces.is_empty()
                    && fs::read_link(path.join("ns/mnt"))
                        .is_ok_and(|namespace| self.namespaces.contains(&namespace)))
        };
        let is_held_by_files = || {
            fs::read_dir(path.join("fdinfo")).is_ok_and(|entries| {
                entries
                    .flatten()
                    .any(|entry| self.contains_descriptor(&entry.path()))
            })
        };
        (task.has_own_root && is_held_by_root()) || (task.has_own_files && is_held_by_files())
    }

    fn is_held_by(&self, pid: u32) -> bool {
        let tasks = list_tasks(pid);
        // Once its first thread has ended, a process shows its program and memory in the others only.
        let has_memory = |task: &&Task| fs::read_link(task.path.join("exe")).is_ok();
        tasks.iter().find(has_memory).is_some_and(|task| {
            self.contains_file(&task.path.join("exe"))
                || self.contains_mapped_file(&task.path.join("maps"), pid)
        }) || tasks.iter().any(|task| self.is_held_by_task(task))
    }
}

struct Holder {
    pid: u32,
    name: String,
    descriptor: OwnedFd,
    is_killed: bool,
}

impl Holder {
    // Once the descriptor is open, a process that takes over the PID can only be looked at by
    // mistake, never signaled.
    fn find(pid: u32, mounts: &HomeMounts) -> Option<Self> {
        let descriptor = unsafe { libc::syscall(libc::SYS_pidfd_open, c_long::from(pid), 0) };
        if descriptor < 0 {
            return None;
        }
        let descriptor = unsafe { OwnedFd::from_raw_fd(c_int::try_from(descriptor).ok()?) };
        if is_kernel_thread(pid) || !mounts.is_held_by(pid) {
            return None;
        }
        Some(Self {
            pid,
            name: read_name(pid),
            descriptor,
            is_killed: false,
        })
    }

    fn send(&self, signal: c_int) -> bool {
        let status = unsafe {
            libc::syscall(
                libc::SYS_pidfd_send_signal,
                self.descriptor.as_raw_fd(),
                signal,
                std::ptr::null::<libc::siginfo_t>(),
                0,
            )
        };
        status == 0
    }

    fn has_exited(&self) -> bool {
        !self.send(0)
    }
}

fn find_holders(
    read_mounts: &dyn Fn() -> io::Result<HomeMounts>,
    deadline: Instant,
) -> io::Result<Vec<Holder>> {
    let mounts = read_mounts()?;
    let mut holders = Vec::new();
    for pid in list_processes()? {
        if Instant::now() >= deadline {
            return Err(io::ErrorKind::TimedOut.into());
        }
        holders.extend(Holder::find(pid, &mounts));
        if holders.len() == MAX_HOLDER_COUNT {
            break;
        }
    }
    if !holders.is_empty() {
        // The kernel reuses the ID of a mount that is gone, so an ID read before the scan may have
        // moved to a mount that has nothing to do with the home.
        let mounts = read_mounts()?;
        holders.retain(|holder| mounts.is_held_by(holder.pid));
    }
    Ok(holders)
}

fn wait_for_exit(holders: &[Holder], deadline: Instant) {
    let mut descriptors: Vec<libc::pollfd> = holders
        .iter()
        .map(|holder| libc::pollfd {
            fd: holder.descriptor.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        })
        .collect();
    while !descriptors.is_empty() {
        let timeout = deadline.saturating_duration_since(Instant::now());
        if timeout.is_zero() {
            return;
        }
        let timeout_millis = c_int::try_from(timeout.as_millis()).unwrap_or(c_int::MAX);
        let count = descriptors.len() as libc::nfds_t;
        unsafe { libc::poll(descriptors.as_mut_ptr(), count, timeout_millis.max(1)) };
        descriptors.retain(|descriptor| descriptor.revents == 0);
    }
}

fn format_map_link(range: &str) -> Option<String> {
    let (start, end) = range.split_once('-')?;
    let start = u64::from_str_radix(start, 16).ok()?;
    let end = u64::from_str_radix(end, 16).ok()?;
    Some(format!("{start:x}-{end:x}"))
}

fn list_processes() -> io::Result<Vec<u32>> {
    let own_pid = std::process::id();
    Ok(fs::read_dir("/proc")?
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
        .filter(|pid| *pid != 1 && *pid != own_pid)
        .collect())
}

struct Task {
    path: PathBuf,
    has_own_root: bool,
    has_own_files: bool,
}

fn list_tasks(pid: u32) -> Vec<Task> {
    let Ok(entries) = fs::read_dir(format!("/proc/{pid}/task")) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let id: u32 = entry.file_name().to_str()?.parse().ok()?;
            let shares_with_process = |kind| id != pid && is_resource_shared(pid, id, kind);
            Some(Task {
                path: entry.path(),
                has_own_root: !shares_with_process(KCMP_FS),
                has_own_files: !shares_with_process(KCMP_FILES),
            })
        })
        .collect()
}

fn is_resource_shared(first_id: u32, second_id: u32, kind: c_int) -> bool {
    let (first_id, second_id) = (c_long::from(first_id), c_long::from(second_id));
    unsafe { libc::syscall(libc::SYS_kcmp, first_id, second_id, kind, 0, 0) == 0 }
}

fn is_kernel_thread(pid: u32) -> bool {
    fs::read(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|text| {
            let name_end = text.iter().rposition(|byte| *byte == b')')?;
            let flags = text.get(name_end..)?.split(|byte| *byte == b' ').nth(7)?;
            parse_number(flags)
        })
        .is_some_and(|flags| flags & KERNEL_THREAD_FLAG != 0)
}

fn read_name(pid: u32) -> String {
    let mut name = Vec::new();
    if let Ok(file) = File::open(format!("/proc/{pid}/comm")) {
        let _ = file.take(64).read_to_end(&mut name);
    }
    let name = String::from_utf8_lossy(&name);
    name.strip_suffix('\n')
        .unwrap_or(&name)
        .chars()
        .map(|letter| if letter.is_control() { '?' } else { letter })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::os::unix::process::ExitStatusExt;
    use std::process::{Child, Command};
    use std::sync::atomic::{AtomicUsize, Ordering};

    static DIRECTORY_COUNT: AtomicUsize = AtomicUsize::new(0);

    struct TestHome {
        directory: PathBuf,
        mounts: HomeMounts,
        children: Vec<Child>,
    }

    impl TestHome {
        fn new() -> Self {
            let directory = PathBuf::from(format!(
                "/dev/shm/proscenio-holders-{}-{}",
                std::process::id(),
                DIRECTORY_COUNT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&directory).unwrap();
            let table = fs::read("/proc/self/mountinfo").unwrap();
            let mut mounts = HomeMounts::default();
            assert!(mounts.add_table(&table, &|mount| mount.mount_point == b"/dev/shm"));
            Self {
                directory,
                mounts,
                children: Vec::new(),
            }
        }

        fn copy(&self, source: &str, name: &str) -> PathBuf {
            let path = self.directory.join(name);
            // Another test's child inherits a file that is open here for writing, and a program that
            // is open for writing anywhere cannot run.
            let status = Command::new("/usr/bin/cp").arg(source).arg(&path).status();
            assert!(status.unwrap().success());
            path
        }

        fn spawn(&mut self, command: &mut Command) -> u32 {
            let child = command.spawn().unwrap();
            let pid = child.id();
            self.children.push(child);
            let own_program = fs::read_link("/proc/self/exe").unwrap();
            let deadline = Instant::now() + Duration::from_secs(20);
            while fs::read_link(format!("/proc/{pid}/exe")).unwrap() == own_program {
                assert!(Instant::now() < deadline);
                std::thread::yield_now();
            }
            pid
        }

        fn find_child(&self, pid: u32) -> Option<Holder> {
            assert!(self.children.iter().any(|child| child.id() == pid));
            Holder::find(pid, &self.mounts)
        }
    }

    impl Drop for TestHome {
        fn drop(&mut self) {
            for child in &mut self.children {
                let _ = child.kill();
                let _ = child.wait();
            }
            let _ = fs::remove_dir_all(&self.directory);
        }
    }

    fn sleep() -> Command {
        let mut command = Command::new("/usr/bin/sleep");
        command.arg("60").current_dir("/");
        command
    }

    fn find_library() -> String {
        let maps = fs::read_to_string("/proc/self/maps").unwrap();
        let line = maps.lines().find(|line| line.contains("/libgcc_s.so"));
        let path = line.unwrap().split_whitespace().last().unwrap();
        path.to_owned()
    }

    #[test]
    fn every_way_to_hold_the_home_is_found() {
        let mut home = TestHome::new();
        let mut own_program = Command::new(home.copy("/usr/bin/sleep", "program"));
        own_program.arg("60").current_dir("/");
        let mut own_library = sleep();
        own_library.env("LD_PRELOAD", home.copy(&find_library(), "library.so"));
        let mut own_directory = sleep();
        own_directory.current_dir(&home.directory);
        let mut own_file = sleep();
        own_file.stdout(File::create(home.directory.join("file")).unwrap());
        for (mut command, expected) in [
            (sleep(), (false, false, false, false)),
            (own_program, (true, true, false, true)),
            (own_library, (false, true, false, true)),
            (own_directory, (false, false, true, true)),
            (own_file, (false, false, true, true)),
        ] {
            let pid = home.spawn(&mut command);
            let process = PathBuf::from(format!("/proc/{pid}"));
            let find_reasons = || {
                (
                    home.mounts.contains_file(&process.join("exe")),
                    home.mounts.contains_mapped_file(&process.join("maps"), pid),
                    home.mounts.is_held_by_task(&Task {
                        path: process.clone(),
                        has_own_root: true,
                        has_own_files: true,
                    }),
                    home.find_child(pid).is_some(),
                )
            };
            let deadline = Instant::now() + Duration::from_secs(20);
            while find_reasons() != expected {
                assert!(
                    Instant::now() < deadline,
                    "{command:?} {:?}",
                    find_reasons()
                );
                std::thread::yield_now();
            }
        }
    }

    #[test]
    fn a_namespace_that_keeps_the_home_mounted_makes_its_processes_holders() {
        let mut home = TestHome::new();
        let pid = home.spawn(&mut sleep());
        assert!(home.find_child(pid).is_none());
        let namespace = fs::read_link("/proc/self/ns/mnt").unwrap();
        home.mounts.namespaces.insert(namespace);
        assert!(home.find_child(pid).is_some());
    }

    #[test]
    fn a_home_mounted_here_makes_no_namespace_a_holder() {
        let mounts = HomeMounts::read(&|mount| mount.mount_point == b"/dev/shm").unwrap();
        assert!(!mounts.ids.is_empty());
        assert!(mounts.namespaces.is_empty());
    }

    #[test]
    fn mounts_below_the_home_belong_to_it() {
        let table = b"40 33 8:1 / /home/bea/usb/card rw - vfat /dev/sdb1 rw\n\
            33 31 0:70 / /home/bea/usb rw shared:9 - tmpfs tmpfs rw\n\
            31 28 0:60 / /home/bea rw shared:2 - btrfs /dev/mapper/home-bea rw\n\
            28 1 0:25 / / rw shared:1 - btrfs /dev/mapper/root rw\n\
            35 28 8:1 / /mnt rw - vfat /dev/sdb1 rw\n";
        let mut mounts = HomeMounts::default();
        assert!(mounts.add_table(table, &|mount| mount.id == 31));
        assert_eq!(mounts.ids, HashSet::from([31, 33, 40]));
        let number = |major, minor| DeviceNumber { major, minor };
        assert_eq!(mounts.devices, HashSet::from([number(0, 60)]));
        assert_eq!(
            mounts.submount_devices,
            HashSet::from([number(0, 70), number(8, 1)])
        );
        assert!(!mounts.add_table(table, &|_| false));
    }

    #[test]
    fn a_file_mapped_from_another_mount_of_a_submount_is_no_holder() {
        let mut home = TestHome::new();
        let library = home.copy(&find_library(), "library.so");
        let pid = home.spawn(sleep().env("LD_PRELOAD", library));
        let process = PathBuf::from(format!("/proc/{pid}"));
        let deadline = Instant::now() + Duration::from_secs(20);
        while !home.mounts.contains_mapped_file(&process.join("maps"), pid) {
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        home.mounts.submount_devices = std::mem::take(&mut home.mounts.devices);
        home.mounts.ids.clear();
        assert!(!home.mounts.contains_mapped_file(&process.join("maps"), pid));
    }

    #[test]
    fn links_to_mapped_files_are_named_the_way_the_kernel_names_them() {
        assert_eq!(
            format_map_link("00400000-00401000").as_deref(),
            Some("400000-401000")
        );
        let maps = fs::read_to_string("/proc/self/maps").unwrap();
        let library = find_library();
        let line = maps.lines().find(|line| line.ends_with(&library)).unwrap();
        let name = format_map_link(line.split(' ').next().unwrap()).unwrap();
        let mut links = fs::read_dir("/proc/self/map_files").unwrap();
        assert!(links.any(|link| link.unwrap().file_name().to_str() == Some(&name)));
    }

    #[test]
    fn only_processes_that_still_hold_the_home_on_a_second_look_are_holders() {
        let mut home = TestHome::new();
        let pid = home.spawn(sleep().current_dir(&home.directory));
        let find_pids = |reads: [&HomeMounts; 2]| -> Vec<u32> {
            let reads = RefCell::new(reads.into_iter());
            let read_mounts = || Ok(reads.borrow_mut().next().unwrap().clone());
            let deadline = Instant::now() + Duration::from_secs(60);
            let holders = find_holders(&read_mounts, deadline).unwrap();
            holders.iter().map(|holder| holder.pid).collect()
        };
        assert!(find_pids([&home.mounts, &home.mounts]).contains(&pid));
        assert!(find_pids([&home.mounts, &HomeMounts::default()]).is_empty());
    }

    #[test]
    fn a_program_that_runs_from_a_submount_is_a_holder() {
        let mut home = TestHome::new();
        let mut command = Command::new(home.copy("/usr/bin/sleep", "program"));
        let pid = home.spawn(command.arg("60").current_dir("/"));
        home.mounts.submount_devices = std::mem::take(&mut home.mounts.devices);
        assert!(home.find_child(pid).is_some());
    }

    #[test]
    fn holders_are_asked_to_end_and_the_stubborn_are_killed_next_time() {
        let mut home = TestHome::new();
        let mut obedient_command = Command::new(home.copy("/usr/bin/sleep", "a\nb"));
        let obedient_pid = home.spawn(obedient_command.arg("60").current_dir("/"));
        let script = "trap '' TERM; exec /usr/bin/sleep 60";
        let mut stubborn_command = Command::new("/bin/sh");
        stubborn_command
            .args(["-c", script])
            .current_dir(&home.directory);
        let stubborn_pid = home.spawn(&mut stubborn_command);
        let deadline = Instant::now() + Duration::from_secs(20);
        while read_name(stubborn_pid) != "sleep" {
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        assert_eq!(unsafe { libc::kill(obedient_pid as i32, libc::SIGSTOP) }, 0);
        let lines = RefCell::new(Vec::new());
        let on_message = |text: &str| lines.borrow_mut().push(text.to_owned());
        let mut terminator = SystemHolderTerminator::new(&on_message, deadline);
        let holders = [obedient_pid, stubborn_pid].map(|pid| home.find_child(pid).unwrap());
        terminator.end(holders.into(), Duration::from_millis(500));
        assert!(home.children[1].try_wait().unwrap().is_none());
        let late_pid = home.spawn(sleep().current_dir(&home.directory));
        let holders = [stubborn_pid, late_pid].map(|pid| home.find_child(pid).unwrap());
        terminator.end(holders.into(), Duration::from_secs(20));
        let signals: Vec<Option<i32>> = home
            .children
            .iter_mut()
            .map(|child| child.try_wait().unwrap().unwrap().signal())
            .collect();
        assert_eq!(
            signals,
            [libc::SIGTERM, libc::SIGKILL, libc::SIGTERM].map(Some)
        );
        let expected = [
            ("a?b", obedient_pid, "ended"),
            ("sleep", stubborn_pid, "ended"),
            ("sleep", stubborn_pid, "killed"),
            ("sleep", late_pid, "ended"),
        ]
        .map(|(name, pid, verb)| {
            format!("To close the encrypted home, {name} (PID {pid}) is {verb}.")
        });
        assert_eq!(lines.into_inner(), expected);
    }

    #[test]
    fn a_holder_that_survives_being_killed_is_given_up() {
        let mut home = TestHome::new();
        let pid = home.spawn(sleep().current_dir(&home.directory));
        // Nobody waits for the child before the end of the test, so its PID stays taken.
        let holders = [(); 3].map(|()| home.find_child(pid).unwrap());
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut terminator = SystemHolderTerminator::new(&|_| {}, deadline);
        let results = holders.map(|holder| terminator.end(vec![holder], Duration::from_secs(20)));
        assert_eq!(results, [true, true, false]);
    }

    #[test]
    fn a_thread_is_looked_at_only_for_what_it_does_not_share() {
        let find_task = |id: i32| {
            let tasks = list_tasks(std::process::id());
            let task = tasks
                .iter()
                .find(|task| task.path.ends_with(id.to_string()));
            task.map(|task| (task.has_own_root, task.has_own_files))
        };
        assert_eq!(find_task(unsafe { libc::gettid() }), Some((false, false)));
        std::thread::scope(|scope| {
            scope.spawn(|| {
                assert_eq!(unsafe { libc::unshare(libc::CLONE_FS) }, 0);
                assert_eq!(find_task(unsafe { libc::gettid() }), Some((true, false)));
            });
        });
    }

    #[test]
    fn a_scan_ends_at_the_deadline() {
        let error = find_holders(&|| Ok(HomeMounts::default()), Instant::now()).err();
        assert_eq!(error.unwrap().kind(), io::ErrorKind::TimedOut);
    }

    #[test]
    fn the_first_process_this_one_and_kernel_threads_are_left_alone() {
        let processes = list_processes().unwrap();
        assert!(!processes.is_empty());
        assert!(!processes.contains(&1));
        assert!(!processes.contains(&std::process::id()));
        assert!(!is_kernel_thread(std::process::id()));
        assert_eq!(is_kernel_thread(2), read_name(2) == "kthreadd");
    }
}
