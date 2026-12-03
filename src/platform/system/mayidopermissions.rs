use serde_json::Value;
use std::path::Path;
use std::process::Stdio;

use crate::core::process;

const EXIT_REFUSED: i32 = 3;
const EXIT_NOT_RUNNING: i32 = 6;

pub const ANCHORS: [&str; 9] = [
    "top-left",
    "top-center",
    "top-right",
    "center-left",
    "center",
    "center-right",
    "bottom-left",
    "bottom-center",
    "bottom-right",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Allow,
    Deny,
    Ask,
}

impl Mode {
    pub fn wire_name(self) -> &'static str {
        match self {
            Mode::Allow => "allow",
            Mode::Deny => "deny",
            Mode::Ask => "ask",
        }
    }

    pub fn parse(name: &str) -> Option<Mode> {
        [Mode::Allow, Mode::Deny, Mode::Ask]
            .into_iter()
            .find(|mode| mode.wire_name() == name)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Rule {
    pub key: String,
    pub mode: Mode,
    pub expires_in_secs: Option<u64>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Grant {
    pub pid: i64,
    pub key: String,
    pub expires_in_secs: Option<u64>,
    pub is_session_bound: bool,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Apps {
    pub rules: Vec<Rule>,
    pub grants: Vec<Grant>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Position {
    pub anchor: String,
    pub gap_x: u32,
    pub gap_y: u32,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    Request { app: String, kinds: String },
    Grant { app: String, choice: String },
    Revoke { app: String, reason: String },
    Deny { app: String, reason: String },
    Timeout { app: String },
}

impl Event {
    pub fn is_grant_change(&self) -> bool {
        matches!(self, Event::Grant { .. } | Event::Revoke { .. })
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    NotRunning,
    Refused(String),
    Other(String),
}

pub async fn run(arguments: &[&str]) -> Result<String, Failure> {
    let mut command = process::command(&[&["mayido", "--json"][..], arguments].concat());
    command.stderr(Stdio::null());
    let Some(output) = process::capture(command).await else {
        return Err(Failure::Other(String::new()));
    };
    classify(
        output.status.code(),
        &String::from_utf8_lossy(&output.stdout),
    )
}

pub fn build_watch_command() -> std::process::Command {
    let mut command = process::command(&["mayido", "--json", "watch"]);
    command.stdout(Stdio::piped()).stderr(Stdio::null());
    command
}

pub fn set_rule_arguments(app: &str, mode: Mode, duration: Option<&str>) -> Vec<String> {
    let mut arguments = vec!["set".to_owned()];
    if let Some(duration) = duration {
        arguments.extend(["--for".to_owned(), duration.to_owned()]);
    }
    arguments.extend(["--".to_owned(), app.to_owned(), mode.wire_name().to_owned()]);
    arguments
}

pub fn forget_rule_arguments(app: &str) -> Vec<String> {
    ["forget", "--", app].map(str::to_owned).to_vec()
}

pub fn move_prompt_arguments(anchor: &str, gap_x: u32, gap_y: u32) -> Vec<String> {
    [
        "prompt",
        "position",
        anchor,
        "--gap",
        &format!("{gap_x},{gap_y}"),
    ]
    .map(str::to_owned)
    .to_vec()
}

pub fn classify(code: Option<i32>, stdout: &str) -> Result<String, Failure> {
    if code == Some(0) {
        return Ok(stdout.to_owned());
    }
    let message = stdout
        .lines()
        .find_map(parse_failure_message)
        .unwrap_or_default();
    Err(match code {
        Some(EXIT_NOT_RUNNING) => Failure::NotRunning,
        Some(EXIT_REFUSED) => Failure::Refused(message),
        _ => Failure::Other(message),
    })
}

pub fn parse_failure(line: &str) -> Option<Failure> {
    let reply: Value = serde_json::from_str(line).ok()?;
    let message = parse_failure_message(line)?;
    Some(match reply["kind"].as_str()? {
        "no_daemon" => Failure::NotRunning,
        "denied" | "restricted" | "revoked" => Failure::Refused(message),
        _ => Failure::Other(message),
    })
}

fn parse_failure_message(line: &str) -> Option<String> {
    let reply: Value = serde_json::from_str(line).ok()?;
    if reply["reply"] != "error" {
        return None;
    }
    Some(reply["message"].as_str()?.to_owned())
}

pub fn parse_apps(stdout: &str) -> Option<Apps> {
    let reply: Value = serde_json::from_str(stdout.lines().next()?).ok()?;
    if reply["reply"] != "apps" {
        return None;
    }
    let rules = reply["rules"]
        .as_array()?
        .iter()
        .filter_map(|rule| {
            Some(Rule {
                key: rule["key"].as_str()?.to_owned(),
                mode: Mode::parse(rule["mode"].as_str()?)?,
                expires_in_secs: rule["expires_in_secs"].as_u64(),
            })
        })
        .collect();
    let grants = reply["grants"]
        .as_array()?
        .iter()
        .filter_map(|grant| {
            Some(Grant {
                pid: grant["pid"].as_i64()?,
                key: grant["key"].as_str()?.to_owned(),
                expires_in_secs: grant["expires_in_secs"].as_u64(),
                is_session_bound: grant["is_session_bound"].as_bool()?,
            })
        })
        .collect();
    Some(Apps { rules, grants })
}

pub fn parse_position(stdout: &str) -> Option<Position> {
    let position: Value = serde_json::from_str(stdout.lines().next()?).ok()?;
    let anchor = position["anchor"].as_str()?;
    ANCHORS.contains(&anchor).then_some(())?;
    Some(Position {
        anchor: anchor.to_owned(),
        gap_x: u32::try_from(position["gap"]["x"].as_u64()?).ok()?,
        gap_y: u32::try_from(position["gap"]["y"].as_u64()?).ok()?,
    })
}

pub fn parse_event(line: &str) -> Option<Event> {
    let event: Value = serde_json::from_str(line).ok()?;
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    Some(match event["event"].as_str()? {
        "request" => Event::Request {
            app: format_trace(&event["trace"]),
            kinds: event["kinds"]
                .as_array()?
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("+"),
        },
        "grant" => Event::Grant {
            app: format_entry(&event["entry"]),
            choice: text(&event["choice"]),
        },
        "revoke" => Event::Revoke {
            app: format_entry(&event),
            reason: text(&event["reason"]),
        },
        "deny" => Event::Deny {
            app: format_trace(&event["trace"]),
            reason: text(&event["reason"]),
        },
        "timeout" => Event::Timeout {
            app: format_trace(&event["trace"]),
        },
        _ => return None,
    })
}

pub fn extract_app_name(key: &str) -> String {
    key.rsplit(' ')
        .next()
        .and_then(|last| Path::new(last).file_name())
        .map_or_else(
            || key.to_owned(),
            |name| name.to_string_lossy().into_owned(),
        )
}

fn format_entry(entry: &Value) -> String {
    let name = extract_app_name(entry["key"].as_str().unwrap_or_default());
    match entry["pid"].as_i64() {
        Some(pid) => format!("{name}[{pid}]"),
        None => name,
    }
}

fn format_trace(trace: &Value) -> String {
    trace
        .as_array()
        .map(|entries| {
            entries
                .iter()
                .map(format_entry)
                .collect::<Vec<_>>()
                .join(" → ")
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    const APPS: &str = r#"{"reply":"apps","rules":[{"key":"/usr/bin/python3 /home/a/tool.py","mode":"allow","expires_in_secs":null,"exe_sha256":"aa","script_sha256":"bb"},{"key":"/usr/bin/foo","mode":"deny","expires_in_secs":540}],"grants":[{"pid":412,"exe":"/usr/bin/foo","key":"/usr/bin/foo","expires_in_secs":null,"is_session_bound":true}]}"#;

    const REVOKE_WITH_PID: &str =
        r#"{"event":"revoke","pid":3,"key":"/usr/bin/foo","reason":"exited"}"#;

    #[test]
    fn apps_reply_lists_rules_and_grants() {
        assert_eq!(
            parse_apps(APPS),
            Some(Apps {
                rules: vec![
                    Rule {
                        key: "/usr/bin/python3 /home/a/tool.py".to_owned(),
                        mode: Mode::Allow,
                        expires_in_secs: None,
                    },
                    Rule {
                        key: "/usr/bin/foo".to_owned(),
                        mode: Mode::Deny,
                        expires_in_secs: Some(540),
                    },
                ],
                grants: vec![Grant {
                    pid: 412,
                    key: "/usr/bin/foo".to_owned(),
                    expires_in_secs: None,
                    is_session_bound: true,
                }],
            })
        );
        assert_eq!(
            parse_apps(r#"{"reply":"apps","rules":[],"grants":[]}"#),
            Some(Apps::default())
        );
        assert_eq!(parse_apps(r#"{"reply":"error","kind":"no_daemon"}"#), None);
        assert_eq!(parse_apps(""), None);
    }

    #[test]
    fn prompt_position_needs_a_known_anchor() {
        assert_eq!(
            parse_position(r#"{"anchor":"bottom-center","gap":{"x":24,"y":32}}"#),
            Some(Position {
                anchor: "bottom-center".to_owned(),
                gap_x: 24,
                gap_y: 32,
            })
        );
        assert_eq!(
            parse_position(r#"{"anchor":"middle","gap":{"x":1,"y":1}}"#),
            None
        );
    }

    #[test]
    fn watch_events_name_the_apps_involved() {
        let events = [
            (
                r#"{"event":"request","trace":[{"pid":7,"exe":"/usr/bin/sh","key":"/usr/bin/sh"},{"pid":9,"exe":"/usr/bin/foo","key":"/usr/bin/foo"}],"kinds":["keyboard","pointer"],"event_count":3,"is_session":false}"#,
                Event::Request {
                    app: "sh[7] → foo[9]".to_owned(),
                    kinds: "keyboard+pointer".to_owned(),
                },
            ),
            (
                r#"{"event":"grant","entry":{"pid":9,"exe":"/usr/bin/python3","key":"/usr/bin/python3 /home/a/tool.py"},"choice":"10m"}"#,
                Event::Grant {
                    app: "tool.py[9]".to_owned(),
                    choice: "10m".to_owned(),
                },
            ),
            (
                r#"{"event":"revoke","pid":null,"key":"/usr/bin/foo","reason":"rule removed"}"#,
                Event::Revoke {
                    app: "foo".to_owned(),
                    reason: "rule removed".to_owned(),
                },
            ),
            (
                r#"{"event":"deny","trace":[],"reason":"session locked"}"#,
                Event::Deny {
                    app: String::new(),
                    reason: "session locked".to_owned(),
                },
            ),
            (
                r#"{"event":"timeout","trace":[{"pid":9,"exe":"/usr/bin/foo","key":"/usr/bin/foo"}]}"#,
                Event::Timeout {
                    app: "foo[9]".to_owned(),
                },
            ),
        ];
        for (line, event) in events {
            assert_eq!(parse_event(line), Some(event), "{line}");
        }
        assert_eq!(parse_event(r#"{"reply":"error"}"#), None);
        assert_eq!(
            parse_event(REVOKE_WITH_PID),
            Some(Event::Revoke {
                app: "foo[3]".to_owned(),
                reason: "exited".to_owned(),
            })
        );
        assert!(parse_event(REVOKE_WITH_PID).is_some_and(|event| event.is_grant_change()));
    }

    #[test]
    fn exit_codes_tell_a_stopped_daemon_from_a_refusal() {
        let refusal = r#"{"reply":"error","kind":"restricted","message":"session is locked"}"#;
        assert_eq!(classify(Some(0), "ok"), Ok("ok".to_owned()));
        assert_eq!(
            classify(Some(3), refusal),
            Err(Failure::Refused("session is locked".to_owned()))
        );
        assert_eq!(
            classify(
                Some(6),
                r#"{"reply":"error","kind":"no_daemon","message":"cannot connect"}"#
            ),
            Err(Failure::NotRunning)
        );
        assert_eq!(
            classify(
                Some(2),
                r#"{"reply":"error","kind":"bad_request","message":"bad"}"#
            ),
            Err(Failure::Other("bad".to_owned()))
        );
        assert_eq!(classify(None, ""), Err(Failure::Other(String::new())));
    }

    #[test]
    fn a_watch_error_line_becomes_a_failure() {
        assert_eq!(
            parse_failure(r#"{"reply":"error","kind":"no_daemon","message":"x"}"#),
            Some(Failure::NotRunning)
        );
        assert_eq!(
            parse_failure(r#"{"reply":"error","kind":"revoked","message":"gone"}"#),
            Some(Failure::Refused("gone".to_owned()))
        );
        assert_eq!(parse_failure(REVOKE_WITH_PID), None);
    }

    #[test]
    fn commands_keep_an_app_name_from_being_read_as_a_flag() {
        assert_eq!(
            set_rule_arguments("-odd", Mode::Allow, Some("1h")),
            ["set", "--for", "1h", "--", "-odd", "allow"]
        );
        assert_eq!(
            set_rule_arguments("foo", Mode::Ask, None),
            ["set", "--", "foo", "ask"]
        );
        assert_eq!(forget_rule_arguments("foo"), ["forget", "--", "foo"]);
        assert_eq!(
            move_prompt_arguments("center", 4, 8),
            ["prompt", "position", "center", "--gap", "4,8"]
        );
    }
}
