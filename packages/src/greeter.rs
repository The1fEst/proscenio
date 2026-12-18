use proscenio_protocol::system::{
    GREETD_CONFIG, GREETER_FILES, GREETER_TMPFILES, is_greeter_config,
};
use std::fs;

use crate::errors::describe_path_error;
use crate::host::{CommandRunner, Host};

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
    let mut host = Host::live();
    if let Err(message) = update_greeter_files(&mut host) {
        host.report(&format!(
            "could not update the login screen files: {message}"
        ));
    }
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
}
