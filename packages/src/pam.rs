use proscenio_protocol::system::{
    GREETD_PAM, OO7_PAM_MODULE, PAM_DIRECTORY, PAM_VENDOR_DIRECTORY, is_pam_file_name,
    loads_keyring_module, needs_oo7, strip_comment, uses_gnome_keyring,
};
use std::fs;
use std::os::unix::fs::PermissionsExt;

use crate::errors::describe_path_error;
use crate::host::{CommandRunner, Host};

const GREETD_OO7_LINES: &str =
    "-auth      optional     pam_oo7.so\n-session   optional     pam_oo7.so auto_start\n";

struct PamFile {
    path: String,
    name: String,
    pam: String,
    is_editable: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum PamChange {
    Add { path: String, pam: String },
    LeaveAlone(String),
}

const RULE_TYPES: [&str; 4] = ["auth", "account", "password", "session"];

fn find_largest_jump(line: &str) -> Option<usize> {
    strip_comment(line)
        .split('[')
        .skip(1)
        .flat_map(|control| {
            control
                .split(']')
                .next()
                .unwrap_or_default()
                .split('=')
                .skip(1)
        })
        .filter_map(|value| {
            let value = value.trim_start();
            let digit_count = value
                .find(|character: char| !character.is_ascii_digit())
                .unwrap_or(value.len());
            (digit_count > 0).then(|| value[..digit_count].parse().unwrap_or(usize::MAX))
        })
        .max()
}

fn is_jump_or_continuation(line: &str) -> bool {
    line.ends_with('\\') || find_largest_jump(line).is_some()
}

fn find_rule_type(line: &str) -> Option<&str> {
    let word = strip_comment(line).split_whitespace().next()?;
    let rule_type = word.strip_prefix('-').unwrap_or(word);
    RULE_TYPES.contains(&rule_type).then_some(rule_type)
}

fn is_include_or_unknown_control(rule: &str) -> bool {
    let mut words = strip_comment(rule).split_whitespace();
    let first_word = words.next().unwrap_or_default();
    let control = words.next().unwrap_or_default();
    first_word.eq_ignore_ascii_case("@include")
        || !control.starts_with('[')
            && !["required", "requisite", "sufficient", "optional"]
                .iter()
                .any(|known_control| control.eq_ignore_ascii_case(known_control))
}

fn can_jump_past_end(pam: &str) -> bool {
    if pam.lines().any(|line| line.ends_with('\\')) {
        return true;
    }
    let rules: Vec<&str> = pam
        .lines()
        .filter(|line| !strip_comment(line).trim().is_empty())
        .collect();
    let has_include_or_unknown_control =
        rules.iter().any(|rule| is_include_or_unknown_control(rule));
    rules.iter().enumerate().any(|(index, rule)| {
        let Some(jump) = find_largest_jump(rule) else {
            return false;
        };
        let Some(rule_type) = find_rule_type(rule) else {
            return true;
        };
        let following_count = rules[index + 1..]
            .iter()
            .filter(|other| find_rule_type(other) == Some(rule_type))
            .count();
        has_include_or_unknown_control || jump >= following_count
    })
}

fn has_jump_or_continuation(pam: &str) -> bool {
    pam.lines().any(is_jump_or_continuation)
}

fn is_optional_gnome_keyring(line: &str) -> bool {
    let mut words = line.split_whitespace();
    let (Some(kind), Some(control), Some(module)) = (words.next(), words.next(), words.next())
    else {
        return false;
    };
    matches!(
        kind.strip_prefix('-').unwrap_or(kind),
        "auth" | "password" | "session"
    ) && control == "optional"
        && !module.contains('#')
        && (module == "pam_gnome_keyring.so" || module.ends_with("/pam_gnome_keyring.so"))
}

fn is_required_gnome_keyring(line: &str) -> bool {
    uses_gnome_keyring(line) && !is_optional_gnome_keyring(line)
}

fn find_included_parts(line: &str) -> Vec<&str> {
    let code = strip_comment(line);
    code.to_ascii_lowercase()
        .match_indices("include")
        .filter_map(|(index, word)| {
            let previous_character = code[..index].chars().next_back()?;
            let rest = &code[index + word.len()..];
            ((previous_character.is_whitespace() || previous_character == '@')
                && rest.starts_with(char::is_whitespace))
            .then_some(rest)
        })
        .collect()
}

fn is_include(line: &str) -> bool {
    !find_included_parts(line).is_empty()
}

fn includes(line: &str, name: &str) -> bool {
    find_included_parts(line).into_iter().any(|rest| {
        rest.split_whitespace().next().is_some_and(|included_name| {
            included_name == name || included_name.ends_with(&format!("/{name}"))
        })
    })
}

fn is_substack(line: &str) -> bool {
    strip_comment(line)
        .split_whitespace()
        .nth(1)
        .is_some_and(|control| control.eq_ignore_ascii_case("substack"))
}

fn stacks(line: &str, name: &str) -> bool {
    includes(line, name)
        || is_substack(line)
            && strip_comment(line)
                .split_whitespace()
                .nth(2)
                .is_some_and(|stacked_name| {
                    stacked_name == name || stacked_name.ends_with(&format!("/{name}"))
                })
}

fn insert_oo7_lines(pam: &str) -> String {
    let mut result = String::with_capacity(pam.len() * 2);
    for chunk in pam.split_inclusive('\n') {
        result.push_str(chunk);
        let line = chunk.strip_suffix('\n').unwrap_or(chunk);
        if !is_optional_gnome_keyring(line) {
            continue;
        }
        let oo7_line = line.replacen("pam_gnome_keyring.so", "pam_oo7.so", 1);
        if chunk.ends_with('\n') {
            result.push_str(&oo7_line);
            result.push('\n');
        } else {
            result.push('\n');
            result.push_str(&oo7_line);
        }
    }
    result
}

fn reaches_jump_past_end<'a>(
    file: &PamFile,
    files: &[&'a PamFile],
    visited_names: &mut Vec<&'a str>,
) -> bool {
    files.iter().any(|other| {
        if visited_names.contains(&other.name.as_str())
            || !file.pam.lines().any(|line| includes(line, &other.name))
        {
            return false;
        }
        visited_names.push(&other.name);
        can_jump_past_end(&other.pam) || reaches_jump_past_end(other, files, visited_names)
    })
}

fn follows_jump_past_end<'a>(
    name: &str,
    files: &[&'a PamFile],
    visited_names: &mut Vec<&'a str>,
) -> bool {
    files.iter().any(|includer| {
        let lines: Vec<&str> = includer.pam.lines().collect();
        let Some(last_index) = lines.iter().rposition(|line| stacks(line, name)) else {
            return false;
        };
        let has_sibling_jump = lines[..last_index].iter().any(|line| {
            files.iter().any(|sibling| {
                includes(line, &sibling.name)
                    && (can_jump_past_end(&sibling.pam)
                        || reaches_jump_past_end(sibling, files, &mut Vec::new()))
            })
        });
        if has_sibling_jump {
            return true;
        }
        if visited_names.contains(&includer.name.as_str()) {
            return false;
        }
        visited_names.push(&includer.name);
        follows_jump_past_end(&includer.name, files, visited_names)
    })
}

fn is_reached_by_jump(file: &PamFile, files: &[&PamFile]) -> bool {
    let has_jump_and_include = files.iter().any(|other| {
        has_jump_or_continuation(&other.pam)
            && other
                .pam
                .lines()
                .any(|line| is_include(line) || is_substack(line))
    });
    let is_included = files
        .iter()
        .any(|other| other.pam.lines().any(|line| stacks(line, &file.name)));
    has_jump_and_include && is_included
        || reaches_jump_past_end(file, files, &mut Vec::new())
        || follows_jump_past_end(&file.name, files, &mut Vec::new())
}

fn plan_oo7_changes(etc_files: &[PamFile], vendor_files: &[PamFile]) -> Vec<PamChange> {
    let files: Vec<&PamFile> = etc_files.iter().chain(vendor_files).collect();
    etc_files
        .iter()
        .filter(|file| needs_oo7(&file.pam))
        .map(|file| {
            if !file.is_editable
                || file.pam.lines().any(is_required_gnome_keyring)
                || has_jump_or_continuation(&file.pam)
                || is_reached_by_jump(file, &files)
            {
                PamChange::LeaveAlone(file.path.clone())
            } else {
                PamChange::Add {
                    path: file.path.clone(),
                    pam: insert_oo7_lines(&file.pam),
                }
            }
        })
        .collect()
}

fn read_pam_files<R: CommandRunner>(host: &Host<R>, dir: &str) -> Vec<PamFile> {
    let Ok(entries) = fs::read_dir(host.locate(dir)) else {
        return Vec::new();
    };
    let mut files: Vec<PamFile> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            if !is_pam_file_name(&name) {
                return None;
            }
            let is_symlink = entry.file_type().ok()?.is_symlink();
            let bytes = fs::read(entry.path()).ok()?;
            let (pam, is_text) = match String::from_utf8(bytes) {
                Ok(pam) => (pam, true),
                Err(error) => (
                    String::from_utf8_lossy(error.as_bytes()).into_owned(),
                    false,
                ),
            };
            Some(PamFile {
                path: format!("{dir}/{name}"),
                name,
                pam,
                is_editable: is_text && !is_symlink,
            })
        })
        .collect();
    files.sort_by(|first, second| first.name.cmp(&second.name));
    files
}

pub fn add_oo7_to_pam<R: CommandRunner>(host: &mut Host<R>) -> Result<(), String> {
    if !host.exists(OO7_PAM_MODULE) {
        return Ok(());
    }
    let etc_files = read_pam_files(host, PAM_DIRECTORY);
    let vendor_files = read_pam_files(host, PAM_VENDOR_DIRECTORY);
    let mut failures = Vec::new();
    for change in plan_oo7_changes(&etc_files, &vendor_files) {
        match change {
            PamChange::LeaveAlone(path) => {
                host.report(&format!("left {path} alone, add pam_oo7.so to it by hand"));
            }
            PamChange::Add { path, pam } => {
                if let Err(message) = replace_pam(host, &path, &pam) {
                    failures.push(message);
                }
            }
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("; "))
    }
}

pub fn has_file_without_oo7<R: CommandRunner>(host: &Host<R>) -> bool {
    let etc_files = read_pam_files(host, PAM_DIRECTORY);
    let vendor_files = read_pam_files(host, PAM_VENDOR_DIRECTORY);
    let is_overridden = |vendor_file: &PamFile| {
        etc_files
            .iter()
            .any(|etc_file| etc_file.name == vendor_file.name)
    };
    etc_files.iter().any(|file| needs_oo7(&file.pam))
        || vendor_files
            .iter()
            .any(|file| !is_overridden(file) && needs_oo7(&file.pam))
}

pub fn requires_gnome_keyring<R: CommandRunner>(host: &Host<R>) -> bool {
    [PAM_DIRECTORY, PAM_VENDOR_DIRECTORY]
        .into_iter()
        .flat_map(|dir| read_pam_files(host, dir))
        .any(|file| file.pam.lines().any(is_required_gnome_keyring))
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
    let all_files: Vec<PamFile> = read_pam_files(host, PAM_DIRECTORY)
        .into_iter()
        .chain(read_pam_files(host, PAM_VENDOR_DIRECTORY))
        .collect();
    let files: Vec<&PamFile> = all_files.iter().collect();
    let greetd_file = PamFile {
        path: GREETD_PAM.to_owned(),
        name: "greetd".to_owned(),
        pam: pam.clone(),
        is_editable: true,
    };
    if is_symlink(host, GREETD_PAM)
        || has_jump_or_continuation(&pam)
        || is_reached_by_jump(&greetd_file, &files)
    {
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

    const SDDM: &str = "#%PAM-1.0\n\
                        auth include system-login\n\
                        -auth optional pam_gnome_keyring.so\n\
                        session include system-login\n\
                        -session optional /usr/lib/security/pam_gnome_keyring.so auto_start\n";

    fn build_pam_file(path: &str, pam: &str) -> PamFile {
        PamFile {
            path: path.to_owned(),
            name: path.rsplit('/').next().unwrap().to_owned(),
            pam: pam.to_owned(),
            is_editable: true,
        }
    }

    #[test]
    fn only_an_optional_gnome_keyring_rule_counts_as_optional() {
        let cases = [
            ("-auth optional pam_gnome_keyring.so", true),
            (
                "  session optional /usr/lib/security/pam_gnome_keyring.so auto_start",
                true,
            ),
            ("password\toptional\tpam_gnome_keyring.so use_authtok", true),
            ("auth required pam_gnome_keyring.so", false),
            ("account optional pam_gnome_keyring.so", false),
            ("auth optional pam_gnome_keyring.so#note", false),
            ("auth optional pam_gnome_keyring.sox", false),
            ("#auth optional pam_gnome_keyring.so", false),
        ];
        for (line, expected) in cases {
            assert_eq!(is_optional_gnome_keyring(line), expected, "{line}");
        }
        assert!(is_required_gnome_keyring(
            "auth required pam_gnome_keyring.so"
        ));
        assert!(!is_required_gnome_keyring(
            "-auth optional pam_gnome_keyring.so"
        ));
        assert!(!is_required_gnome_keyring(
            "# auth required pam_gnome_keyring.so"
        ));
    }

    #[test]
    fn an_include_names_the_file_after_the_word() {
        assert!(includes("auth include system-login", "system-login"));
        assert!(includes("@include common-auth", "common-auth"));
        assert!(includes(
            "auth include /etc/pam.d/system-login",
            "system-login"
        ));
        assert!(!includes("auth include system-login-extra", "system-login"));
        assert!(!includes("auth substack system-login", "system-login"));
        assert!(!includes("# auth include system-login", "system-login"));
        assert!(is_include("auth include system-login"));
        assert!(includes("auth Include system-login", "system-login"));
        assert!(!is_include("auth required pam_include.so"));
        assert!(!is_include("include system-login"));
    }

    #[test]
    fn each_optional_gnome_keyring_rule_gets_an_oo7_rule_below_it() {
        assert_eq!(
            insert_oo7_lines(SDDM),
            "#%PAM-1.0\n\
             auth include system-login\n\
             -auth optional pam_gnome_keyring.so\n\
             -auth optional pam_oo7.so\n\
             session include system-login\n\
             -session optional /usr/lib/security/pam_gnome_keyring.so auto_start\n\
             -session optional /usr/lib/security/pam_oo7.so auto_start\n"
        );
        assert_eq!(
            insert_oo7_lines("-auth optional pam_gnome_keyring.so"),
            "-auth optional pam_gnome_keyring.so\n-auth optional pam_oo7.so"
        );
    }

    #[test]
    fn a_pam_file_is_left_alone_wherever_a_new_line_could_change_a_jump() {
        let add = |path: &str, pam: &str| PamChange::Add {
            path: path.to_owned(),
            pam: insert_oo7_lines(pam),
        };
        let leave_alone = |path: &str| PamChange::LeaveAlone(path.to_owned());
        let sddm = build_pam_file("/etc/pam.d/sddm", SDDM);
        let login = build_pam_file(
            "/etc/pam.d/login",
            "auth include system-local-login\n-auth optional pam_gnome_keyring.so\n",
        );
        let required_file =
            build_pam_file("/etc/pam.d/lightdm", "auth required pam_gnome_keyring.so\n");
        let jump_file = build_pam_file(
            "/etc/pam.d/gdm",
            "auth [success=1 default=ignore] pam_x.so\n-auth optional pam_gnome_keyring.so\n",
        );
        let migrated_file = build_pam_file(
            "/etc/pam.d/ly",
            "-auth optional pam_gnome_keyring.so\n-auth optional pam_oo7.so\n",
        );
        let other = build_pam_file("/etc/pam.d/su", "auth include system-auth\n");
        let binary = PamFile {
            is_editable: false,
            ..build_pam_file("/etc/pam.d/odd", "-auth optional pam_gnome_keyring.so\n")
        };
        let vendor_includer = build_pam_file(
            "/usr/lib/pam.d/vendor",
            "auth [success=1 default=ignore] pam_x.so\nauth include login\n",
        );
        let common_file = build_pam_file(
            "/etc/pam.d/common-x",
            "auth [success=2 default=ignore] pam_y.so\n",
        );
        let common_includer = build_pam_file(
            "/etc/pam.d/lxdm",
            "auth include common-x\n-auth optional pam_gnome_keyring.so\n",
        );
        let etc_files = [
            sddm,
            login,
            required_file,
            jump_file,
            migrated_file,
            other,
            binary,
            common_file,
            common_includer,
        ];
        assert_eq!(
            plan_oo7_changes(&etc_files, &[]),
            [
                add("/etc/pam.d/sddm", SDDM),
                add("/etc/pam.d/login", &etc_files[1].pam),
                leave_alone("/etc/pam.d/lightdm"),
                leave_alone("/etc/pam.d/gdm"),
                leave_alone("/etc/pam.d/odd"),
                leave_alone("/etc/pam.d/lxdm"),
            ]
        );
        assert_eq!(
            plan_oo7_changes(&etc_files, &[vendor_includer]),
            [
                add("/etc/pam.d/sddm", SDDM),
                leave_alone("/etc/pam.d/login"),
                leave_alone("/etc/pam.d/lightdm"),
                leave_alone("/etc/pam.d/gdm"),
                leave_alone("/etc/pam.d/odd"),
                leave_alone("/etc/pam.d/lxdm"),
            ]
        );
    }

    const SYSTEM_AUTH: &str = "#%PAM-1.0\n\
        \n\
        auth       required                    pam_faillock.so      preauth\n\
        -auth      [success=2 default=ignore]  pam_systemd_home.so\n\
        auth       [success=1 default=bad]     pam_unix.so          try_first_pass nullok\n\
        auth       [default=die]               pam_faillock.so      authfail\n\
        auth       optional                    pam_permit.so\n\
        auth       required                    pam_env.so\n\
        auth       required                    pam_faillock.so      authsucc\n\
        # If you drop the above call to pam_faillock.so the lock will be done also\n\
        \n\
        -account   [success=1 default=ignore]  pam_systemd_home.so\n\
        account    required                    pam_unix.so\n\
        account    optional                    pam_permit.so\n\
        account    required                    pam_time.so\n\
        \n\
        -password  [success=1 default=ignore]  pam_systemd_home.so\n\
        password   required                    pam_unix.so          try_first_pass nullok shadow\n\
        password   optional                    pam_permit.so\n\
        \n\
        -session   optional                    pam_systemd_home.so\n\
        session    required                    pam_limits.so\n\
        session    required                    pam_unix.so\n\
        session    optional                    pam_permit.so\n";

    const SYSTEM_LOGIN: &str = "#%PAM-1.0\n\
        \n\
        auth       required   pam_shells.so\n\
        auth       requisite  pam_nologin.so\n\
        auth       include    system-auth\n\
        \n\
        account    required   pam_access.so\n\
        account    required   pam_nologin.so\n\
        account    include    system-auth\n\
        \n\
        password   include    system-auth\n\
        \n\
        session    optional   pam_loginuid.so\n\
        session    optional   pam_keyinit.so       force revoke\n\
        session    include    system-auth\n\
        session    optional   pam_lastlog2.so      silent\n\
        session    optional   pam_motd.so\n\
        session    optional   pam_mail.so          dir=/var/spool/mail standard quiet\n\
        session    optional   pam_umask.so\n\
        -session   optional   pam_systemd.so\n\
        session    required   pam_env.so\n";

    const SYSTEM_LOCAL_LOGIN: &str = "#%PAM-1.0\n\
        \n\
        auth      include   system-login\n\
        account   include   system-login\n\
        password  include   system-login\n\
        session   include   system-login\n";

    const LOGIN: &str = "#%PAM-1.0\n\
        \n\
        auth       requisite    pam_nologin.so\n\
        auth       include      system-local-login\n\
        account    include      system-local-login\n\
        session    include      system-local-login\n\
        password   include      system-local-login\n\
        auth       optional     pam_gnome_keyring.so\n\
        session    optional     pam_gnome_keyring.so auto_start\n";

    #[test]
    fn only_a_jump_past_the_end_of_an_included_file_blocks_the_includer() {
        let cases = [
            (SYSTEM_AUTH, false),
            (SYSTEM_LOGIN, false),
            (SYSTEM_LOCAL_LOGIN, false),
            (
                "auth [success=2 default=ignore] pam_x.so\nauth required pam_y.so\n",
                true,
            ),
            (
                "auth [success=ok default=2] pam_x.so\nauth required pam_y.so\nauth required pam_z.so\n",
                true,
            ),
            (
                "auth [success=1 default=ignore] pam_x.so\naccount required pam_y.so\n",
                true,
            ),
            (
                "-auth [success=1 default=ignore] pam_x.so\n-auth optional pam_y.so\nauth required pam_z.so\n",
                false,
            ),
            (
                "auth [success=1 default=ignore] pam_x.so\nauth required pam_y.so\nauth required pam_z.so\nauth include other\n",
                true,
            ),
            (
                "auth [success=1 default=ignore] pam_x.so\nauth required pam_y.so\nauth required pam_z.so\nsession substack other\n",
                true,
            ),
            (
                "other [success=1] pam_x.so\nauth required pam_y.so\nauth required pam_z.so\n",
                true,
            ),
            (
                "auth required pam_x.so \\\n  arg\nauth required pam_y.so\n",
                true,
            ),
            (
                "auth [success=2 default=ignore] pam_x.so\nauth Include other\nauth required pam_y.so\nauth required pam_z.so\n",
                true,
            ),
            (
                "auth [success=99999999999999999999999 default=ignore] pam_x.so\nauth required pam_y.so\n",
                true,
            ),
        ];
        for (pam, expected) in cases {
            assert_eq!(can_jump_past_end(pam), expected, "{pam}");
        }
    }

    #[test]
    fn a_login_on_arch_s_pambase_stack_gets_oo7_unless_an_include_jumps_out() {
        let pambase = [
            build_pam_file("/etc/pam.d/system-auth", SYSTEM_AUTH),
            build_pam_file("/etc/pam.d/system-login", SYSTEM_LOGIN),
            build_pam_file("/etc/pam.d/system-local-login", SYSTEM_LOCAL_LOGIN),
            build_pam_file("/etc/pam.d/login", LOGIN),
        ];
        assert_eq!(
            plan_oo7_changes(&pambase, &[]),
            [PamChange::Add {
                path: "/etc/pam.d/login".to_owned(),
                pam: insert_oo7_lines(LOGIN),
            }]
        );
        let overshooting_auth =
            SYSTEM_AUTH.replace("[success=1 default=bad]", "[success=5 default=bad]");
        let overshooting_stack = [
            build_pam_file("/etc/pam.d/system-auth", &overshooting_auth),
            build_pam_file("/etc/pam.d/system-login", SYSTEM_LOGIN),
            build_pam_file("/etc/pam.d/system-local-login", SYSTEM_LOCAL_LOGIN),
            build_pam_file("/etc/pam.d/login", LOGIN),
        ];
        assert_eq!(
            plan_oo7_changes(&overshooting_stack, &[]),
            [PamChange::LeaveAlone("/etc/pam.d/login".to_owned())]
        );
    }

    #[test]
    fn a_file_after_a_sibling_include_that_jumps_out_is_left_alone() {
        let escaping_pam = "auth [success=3 default=ignore] pam_x.so\nauth required pam_y.so\n";
        let target =
            "auth required pam_a.so\n-auth optional pam_gnome_keyring.so\nauth required pam_b.so\n";
        let cases = [
            (
                &["auth include escaping\nauth include target\n", ""][..],
                true,
            ),
            (
                &["auth include target\nauth include escaping\n", ""][..],
                false,
            ),
            (
                &[
                    "auth include middle\n",
                    "auth include escaping\nauth include includer\n",
                ][..],
                true,
            ),
        ];
        let outer_pam = "auth include middle\nauth include escaping\nauth include target\n";
        let cases = [
            cases[0],
            cases[1],
            cases[2],
            (&["", outer_pam][..], true),
            (
                &[
                    "auth [success=1 default=ignore] pam_a.so\nauth substack target\n",
                    "",
                ][..],
                true,
            ),
        ];
        for (index, (includers, is_left_alone)) in cases.into_iter().enumerate() {
            let files = [
                build_pam_file("/etc/pam.d/escaping", escaping_pam),
                build_pam_file("/etc/pam.d/target", target),
                build_pam_file("/etc/pam.d/middle", "auth include target\n"),
                build_pam_file("/etc/pam.d/includer", includers[0]),
                build_pam_file("/etc/pam.d/top", includers[1]),
            ];
            let expected = if is_left_alone {
                PamChange::LeaveAlone("/etc/pam.d/target".to_owned())
            } else {
                PamChange::Add {
                    path: "/etc/pam.d/target".to_owned(),
                    pam: insert_oo7_lines(target),
                }
            };
            assert_eq!(plan_oo7_changes(&files, &[]), [expected], "case {index}");
        }
    }

    #[test]
    fn oo7_goes_into_the_pam_files_once_its_module_is_installed() {
        let scratch = Scratch::new("pam-oo7");
        scratch.write("/etc/pam.d/sddm", SDDM);
        scratch.write("/etc/pam.d/lightdm", "auth required pam_gnome_keyring.so\n");
        scratch.write(
            "/usr/lib/pam.d/vendor",
            "-auth optional pam_gnome_keyring.so\n",
        );
        add_oo7_to_pam(&mut scratch.host()).unwrap();
        assert_eq!(scratch.read("/etc/pam.d/sddm").as_deref(), Some(SDDM));
        scratch.write(OO7_PAM_MODULE, "");
        add_oo7_to_pam(&mut scratch.host()).unwrap();
        assert_eq!(
            scratch.read("/etc/pam.d/sddm"),
            Some(insert_oo7_lines(SDDM))
        );
        assert_eq!(
            scratch.read_backup("/etc/pam.d/sddm").as_deref(),
            Some(SDDM)
        );
        assert_eq!(
            scratch.read("/usr/lib/pam.d/vendor").as_deref(),
            Some("-auth optional pam_gnome_keyring.so\n")
        );
        assert!(
            scratch.runner.lines().contains(
                &"left /etc/pam.d/lightdm alone, add pam_oo7.so to it by hand".to_owned()
            )
        );
        assert!(requires_gnome_keyring(&scratch.host()));
        assert!(has_file_without_oo7(&scratch.host()));
        scratch.write("/etc/pam.d/lightdm", "auth include login\n");
        assert!(has_file_without_oo7(&scratch.host()));
        scratch.write("/etc/pam.d/vendor", "auth include login\n");
        assert!(!has_file_without_oo7(&scratch.host()));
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
            ("auth include system-local-login\n", true, true),
            ("auth include escaping\n", true, false),
        ];
        for (index, (pam, has_module, is_changed)) in cases.into_iter().enumerate() {
            let scratch = Scratch::new(&format!("pam-greetd-{index}"));
            scratch.write("/etc/pam.d/system-auth", SYSTEM_AUTH);
            scratch.write("/etc/pam.d/system-login", SYSTEM_LOGIN);
            scratch.write("/etc/pam.d/system-local-login", SYSTEM_LOCAL_LOGIN);
            scratch.write(
                "/usr/lib/pam.d/escaping",
                "auth [success=1 default=ignore] pam_x.so\n",
            );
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
    fn greetd_is_left_alone_when_a_file_that_includes_it_jumps_over_it() {
        let scratch = Scratch::new("pam-greetd-parent");
        scratch.write(OO7_PAM_MODULE, "");
        scratch.write(GREETD_PAM, "auth required pam_unix.so\n");
        scratch.write(
            "/etc/pam.d/wrapper",
            "auth [success=2 default=ignore] pam_x.so\nauth include greetd\nauth required pam_deny.so\n",
        );
        add_oo7_to_greetd(&mut scratch.host()).unwrap();
        assert_eq!(
            scratch.read(GREETD_PAM).as_deref(),
            Some("auth required pam_unix.so\n")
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
