use proscenio_protocol::catalog::{self, SystemSetup};
use proscenio_protocol::system::{
    GNOME_KEYRING_UNIT_FILE, GNOME_KEYRING_UNITS, GREETD_CONFIG, GREETD_PAM, GREETD_SERVICE,
    GREETER_TMPFILES, GROUP_FILE, I2C_GROUP, I2C_MODULE, I2C_MODULE_CONFIG, OO7_PAM_MODULE,
    PAM_DIRECTORY, VIDEO_GROUP, is_greeter_config, is_group_member, is_pam_file_name, lists_module,
    loads_keyring_module, locate, needs_oo7, read_display_manager,
};
use std::collections::HashSet;
use std::path::Path;

pub fn find_incomplete_setups(root: &Path, user: &str, unit_states: &str) -> HashSet<SystemSetup> {
    catalog::features()
        .filter_map(|feature| feature.setup)
        .filter(|setup| !is_complete(*setup, root, user, unit_states))
        .collect()
}

fn has_keyring_units_in_place(root: &Path, unit_states: &str) -> bool {
    let states: Vec<&str> = unit_states.lines().map(str::trim).collect();
    let Some((keyring_state, gnome_keyring_states)) = states.split_first() else {
        return false;
    };
    let are_gnome_keyring_units_masked = gnome_keyring_states.len() == GNOME_KEYRING_UNITS.len()
        && gnome_keyring_states.iter().all(|state| *state == "masked");
    *keyring_state == "enabled"
        && (are_gnome_keyring_units_masked || !locate(root, GNOME_KEYRING_UNIT_FILE).exists())
}

fn has_oo7_in_pam(root: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(locate(root, PAM_DIRECTORY)) else {
        return true;
    };
    !entries.filter_map(Result::ok).any(|entry| {
        is_pam_file_name(&entry.file_name().to_string_lossy())
            && std::fs::read(entry.path())
                .is_ok_and(|bytes| needs_oo7(&String::from_utf8_lossy(&bytes)))
    })
}

fn is_complete(setup: SystemSetup, root: &Path, user: &str, unit_states: &str) -> bool {
    let read = |path: &str| std::fs::read_to_string(locate(root, path)).unwrap_or_default();
    match setup {
        SystemSetup::I2cAccess => {
            let groups = read(GROUP_FILE);
            is_group_member(&groups, I2C_GROUP, user)
                && is_group_member(&groups, VIDEO_GROUP, user)
                && lists_module(&read(I2C_MODULE_CONFIG), I2C_MODULE)
        }
        SystemSetup::Keyring => {
            has_keyring_units_in_place(root, unit_states)
                && (!locate(root, OO7_PAM_MODULE).exists() || has_oo7_in_pam(root))
        }
        SystemSetup::LoginScreen => {
            read_display_manager(root).as_deref() == Some(GREETD_SERVICE)
                && is_greeter_config(&read(GREETD_CONFIG))
                && locate(root, GREETER_TMPFILES).exists()
                && (!locate(root, OO7_PAM_MODULE).exists()
                    || loads_keyring_module(&read(GREETD_PAM)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proscenio_protocol::system::DISPLAY_MANAGER;
    use std::path::PathBuf;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let root =
                std::env::temp_dir().join(format!("proscenio-setup-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).unwrap();
            Scratch(root)
        }

        fn write(&self, path: &str, text: &str) {
            let target = locate(&self.0, path);
            std::fs::create_dir_all(target.parent().unwrap()).unwrap();
            std::fs::write(target, text).unwrap();
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn i2c_access_is_complete_with_both_groups_and_the_module_at_boot() {
        let cases = [
            (
                "video:x:985:fest\ni2c:x:900:fest\n",
                Some("i2c-dev\n"),
                true,
            ),
            (
                "video:x:985:fest\ni2c:x:900:other\n",
                Some("i2c-dev\n"),
                false,
            ),
            ("video:x:985:\ni2c:x:900:fest\n", Some("i2c-dev\n"), false),
            ("video:x:985:fest\n", Some("i2c-dev\n"), false),
            ("video:x:985:fest\ni2c:x:900:fest\n", None, false),
        ];
        for (index, (groups, modules, expected)) in cases.into_iter().enumerate() {
            let scratch = Scratch::new(&format!("i2c-{index}"));
            scratch.write(GROUP_FILE, groups);
            if let Some(modules) = modules {
                scratch.write(I2C_MODULE_CONFIG, modules);
            }
            assert_eq!(
                find_incomplete_setups(&scratch.0, "fest", "").contains(&SystemSetup::I2cAccess),
                !expected,
                "case {index}"
            );
        }
    }

    #[test]
    fn the_login_screen_is_complete_once_greetd_shows_it_at_boot() {
        let greeter_config =
            "command = \"Hyprland --config /usr/share/proscenio/greeter/hyprland.lua\"\n";
        let cases = [
            (
                "greetd.service",
                greeter_config,
                true,
                "-session optional pam_oo7.so\n",
                true,
            ),
            (
                "sddm.service",
                greeter_config,
                true,
                "-session optional pam_oo7.so\n",
                false,
            ),
            ("greetd.service", "command = \"agreety\"\n", true, "", false),
            (
                "greetd.service",
                greeter_config,
                false,
                "-session optional pam_oo7.so\n",
                false,
            ),
            (
                "greetd.service",
                greeter_config,
                true,
                "auth include login\n",
                false,
            ),
        ];
        for (index, (unit, config, has_tmpfiles, pam, expected)) in cases.into_iter().enumerate() {
            let scratch = Scratch::new(&format!("login-{index}"));
            scratch.write(GREETD_CONFIG, config);
            scratch.write(GREETD_PAM, pam);
            scratch.write(OO7_PAM_MODULE, "");
            if has_tmpfiles {
                scratch.write(GREETER_TMPFILES, "");
            }
            let link = locate(&scratch.0, DISPLAY_MANAGER);
            std::fs::create_dir_all(link.parent().unwrap()).unwrap();
            std::os::unix::fs::symlink(unit, link).unwrap();
            assert_eq!(
                find_incomplete_setups(&scratch.0, "fest", "").contains(&SystemSetup::LoginScreen),
                !expected,
                "case {index}"
            );
        }
    }

    #[test]
    fn the_keyring_is_complete_once_oo7_serves_it_and_pam_unlocks_it() {
        let enabled_states = "enabled\nnot-found\nnot-found\n";
        let masked_states = "enabled\nmasked\nmasked\n";
        let migrated_pam = "-auth optional pam_gnome_keyring.so\n-auth optional pam_oo7.so\n";
        let unmigrated_pam = "-auth optional pam_gnome_keyring.so\n";
        let cases = [
            (enabled_states, false, migrated_pam, true),
            (masked_states, true, migrated_pam, true),
            (enabled_states, true, migrated_pam, false),
            (
                "disabled\nnot-found\nnot-found\n",
                false,
                migrated_pam,
                false,
            ),
            ("", false, migrated_pam, false),
            (enabled_states, false, unmigrated_pam, false),
            (enabled_states, false, "auth include system-login\n", true),
        ];
        for (index, (unit_states, has_gnome_keyring, pam, expected)) in
            cases.into_iter().enumerate()
        {
            let scratch = Scratch::new(&format!("keyring-{index}"));
            scratch.write(OO7_PAM_MODULE, "");
            scratch.write("/etc/pam.d/sddm", pam);
            scratch.write("/etc/pam.d/.sddm.proscenio", unmigrated_pam);
            scratch.write("/etc/pam.d/sddm.pacnew", unmigrated_pam);
            if has_gnome_keyring {
                scratch.write(GNOME_KEYRING_UNIT_FILE, "");
            }
            assert_eq!(
                find_incomplete_setups(&scratch.0, "fest", unit_states)
                    .contains(&SystemSetup::Keyring),
                !expected,
                "case {index}"
            );
        }
    }
}
