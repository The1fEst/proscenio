use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use crate::core::process;
use crate::platform::hyprland::hypr;
use crate::platform::system::desktop::{self, DesktopEntry};
use crate::services::media::audio::{Audio, Client, Stream, choose_volume_step};

const REPLY_TIMEOUT: Duration = Duration::from_secs(1);
const LAUNCHERS: &[&str] = &[
    "bash",
    "electron",
    "env",
    "flatpak",
    "gtklaunch",
    "java",
    "python",
    "python3",
    "sh",
    "snap",
    "systemdrun",
    "wine",
    "xdgopen",
];

struct AppIdentity {
    ids: Vec<String>,
    names: Vec<String>,
}

impl AppIdentity {
    fn new(class: &str, entry: Option<&DesktopEntry>) -> Self {
        let mut ids = vec![class.to_owned()];
        let mut names = Vec::new();
        if let Some(entry) = entry {
            ids.push(entry.id.trim_end_matches(".desktop").to_owned());
            ids.extend(entry.string("StartupWMClass"));
            names.push(entry.name());
            names.push(entry.icon());
            names.extend(find_program(&entry.command()));
        }
        names.extend(ids.iter().cloned());
        AppIdentity {
            ids: normalize_all(&ids),
            names: normalize_all(&names),
        }
    }
}

pub fn normalize_alphanumeric(text: &str) -> String {
    text.chars()
        .filter(|character| character.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn normalize_all(names: &[String]) -> Vec<String> {
    names
        .iter()
        .map(|name| normalize_alphanumeric(name))
        .filter(|name| !name.is_empty())
        .collect()
}

fn find_program(command: &[String]) -> Option<String> {
    // A web app's entry runs the browser, whose sound is not the web app's to claim by name.
    if command
        .iter()
        .any(|argument| argument.starts_with("--app=") || argument.starts_with("--app-id="))
    {
        return None;
    }
    let program = command
        .iter()
        .find(|argument| argument.rsplit('/').next() != Some("env") && !argument.contains('='))?;
    let program = program.rsplit('/').next()?;
    (!LAUNCHERS.contains(&normalize_alphanumeric(program).as_str())).then(|| program.to_owned())
}

fn collect_window_owners(windows: &[Value]) -> HashMap<u32, Vec<String>> {
    let mut owners: HashMap<u32, Vec<String>> = HashMap::new();
    for window in windows {
        if window.get("mapped").and_then(Value::as_bool) == Some(false) {
            continue;
        }
        let Some(pid) = window
            .get("pid")
            .and_then(Value::as_u64)
            .and_then(|pid| u32::try_from(pid).ok())
        else {
            continue;
        };
        let class = window.get("class").and_then(Value::as_str);
        owners
            .entry(pid)
            .or_default()
            .push(class.unwrap_or_default().to_lowercase());
    }
    owners
}

fn find_host_pid(stream: &Stream, client: Option<&Client>) -> Option<u32> {
    let Some(client) = client else {
        return stream.pid;
    };
    if client.socket_pid.is_some() {
        return client.socket_pid;
    }
    // A sandbox numbers its processes itself, so its pid can be an unrelated process on the host.
    if client.flatpak_id.is_some() {
        return None;
    }
    stream.pid.or(client.pid)
}

fn matches_names(stream: &Stream, client: Option<&Client>, app: &AppIdentity) -> bool {
    if let Some(flatpak_id) = client.and_then(|client| client.flatpak_id.as_deref()) {
        return app.ids.contains(&normalize_alphanumeric(flatpak_id));
    }
    let binary = normalize_alphanumeric(&stream.binary);
    // Electron apps name their streams after the Chromium they embed.
    let is_borrowed_name = |name: &str| {
        matches!(name, "chromium" | "chromiumbrowser") && !binary.is_empty() && binary != "chromium"
    };
    [&stream.name, &stream.node, &stream.icon]
        .into_iter()
        .map(|name| normalize_alphanumeric(name))
        .filter(|name| !is_borrowed_name(name))
        .chain([binary.clone()])
        .any(|name| app.names.contains(&name))
}

fn select_streams<'a>(
    streams: &'a [Stream],
    clients: &HashMap<u32, Client>,
    owners: &HashMap<u32, Vec<String>>,
    app: &AppIdentity,
    ancestors: impl Fn(u32) -> Vec<u32>,
) -> Vec<&'a Stream> {
    streams
        .iter()
        .filter(|stream| {
            let client = stream.client.and_then(|index| clients.get(&index));
            let classes = find_host_pid(stream, client)
                .and_then(|pid| ancestors(pid).iter().find_map(|pid| owners.get(pid)));
            match classes {
                Some(classes) => classes
                    .iter()
                    .any(|class| app.ids.contains(&normalize_alphanumeric(class))),
                None => matches_names(stream, client, app),
            }
        })
        .collect()
}

fn change_volume(level: f64, steps: &[bool]) -> f64 {
    steps.iter().fold(level, |level, &is_raise| {
        let step = choose_volume_step(level);
        if is_raise {
            (level + step).min(1.0).max(level)
        } else {
            (level - step).max(0.0)
        }
    })
}

#[derive(Default)]
struct StepQueue {
    steps: Vec<bool>,
    requested_at: Option<Instant>,
}

impl StepQueue {
    fn push(&mut self, is_raise: bool, now: Instant) -> bool {
        let is_waiting = self
            .requested_at
            .is_some_and(|requested_at| now - requested_at < REPLY_TIMEOUT);
        if !is_waiting {
            self.steps.clear();
            self.requested_at = Some(now);
        }
        self.steps.push(is_raise);
        !is_waiting
    }

    fn take(&mut self) -> Vec<bool> {
        std::mem::take(&mut self.steps)
    }

    fn finish(&mut self, now: Instant) -> bool {
        let has_steps = !self.steps.is_empty();
        self.requested_at = has_steps.then_some(now);
        has_steps
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AppLevel {
    pub volume: f64,
    pub is_muted: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AppVolume {
    pub name: String,
    pub level: Option<AppLevel>,
}

fn find_loudest_level(levels: &[(&Stream, f64)]) -> Option<AppLevel> {
    let volume = levels
        .iter()
        .map(|(_, volume)| *volume)
        .max_by(f64::total_cmp)?;
    Some(AppLevel {
        volume,
        is_muted: levels.iter().all(|(stream, _)| stream.is_muted),
    })
}

pub struct AppVolumeStepper {
    audio: Audio,
    app_class: String,
    queue: RefCell<StepQueue>,
    on_change: Box<dyn Fn(AppVolume)>,
}

impl AppVolumeStepper {
    pub fn new(
        audio: Audio,
        app_class: String,
        on_change: impl Fn(AppVolume) + 'static,
    ) -> Rc<Self> {
        Rc::new(AppVolumeStepper {
            audio,
            app_class,
            queue: RefCell::default(),
            on_change: Box::new(on_change),
        })
    }

    pub fn step(self: &Rc<Self>, is_raise: bool) {
        if self.queue.borrow_mut().push(is_raise, Instant::now()) {
            self.apply_steps();
        }
    }

    fn apply_steps(self: &Rc<Self>) {
        let stepper = self.clone();
        self.audio.read_clients(move |clients| {
            let reader = stepper.clone();
            stepper.audio.read_streams(true, move |streams| {
                reader.change_streams(&streams, &clients);
            });
        });
    }

    fn change_streams(self: &Rc<Self>, streams: &[Stream], clients: &HashMap<u32, Client>) {
        let steps = self.queue.borrow_mut().take();
        let owners = match hypr::json("clients") {
            Some(Value::Array(windows)) => collect_window_owners(&windows),
            _ => HashMap::new(),
        };
        let entry = desktop::find(&self.app_class);
        let app = AppIdentity::new(&self.app_class, entry.as_ref());
        let app_streams = select_streams(streams, clients, &owners, &app, process::ancestors);
        let levels: Vec<(&Stream, f64)> = app_streams
            .into_iter()
            .map(|stream| (stream, change_volume(stream.volume, &steps)))
            .collect();

        let changed_levels: Vec<&(&Stream, f64)> = levels
            .iter()
            .filter(|(stream, level)| *level != stream.volume)
            .collect();
        let pending_count = Rc::new(Cell::new(changed_levels.len()));
        for (stream, level) in &changed_levels {
            let (stepper, pending_count) = (self.clone(), pending_count.clone());
            self.audio
                .set_sink_input_volume(stream.index, *level, move |_| {
                    pending_count.set(pending_count.get() - 1);
                    if pending_count.get() == 0 {
                        stepper.continue_steps();
                    }
                });
        }
        if changed_levels.is_empty() {
            self.continue_steps();
        }
        let name = entry
            .map(|entry| entry.name())
            .filter(|name| !name.is_empty())
            .or_else(|| {
                let loudest_stream = levels.iter().max_by(|a, b| a.1.total_cmp(&b.1));
                loudest_stream
                    .map(|(stream, _)| stream.name.clone())
                    .filter(|name| !name.is_empty())
            })
            .unwrap_or_else(|| self.app_class.clone());
        (self.on_change)(AppVolume {
            name,
            level: find_loudest_level(&levels),
        });
    }

    fn continue_steps(self: &Rc<Self>) {
        if self.queue.borrow_mut().finish(Instant::now()) {
            self.apply_steps();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BRAVE_PID: u32 = 100;
    const KITTY_PID: u32 = 200;
    const FIREFOX_PID: u32 = 300;

    fn build_stream(name: &str, binary: &str, pid: Option<u32>) -> Stream {
        Stream {
            index: 0,
            name: name.to_owned(),
            media: None,
            icon: String::new(),
            node: name.to_owned(),
            pid,
            binary: binary.to_owned(),
            client: None,
            volume: 1.0,
            is_muted: false,
        }
    }

    fn build_identity(id: &str) -> AppIdentity {
        AppIdentity::new(id, None)
    }

    fn load_identity(file_name: &str, content: &str) -> AppIdentity {
        let directory =
            std::env::temp_dir().join(format!("proscenio-appvolume-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join(file_name);
        std::fs::write(&path, format!("[Desktop Entry]\n{content}")).unwrap();
        let entry = desktop::load(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        AppIdentity::new(file_name.trim_end_matches(".desktop"), Some(&entry))
    }

    fn fake_ancestors(pid: u32) -> Vec<u32> {
        match pid {
            101 => vec![101, BRAVE_PID],
            202 => vec![202, 201, KITTY_PID],
            FIREFOX_PID => vec![FIREFOX_PID, 201, KITTY_PID],
            _ => vec![pid],
        }
    }

    fn owns(app: &AppIdentity, stream: Stream, client: Option<Client>) -> bool {
        let build_window =
            |pid: u32, class: &str| serde_json::json!({"pid": pid, "class": class, "mapped": true});
        let owners = collect_window_owners(&[
            build_window(BRAVE_PID, "brave-origin"),
            build_window(BRAVE_PID, "brave-music-Default"),
            build_window(KITTY_PID, "kitty"),
            build_window(FIREFOX_PID, "Firefox"),
        ]);
        let stream = Stream {
            client: client.as_ref().map(|_| 5),
            ..stream
        };
        let clients = client.map(|client| (5, client)).into_iter().collect();
        !select_streams(&[stream], &clients, &owners, app, fake_ancestors).is_empty()
    }

    #[test]
    fn a_stream_belongs_to_the_nearest_process_that_has_a_window() {
        for (id, pid, expected) in [
            ("brave-origin", 101, true),
            ("kitty", 101, false),
            ("kitty", 202, true),
            ("firefox", FIREFOX_PID, true),
            ("kitty", FIREFOX_PID, false),
        ] {
            let is_owned = owns(
                &build_identity(id),
                build_stream("mpv", "mpv", Some(pid)),
                None,
            );
            assert_eq!(is_owned, expected, "{id} {pid}");
        }
        assert!(!owns(
            &build_identity("mpv"),
            build_stream("mpv", "mpv", Some(202)),
            None
        ));
    }

    #[test]
    fn every_window_class_of_one_process_shares_its_streams() {
        for id in ["brave-origin", "brave-music-default"] {
            assert!(owns(
                &build_identity(id),
                build_stream("Brave", "brave", Some(101)),
                None
            ));
        }
    }

    #[test]
    fn a_stream_without_a_window_is_matched_by_whole_names() {
        for (id, name, binary, expected) in [
            ("mpv", "mpv Media Player", "mpv", true),
            ("sone-gpui", "Sone-GPUI", "", true),
            ("spot", "Spotify", "spotify", false),
            ("spotify", "Spot", "spot", false),
            ("chromium", "Chromium", "Discord", false),
            ("discord", "Chromium", "Discord", true),
            ("chromium", "Chromium", "chromium", true),
            ("", "", "", false),
        ] {
            let is_owned = owns(
                &build_identity(id),
                build_stream(name, binary, Some(999)),
                None,
            );
            assert_eq!(is_owned, expected, "{id} {name} {binary}");
        }
    }

    #[test]
    fn a_desktop_entry_adds_its_names_but_not_a_launcher_or_a_web_apps_browser() {
        let player = load_identity(
            "org.example.Player.desktop",
            "Name=Example Player\nIcon=example-icon\nExec=env A=b /usr/bin/example-bin %U\n",
        );
        for name in ["Example Player", "example-icon", "example-bin"] {
            assert!(owns(&player, build_stream(name, "", None), None), "{name}");
        }
        let env_app = load_identity(
            "wrapped.desktop",
            "Name=Wrapped\nExec=/usr/bin/env A=b wrapped-bin\n",
        );
        assert!(owns(&env_app, build_stream("wrapped-bin", "", None), None));
        for (content, binary) in [
            ("Name=Script\nExec=python3 /opt/script.py\n", "python3"),
            (
                "Name=Sandboxed\nExec=flatpak run org.example.App\n",
                "flatpak",
            ),
            ("Name=Music\nExec=brave --app-id=abc\n", "brave"),
        ] {
            let app = load_identity("launched.desktop", content);
            assert!(
                !owns(&app, build_stream("x", binary, None), None),
                "{binary}"
            );
        }
    }

    #[test]
    fn a_sandboxed_stream_is_matched_by_its_app_id_and_not_by_its_process_id() {
        let sandboxed_client = Client {
            pid: Some(101),
            socket_pid: None,
            flatpak_id: Some("org.example.App".to_owned()),
        };
        let build_chromium_stream = || build_stream("Chromium", "brave", Some(101));
        assert!(!owns(
            &build_identity("brave-origin"),
            build_chromium_stream(),
            Some(sandboxed_client.clone())
        ));
        assert!(!owns(
            &build_identity("chromium"),
            build_chromium_stream(),
            Some(sandboxed_client.clone())
        ));
        assert!(owns(
            &build_identity("org.example.app"),
            build_chromium_stream(),
            Some(sandboxed_client)
        ));
    }

    #[test]
    fn a_stream_without_a_process_id_takes_its_clients() {
        let native_client = Client {
            pid: Some(5),
            socket_pid: Some(202),
            flatpak_id: None,
        };
        assert!(owns(
            &build_identity("kitty"),
            build_stream("larp.exe", "", None),
            Some(native_client)
        ));
    }

    #[test]
    fn each_notch_steps_from_the_level_the_one_before_left() {
        for (level, steps, expected) in [
            (0.5, vec![true, true, true], 0.56),
            (0.5, vec![false], 0.48),
            (0.095, vec![true, true], 0.125),
            (0.1, vec![false, false], 0.07),
            (0.99, vec![true, true], 1.0),
            (1.3, vec![true], 1.3),
            (1.3, vec![false], 1.28),
            (0.005, vec![false], 0.0),
        ] {
            let volume = change_volume(level, &steps);
            assert!(
                (volume - expected).abs() < 1e-9,
                "{level} {steps:?}: {volume}"
            );
        }
    }

    #[test]
    fn an_app_shows_its_loudest_stream_and_is_muted_when_all_are() {
        let build_muted_stream = |is_muted| Stream {
            is_muted,
            ..build_stream("mpv", "mpv", None)
        };
        let (muted_stream, audible_stream) = (build_muted_stream(true), build_muted_stream(false));
        let build_level = |volume, is_muted| Some(AppLevel { volume, is_muted });
        for (levels, expected) in [
            (vec![], None),
            (
                vec![(&muted_stream, 0.4), (&audible_stream, 0.2)],
                build_level(0.4, false),
            ),
            (
                vec![(&muted_stream, 0.4), (&muted_stream, 0.7)],
                build_level(0.7, true),
            ),
        ] {
            assert_eq!(find_loudest_level(&levels), expected);
        }
    }

    #[test]
    fn notches_during_a_request_wait_for_its_answer() {
        let start = Instant::now();
        let mut queue = StepQueue::default();
        assert!(queue.push(true, start));
        assert!(!queue.push(true, start));
        assert_eq!(queue.take(), [true, true]);
        assert!(!queue.push(false, start));
        assert!(queue.finish(start));
        assert_eq!(queue.take(), [false]);
        assert!(!queue.finish(start));
        assert!(queue.push(true, start));
    }

    #[test]
    fn an_unanswered_request_is_given_up() {
        let start = Instant::now();
        let mut queue = StepQueue::default();
        assert!(queue.push(true, start));
        assert!(queue.push(false, start + REPLY_TIMEOUT));
        assert_eq!(queue.take(), [false]);
    }
}
