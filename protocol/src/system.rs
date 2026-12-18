use std::path::{Path, PathBuf};

pub const GROUP_FILE: &str = "/etc/group";
pub const I2C_GROUP: &str = "i2c";
pub const VIDEO_GROUP: &str = "video";
pub const I2C_MODULE: &str = "i2c-dev";
pub const I2C_MODULE_CONFIG: &str = "/etc/modules-load.d/i2c-dev.conf";
pub const GREETER_FILES: &str = "/usr/share/proscenio/greeter";
pub const GREETD_CONFIG: &str = "/etc/greetd/config.toml";
pub const GREETER_TMPFILES: &str = "/etc/tmpfiles.d/proscenio-greeter.conf";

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
}
