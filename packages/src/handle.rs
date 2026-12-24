use alpm::{
    Alpm, AnyDownloadEvent, AnyEvent, AnyQuestion, DownloadEvent, Event as AlpmEvent, HookWhen,
    LogLevel, Progress, Question,
};
use proscenio_protocol::{Event, Stage};
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::{CStr, c_char, c_int};
use std::mem::MaybeUninit;
use std::rc::Rc;

use crate::errors::format_error;
use crate::output::emit;

pub const ALPM_LOCK: &str = "db.lck";
pub const USER_AGENT_VARIABLE: &str = "HTTP_USER_AGENT";
const DOWNLOAD_STEPS: u64 = 200;
const SYSTEM_HOOK_DIR: &str = "/usr/share/libalpm/hooks/";
const UTS_FIELD_LENGTH: usize = 65;

#[repr(C)]
struct Utsname {
    sysname: [c_char; UTS_FIELD_LENGTH],
    _nodename: [c_char; UTS_FIELD_LENGTH],
    _release: [c_char; UTS_FIELD_LENGTH],
    _version: [c_char; UTS_FIELD_LENGTH],
    machine: [c_char; UTS_FIELD_LENGTH],
    _domainname: [c_char; UTS_FIELD_LENGTH],
}

unsafe extern "C" {
    fn uname(name: *mut Utsname) -> c_int;
}

#[derive(Default)]
struct Downloads {
    files: HashMap<String, (u64, u64)>,
    expected_bytes: u64,
    reported_bytes: u64,
}

#[derive(Default)]
struct HookTracker {
    is_post_transaction: bool,
    running_hook: Option<String>,
    is_last_message_error: bool,
}

impl HookTracker {
    fn start_hook(&mut self, description: &str) {
        self.running_hook = Some(description.to_owned());
        self.is_last_message_error = false;
    }

    // A hook that succeeds without reading all its targets also logs an error, but libalpm logs a
    // debug message after it. After the error of a failed hook it logs nothing.
    fn record_message(&mut self, is_error: bool) {
        self.is_last_message_error = is_error;
    }

    fn finish_hook(&mut self) -> Option<String> {
        self.running_hook
            .take()
            .filter(|_| self.is_post_transaction && self.is_last_message_error)
    }
}

pub fn describe_user_agent() -> String {
    let mut name = MaybeUninit::<Utsname>::zeroed();
    let name = unsafe {
        uname(name.as_mut_ptr());
        name.assume_init()
    };
    format_user_agent(
        &read_uts_field(&name.sysname),
        &read_uts_field(&name.machine),
        alpm::version(),
    )
}

fn read_uts_field(field: &[c_char; UTS_FIELD_LENGTH]) -> String {
    let bytes = field.map(|character| character as u8);
    CStr::from_bytes_until_nul(&bytes)
        .map(|text| text.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn format_user_agent(system: &str, machine: &str, alpm_version: &str) -> String {
    format!(
        "{}/{} ({system} {machine}) libalpm/{alpm_version}",
        env!("CARGO_PKG_NAME"),
        env!("CARGO_PKG_VERSION")
    )
}

pub fn open_alpm(db_path: Option<&str>) -> Result<Alpm, String> {
    let pacman_config = pacmanconf::Config::new().map_err(format_error)?;
    let db_path = db_path.unwrap_or(&pacman_config.db_path);
    let mut alpm = Alpm::new(&*pacman_config.root_dir, db_path).map_err(format_error)?;
    alpm_utils::configure_alpm(&mut alpm, &pacman_config).map_err(format_error)?;
    alpm.set_hookdirs(list_hook_dirs(&pacman_config.hook_dir).iter())
        .map_err(format_error)?;
    Ok(alpm)
}

fn list_hook_dirs(configured_dirs: &[String]) -> Vec<String> {
    let mut hook_dirs = vec![SYSTEM_HOOK_DIR.to_owned()];
    hook_dirs.extend(
        configured_dirs
            .iter()
            .filter(|dir| dir.as_str() != SYSTEM_HOOK_DIR)
            .cloned(),
    );
    hook_dirs
}

pub fn watch(alpm: &Alpm) {
    set_callbacks(alpm, emit);
}

fn set_callbacks(alpm: &Alpm, on_event: impl Fn(&Event) + Clone + 'static) {
    let downloads = Rc::new(RefCell::new(Downloads::default()));
    let hooks = Rc::new(RefCell::new(HookTracker::default()));
    alpm.set_dl_cb(
        (downloads.clone(), on_event.clone()),
        |file: &str, event: AnyDownloadEvent, (downloads, on_event)| {
            let mut downloads = downloads.borrow_mut();
            let entry = downloads.files.entry(file.to_owned()).or_default();
            match event.event() {
                DownloadEvent::Init(_) => *entry = (0, 0),
                DownloadEvent::Progress(progress) => {
                    *entry = (
                        progress.downloaded.max(0) as u64,
                        progress.total.max(0) as u64,
                    );
                }
                DownloadEvent::Completed(completion) => {
                    let total = completion.total.max(0) as u64;
                    *entry = (total, total);
                }
                DownloadEvent::Retry(_) => {}
            }
            let received_bytes: u64 = downloads.files.values().map(|(received, _)| received).sum();
            let file_total_bytes: u64 = downloads.files.values().map(|(_, total)| total).sum();
            let total_bytes = file_total_bytes.max(downloads.expected_bytes);
            let step = (total_bytes / DOWNLOAD_STEPS).max(1);
            if received_bytes < downloads.reported_bytes + step && received_bytes < total_bytes {
                return;
            }
            downloads.reported_bytes = received_bytes;
            on_event(&Event::Download {
                received_bytes,
                total_bytes,
            });
        },
    );
    let event_data = (downloads, hooks.clone(), on_event.clone());
    alpm.set_event_cb(
        event_data,
        |event: AnyEvent, (downloads, hooks, on_event)| match event.event() {
            AlpmEvent::RetrieveStart => *downloads.borrow_mut() = Downloads::default(),
            AlpmEvent::PkgRetrieveStart(retrieval) => {
                *downloads.borrow_mut() = Downloads {
                    expected_bytes: retrieval.total_size().max(0) as u64,
                    ..Downloads::default()
                };
                on_event(&Event::Stage(Stage::Download));
            }
            AlpmEvent::TransactionStart => on_event(&Event::Stage(Stage::Install)),
            AlpmEvent::HookStart(hook) => {
                let is_post_transaction = hook.when() == HookWhen::PostTransaction;
                hooks.borrow_mut().is_post_transaction = is_post_transaction;
                if is_post_transaction {
                    on_event(&Event::Stage(Stage::Hooks));
                }
            }
            AlpmEvent::HookRunStart(hook) => {
                let description = hook.desc().unwrap_or(hook.name());
                hooks.borrow_mut().start_hook(description);
                on_event(&Event::Hook {
                    index: hook.position() as u32,
                    count: hook.total() as u32,
                    name: description.to_owned(),
                });
            }
            AlpmEvent::HookRunDone(_) => {
                if let Some(description) = hooks.borrow_mut().finish_hook() {
                    on_event(&Event::HookFailed(description));
                }
            }
            AlpmEvent::ScriptletInfo(info) => {
                on_event(&Event::Line(info.line().trim_end().to_owned()))
            }
            AlpmEvent::PacnewCreated(pacnew_event) => on_event(&Event::Line(format!(
                "{} installed as {}.pacnew",
                pacnew_event.file(),
                pacnew_event.file()
            ))),
            AlpmEvent::PacsaveCreated(pacsave_event) => on_event(&Event::Line(format!(
                "{} saved as {}.pacsave",
                pacsave_event.file(),
                pacsave_event.file()
            ))),
            _ => {}
        },
    );
    alpm.set_progress_cb(
        on_event.clone(),
        |progress: Progress, name: &str, percent: i32, count: usize, index: usize, on_event| {
            if matches!(
                progress,
                Progress::AddStart
                    | Progress::UpgradeStart
                    | Progress::DowngradeStart
                    | Progress::ReinstallStart
                    | Progress::RemoveStart
            ) {
                on_event(&Event::Package {
                    index: index as u32,
                    count: count as u32,
                    name: name.to_owned(),
                    percent: percent.clamp(0, 100) as u32,
                });
            }
        },
    );
    alpm.set_log_cb(
        (hooks, on_event),
        |level: LogLevel, message: &str, (hooks, on_event)| {
            let is_error = level.contains(LogLevel::ERROR);
            hooks.borrow_mut().record_message(is_error);
            let prefix = if is_error {
                "error"
            } else if level.contains(LogLevel::WARNING) {
                "warning"
            } else {
                return;
            };
            on_event(&Event::Line(format!("{prefix}: {}", message.trim_end())));
        },
    );
    alpm.set_question_cb((), |question: AnyQuestion, _| match question.question() {
        Question::InstallIgnorepkg(mut ignore_question) => ignore_question.set_install(false),
        Question::Replace(replace_question) => replace_question.set_replace(true),
        Question::Conflict(mut conflict_question) => conflict_question.set_remove(false),
        Question::Corrupted(mut corruption_question) => corruption_question.set_remove(true),
        Question::RemovePkgs(mut removal_question) => removal_question.set_skip(false),
        Question::SelectProvider(mut provider_question) => provider_question.set_index(0),
        Question::ImportKey(mut key_question) => key_question.set_import(true),
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use alpm::TransFlag;
    use std::path::Path;

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| item.to_string()).collect()
    }

    #[test]
    fn the_user_agent_has_the_shape_of_pacmans() {
        assert_eq!(
            format_user_agent("Linux", "x86_64", "16.0.1"),
            format!(
                "proscenio-packages/{} (Linux x86_64) libalpm/16.0.1",
                env!("CARGO_PKG_VERSION")
            )
        );
    }

    #[test]
    fn the_user_agent_names_the_running_system_as_uname_does() {
        let output = std::process::Command::new("uname")
            .args(["-s", "-m"])
            .output()
            .unwrap();
        let system_and_machine = String::from_utf8(output.stdout).unwrap();
        let (system, machine) = system_and_machine.trim_end().split_once(' ').unwrap();
        assert_eq!(
            describe_user_agent(),
            format_user_agent(system, machine, alpm::version())
        );
    }

    fn remove_package_with_hooks(root: &Path) -> Vec<Event> {
        let database = root.join("var/lib/pacman");
        let package = database.join("local/example-1-1");
        std::fs::create_dir_all(&package).unwrap();
        std::fs::write(database.join("local/ALPM_DB_VERSION"), "9\n").unwrap();
        std::fs::write(
            package.join("desc"),
            "%NAME%\nexample\n\n%VERSION%\n1-1\n\n%ARCH%\nany\n\n",
        )
        .unwrap();
        std::fs::write(package.join("files"), "%FILES%\n\n").unwrap();
        let hook_dir = root.join("hooks");
        std::fs::create_dir_all(&hook_dir).unwrap();
        for (file, action) in [
            (
                "10-before.hook",
                "Description = Before...\nWhen = PreTransaction\nExec = /missing",
            ),
            (
                "20-command.hook",
                "Description = Command...\nWhen = PostTransaction\nExec = /missing",
            ),
            (
                "30-dependency.hook",
                "When = PostTransaction\nExec = /missing\nDepends = missing",
            ),
        ] {
            let trigger = "[Trigger]\nType = Package\nOperation = Remove\nTarget = *";
            std::fs::write(
                hook_dir.join(file),
                format!("{trigger}\n\n[Action]\n{action}\n"),
            )
            .unwrap();
        }

        let mut alpm = Alpm::new(root.to_str().unwrap(), database.to_str().unwrap()).unwrap();
        alpm.set_hookdirs([hook_dir.to_str().unwrap()].iter())
            .unwrap();
        let events = Rc::new(RefCell::new(Vec::new()));
        set_callbacks(&alpm, {
            let events = events.clone();
            move |event: &Event| events.borrow_mut().push(event.clone())
        });
        alpm.trans_init(TransFlag::NONE).unwrap();
        alpm.trans_remove_pkg(alpm.localdb().pkg("example").unwrap())
            .unwrap();
        alpm.trans_prepare().unwrap();
        alpm.trans_commit().unwrap();
        alpm.trans_release().unwrap();
        events.take()
    }

    #[test]
    fn a_transaction_reports_each_failed_hook_that_ran_after_it() {
        let root = std::env::temp_dir().join(format!("proscenio-hooks-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let events = remove_package_with_hooks(&root);
        std::fs::remove_dir_all(&root).unwrap();
        let failed_hooks: Vec<&str> = events
            .iter()
            .filter_map(|event| match event {
                Event::HookFailed(name) => Some(name.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            failed_hooks,
            ["Command...", "30-dependency.hook"],
            "{events:?}"
        );
    }

    #[test]
    fn a_hook_failed_when_its_last_message_is_an_error() {
        let cases = [
            (true, &[][..], None),
            (true, &[false][..], None),
            (true, &[true, false][..], None),
            (true, &[false, true][..], Some("hook".to_owned())),
            (true, &[true][..], Some("hook".to_owned())),
            (false, &[true][..], None),
        ];
        for (index, (is_post_transaction, messages, expected)) in cases.into_iter().enumerate() {
            let mut tracker = HookTracker {
                is_post_transaction,
                is_last_message_error: true,
                ..HookTracker::default()
            };
            tracker.start_hook("hook");
            for is_error in messages {
                tracker.record_message(*is_error);
            }
            assert_eq!(tracker.finish_hook(), expected, "case {index}");
            assert_eq!(tracker.finish_hook(), None, "case {index}");
        }
    }

    #[test]
    fn transactions_run_the_system_hooks_before_the_configured_ones_as_pacman_does() {
        assert_eq!(
            list_hook_dirs(&strings(&["/etc/pacman.d/hooks/"])),
            strings(&[SYSTEM_HOOK_DIR, "/etc/pacman.d/hooks/"])
        );
        assert_eq!(
            list_hook_dirs(&strings(&[SYSTEM_HOOK_DIR, "/etc/pacman.d/hooks/"])),
            strings(&[SYSTEM_HOOK_DIR, "/etc/pacman.d/hooks/"])
        );
    }
}
