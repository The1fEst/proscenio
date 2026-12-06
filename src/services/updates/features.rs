use gtk4::glib;
use proscenio_protocol::catalog::{self, Feature};
use proscenio_protocol::{Decoder, OUTDATED_SYSTEM_STATUS};
use std::cell::Cell;
use std::collections::HashSet;
use std::process::{Output, Stdio};
use std::rc::Rc;

use super::manager::{aur_query, package_manager};
use super::output::{decode_events, exit_code, watch_output};
use super::runner::FAILED_STATUS;
use super::updateprogress::UpdateProgress;
use super::{HELPER, Job, Review, Updates};
use crate::core::process;

const MISSING_STATUS: i32 = 127;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Availability {
    Present,
    Repositories,
    Aur,
    AurWithoutHelper,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PackageState {
    missing_packages: HashSet<String>,
    packages_in_repositories: HashSet<String>,
}

impl PackageState {
    pub fn find_availability(&self, feature: &Feature, has_aur_helper: bool) -> Availability {
        let mut missing_packages = feature
            .packages
            .iter()
            .filter(|package| self.missing_packages.contains(**package))
            .peekable();
        if missing_packages.peek().is_none() {
            return Availability::Present;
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

    pub fn split_missing(&self, features: &[&Feature]) -> (Vec<String>, Vec<String>) {
        let mut repository_packages: Vec<String> = Vec::new();
        let mut aur_packages: Vec<String> = Vec::new();
        for package in features.iter().flat_map(|feature| feature.packages) {
            let is_listed = repository_packages
                .iter()
                .chain(&aur_packages)
                .any(|name| name == package);
            if is_listed || !self.missing_packages.contains(*package) {
                continue;
            }
            if self.packages_in_repositories.contains(*package) {
                repository_packages.push((*package).to_owned());
            } else {
                aur_packages.push((*package).to_owned());
            }
        }
        (repository_packages, aur_packages)
    }
}

pub fn has_aur_helper() -> bool {
    package_manager().and_then(aur_query).is_some()
}

pub async fn load_package_state() -> Option<PackageState> {
    let mut command = process::command(&["pacman", "-T"]);
    command.args(catalog::packages()).env("LC_ALL", "C");
    let missing_packages = parse_missing(&process::capture(command).await?)?;
    if missing_packages.is_empty() {
        return Some(PackageState::default());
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
    Some(PackageState {
        missing_packages,
        packages_in_repositories,
    })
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
            self.start_session(Job::Install, review, None)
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
        watch_output(
            stdout,
            glib::Pid(child.id() as i32),
            on_bytes,
            move |status| {
                updates
                    .is_system_outdated
                    .set(reports_outdated_system(status));
                if status != 0 || review.aur_packages.is_empty() {
                    updates.end(status);
                    return;
                }
                if !has_aur_helper() {
                    updates.push_log("No paru or yay: the AUR packages are not installed");
                    updates.end(FAILED_STATUS);
                    return;
                }
                if !updates.start_session(Job::Install, review, None) {
                    updates.push_log("Could not start the installation");
                    updates.end(FAILED_STATUS);
                }
            },
        );
        true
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
        };
        let wave = Feature {
            summary: "",
            packages: &["cava", "ffmpeg", "grim"],
        };
        assert_eq!(
            state.split_missing(&[&video, &wave]),
            (
                vec!["ffmpeg".to_owned(), "cava".to_owned()],
                vec!["mpvpaper".to_owned()]
            )
        );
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
