use std::ops::RangeInclusive;

const PASSWD_PATH: &str = "/etc/passwd";
const LOGIN_DEFINITIONS_PATH: &str = "/etc/login.defs";
const DEFAULT_UID_MIN: u32 = 1000;
const DEFAULT_UID_MAX: u32 = 60000;
const LOCKED_SHELLS: [&str; 2] = ["nologin", "false"];

#[derive(Clone, Debug, PartialEq)]
pub struct Account {
    pub name: String,
    pub uid: u32,
    full_name: String,
    shell: String,
}

impl Account {
    fn parse(line: &str) -> Option<Self> {
        let mut fields = line.split(':');
        let name = fields.next().filter(|name| !name.is_empty())?;
        let uid = fields.nth(1)?.parse().ok()?;
        let full_name = fields.nth(1)?.split(',').next()?.trim();
        let shell = fields.nth(1)?.trim();
        Some(Account {
            name: name.to_owned(),
            uid,
            full_name: full_name.to_owned(),
            shell: shell.to_owned(),
        })
    }

    pub fn display_name(&self) -> &str {
        if self.full_name.is_empty() {
            &self.name
        } else {
            &self.full_name
        }
    }

    fn has_login_shell(&self) -> bool {
        let program = self.shell.rsplit('/').next().unwrap_or_default();
        !LOCKED_SHELLS.contains(&program)
    }
}

fn read_lossy(path: &str) -> String {
    let bytes = std::fs::read(path).unwrap_or_else(|error| {
        eprintln!("could not read {path}: {error}");
        Vec::new()
    });
    String::from_utf8_lossy(&bytes).into_owned()
}

fn read_accounts() -> Vec<Account> {
    parse_accounts(&read_lossy(PASSWD_PATH))
}

pub fn read_display_name(user_name: &str) -> String {
    read_accounts()
        .iter()
        .find(|account| account.name == user_name)
        .map_or(user_name, Account::display_name)
        .to_owned()
}

pub fn read_login_accounts() -> Vec<Account> {
    let uid_range = parse_uid_range(&read_lossy(LOGIN_DEFINITIONS_PATH));
    select_login_accounts(read_accounts(), &uid_range)
}

pub(super) fn parse_accounts(text: &str) -> Vec<Account> {
    text.lines().filter_map(Account::parse).collect()
}

fn parse_uid_range(text: &str) -> RangeInclusive<u32> {
    let find_value = |key: &str| {
        text.lines().find_map(|line| {
            let mut words = line.split_whitespace();
            (words.next()? == key).then(|| words.next()?.parse().ok())?
        })
    };
    find_value("UID_MIN").unwrap_or(DEFAULT_UID_MIN)
        ..=find_value("UID_MAX").unwrap_or(DEFAULT_UID_MAX)
}

fn select_login_accounts(accounts: Vec<Account>, uid_range: &RangeInclusive<u32>) -> Vec<Account> {
    let mut login_accounts: Vec<Account> = accounts
        .into_iter()
        .filter(|account| uid_range.contains(&account.uid) && account.has_login_shell())
        .collect();
    login_accounts.sort_by_key(|account| account.uid);
    login_accounts
}

#[cfg(test)]
mod tests {
    use super::*;

    const PASSWD: &str = "\
root:x:0:0::/root:/usr/bin/bash
greeter:x:958:958:Greeter:/var/lib/greetd:/bin/bash
noah:x:1001:1001::/home/noah:/usr/bin/fish
mia:x:1000:1000:Mia Wong,Room 4,,:/home/mia:/bin/zsh
backup:x:1002:1002:Backup:/srv/backup:/usr/bin/nologin
ftp:x:1003:1003:FTP:/srv/ftp:/bin/false
nobody:x:65534:65534:Kernel Overflow User:/:/usr/bin/nologin
broken:x:many:1004:Broken:/home/broken:/bin/bash
short:x:1005
empty:x:1006:1006::/home/empty:
";

    #[test]
    fn only_people_who_can_log_in_are_offered() {
        let accounts = select_login_accounts(parse_accounts(PASSWD), &(1000..=60000));
        let names: Vec<(&str, &str)> = accounts
            .iter()
            .map(|account| (account.name.as_str(), account.display_name()))
            .collect();
        assert_eq!(
            names,
            [("mia", "Mia Wong"), ("noah", "noah"), ("empty", "empty")]
        );
    }

    #[test]
    fn the_uid_range_comes_from_the_login_definitions() {
        let cases = [
            ("", 1000..=60000),
            ("UID_MIN\t\t\t 500\nUID_MAX 2000\n", 500..=2000),
            (
                "# UID_MIN 7\nSYS_UID_MIN 100\nUID_MAX 900000",
                1000..=900000,
            ),
            ("UID_MIN many\nUID_MAX", 1000..=60000),
        ];
        for (text, uid_range) in cases {
            assert_eq!(parse_uid_range(text), uid_range, "{text:?}");
        }
    }
}
