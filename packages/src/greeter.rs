use proscenio_protocol::system::{
    GREETD_CONFIG, GREETD_SERVICE, GREETER_FILES, GREETER_TMPFILES, is_greeter_config,
    read_display_manager,
};
use std::fs;

use crate::errors::describe_path_error;
use crate::files::is_name;
use crate::host::{CommandRunner, Host, LiveRunner};
use crate::pam::add_oo7_to_greetd;

const GREETER_TARGETS: [(&str, &str); 2] = [
    ("greetd.toml", GREETD_CONFIG),
    ("tmpfiles.conf", GREETER_TMPFILES),
];
const GREETER_DROP_IN: &str = "/etc/systemd/system/greetd.service.d/proscenio.conf";
const PACKAGED_GREETER_DROP_IN: &str = "/usr/lib/systemd/system/greetd.service.d/proscenio.conf";
const GREETER_FILE_MODE: u32 = 0o644;
const SYSTEMCTL: &str = "/usr/bin/systemctl";
const SYSTEMD_TMPFILES: &str = "/usr/bin/systemd-tmpfiles";

pub fn refresh_greeter_files() {
    let mut host = Host::live(LiveRunner);
    if let Err(message) = update_greeter_files(&mut host) {
        host.report(&format!(
            "could not update the login screen files: {message}"
        ));
    }
}

pub fn set_up_login_screen<R: CommandRunner>(host: &mut Host<R>) -> Result<(), String> {
    if !host.locate(GREETER_FILES).is_dir() {
        return Err("the installed proscenio has no login screen, update it first".to_owned());
    }
    for (name, target) in GREETER_TARGETS {
        if install_greeter_file(host, name, target)? {
            host.report(&format!("installed {target}"));
        }
    }
    remove_greeter_drop_in(host)?;
    create_greeter_dirs(host)?;
    add_oo7_to_greetd(host)?;
    switch_display_manager(host)
}

fn switch_display_manager<R: CommandRunner>(host: &mut Host<R>) -> Result<(), String> {
    let current_unit = read_display_manager(host.root())
        .filter(|unit| is_name(unit) && !unit.starts_with('-') && unit.ends_with(".service"));
    if let Some(unit) = current_unit
        .as_deref()
        .filter(|unit| *unit != GREETD_SERVICE)
    {
        if host.run(SYSTEMCTL, &["disable", unit]) {
            host.report(&format!("disabled {unit}, its package and settings stay"));
        } else {
            host.report(&format!("could not disable {unit}"));
        }
    }
    if host.run(SYSTEMCTL, &["enable", GREETD_SERVICE]) {
        host.report("the login screen shows from the next boot");
        return Ok(());
    }
    let is_restored = match current_unit.as_deref() {
        Some(GREETD_SERVICE) | None => true,
        Some(unit) => host.run(SYSTEMCTL, &["enable", unit]),
    };
    Err(if is_restored {
        format!("{GREETD_SERVICE} could not be enabled, the login stays as it is")
    } else {
        format!("{GREETD_SERVICE} could not be enabled, and no display manager is enabled now")
    })
}

fn update_greeter_files<R: CommandRunner>(host: &mut Host<R>) -> Result<(), String> {
    let is_in_use = host.locate(GREETER_FILES).is_dir()
        && host
            .read(GREETD_CONFIG)
            .is_some_and(|config| is_greeter_config(&config));
    if !is_in_use {
        return Ok(());
    }
    for (name, target) in GREETER_TARGETS {
        if host.locate(&format!("{GREETER_FILES}/{name}")).is_file()
            && install_greeter_file(host, name, target)?
        {
            host.report(&format!(
                "updated {target}, the login screen uses it from the next boot"
            ));
            if target == GREETER_TMPFILES {
                create_greeter_dirs(host)?;
            }
        }
    }
    remove_greeter_drop_in(host)
}

fn install_greeter_file<R: CommandRunner>(
    host: &mut Host<R>,
    name: &str,
    target: &str,
) -> Result<bool, String> {
    let source = format!("{GREETER_FILES}/{name}");
    let bytes = host
        .read_bytes(&source)
        .ok_or_else(|| format!("could not read {source}"))?;
    if host.read_bytes(target).as_ref() == Some(&bytes) {
        return Ok(false);
    }
    if host.exists(target) {
        host.back_up(target)?;
    }
    host.replace(target, &bytes, GREETER_FILE_MODE)?;
    Ok(true)
}

fn create_greeter_dirs<R: CommandRunner>(host: &mut Host<R>) -> Result<(), String> {
    if host.run(SYSTEMD_TMPFILES, &["--create", GREETER_TMPFILES]) {
        Ok(())
    } else {
        Err(format!("could not create what {GREETER_TMPFILES} lists"))
    }
}

fn remove_greeter_drop_in<R: CommandRunner>(host: &mut Host<R>) -> Result<(), String> {
    if !host.exists(PACKAGED_GREETER_DROP_IN) || !host.exists(GREETER_DROP_IN) {
        return Ok(());
    }
    host.back_up(GREETER_DROP_IN)?;
    let drop_in = host.locate(GREETER_DROP_IN);
    fs::remove_file(&drop_in).map_err(|error| describe_path_error(&drop_in, error))?;
    if let Some(dir) = drop_in.parent() {
        let _ = fs::remove_dir(dir);
    }
    host.report(&format!(
        "removed {GREETER_DROP_IN}, the package of the shell provides the drop-in"
    ));
    if !host.run(SYSTEMCTL, &["daemon-reload"]) {
        host.report("could not reload systemd, the old drop-in applies until the next boot");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::tests::Scratch;
    use proscenio_protocol::system::{DISPLAY_MANAGER, GREETD_PAM, OO7_PAM_MODULE};

    const GREETER_CONFIG: &str = "[default_session]\ncommand = \"Hyprland --config /usr/share/proscenio/greeter/hyprland.lua\"\n";

    fn fill_greeter_files(scratch: &Scratch) {
        scratch.write(&format!("{GREETER_FILES}/greetd.toml"), GREETER_CONFIG);
        scratch.write(
            &format!("{GREETER_FILES}/tmpfiles.conf"),
            "d /var/lib/proscenio\n",
        );
    }

    #[test]
    fn greeter_files_that_differ_are_backed_up_and_replaced_when_greetd_shows_the_greeter() {
        let scratch = Scratch::new("greeter-update");
        fill_greeter_files(&scratch);
        let old_config = format!("{GREETER_CONFIG}# old\n");
        scratch.write(GREETD_CONFIG, &old_config);
        scratch.write(GREETER_TMPFILES, "d /var/lib/proscenio 0755 root root\n");
        update_greeter_files(&mut scratch.host()).unwrap();
        assert_eq!(scratch.read(GREETD_CONFIG).as_deref(), Some(GREETER_CONFIG));
        assert_eq!(
            scratch.read_backup(GREETD_CONFIG).as_deref(),
            Some(old_config.as_str())
        );
        assert_eq!(
            scratch.read(GREETER_TMPFILES).as_deref(),
            Some("d /var/lib/proscenio\n")
        );
        assert_eq!(
            scratch.runner.calls(),
            ["/usr/bin/systemd-tmpfiles --create /etc/tmpfiles.d/proscenio-greeter.conf"]
        );
    }

    #[test]
    fn a_greeter_file_that_links_nowhere_is_replaced_without_a_backup() {
        let scratch = Scratch::new("greeter-dangling");
        fill_greeter_files(&scratch);
        scratch.write(GREETD_CONFIG, GREETER_CONFIG);
        let link = scratch.locate(GREETER_TMPFILES);
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink("/nowhere", link).unwrap();
        update_greeter_files(&mut scratch.host()).unwrap();
        assert_eq!(
            scratch.read(GREETER_TMPFILES).as_deref(),
            Some("d /var/lib/proscenio\n")
        );
        assert_eq!(scratch.read_backup(GREETER_TMPFILES), None);
    }

    #[test]
    fn greeter_files_stay_when_greetd_shows_another_greeter() {
        let scratch = Scratch::new("greeter-other");
        fill_greeter_files(&scratch);
        let other_config = "[default_session]\ncommand = \"tuigreet\"\n";
        scratch.write(GREETD_CONFIG, other_config);
        scratch.write(GREETER_DROP_IN, "[Service]\n");
        scratch.write(PACKAGED_GREETER_DROP_IN, "[Service]\n");
        update_greeter_files(&mut scratch.host()).unwrap();
        assert_eq!(scratch.read(GREETD_CONFIG).as_deref(), Some(other_config));
        assert_eq!(scratch.read(GREETER_TMPFILES), None);
        assert!(scratch.read(GREETER_DROP_IN).is_some());
        assert_eq!(scratch.runner.calls(), Vec::<String>::new());
    }

    #[test]
    fn an_old_drop_in_goes_once_the_package_has_its_own() {
        let scratch = Scratch::new("greeter-drop-in");
        fill_greeter_files(&scratch);
        scratch.write(GREETD_CONFIG, GREETER_CONFIG);
        scratch.write(GREETER_TMPFILES, "d /var/lib/proscenio\n");
        scratch.write(GREETER_DROP_IN, "[Service]\nRestart=always\n");
        update_greeter_files(&mut scratch.host()).unwrap();
        assert!(scratch.read(GREETER_DROP_IN).is_some());
        scratch.write(PACKAGED_GREETER_DROP_IN, "[Service]\n");
        update_greeter_files(&mut scratch.host()).unwrap();
        assert_eq!(scratch.read(GREETER_DROP_IN), None);
        assert!(
            !scratch
                .locate("/etc/systemd/system/greetd.service.d")
                .exists()
        );
        assert_eq!(
            scratch.read_backup(GREETER_DROP_IN).as_deref(),
            Some("[Service]\nRestart=always\n")
        );
        assert_eq!(scratch.runner.calls(), ["/usr/bin/systemctl daemon-reload"]);
    }

    fn link_display_manager(scratch: &Scratch, unit: &str) {
        let link = scratch.locate(DISPLAY_MANAGER);
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(format!("/usr/lib/systemd/system/{unit}"), link).unwrap();
    }

    #[test]
    fn the_login_screen_replaces_the_display_manager_with_greetd() {
        let scratch = Scratch::new("greeter-login");
        fill_greeter_files(&scratch);
        scratch.write(GREETD_CONFIG, "[default_session]\ncommand = \"agreety\"\n");
        scratch.write(GREETD_PAM, "auth include login\n");
        scratch.write(OO7_PAM_MODULE, "");
        link_display_manager(&scratch, "sddm.service");
        set_up_login_screen(&mut scratch.host()).unwrap();
        assert_eq!(scratch.read(GREETD_CONFIG).as_deref(), Some(GREETER_CONFIG));
        assert_eq!(
            scratch.read(GREETER_TMPFILES).as_deref(),
            Some("d /var/lib/proscenio\n")
        );
        assert!(scratch.read_backup(GREETD_CONFIG).is_some());
        assert!(scratch.read(GREETD_PAM).unwrap().contains("pam_oo7.so"));
        assert_eq!(
            scratch.runner.calls(),
            [
                "/usr/bin/systemd-tmpfiles --create /etc/tmpfiles.d/proscenio-greeter.conf",
                "/usr/bin/systemctl disable sddm.service",
                "/usr/bin/systemctl enable greetd.service",
            ]
        );
    }

    #[test]
    fn a_display_manager_comes_back_when_greetd_cannot_be_enabled() {
        let cases = [
            (Some("sddm.service"), true, "the login stays as it is"),
            (
                Some("sddm.service"),
                false,
                "no display manager is enabled now",
            ),
            (Some("greetd.service"), true, "the login stays as it is"),
            (None, true, "the login stays as it is"),
            (Some("sddm"), true, "the login stays as it is"),
        ];
        for (index, (unit, can_restore, message_suffix)) in cases.into_iter().enumerate() {
            let scratch = Scratch::new(&format!("greeter-fallback-{index}"));
            fill_greeter_files(&scratch);
            scratch.write(GREETD_PAM, "auth include login\n");
            if let Some(unit) = unit {
                link_display_manager(&scratch, unit);
            }
            scratch
                .runner
                .fail("/usr/bin/systemctl enable greetd.service");
            if !can_restore {
                scratch
                    .runner
                    .fail("/usr/bin/systemctl enable sddm.service");
            }
            let message = set_up_login_screen(&mut scratch.host()).unwrap_err();
            assert!(message.ends_with(message_suffix), "case {index}: {message}");
            let calls = scratch.runner.calls();
            assert_eq!(
                calls.contains(&"/usr/bin/systemctl enable sddm.service".to_owned()),
                unit == Some("sddm.service"),
                "case {index}"
            );
            assert!(
                !calls.contains(&"/usr/bin/systemctl disable greetd.service".to_owned()),
                "case {index}"
            );
        }
    }

    #[test]
    fn the_login_screen_needs_the_greeter_files_of_the_package() {
        let scratch = Scratch::new("greeter-missing");
        assert!(set_up_login_screen(&mut scratch.host()).is_err());
        assert_eq!(scratch.runner.calls(), Vec::<String>::new());
    }
}
