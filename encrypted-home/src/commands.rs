use std::path::Path;

use crate::Secret;

const CRYPTSETUP: &str = "/usr/bin/systemd-cryptsetup";
const CRYPTENROLL: &str = "/usr/bin/systemd-cryptenroll";
const PASSWORD_CHECKER: &str = "/usr/bin/unix_chkpwd";
const LOGINCTL: &str = "/usr/bin/loginctl";
const SYSTEMCTL: &str = "/usr/bin/systemctl";
const UMOUNT: &str = "/usr/bin/umount";
const STANDARD_INPUT: &str = "/dev/stdin";

pub enum Key {
    Pin(Secret),
    RecoveryKey(Secret),
}

pub struct Invocation {
    pub program: &'static str,
    pub arguments: Vec<String>,
    pub environment: Vec<Secret>,
    pub input: Option<Secret>,
    pub has_output: bool,
}

impl Invocation {
    fn new<const N: usize>(program: &'static str, arguments: [&str; N]) -> Self {
        Self {
            program,
            arguments: arguments.map(str::to_owned).into(),
            environment: vec![format_variable("SYSTEMD_LOG_TARGET", b"console")],
            input: None,
            has_output: false,
        }
    }

    fn with_variable(mut self, name: &str, value: &[u8]) -> Self {
        self.environment.push(format_variable(name, value));
        self
    }

    fn with_output(mut self) -> Self {
        self.has_output = true;
        self
    }

    fn with_input(mut self, input: &Secret) -> Self {
        self.input = Some(input.clone());
        self
    }
}

fn format_variable(name: &str, value: &[u8]) -> Secret {
    let mut variable = Secret::new(Vec::with_capacity(name.len() + value.len() + 2));
    variable.extend_from_slice(name.as_bytes());
    variable.push(b'=');
    variable.extend_from_slice(value);
    variable.push(0);
    variable
}

pub fn attach(mapping_name: &str, device: &Path, key: &Key) -> Invocation {
    let device = device.to_string_lossy();
    match key {
        // With `headless`, systemd-cryptsetup takes the PIN from the environment only and tries it
        // once. From a credential it would try a wrong PIN five times, each counting toward the
        // TPM's lockout, and the token module would try it on every TPM2 slot.
        Key::Pin(pin) => Invocation::new(
            CRYPTSETUP,
            [
                "attach",
                mapping_name,
                &device,
                "-",
                "luks,tpm2-device=auto,headless=true",
            ],
        )
        .with_variable("SYSTEMD_CRYPTSETUP_USE_TOKEN_MODULE", b"0")
        .with_variable("PIN", pin),
        Key::RecoveryKey(recovery_key) => Invocation::new(
            CRYPTSETUP,
            [
                "attach",
                mapping_name,
                &device,
                STANDARD_INPUT,
                "luks,headless=true",
            ],
        )
        .with_input(recovery_key),
    }
}

pub fn detach(mapping_name: &str) -> Invocation {
    Invocation::new(CRYPTSETUP, ["detach", mapping_name])
}

pub fn start_unit(unit: &str) -> Invocation {
    Invocation::new(SYSTEMCTL, ["--no-ask-password", "start", unit])
}

pub fn queue_unit(unit: &str) -> Invocation {
    Invocation::new(
        SYSTEMCTL,
        ["--no-ask-password", "--no-block", "start", unit],
    )
}

pub fn stop_unit(unit: &str) -> Invocation {
    Invocation::new(
        SYSTEMCTL,
        ["--no-ask-password", "--no-block", "stop", "--", unit],
    )
}

pub fn list_sessions() -> Invocation {
    Invocation::new(LOGINCTL, ["--no-legend", "--no-pager", "list-sessions"]).with_output()
}

pub fn show_session(id: &str) -> Invocation {
    Invocation::new(
        LOGINCTL,
        [
            "--no-pager",
            "--property=Class",
            "--property=State",
            "--property=Scope",
            "show-session",
            "--",
            id,
        ],
    )
    .with_output()
}

pub fn show_lingering(uid: u32) -> Invocation {
    Invocation::new(
        LOGINCTL,
        [
            "--no-pager",
            "--property=Linger",
            "show-user",
            "--",
            &uid.to_string(),
        ],
    )
    .with_output()
}

pub fn unmount(mount_point: &str) -> Invocation {
    Invocation::new(UMOUNT, ["--recursive", mount_point])
}

pub fn verify_password(user: &str, password: &Secret) -> Invocation {
    let mut input = Secret::new(Vec::with_capacity(password.len() + 1));
    input.extend_from_slice(password);
    input.push(0);
    Invocation::new(PASSWORD_CHECKER, [user, "nonull"]).with_input(&input)
}

pub fn enroll(device: &Path, key: &Key, password: &Secret) -> Invocation {
    let unlock_option = match key {
        Key::Pin(_) => "--unlock-tpm2-device=auto",
        Key::RecoveryKey(_) => "--unlock-key-file=/dev/stdin",
    };
    let invocation = Invocation::new(
        CRYPTENROLL,
        [
            unlock_option,
            "--wipe-slot=tpm2",
            "--tpm2-device=auto",
            "--tpm2-with-pin=yes",
            "--tpm2-public-key=",
            "--tpm2-pcrlock=",
            &device.to_string_lossy(),
        ],
    )
    .with_variable("NEWPIN", password);
    match key {
        // After a wrong $PIN, systemd-cryptenroll waits for an answer from a password agent. It
        // looks for a credential first and gives up when that lookup fails with ENOTDIR.
        Key::Pin(pin) => invocation
            .with_variable("PIN", pin)
            .with_variable("CREDENTIALS_DIRECTORY", b"/dev/null"),
        Key::RecoveryKey(recovery_key) => invocation.with_input(recovery_key),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fakes::make_secret;

    fn describe(invocation: &Invocation) -> (String, Vec<String>, Option<String>) {
        let decode = |bytes: &Secret| String::from_utf8(bytes.to_vec()).unwrap();
        (
            format!("{} {}", invocation.program, invocation.arguments.join(" ")),
            invocation.environment.iter().map(decode).collect(),
            invocation.input.as_ref().map(decode),
        )
    }

    #[test]
    fn secrets_go_to_the_environment_or_standard_input_only() {
        let device = Path::new("/dev/disk/by-uuid/1234");
        let pin = Key::Pin(make_secret("old"));
        let recovery_key = Key::RecoveryKey(make_secret("cbde"));
        let log_target = "SYSTEMD_LOG_TARGET=console\0".to_owned();
        assert_eq!(
            [
                attach("home-bea", device, &pin),
                attach("home-bea", device, &recovery_key),
                enroll(device, &pin, &make_secret("new")),
                enroll(device, &recovery_key, &make_secret("new")),
                detach("home-bea"),
                start_unit("home-bea.mount"),
                unmount("/home/bea"),
                verify_password("bea", &make_secret("new")),
                queue_unit("watch@1000.service"),
                stop_unit("session-5.scope"),
                list_sessions(),
                show_session("5"),
                show_lingering(1000),
            ]
            .map(|invocation| describe(&invocation)),
            [
                (
                    "/usr/bin/systemd-cryptsetup attach home-bea /dev/disk/by-uuid/1234 - luks,tpm2-device=auto,headless=true".to_owned(),
                    vec![
                        log_target.clone(),
                        "SYSTEMD_CRYPTSETUP_USE_TOKEN_MODULE=0\0".to_owned(),
                        "PIN=old\0".to_owned(),
                    ],
                    None,
                ),
                (
                    "/usr/bin/systemd-cryptsetup attach home-bea /dev/disk/by-uuid/1234 /dev/stdin luks,headless=true".to_owned(),
                    vec![log_target.clone()],
                    Some("cbde".to_owned()),
                ),
                (
                    "/usr/bin/systemd-cryptenroll --unlock-tpm2-device=auto --wipe-slot=tpm2 --tpm2-device=auto --tpm2-with-pin=yes --tpm2-public-key= --tpm2-pcrlock= /dev/disk/by-uuid/1234".to_owned(),
                    vec![
                        log_target.clone(),
                        "NEWPIN=new\0".to_owned(),
                        "PIN=old\0".to_owned(),
                        "CREDENTIALS_DIRECTORY=/dev/null\0".to_owned(),
                    ],
                    None,
                ),
                (
                    "/usr/bin/systemd-cryptenroll --unlock-key-file=/dev/stdin --wipe-slot=tpm2 --tpm2-device=auto --tpm2-with-pin=yes --tpm2-public-key= --tpm2-pcrlock= /dev/disk/by-uuid/1234".to_owned(),
                    vec![log_target.clone(), "NEWPIN=new\0".to_owned()],
                    Some("cbde".to_owned()),
                ),
                (
                    "/usr/bin/systemd-cryptsetup detach home-bea".to_owned(),
                    vec![log_target.clone()],
                    None,
                ),
                (
                    "/usr/bin/systemctl --no-ask-password start home-bea.mount".to_owned(),
                    vec![log_target.clone()],
                    None,
                ),
                (
                    "/usr/bin/umount --recursive /home/bea".to_owned(),
                    vec![log_target.clone()],
                    None,
                ),
                (
                    "/usr/bin/unix_chkpwd bea nonull".to_owned(),
                    vec![log_target.clone()],
                    Some("new\0".to_owned()),
                ),
                (
                    "/usr/bin/systemctl --no-ask-password --no-block start watch@1000.service"
                        .to_owned(),
                    vec![log_target.clone()],
                    None,
                ),
                (
                    "/usr/bin/systemctl --no-ask-password --no-block stop -- session-5.scope"
                        .to_owned(),
                    vec![log_target.clone()],
                    None,
                ),
                (
                    "/usr/bin/loginctl --no-legend --no-pager list-sessions".to_owned(),
                    vec![log_target.clone()],
                    None,
                ),
                (
                    "/usr/bin/loginctl --no-pager --property=Class --property=State --property=Scope show-session -- 5".to_owned(),
                    vec![log_target.clone()],
                    None,
                ),
                (
                    "/usr/bin/loginctl --no-pager --property=Linger show-user -- 1000".to_owned(),
                    vec![log_target],
                    None,
                ),
            ]
        );
    }
}
