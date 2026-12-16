use std::io;
use std::path::{Path, PathBuf};

use crate::platform::greeter::passwd::Account;

const DIRECTORY: &str = "/var/lib/proscenio/greeter-state";
const FILE: &str = "last-user";

fn find_path() -> PathBuf {
    Path::new(DIRECTORY).join(FILE)
}

pub fn find_index(accounts: &[Account]) -> usize {
    find_index_in(&find_path(), accounts)
}

pub fn store(name: &str) -> io::Result<()> {
    store_in(&find_path(), name)
}

fn find_index_in(path: &Path, accounts: &[Account]) -> usize {
    let last_name = std::fs::read_to_string(path).unwrap_or_default();
    accounts
        .iter()
        .position(|account| account.name == last_name.trim())
        .unwrap_or_default()
}

fn store_in(path: &Path, name: &str) -> io::Result<()> {
    let staging_path = path.with_extension("part");
    std::fs::write(&staging_path, format!("{name}\n"))?;
    std::fs::rename(staging_path, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::greeter::passwd::parse_accounts;

    #[test]
    fn the_last_user_is_preselected_while_the_account_exists() {
        let directory =
            std::env::temp_dir().join(format!("proscenio-lastuser-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join(FILE);
        let accounts = parse_accounts(
            "mia:x:1000:1000::/home/mia:/bin/sh\nnoah:x:1001:1001::/home/noah:/bin/sh\n",
        );
        assert_eq!(find_index_in(&path, &accounts), 0);
        for (name, index) in [("noah", 1), ("mia", 0), ("gone", 0)] {
            store_in(&path, name).unwrap();
            assert_eq!(find_index_in(&path, &accounts), index, "{name}");
        }
        std::fs::remove_dir_all(&directory).unwrap();
    }
}
