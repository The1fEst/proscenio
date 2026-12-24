use gtk4::gio;
use gtk4::glib;
use proscenio_protocol::catalog::{self, Feature, SystemSetup};
use proscenio_protocol::system::{GNOME_KEYRING_UNIT_FILE, GNOME_KEYRING_UNITS, KEYRING_SERVICE};
use proscenio_protocol::{Decoder, OUTDATED_SYSTEM_STATUS};
use std::cell::Cell;
use std::collections::HashSet;
use std::path::Path;
use std::process::{Output, Stdio};
use std::rc::Rc;

use super::diskspace::check_disk_space;
use super::manager::{aur_query, package_manager};
use super::output::{decode_events, exit_code, watch_output};
use super::runner::{FAILED_STATUS, LoggedCommand};
use super::setup::find_incomplete_setups;
use super::updateprogress::UpdateProgress;
use super::{HELPER, Job, Review, Updates};
use crate::core::{config, process};
use crate::platform::security::keysource::KeySource;
use crate::platform::security::secretservice::SecretService;

const MISSING_STATUS: i32 = 127;
const LOCK_ON_STARTUP: &str = "/lock/launchOnStartup";
pub const KEYRING_PACKAGE: &str = "oo7";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Availability {
    Present,
    Incomplete,
    Repositories,
    Aur,
    AurWithoutHelper,
    OtherKeyring,
}

impl Availability {
    pub fn is_installable(self) -> bool {
        matches!(
            self,
            Availability::Incomplete | Availability::Repositories | Availability::Aur
        )
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PackageState {
    missing_packages: HashSet<String>,
    packages_in_repositories: HashSet<String>,
    has_other_keyring_service: bool,
    incomplete_setups: HashSet<SystemSetup>,
}

impl PackageState {
    pub fn find_availability(&self, feature: &Feature, has_aur_helper: bool) -> Availability {
        let mut missing_packages = feature
            .packages
            .iter()
            .filter(|package| self.missing_packages.contains(**package))
            .peekable();
        if missing_packages.peek().is_none() {
            return if self.needs_setup(feature) {
                Availability::Incomplete
            } else {
                Availability::Present
            };
        }
        if self.has_other_keyring_service && feature.packages.contains(&KEYRING_PACKAGE) {
            return Availability::OtherKeyring;
        }
        if missing_packages.all(|package| self.packages_in_repositories.contains(*package)) {
            return Availability::Repositories;
        }
        if has_aur_helper {
            Availability::Aur
        } else {
            Availability::AurWithoutHelper
        }
    }

    pub fn split_packages(&self, features: &[&Feature]) -> (Vec<String>, Vec<String>) {
        let mut repository_packages: Vec<String> = Vec::new();
        let mut aur_packages: Vec<String> = Vec::new();
        for feature in features {
            let needs_setup = self.needs_setup(feature);
            for package in feature.packages {
                let is_listed = repository_packages
                    .iter()
                    .chain(&aur_packages)
                    .any(|name| name == package);
                let is_missing = self.missing_packages.contains(*package);
                if is_listed || !(is_missing || needs_setup) {
                    continue;
                }
                if feature.setup.is_some()
                    || !is_missing
                    || self.packages_in_repositories.contains(*package)
                {
                    repository_packages.push((*package).to_owned());
                } else {
                    aur_packages.push((*package).to_owned());
                }
            }
        }
        (repository_packages, aur_packages)
    }

    fn needs_setup(&self, feature: &Feature) -> bool {
        feature
            .setup
            .is_some_and(|setup| self.incomplete_setups.contains(&setup))
    }
}

pub fn has_aur_helper() -> bool {
    package_manager().and_then(aur_query).is_some()
}

pub async fn load_package_state() -> Option<PackageState> {
    let mut command = process::command(&["pacman", "-T"]);
    command.args(catalog::packages()).env("LC_ALL", "C");
    let missing_packages = parse_missing(&process::capture(command).await?)?;
    let user = glib::user_name().to_string_lossy().into_owned();
    let mut command = process::command(&["systemctl", "--user", "is-enabled", KEYRING_SERVICE]);
    command.args(GNOME_KEYRING_UNITS).env("LC_ALL", "C");
    let unit_states = process::capture(command)
        .await
        .map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
        .unwrap_or_default();
    let incomplete_setups =
        gio::spawn_blocking(move || find_incomplete_setups(Path::new("/"), &user, &unit_states))
            .await
            .unwrap_or_default();
    if missing_packages.is_empty() {
        return Some(PackageState {
            incomplete_setups,
            ..PackageState::default()
        });
    }
    let mut command = process::command(&["pacman", "-Slq"]);
    command.env("LC_ALL", "C");
    let output = process::capture(command).await?;
    if !output.status.success() {
        return None;
    }
    let packages_in_repositories = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|name| missing_packages.contains(*name))
        .map(str::to_owned)
        .collect();
    let has_other_keyring_service = gio::spawn_blocking(has_other_keyring_service)
        .await
        .unwrap_or(true);
    Some(PackageState {
        missing_packages,
        packages_in_repositories,
        has_other_keyring_service,
        incomplete_setups,
    })
}

fn connect_secret_service() -> SecretService {
    let session_bus = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).ok();
    SecretService::new(session_bus)
}

fn is_secret_service_absent() -> bool {
    connect_secret_service().is_absent()
}

fn has_other_keyring_service() -> bool {
    let service = connect_secret_service();
    if service.is_absent() {
        return false;
    }
    if !Path::new(GNOME_KEYRING_UNIT_FILE).exists() {
        return true;
    }
    match service.find_owner_pid() {
        Some(pid) => std::fs::read_to_string(format!("/proc/{pid}/comm"))
            .map_or(true, |name| !name.starts_with("gnome-keyring")),
        None => service.has_owner() != Some(false),
    }
}

fn build_keyring_unit_commands(
    has_gnome_keyring: bool,
    is_secret_service_absent: bool,
) -> [Vec<&'static str>; 2] {
    let mut gnome_keyring_command = vec![
        "systemctl",
        "--user",
        if has_gnome_keyring { "mask" } else { "unmask" },
    ];
    gnome_keyring_command.extend(GNOME_KEYRING_UNITS);
    let mut keyring_command = vec!["systemctl", "--user", "enable"];
    if is_secret_service_absent {
        keyring_command.push("--now");
    }
    keyring_command.push(KEYRING_SERVICE);
    [gnome_keyring_command, keyring_command]
}

fn reports_outdated_system(wait_status: i32) -> bool {
    exit_code(wait_status) == Some(OUTDATED_SYSTEM_STATUS)
}

fn parse_missing(output: &Output) -> Option<HashSet<String>> {
    match output.status.code() {
        Some(0) => Some(HashSet::new()),
        Some(MISSING_STATUS) => Some(
            String::from_utf8_lossy(&output.stdout)
                .lines()
                .filter(|line| !line.is_empty())
                .map(str::to_owned)
                .collect(),
        ),
        _ => None,
    }
}

impl Updates {
    pub fn install(&self, repository_packages: Vec<String>, aur_packages: Vec<String>) {
        let is_empty = repository_packages.is_empty() && aur_packages.is_empty();
        if is_empty
            || !self.can_start(Job::Install)
            || (!aur_packages.is_empty() && !has_aur_helper())
        {
            return;
        }
        self.begin(Job::Install);
        if let Some(low_space) = check_disk_space(Job::Install, !aur_packages.is_empty()) {
            self.push_log(&low_space.describe());
            self.low_space.replace(Some(low_space));
            self.last_job_succeeded.set(Some(false));
            self.abandon();
            return;
        }
        self.is_installing.set(true);
        self.progress.replace(Some(UpdateProgress::system(
            repository_packages.len(),
            aur_packages.len(),
            !aur_packages.is_empty(),
            0,
        )));
        let review = Review {
            aur_packages,
            ..Review::default()
        };
        let is_started = if repository_packages.is_empty() {
            self.start_session(Job::Install, review)
        } else {
            self.install_from_repositories(&repository_packages, review)
        };
        if !is_started {
            self.push_log("Could not start the installation");
            self.last_job_succeeded.set(Some(false));
            self.abandon();
            return;
        }
        self.listeners.notify();
        self.output_listeners.notify();
    }

    fn install_from_repositories(&self, packages: &[String], review: Review) -> bool {
        let mut line = vec!["pkexec", HELPER, "install"];
        line.extend(packages.iter().map(String::as_str));
        let mut command = process::own_scope(None, &line);
        command.stdout(Stdio::piped());
        let Ok(mut child) = command.spawn() else {
            return false;
        };
        let Some(stdout) = child.stdout.take() else {
            return false;
        };
        self.push_log(&format!("$ {}", line.join(" ")));
        let mut decoder = Decoder::default();
        let package_index = Rc::new(Cell::new(0));
        let updates = self.clone();
        let on_bytes = move |bytes: Option<&[u8]>| {
            for message in decode_events(&mut decoder, bytes) {
                match message {
                    Ok(event) => updates.show_event(&event, &package_index),
                    Err(error) => updates.push_log(&format!("protocol error: {error:?}")),
                }
            }
        };
        let updates = self.clone();
        let names: Vec<&str> = packages.iter().map(String::as_str).collect();
        let setups = catalog::find_setups(&names);
        let has_login_screen_setup = setups.contains(&SystemSetup::LoginScreen);
        let has_keyring_setup = setups.contains(&SystemSetup::Keyring);
        watch_output(
            stdout,
            glib::Pid(child.id() as i32),
            on_bytes,
            move |status| {
                updates
                    .is_system_outdated
                    .set(reports_outdated_system(status));
                if status != 0 {
                    updates.end(status);
                    return;
                }
                if has_login_screen_setup {
                    updates.turn_off_lock_on_startup();
                }
                if has_keyring_setup {
                    updates.set_up_keyring_units(review);
                } else {
                    updates.install_from_aur(review);
                }
            },
        );
        true
    }

    fn turn_off_lock_on_startup(&self) {
        if config::value_bool(LOCK_ON_STARTUP, false) {
            config::store_value(LOCK_ON_STARTUP, false.into());
            self.push_log(
                "Turned off lock.launchOnStartup: the login screen already asks for the password",
            );
        }
    }

    fn set_up_keyring_units(&self, review: Review) {
        let updates = self.clone();
        glib::spawn_future_local(async move {
            let is_secret_service_absent = gio::spawn_blocking(is_secret_service_absent)
                .await
                .unwrap_or(false);
            let [gnome_keyring_command, keyring_command] = build_keyring_unit_commands(
                Path::new(GNOME_KEYRING_UNIT_FILE).exists(),
                is_secret_service_absent,
            );
            let updates_for_enable = updates.clone();
            updates.run_user_command(&gnome_keyring_command, move |status| {
                if status != 0 {
                    updates_for_enable.end(status);
                    return;
                }
                let updates_for_exit = updates_for_enable.clone();
                updates_for_enable.run_user_command(&keyring_command, move |status| {
                    if status == 0 {
                        updates_for_exit.install_from_aur(review);
                    } else {
                        updates_for_exit.end(status);
                    }
                });
            });
        });
    }

    fn run_user_command(&self, command: &[&str], on_exit: impl FnOnce(i32) + 'static) {
        let child_pid = self.run_logged(
            &LoggedCommand {
                text: command.join(" "),
                line: command.iter().map(|word| (*word).to_owned()).collect(),
                environment: Vec::new(),
            },
            |_| {},
            on_exit,
        );
        if child_pid.is_none() {
            self.push_log("Could not start systemctl");
            self.end(FAILED_STATUS);
        }
    }

    fn install_from_aur(&self, review: Review) {
        if review.aur_packages.is_empty() {
            self.end(0);
            return;
        }
        if !has_aur_helper() {
            self.push_log("No paru or yay: the AUR packages are not installed");
            self.end(FAILED_STATUS);
            return;
        }
        if !self.start_session(Job::Install, review) {
            self.push_log("Could not start the installation");
            self.end(FAILED_STATUS);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::i18n;
    use std::os::unix::process::ExitStatusExt;
    use std::process::ExitStatus;

    fn collect_names(items: &[&str]) -> HashSet<String> {
        items.iter().map(|item| item.to_string()).collect()
    }

    #[test]
    fn a_feature_is_installed_from_where_its_missing_packages_are() {
        let state = PackageState {
            missing_packages: collect_names(&["mpvpaper", "ffmpeg", "cava", "satty"]),
            packages_in_repositories: collect_names(&["ffmpeg", "cava", "satty"]),
            has_other_keyring_service: true,
            incomplete_setups: HashSet::new(),
        };
        let cases = [
            (&["networkmanager"][..], true, Availability::Present),
            (&["cava"][..], false, Availability::Repositories),
            (&["grim", "satty"][..], false, Availability::Repositories),
            (&["mpvpaper", "ffmpeg"][..], true, Availability::Aur),
            (
                &["mpvpaper", "ffmpeg"][..],
                false,
                Availability::AurWithoutHelper,
            ),
        ];
        for (packages, has_aur_helper, expected) in cases {
            let feature = Feature {
                summary: "",
                packages,
                setup: None,
            };
            assert_eq!(
                state.find_availability(&feature, has_aur_helper),
                expected,
                "{packages:?}"
            );
        }
        let video = Feature {
            summary: "",
            packages: &["mpvpaper", "ffmpeg"],
            setup: None,
        };
        let wave = Feature {
            summary: "",
            packages: &["cava", "ffmpeg", "grim"],
            setup: None,
        };
        assert_eq!(
            state.split_packages(&[&video, &wave]),
            (
                vec!["ffmpeg".to_owned(), "cava".to_owned()],
                vec!["mpvpaper".to_owned()]
            )
        );
    }

    #[test]
    fn an_installed_feature_whose_setup_is_incomplete_is_offered_again() {
        let brightness = Feature {
            summary: "",
            packages: &["ddcutil"],
            setup: Some(SystemSetup::I2cAccess),
        };
        let wave = Feature {
            summary: "",
            packages: &["cava"],
            setup: None,
        };
        let state = PackageState {
            missing_packages: collect_names(&["cava"]),
            packages_in_repositories: collect_names(&["cava"]),
            has_other_keyring_service: false,
            incomplete_setups: HashSet::from([SystemSetup::I2cAccess]),
        };
        let availability = state.find_availability(&brightness, false);
        assert_eq!(availability, Availability::Incomplete);
        assert!(availability.is_installable());
        assert_eq!(
            state.split_packages(&[&brightness, &wave]),
            (vec!["ddcutil".to_owned(), "cava".to_owned()], Vec::new())
        );
        let complete_state = PackageState {
            incomplete_setups: HashSet::new(),
            ..state
        };
        assert_eq!(
            complete_state.find_availability(&brightness, false),
            Availability::Present
        );
        assert_eq!(
            complete_state.split_packages(&[&brightness, &wave]),
            (vec!["cava".to_owned()], Vec::new())
        );
        let missing_state = PackageState {
            missing_packages: collect_names(&["ddcutil"]),
            ..complete_state
        };
        assert_eq!(
            missing_state.split_packages(&[&brightness]),
            (vec!["ddcutil".to_owned()], Vec::new())
        );
    }

    #[test]
    fn oo7_is_offered_only_when_nothing_else_serves_the_keyring() {
        let keyring = Feature {
            summary: "",
            packages: &["oo7"],
            setup: None,
        };
        let wave = Feature {
            summary: "",
            packages: &["cava"],
            setup: None,
        };
        let cases = [
            (&["cava"][..], false, Availability::Present, false),
            (&["cava"][..], true, Availability::Present, false),
            (
                &["cava", "oo7"][..],
                true,
                Availability::OtherKeyring,
                false,
            ),
            (
                &["cava", "oo7"][..],
                false,
                Availability::Repositories,
                true,
            ),
        ];
        for (missing_packages, has_other_keyring_service, expected, is_installable) in cases {
            let state = PackageState {
                missing_packages: collect_names(missing_packages),
                packages_in_repositories: collect_names(missing_packages),
                has_other_keyring_service,
                incomplete_setups: HashSet::new(),
            };
            for has_aur_helper in [false, true] {
                let availability = state.find_availability(&keyring, has_aur_helper);
                assert_eq!(availability, expected, "{missing_packages:?}");
                assert_eq!(availability.is_installable(), is_installable);
                assert_eq!(
                    state.find_availability(&wave, has_aur_helper),
                    Availability::Repositories
                );
            }
        }
    }

    #[test]
    fn the_keyring_units_follow_whether_gnome_keyring_stays() {
        let cases = [
            (
                true,
                true,
                [
                    "systemctl --user mask gnome-keyring-daemon.service gnome-keyring-daemon.socket",
                    "systemctl --user enable --now oo7-daemon.service",
                ],
            ),
            (
                false,
                false,
                [
                    "systemctl --user unmask gnome-keyring-daemon.service gnome-keyring-daemon.socket",
                    "systemctl --user enable oo7-daemon.service",
                ],
            ),
        ];
        for (has_gnome_keyring, is_secret_service_absent, expected) in cases {
            assert_eq!(
                build_keyring_unit_commands(has_gnome_keyring, is_secret_service_absent)
                    .map(|command| command.join(" ")),
                expected
            );
        }
    }

    #[test]
    fn missing_packages_are_what_pacman_t_prints_when_it_exits_with_127() {
        let build_output = |code: i32, stdout: &str| Output {
            status: ExitStatus::from_raw(code << 8),
            stdout: stdout.as_bytes().to_vec(),
            stderr: Vec::new(),
        };
        assert_eq!(parse_missing(&build_output(0, "")), Some(HashSet::new()));
        assert_eq!(
            parse_missing(&build_output(127, "cava\nmpvpaper\n")),
            Some(collect_names(&["cava", "mpvpaper"]))
        );
        assert_eq!(parse_missing(&build_output(1, "error: no targets")), None);
    }

    #[test]
    fn only_the_outdated_system_status_asks_for_a_system_update() {
        assert!(reports_outdated_system(OUTDATED_SYSTEM_STATUS << 8));
        for wait_status in [0, 1 << 8, 2 << 8, 126 << 8, 127 << 8, 9] {
            assert!(!reports_outdated_system(wait_status), "{wait_status}");
        }
    }

    #[test]
    fn every_feature_and_group_is_translated_in_every_catalog() {
        let keys: HashSet<&str> = catalog::GROUPS
            .iter()
            .map(|group| group.title)
            .chain(catalog::features().map(|feature| feature.summary))
            .collect();
        let translations = i18n::every_translation(&keys);
        for key in keys {
            assert_eq!(
                translations.get(key).map(Vec::len),
                Some(i18n::available().len()),
                "{key}"
            );
        }
    }
}
