use proscenio_protocol::catalog::{self, SystemSetup};
use proscenio_protocol::system::{
    GNOME_KEYRING_PACKAGE, GROUP_FILE, I2C_GROUP, I2C_MODULE, I2C_MODULE_CONFIG,
    KEYRING_SERVICE_FILE, VIDEO_GROUP, has_group, is_group_member, lists_module,
};

use crate::files::is_name;
use crate::greeter::set_up_login_screen;
use crate::host::{CommandRunner, Host, LiveRunner, TextRunner};
use crate::pacman::PACMAN;
use crate::pam::{add_oo7_to_pam, has_file_without_oo7, requires_gnome_keyring};
use crate::private_database::find_user_name;
use crate::session::read_session_uid;
use crate::transaction::parse_install_names;

const GROUPADD: &str = "/usr/bin/groupadd";
const USERMOD: &str = "/usr/bin/usermod";
const MODPROBE: &str = "/usr/bin/modprobe";
const LOADED_I2C_MODULE: &str = "/sys/module/i2c_dev";
const CONFIG_MODE: u32 = 0o644;

pub fn set_up(names: &[&str]) -> Result<(), String> {
    run_setups(&mut Host::live(LiveRunner), names, true, || {
        find_user_name(read_session_uid()?)
    })
}

pub fn set_up_for_user(user: &str, args: &[String]) -> Result<(), String> {
    if !is_name(user) || user.starts_with('-') {
        return Err(format!("{user:?} is not a user name"));
    }
    let names = parse_install_names(args)?;
    run_setups(&mut Host::live(TextRunner), &names, false, || {
        Ok(user.to_owned())
    })
}

fn run_setups<R: CommandRunner>(
    host: &mut Host<R>,
    names: &[&str],
    can_load_modules: bool,
    user_lookup: impl Fn() -> Result<String, String>,
) -> Result<(), String> {
    for setup in catalog::find_setups(names) {
        match setup {
            SystemSetup::I2cAccess => {
                set_up_i2c_access(host, &user_lookup()?, can_load_modules)?;
            }
            SystemSetup::Keyring => {
                add_oo7_to_pam(host)?;
                remove_gnome_keyring(host);
            }
            SystemSetup::LoginScreen => set_up_login_screen(host)?,
        }
    }
    Ok(())
}

fn set_up_i2c_access<R: CommandRunner>(
    host: &mut Host<R>,
    user: &str,
    can_load_modules: bool,
) -> Result<(), String> {
    let groups = host
        .read(GROUP_FILE)
        .ok_or_else(|| format!("could not read {GROUP_FILE}"))?;
    if !has_group(&groups, I2C_GROUP) && !host.run(GROUPADD, &["--system", I2C_GROUP]) {
        return Err(format!("could not create the group {I2C_GROUP}"));
    }
    if !is_group_member(&groups, VIDEO_GROUP, user) || !is_group_member(&groups, I2C_GROUP, user) {
        let groups = format!("{VIDEO_GROUP},{I2C_GROUP}");
        if !host.run(USERMOD, &["-aG", &groups, "--", user]) {
            return Err(format!("could not add {user} to the groups {groups}"));
        }
        host.report(&format!(
            "added {user} to the groups {groups}, which apply from the next login"
        ));
    }
    let modules = if host.exists(I2C_MODULE_CONFIG) {
        host.read(I2C_MODULE_CONFIG)
            .ok_or_else(|| format!("could not read {I2C_MODULE_CONFIG}"))?
    } else {
        String::new()
    };
    if !lists_module(&modules, I2C_MODULE) {
        if host.exists(I2C_MODULE_CONFIG) {
            host.back_up(I2C_MODULE_CONFIG)?;
        }
        let separator = if modules.is_empty() || modules.ends_with('\n') {
            ""
        } else {
            "\n"
        };
        host.replace(
            I2C_MODULE_CONFIG,
            format!("{modules}{separator}{I2C_MODULE}\n").as_bytes(),
            CONFIG_MODE,
        )?;
        host.report(&format!(
            "{I2C_MODULE_CONFIG} loads {I2C_MODULE} at every boot"
        ));
    }
    if can_load_modules && !host.exists(LOADED_I2C_MODULE) && !host.run(MODPROBE, &[I2C_MODULE]) {
        host.report(&format!(
            "could not load {I2C_MODULE} now, it loads from the next boot"
        ));
    }
    Ok(())
}

fn remove_gnome_keyring<R: CommandRunner>(host: &mut Host<R>) {
    if !host.run_quietly(PACMAN, &["-Q", GNOME_KEYRING_PACKAGE]) {
        return;
    }
    let reason = if !host.run_quietly(PACMAN, &["-Rp", GNOME_KEYRING_PACKAGE]) {
        "another package requires it"
    } else if requires_gnome_keyring(host) {
        "a PAM rule that is not optional uses it"
    } else if has_file_without_oo7(host) {
        "a file in /etc/pam.d uses it without pam_oo7.so"
    } else if !host.exists(KEYRING_SERVICE_FILE) {
        "oo7-daemon.service is not installed"
    } else if host.run(PACMAN, &["-R", "--noconfirm", GNOME_KEYRING_PACKAGE]) {
        host.report("removed gnome-keyring, oo7 serves the keyring from the next login");
        return;
    } else {
        "it could not be removed"
    };
    host.report(&format!("gnome-keyring stays installed, {reason}"));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::tests::Scratch;

    #[test]
    fn i2c_access_adds_the_group_the_membership_and_the_module_that_are_missing() {
        let scratch = Scratch::new("i2c-missing");
        scratch.write(GROUP_FILE, "video:x:985:\n");
        scratch.write(I2C_MODULE_CONFIG, "# monitors\nnvidia_uvm");
        set_up_i2c_access(&mut scratch.host(), "fest", true).unwrap();
        assert_eq!(
            scratch.runner.calls(),
            [
                "/usr/bin/groupadd --system i2c",
                "/usr/bin/usermod -aG video,i2c -- fest",
                "/usr/bin/modprobe i2c-dev",
            ]
        );
        assert_eq!(
            scratch.read(I2C_MODULE_CONFIG).as_deref(),
            Some("# monitors\nnvidia_uvm\ni2c-dev\n")
        );
        assert_eq!(
            scratch.read_backup(I2C_MODULE_CONFIG).as_deref(),
            Some("# monitors\nnvidia_uvm")
        );
    }

    #[test]
    fn setups_run_for_the_given_user_and_the_features_of_the_named_packages() {
        let scratch = Scratch::new("setups-user");
        scratch.write(GROUP_FILE, "video:x:985:ann\ni2c:x:900:ann\n");
        scratch.write(I2C_MODULE_CONFIG, "i2c-dev\n");
        scratch.runner.fail("/usr/bin/pacman -Q gnome-keyring");
        let mut host = scratch.host();
        run_setups(&mut host, &["ddcutil", "oo7"], false, || {
            Ok("fest".to_owned())
        })
        .unwrap();
        assert_eq!(
            scratch.runner.calls(),
            [
                "/usr/bin/usermod -aG video,i2c -- fest",
                "/usr/bin/pacman -Q gnome-keyring",
            ]
        );
        assert!(run_setups(&mut host, &["kitty"], true, || Err("no user".to_owned())).is_ok());
    }

    #[test]
    fn setups_for_a_user_need_a_user_name_and_optional_packages() {
        let cases = [
            ("-r", "ddcutil"),
            ("a/b", "ddcutil"),
            ("", "ddcutil"),
            ("ann", "bash"),
        ];
        for (user, package) in cases {
            assert!(
                set_up_for_user(user, &[package.to_owned()]).is_err(),
                "{user} {package}"
            );
        }
    }

    #[test]
    fn i2c_access_that_is_in_place_changes_nothing() {
        let scratch = Scratch::new("i2c-present");
        scratch.write(GROUP_FILE, "video:x:985:fest\ni2c:x:900:other,fest\n");
        scratch.write(I2C_MODULE_CONFIG, "i2c-dev\n");
        scratch.write(LOADED_I2C_MODULE, "");
        set_up_i2c_access(&mut scratch.host(), "fest", true).unwrap();
        assert_eq!(scratch.runner.calls(), Vec::<String>::new());
        assert_eq!(scratch.runner.lines(), Vec::<String>::new());
        assert_eq!(scratch.read_backup(I2C_MODULE_CONFIG), None);
    }

    #[test]
    fn i2c_access_fails_when_the_group_cannot_be_created() {
        let scratch = Scratch::new("i2c-groupadd");
        scratch.write(GROUP_FILE, "video:x:985:fest\n");
        scratch.runner.fail("/usr/bin/groupadd --system i2c");
        assert!(set_up_i2c_access(&mut scratch.host(), "fest", true).is_err());
        assert_eq!(scratch.runner.calls(), ["/usr/bin/groupadd --system i2c"]);
        assert_eq!(scratch.read(I2C_MODULE_CONFIG), None);
    }

    #[test]
    fn i2c_access_fails_without_a_readable_group_file() {
        let scratch = Scratch::new("i2c-no-groups");
        assert!(set_up_i2c_access(&mut scratch.host(), "fest", true).is_err());
        assert_eq!(scratch.runner.calls(), Vec::<String>::new());
    }

    #[test]
    fn gnome_keyring_goes_only_when_nothing_needs_it_and_oo7_can_serve() {
        let removal = "/usr/bin/pacman -R --noconfirm gnome-keyring";
        let prefix = "gnome-keyring stays installed, ";
        let cases = [
            (
                None,
                "",
                true,
                Some(
                    "removed gnome-keyring, oo7 serves the keyring from the next login".to_owned(),
                ),
            ),
            (Some("/usr/bin/pacman -Q gnome-keyring"), "", true, None),
            (
                Some("/usr/bin/pacman -Rp gnome-keyring"),
                "",
                true,
                Some(format!("{prefix}another package requires it")),
            ),
            (
                None,
                "auth required pam_gnome_keyring.so\n",
                true,
                Some(format!("{prefix}a PAM rule that is not optional uses it")),
            ),
            (
                None,
                "-auth optional pam_gnome_keyring.so\n",
                true,
                Some(format!(
                    "{prefix}a file in /etc/pam.d uses it without pam_oo7.so"
                )),
            ),
            (
                None,
                "",
                false,
                Some(format!("{prefix}oo7-daemon.service is not installed")),
            ),
            (
                Some(removal),
                "",
                true,
                Some(format!("{prefix}it could not be removed")),
            ),
        ];
        for (index, (failing_call, pam, has_service, report)) in cases.into_iter().enumerate() {
            let scratch = Scratch::new(&format!("gnome-keyring-{index}"));
            scratch.write("/etc/pam.d/login", pam);
            if has_service {
                scratch.write(KEYRING_SERVICE_FILE, "");
            }
            if let Some(call) = failing_call {
                scratch.runner.fail(call);
            }
            remove_gnome_keyring(&mut scratch.host());
            assert_eq!(
                scratch.runner.lines(),
                Vec::from_iter(report),
                "case {index}"
            );
            assert_eq!(
                scratch.runner.calls().contains(&removal.to_owned()),
                index == 0 || index == 6,
                "case {index}"
            );
        }
    }
}
