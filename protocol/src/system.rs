use std::path::{Path, PathBuf};

pub const GROUP_FILE: &str = "/etc/group";
pub const I2C_GROUP: &str = "i2c";
pub const VIDEO_GROUP: &str = "video";
pub const I2C_MODULE: &str = "i2c-dev";
pub const I2C_MODULE_CONFIG: &str = "/etc/modules-load.d/i2c-dev.conf";
pub const GREETER_FILES: &str = "/usr/share/proscenio/greeter";
pub const GREETD_CONFIG: &str = "/etc/greetd/config.toml";
pub const GREETER_TMPFILES: &str = "/etc/tmpfiles.d/proscenio-greeter.conf";
pub const GREETD_PAM: &str = "/etc/pam.d/greetd";
pub const GREETD_SERVICE: &str = "greetd.service";
pub const DISPLAY_MANAGER: &str = "/etc/systemd/system/display-manager.service";
pub const OO7_PAM_MODULE: &str = "/usr/lib/security/pam_oo7.so";
pub const PAM_DIRECTORY: &str = "/etc/pam.d";
pub const PAM_VENDOR_DIRECTORY: &str = "/usr/lib/pam.d";
pub const GNOME_KEYRING_PACKAGE: &str = "gnome-keyring";
pub const GNOME_KEYRING_UNITS: [&str; 2] = [
    "gnome-keyring-daemon.service",
    "gnome-keyring-daemon.socket",
];
pub const GNOME_KEYRING_UNIT_FILE: &str = "/usr/lib/systemd/user/gnome-keyring-daemon.service";
pub const KEYRING_SERVICE: &str = "oo7-daemon.service";
pub const KEYRING_SERVICE_FILE: &str = "/usr/lib/systemd/user/oo7-daemon.service";

pub fn locate(root: &Path, path: &str) -> PathBuf {
    root.join(path.trim_start_matches('/'))
}

pub fn has_group(groups: &str, group: &str) -> bool {
    groups
        .lines()
        .any(|line| line.split(':').next() == Some(group))
}

pub fn is_group_member(groups: &str, group: &str, user: &str) -> bool {
    groups.lines().any(|line| {
        let fields: Vec<&str> = line.split(':').collect();
        fields.first() == Some(&group)
            && fields
                .get(3)
                .is_some_and(|members| members.split(',').any(|member| member.trim() == user))
    })
}

pub fn lists_module(modules: &str, module: &str) -> bool {
    modules
        .lines()
        .any(|line| line.trim().replace('_', "-") == module.replace('_', "-"))
}

pub fn is_greeter_config(config: &str) -> bool {
    config.lines().any(|line| {
        line.trim_start()
            .strip_prefix("command")
            .is_some_and(|rest| {
                rest.trim_start().starts_with('=') && rest.contains(&format!("{GREETER_FILES}/"))
            })
    })
}

pub fn strip_comment(line: &str) -> &str {
    line.split('#').next().unwrap_or_default()
}

pub fn loads_keyring_module(pam: &str) -> bool {
    pam.lines().any(|line| {
        let code = strip_comment(line);
        code.contains("pam_oo7.so") || code.contains("pam_gnome_keyring.so")
    })
}

pub fn uses_gnome_keyring(line: &str) -> bool {
    strip_comment(line).contains("pam_gnome_keyring.so")
}

pub fn is_pam_file_name(name: &str) -> bool {
    !name.starts_with('.')
        && ![".pacnew", ".pacsave", ".pacorig"]
            .iter()
            .any(|suffix| name.ends_with(suffix))
}

pub fn needs_oo7(pam: &str) -> bool {
    pam.lines().any(uses_gnome_keyring)
        && !pam
            .lines()
            .any(|line| strip_comment(line).contains("pam_oo7.so"))
}

pub fn read_display_manager(root: &Path) -> Option<String> {
    let target = std::fs::read_link(locate(root, DISPLAY_MANAGER)).ok()?;
    Some(target.file_name()?.to_str()?.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_of_the_system_is_found_under_the_root() {
        assert_eq!(
            locate(Path::new("/tmp/root"), "/etc/group"),
            Path::new("/tmp/root/etc/group")
        );
        assert_eq!(
            locate(Path::new("/"), "/etc/group"),
            Path::new("/etc/group")
        );
    }

    #[test]
    fn group_members_are_the_names_in_the_fourth_field() {
        let groups = "video:x:985:alice,bob\ni2c:x:900:\nwheel:x:998:carol\n";
        assert!(has_group(groups, "i2c"));
        assert!(!has_group(groups, "i2"));
        assert!(is_group_member(groups, "video", "bob"));
        assert!(is_group_member(groups, "video", "alice"));
        assert!(!is_group_member(groups, "i2c", "alice"));
        assert!(!is_group_member(groups, "wheel", "alice"));
        assert!(!is_group_member(groups, "audio", "alice"));
        assert!(!is_group_member(groups, "video", "ali"));
    }

    #[test]
    fn a_module_is_listed_on_a_line_of_its_own() {
        assert!(lists_module("i2c-dev\n", "i2c-dev"));
        assert!(lists_module("# monitors\n  i2c-dev  \n", "i2c-dev"));
        assert!(lists_module("nvidia_uvm\ni2c_dev\n", "i2c-dev"));
        assert!(!lists_module("#i2c-dev\n", "i2c-dev"));
        assert!(!lists_module("i2c-dev-extra\n", "i2c-dev"));
        assert!(!lists_module("", "i2c-dev"));
    }

    #[test]
    fn greetd_shows_the_greeter_when_its_command_runs_the_greeter_files() {
        assert!(is_greeter_config(
            "[default_session]\ncommand = \"Hyprland --config /usr/share/proscenio/greeter/hyprland.lua\"\n"
        ));
        assert!(is_greeter_config(
            "  command=\"x /usr/share/proscenio/greeter/hyprland.lua\""
        ));
        assert!(!is_greeter_config("command = \"tuigreet\"\n"));
        assert!(!is_greeter_config(
            "# command = \"x /usr/share/proscenio/greeter/hyprland.lua\"\n"
        ));
        assert!(!is_greeter_config(
            "commander = \"x /usr/share/proscenio/greeter/hyprland.lua\"\n"
        ));
        assert!(!is_greeter_config(""));
    }

    #[test]
    fn a_pam_file_loads_a_keyring_module_on_a_line_that_is_not_a_comment() {
        assert!(loads_keyring_module(
            "-session optional pam_oo7.so auto_start\n"
        ));
        assert!(loads_keyring_module(
            "auth include login\nauth optional /usr/lib/security/pam_gnome_keyring.so\n"
        ));
        assert!(!loads_keyring_module("# -auth optional pam_oo7.so\n"));
        assert!(!loads_keyring_module("auth include login\n"));
    }

    #[test]
    fn the_display_manager_is_the_unit_its_alias_links_to() {
        let root =
            std::env::temp_dir().join(format!("proscenio-display-manager-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let link = locate(&root, DISPLAY_MANAGER);
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        assert_eq!(read_display_manager(&root), None);
        std::os::unix::fs::symlink("/usr/lib/systemd/system/sddm.service", &link).unwrap();
        assert_eq!(read_display_manager(&root).as_deref(), Some("sddm.service"));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_pam_file_with_gnome_keyring_needs_oo7_until_it_names_pam_oo7() {
        assert!(needs_oo7("-auth optional pam_gnome_keyring.so\n"));
        assert!(!needs_oo7(
            "-auth optional pam_gnome_keyring.so\n-auth optional pam_oo7.so\n"
        ));
        assert!(!needs_oo7("# -auth optional pam_gnome_keyring.so\n"));
        assert!(needs_oo7(
            "-auth optional pam_gnome_keyring.so\n# -auth optional pam_oo7.so\n"
        ));
        assert!(!needs_oo7("auth include login\n"));
        assert!(is_pam_file_name("sddm"));
        assert!(!is_pam_file_name(".sddm.proscenio"));
        assert!(!is_pam_file_name("sddm.pacnew"));
    }
}
