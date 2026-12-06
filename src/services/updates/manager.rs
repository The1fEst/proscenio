use gtk4::glib;

use super::HELPER;

const PACKAGE_MANAGERS: [&str; 3] = ["paru", "yay", "pacman"];

pub(super) fn package_manager() -> Option<&'static str> {
    PACKAGE_MANAGERS
        .into_iter()
        .find(|program| glib::find_program_in_path(program).is_some())
}

pub(super) fn repository_query(database: &str) -> [&str; 3] {
    [HELPER, "check", database]
}

pub(super) fn build_plan_query(database: &str) -> [&str; 3] {
    [HELPER, "plan", database]
}

pub(super) fn aur_query(manager: &str) -> Option<[&str; 2]> {
    matches!(manager, "paru" | "yay").then_some([manager, "-Qua"])
}

pub fn install_command<'a>(packages: &[&'a str]) -> Option<Vec<&'a str>> {
    Some(unattended_command(package_manager()?, "-S", packages))
}

pub(super) fn aur_upgrade<'a>(manager: &'a str, packages: &[&'a str]) -> Vec<&'a str> {
    let mut command = replace_sudo(unattended_command(manager, "-Sa", &[]));
    command.extend_from_slice(packages);
    command
}

pub(super) fn build_aur_install<'a>(manager: &'a str, packages: &[&'a str]) -> Vec<&'a str> {
    let mut command = replace_sudo(unattended_command(manager, "-Sa", &["--needed"]));
    command.extend_from_slice(packages);
    command
}

pub(super) fn build_dependency_install<'a>(
    manager: &'a str,
    packages: &[&'a str],
) -> Option<Vec<&'a str>> {
    aur_query(manager)?;
    let mut command = replace_sudo(unattended_command(manager, "-S", &["--asdeps", "--needed"]));
    command.extend_from_slice(packages);
    Some(command)
}

fn replace_sudo(command: Vec<&str>) -> Vec<&str> {
    command
        .into_iter()
        .map(|argument| {
            if argument == "pkexec" {
                HELPER
            } else {
                argument
            }
        })
        .collect()
}

fn unattended_command<'a>(
    manager: &'a str,
    operation: &'a str,
    packages: &[&'a str],
) -> Vec<&'a str> {
    let mut line = match manager {
        "paru" => vec![
            "paru",
            operation,
            "--noconfirm",
            "--skipreview",
            "--batchinstall",
            "--sudo",
            "pkexec",
            "--nosudoloop",
        ],
        "yay" => vec![
            "yay",
            operation,
            "--noconfirm",
            "--answerclean",
            "None",
            "--answerdiff",
            "None",
            "--sudo",
            "pkexec",
            "--nosudoloop",
        ],
        _ => vec!["pkexec", "pacman", operation, "--noconfirm"],
    };
    line.extend_from_slice(packages);
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_aur_upgrade_builds_only_the_confirmed_packages_with_the_helper_in_place_of_sudo() {
        for manager in ["paru", "yay"] {
            let command = aur_upgrade(manager, &["zen-browser-bin", "foo-git"]);
            assert_eq!(command[..2], [manager, "-Sa"]);
            assert!(!command.contains(&"-Sua"), "{manager}");
            assert!(command.contains(&"--noconfirm"), "{manager}");
            assert!(
                command.windows(2).any(|pair| pair == ["--sudo", HELPER]),
                "{manager}"
            );
            assert!(!command.contains(&"pkexec"), "{manager}");
            assert_eq!(command[command.len() - 2..], ["zen-browser-bin", "foo-git"]);
        }
        assert!(!aur_upgrade("paru", &["pkexec"]).ends_with(&[HELPER]));
    }

    #[test]
    fn an_aur_install_skips_installed_packages_and_runs_like_an_aur_upgrade() {
        for manager in ["paru", "yay"] {
            let mut expected = aur_upgrade(manager, &[]);
            expected.extend(["--needed", "mpvpaper", "mayido"]);
            assert_eq!(
                build_aur_install(manager, &["mpvpaper", "mayido"]),
                expected
            );
        }
    }

    #[test]
    fn missing_dependencies_are_installed_by_the_aur_helpers_with_the_helper_in_place_of_sudo() {
        for manager in ["paru", "yay"] {
            let command = build_dependency_install(manager, &["foo-bin", "bar>=2"]).unwrap();
            let mut expected = aur_upgrade(manager, &[]);
            expected[1] = "-S";
            expected.extend(["--asdeps", "--needed", "foo-bin", "bar>=2"]);
            assert_eq!(command, expected, "{manager}");
        }
        assert_eq!(build_dependency_install("pacman", &["foo-bin"]), None);
    }

    #[test]
    fn an_install_runs_like_an_upgrade_with_the_packages_at_the_end() {
        assert_eq!(
            unattended_command("pacman", "-S", &["mpvpaper", "ffmpeg"]),
            [
                "pkexec",
                "pacman",
                "-S",
                "--noconfirm",
                "mpvpaper",
                "ffmpeg"
            ]
        );
        let paru = unattended_command("paru", "-S", &["upscayl-bin"]);
        assert_eq!(paru[..2], ["paru", "-S"]);
        assert_eq!(
            paru[2..paru.len() - 1],
            unattended_command("paru", "-Syu", &[])[2..]
        );
        assert_eq!(paru.last(), Some(&"upscayl-bin"));
    }

    #[test]
    fn repository_updates_come_from_the_helper_so_aur_packages_are_not_listed_twice() {
        assert_eq!(
            repository_query("/tmp/db"),
            ["/usr/lib/proscenio/proscenio-packages", "check", "/tmp/db"]
        );
    }

    #[test]
    fn the_repository_plan_comes_from_the_helper_without_root() {
        assert_eq!(
            build_plan_query("/tmp/db"),
            ["/usr/lib/proscenio/proscenio-packages", "plan", "/tmp/db"]
        );
    }

    #[test]
    fn aur_updates_are_listed_by_the_aur_helpers_only() {
        assert_eq!(aur_query("paru"), Some(["paru", "-Qua"]));
        assert_eq!(aur_query("yay"), Some(["yay", "-Qua"]));
        assert_eq!(aur_query("pacman"), None);
    }
}
