use proscenio_protocol::catalog::{self, SystemSetup};
use proscenio_protocol::system::{
    GROUP_FILE, I2C_GROUP, I2C_MODULE, I2C_MODULE_CONFIG, VIDEO_GROUP, is_group_member,
    lists_module, locate,
};
use std::collections::HashSet;
use std::path::Path;

pub fn find_incomplete_setups(root: &Path, user: &str) -> HashSet<SystemSetup> {
    catalog::features()
        .filter_map(|feature| feature.setup)
        .filter(|setup| !is_complete(*setup, root, user))
        .collect()
}

fn is_complete(setup: SystemSetup, root: &Path, user: &str) -> bool {
    let read = |path: &str| std::fs::read_to_string(locate(root, path)).unwrap_or_default();
    match setup {
        SystemSetup::I2cAccess => {
            let groups = read(GROUP_FILE);
            is_group_member(&groups, I2C_GROUP, user)
                && is_group_member(&groups, VIDEO_GROUP, user)
                && lists_module(&read(I2C_MODULE_CONFIG), I2C_MODULE)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
                find_incomplete_setups(&scratch.0, "fest").contains(&SystemSetup::I2cAccess),
                !expected,
                "case {index}"
            );
        }
    }
}
