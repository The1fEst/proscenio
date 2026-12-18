use proscenio_protocol::catalog::{self, SystemSetup};
use proscenio_protocol::system::{
    GROUP_FILE, I2C_GROUP, I2C_MODULE, I2C_MODULE_CONFIG, VIDEO_GROUP, has_group, is_group_member,
    lists_module,
};

use crate::greeter::set_up_login_screen;
use crate::host::{CommandRunner, Host};
use crate::private_database::find_user_name;
use crate::session::read_session_uid;

const GROUPADD: &str = "/usr/bin/groupadd";
const USERMOD: &str = "/usr/bin/usermod";
const MODPROBE: &str = "/usr/bin/modprobe";
const LOADED_I2C_MODULE: &str = "/sys/module/i2c_dev";
const CONFIG_MODE: u32 = 0o644;

pub fn set_up(names: &[&str]) -> Result<(), String> {
    let setups = catalog::find_setups(names);
    if setups.is_empty() {
        return Ok(());
    }
    let mut host = Host::live();
    for setup in setups {
        match setup {
            SystemSetup::I2cAccess => {
                set_up_i2c_access(&mut host, &find_user_name(read_session_uid()?)?)?;
            }
            SystemSetup::LoginScreen => set_up_login_screen(&mut host)?,
        }
    }
    Ok(())
}

fn set_up_i2c_access<R: CommandRunner>(host: &mut Host<R>, user: &str) -> Result<(), String> {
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
    if !host.exists(LOADED_I2C_MODULE) && !host.run(MODPROBE, &[I2C_MODULE]) {
        host.report(&format!(
            "could not load {I2C_MODULE} now, it loads from the next boot"
        ));
    }
    Ok(())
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
        set_up_i2c_access(&mut scratch.host(), "fest").unwrap();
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
    fn i2c_access_that_is_in_place_changes_nothing() {
        let scratch = Scratch::new("i2c-present");
        scratch.write(GROUP_FILE, "video:x:985:fest\ni2c:x:900:other,fest\n");
        scratch.write(I2C_MODULE_CONFIG, "i2c-dev\n");
        scratch.write(LOADED_I2C_MODULE, "");
        set_up_i2c_access(&mut scratch.host(), "fest").unwrap();
        assert_eq!(scratch.runner.calls(), Vec::<String>::new());
        assert_eq!(scratch.runner.lines(), Vec::<String>::new());
        assert_eq!(scratch.read_backup(I2C_MODULE_CONFIG), None);
    }

    #[test]
    fn i2c_access_fails_when_the_group_cannot_be_created() {
        let scratch = Scratch::new("i2c-groupadd");
        scratch.write(GROUP_FILE, "video:x:985:fest\n");
        scratch.runner.fail("/usr/bin/groupadd --system i2c");
        assert!(set_up_i2c_access(&mut scratch.host(), "fest").is_err());
        assert_eq!(scratch.runner.calls(), ["/usr/bin/groupadd --system i2c"]);
        assert_eq!(scratch.read(I2C_MODULE_CONFIG), None);
    }

    #[test]
    fn i2c_access_fails_without_a_readable_group_file() {
        let scratch = Scratch::new("i2c-no-groups");
        assert!(set_up_i2c_access(&mut scratch.host(), "fest").is_err());
        assert_eq!(scratch.runner.calls(), Vec::<String>::new());
    }
}
