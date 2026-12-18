use proscenio_protocol::system::{GREETD_PAM, OO7_PAM_MODULE, loads_keyring_module};
use std::fs;
use std::os::unix::fs::PermissionsExt;

use crate::errors::describe_path_error;
use crate::host::{CommandRunner, Host};

const GREETD_OO7_LINES: &str =
    "-auth      optional     pam_oo7.so\n-session   optional     pam_oo7.so auto_start\n";

fn strip_comment(line: &str) -> &str {
    line.split('#').next().unwrap_or_default()
}

fn is_jump_or_continuation(line: &str) -> bool {
    if line.ends_with('\\') {
        return true;
    }
    strip_comment(line).split('[').skip(1).any(|control| {
        control
            .split(']')
            .next()
            .unwrap_or_default()
            .split('=')
            .skip(1)
            .any(|value| {
                value
                    .trim_start()
                    .starts_with(|character: char| character.is_ascii_digit())
            })
    })
}

fn has_jump_or_continuation(pam: &str) -> bool {
    pam.lines().any(is_jump_or_continuation)
}

fn append_oo7_lines(pam: &str) -> String {
    let separator = if pam.is_empty() || pam.ends_with('\n') {
        ""
    } else {
        "\n"
    };
    format!("{pam}{separator}{GREETD_OO7_LINES}")
}

fn read_mode<R: CommandRunner>(host: &Host<R>, path: &str) -> Result<u32, String> {
    let file = host.locate(path);
    fs::metadata(&file)
        .map(|metadata| metadata.permissions().mode() & 0o7777)
        .map_err(|error| describe_path_error(&file, error))
}

fn is_symlink<R: CommandRunner>(host: &Host<R>, path: &str) -> bool {
    fs::symlink_metadata(host.locate(path)).is_ok_and(|metadata| metadata.is_symlink())
}

fn replace_pam<R: CommandRunner>(host: &mut Host<R>, path: &str, pam: &str) -> Result<(), String> {
    host.back_up(path)?;
    read_mode(host, path)
        .and_then(|mode| host.replace(path, pam.as_bytes(), mode))
        .map_err(|message| format!("could not add pam_oo7.so to {path}: {message}"))?;
    host.report(&format!("added pam_oo7.so to {path}"));
    Ok(())
}

pub fn add_oo7_to_greetd<R: CommandRunner>(host: &mut Host<R>) -> Result<(), String> {
    if !host.exists(OO7_PAM_MODULE) {
        return Ok(());
    }
    let pam = host
        .read(GREETD_PAM)
        .ok_or_else(|| format!("could not read {GREETD_PAM}"))?;
    if loads_keyring_module(&pam) {
        return Ok(());
    }
    if is_symlink(host, GREETD_PAM) || has_jump_or_continuation(&pam) {
        host.report(&format!(
            "left {GREETD_PAM} alone, add pam_oo7.so to it by hand"
        ));
        return Ok(());
    }
    replace_pam(host, GREETD_PAM, &append_oo7_lines(&pam))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::tests::Scratch;

    #[test]
    fn a_numeric_jump_or_a_continuation_makes_a_line_unsafe_to_move() {
        let cases = [
            ("auth [success=1 default=ignore] pam_unix.so", true),
            ("auth [default=ignore success = 2] pam_unix.so", true),
            ("auth [success=ok default=bad] pam_unix.so", false),
            ("auth required pam_unix.so \\", true),
            ("auth required pam_unix.so", false),
            ("# auth [success=1 default=ignore] pam_unix.so", false),
            ("auth required pam_x.so # [success=1]", false),
            ("auth required pam_x.so [arg] success=1", false),
        ];
        for (line, expected) in cases {
            assert_eq!(is_jump_or_continuation(line), expected, "{line}");
        }
    }

    #[test]
    fn the_oo7_lines_go_at_the_end_of_greetd_s_file() {
        assert_eq!(
            append_oo7_lines("auth include login\n"),
            format!("auth include login\n{GREETD_OO7_LINES}")
        );
        assert_eq!(
            append_oo7_lines("auth include login"),
            format!("auth include login\n{GREETD_OO7_LINES}")
        );
    }

    #[test]
    fn greetd_gets_pam_oo7_only_when_it_is_safe_and_missing() {
        let cases = [
            ("auth include login\n", true, true),
            ("auth include login\n", false, false),
            (
                "auth include login\n-session optional pam_oo7.so\n",
                true,
                false,
            ),
            ("auth optional pam_gnome_keyring.so\n", true, false),
            ("auth [success=1 default=ignore] pam_x.so\n", true, false),
        ];
        for (index, (pam, has_module, is_changed)) in cases.into_iter().enumerate() {
            let scratch = Scratch::new(&format!("pam-greetd-{index}"));
            scratch.write(GREETD_PAM, pam);
            if has_module {
                scratch.write(OO7_PAM_MODULE, "");
            }
            add_oo7_to_greetd(&mut scratch.host()).unwrap();
            let expected = if is_changed {
                append_oo7_lines(pam)
            } else {
                pam.to_owned()
            };
            assert_eq!(scratch.read(GREETD_PAM), Some(expected), "case {index}");
            assert_eq!(
                scratch.read_backup(GREETD_PAM).is_some(),
                is_changed,
                "case {index}"
            );
        }
    }

    #[test]
    fn a_greetd_file_that_cannot_be_written_fails_the_setup() {
        let scratch = Scratch::new("pam-greetd-read-only");
        scratch.write(OO7_PAM_MODULE, "");
        scratch.write(GREETD_PAM, "auth include login\n");
        fs::create_dir(scratch.locate("/etc/pam.d/.greetd.proscenio")).unwrap();
        assert!(add_oo7_to_greetd(&mut scratch.host()).is_err());
        assert_eq!(
            scratch.read(GREETD_PAM).as_deref(),
            Some("auth include login\n")
        );
    }

    #[test]
    fn a_linked_greetd_file_is_left_alone() {
        let scratch = Scratch::new("pam-greetd-link");
        scratch.write(OO7_PAM_MODULE, "");
        scratch.write("/etc/pam.d/real-greetd", "auth include login\n");
        std::os::unix::fs::symlink("real-greetd", scratch.locate(GREETD_PAM)).unwrap();
        add_oo7_to_greetd(&mut scratch.host()).unwrap();
        assert_eq!(
            scratch.read("/etc/pam.d/real-greetd").as_deref(),
            Some("auth include login\n")
        );
        assert_eq!(
            scratch.runner.lines(),
            ["left /etc/pam.d/greetd alone, add pam_oo7.so to it by hand"]
        );
    }
}
