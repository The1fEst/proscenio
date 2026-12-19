use crate::platform::hyprland::hypr;
use crate::platform::hyprland::hyprconfig::{self, Area, lua_string, read_lua_string};
use crate::platform::hyprland::monitorrules::{self, PRIMARY_VARIABLE};
use crate::platform::hyprland::windowrules::{escape_regex, unescape_regex};

pub const TAG: &str = "proscenio-game";
pub const WORKSPACE: &str = "special:proscenio-games";
const BUILT_IN_PATTERN: &str = "^(steam_app_.*|gamescope)$";
const DISABLED_PREFIX: &str = "enabled = false, ";
const CONTENT_EFFECTS: &str = "content = \"game\", immediate = true";
const SUPPRESSED_EVENT: &str = ", suppress_event = \"fullscreenoutput\"";
const MAIN_MONITOR_EFFECT: &str = ", monitor = os.getenv(\"WAYLANDDRV_PRIMARY_MONITOR\")";

#[derive(Clone, Debug, Default, PartialEq)]
pub enum DisplayChoice {
    #[default]
    Automatic,
    Main,
    Named(String),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Settings {
    pub is_enabled: bool,
    pub has_own_workspace: bool,
    pub is_silent: bool,
    pub display: DisplayChoice,
    pub is_game_content: bool,
    pub game_classes: Vec<String>,
    pub excluded_classes: Vec<String>,
}

#[derive(Debug, PartialEq)]
enum Rule {
    BuiltIn,
    Inclusion(String),
    Exclusion(String),
    Workspace { is_silent: bool },
    Content,
    Display(DisplayChoice),
}

pub fn is_built_in_class(class: &str) -> bool {
    class.starts_with("steam_app_") || class == "gamescope"
}

fn format_disabled_prefix(is_enabled: bool) -> &'static str {
    if is_enabled { "" } else { DISABLED_PREFIX }
}

fn format_window_rule(is_enabled: bool, matcher: &str, effects: &str) -> String {
    format!(
        "hl.window_rule({{ {}match = {{ {matcher} }}, {effects} }})",
        format_disabled_prefix(is_enabled)
    )
}

fn split_disabled(text: &str) -> (&str, bool) {
    match text.strip_prefix(DISABLED_PREFIX) {
        Some(rest) => (rest, false),
        None => (text, true),
    }
}

fn parse_class_rule(pattern: &str, sign: &str) -> Option<Rule> {
    let class = if pattern == BUILT_IN_PATTERN {
        None
    } else {
        let class_pattern = pattern.strip_prefix("^(")?.strip_suffix(")$")?;
        let class = unescape_regex(class_pattern);
        if class.is_empty() || escape_regex(&class) != class_pattern {
            return None;
        }
        Some(class)
    };
    match (sign, class) {
        ("+", None) => Some(Rule::BuiltIn),
        ("+", Some(class)) => Some(Rule::Inclusion(class)),
        ("-", Some(class)) => Some(Rule::Exclusion(class)),
        _ => None,
    }
}

fn parse_line(line: &str) -> Option<(Rule, bool)> {
    let line = line.trim();
    if let Some(rest) = line.strip_prefix("hl.workspace_rule({ ") {
        let (rest, is_enabled) = split_disabled(rest);
        let rest = rest.strip_prefix(&format!("workspace = \"{WORKSPACE}\", monitor = "))?;
        let main_value = format!("os.getenv(\"{PRIMARY_VARIABLE}\") }})");
        if rest == main_value {
            return Some((Rule::Display(DisplayChoice::Main), is_enabled));
        }
        let (name, rest) = read_lua_string(rest)?;
        if rest != " })" || name.is_empty() {
            return None;
        }
        return Some((Rule::Display(DisplayChoice::Named(name)), is_enabled));
    }
    let rest = line.strip_prefix("hl.window_rule({ ")?;
    let (rest, is_enabled) = split_disabled(rest);
    let rest = rest.strip_prefix("match = { ")?;
    let rule = if let Some(rest) = rest.strip_prefix("class = ") {
        let (pattern, rest) = read_lua_string(rest)?;
        let sign = rest
            .strip_prefix(" }, tag = \"")?
            .strip_suffix(&format!("{TAG}\" }})"))?;
        parse_class_rule(&pattern, sign)?
    } else {
        let effects = rest
            .strip_prefix(&format!("tag = \"{TAG}\" }}, "))?
            .strip_suffix(" })")?;
        let effects = effects.strip_suffix(SUPPRESSED_EVENT).unwrap_or(effects);
        let workspace_prefix = format!("workspace = \"{WORKSPACE}");
        if effects == CONTENT_EFFECTS {
            Rule::Content
        } else if effects == format!("{workspace_prefix}\"")
            || effects == format!("{workspace_prefix}\"{MAIN_MONITOR_EFFECT}")
        {
            Rule::Workspace { is_silent: false }
        } else if effects == format!("{workspace_prefix} silent\"") {
            Rule::Workspace { is_silent: true }
        } else {
            return None;
        }
    };
    Some((rule, is_enabled))
}

fn render(settings: &Settings) -> Vec<String> {
    if *settings == Settings::default() {
        return Vec::new();
    }
    let is_enabled = settings.is_enabled;
    let format_class_line = |pattern: &str, sign: &str| {
        format_window_rule(
            is_enabled,
            &format!("class = {}", lua_string(pattern)),
            &format!("tag = \"{sign}{TAG}\""),
        )
    };
    let format_pattern = |class: &String| format!("^({})$", escape_regex(class));
    let mut lines = vec![format_class_line(BUILT_IN_PATTERN, "+")];
    lines.extend(
        settings
            .game_classes
            .iter()
            .map(|class| format_class_line(&format_pattern(class), "+")),
    );
    lines.extend(
        settings
            .excluded_classes
            .iter()
            .map(|class| format_class_line(&format_pattern(class), "-")),
    );
    let tag_matcher = format!("tag = \"{TAG}\"");
    if settings.has_own_workspace {
        let suffix = if settings.is_silent { " silent" } else { "" };
        let monitor = if is_opening_on_main(settings) {
            MAIN_MONITOR_EFFECT
        } else {
            ""
        };
        lines.push(format_window_rule(
            is_enabled,
            &tag_matcher,
            &format!(
                "workspace = {}{monitor}{SUPPRESSED_EVENT}",
                lua_string(&format!("{WORKSPACE}{suffix}"))
            ),
        ));
    }
    if settings.is_game_content {
        lines.push(format_window_rule(
            is_enabled,
            &tag_matcher,
            CONTENT_EFFECTS,
        ));
    }
    let monitor = match &settings.display {
        DisplayChoice::Automatic => None,
        DisplayChoice::Main => Some(format!("os.getenv(\"{PRIMARY_VARIABLE}\")")),
        DisplayChoice::Named(name) => Some(lua_string(name)),
    };
    if let Some(monitor) = monitor {
        lines.push(format!(
            "hl.workspace_rule({{ {}workspace = \"{WORKSPACE}\", monitor = {monitor} }})",
            format_disabled_prefix(is_enabled)
        ));
    }
    lines
}

pub fn is_opening_on_main(settings: &Settings) -> bool {
    settings.has_own_workspace
        && !settings.is_silent
        && settings.display == DisplayChoice::Automatic
}

fn push_unique(classes: &mut Vec<String>, class: String) {
    if !classes.contains(&class) {
        classes.push(class);
    }
}

pub fn parse(text: &str) -> Settings {
    let mut settings = Settings::default();
    for (rule, is_enabled) in text.lines().filter_map(parse_line) {
        settings.is_enabled |= is_enabled;
        match rule {
            Rule::BuiltIn => {}
            Rule::Inclusion(class) => push_unique(&mut settings.game_classes, class),
            Rule::Exclusion(class) => push_unique(&mut settings.excluded_classes, class),
            Rule::Workspace { is_silent } => {
                settings.has_own_workspace = true;
                settings.is_silent = is_silent;
            }
            Rule::Content => settings.is_game_content = true,
            Rule::Display(display) => settings.display = display,
        }
    }
    settings
}

pub fn with_settings(text: &str, settings: &Settings) -> String {
    let block = render(settings);
    if block.is_empty() && !text.lines().any(|line| parse_line(line).is_some()) {
        return text.to_owned();
    }
    let mut lines: Vec<String> = Vec::new();
    let mut is_placed = false;
    for line in text.lines() {
        if parse_line(line).is_none() {
            lines.push(line.to_owned());
        } else if !is_placed {
            lines.extend(block.iter().cloned());
            is_placed = true;
        }
    }
    if !is_placed {
        lines.extend(block);
    }
    if lines.is_empty() {
        return String::new();
    }
    format!("{}\n", lines.join("\n"))
}

pub fn read() -> Settings {
    parse(&hyprconfig::read(Area::Games))
}

pub fn read_for_edit() -> std::io::Result<Settings> {
    hyprconfig::read_for_edit(Area::Games).map(|text| parse(&text))
}

fn find_display_to_move_to<'a>(
    settings: &'a Settings,
    main: &'a str,
    connected_names: &[String],
) -> Option<&'a str> {
    if !settings.is_enabled || !settings.has_own_workspace {
        return None;
    }
    let name = match &settings.display {
        DisplayChoice::Automatic => return None,
        DisplayChoice::Main => main,
        DisplayChoice::Named(name) => name,
    };
    connected_names
        .iter()
        .any(|output| output == name)
        .then_some(name)
}

pub fn move_workspace_to_display() {
    let connected_names: Vec<String> = hypr::json("monitors")
        .and_then(|monitors| monitors.as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|monitor| monitor.get("name")?.as_str().map(str::to_owned))
        .collect();
    let main = monitorrules::choose_primary(
        connected_names.iter().map(String::as_str),
        &monitorrules::read().primary,
    );
    if let Some(name) = find_display_to_move_to(&read(), &main, &connected_names) {
        hypr::move_workspace_to_monitor(WORKSPACE, name);
    }
}

pub fn update(edit: impl FnOnce(&mut Settings)) -> std::io::Result<bool> {
    let mut settings = read_for_edit()?;
    edit(&mut settings);
    hyprconfig::replace_if_changed(&hyprconfig::path(Area::Games), |text| {
        with_settings(text, &settings)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const BUILT_IN: &str = "hl.window_rule({ match = { class = \"^(steam_app_.*|gamescope)$\" }, tag = \"+proscenio-game\" })";
    const BUILT_IN_OFF: &str = "hl.window_rule({ enabled = false, match = { class = \"^(steam_app_.*|gamescope)$\" }, tag = \"+proscenio-game\" })";

    fn build_classes(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    fn build_enabled_settings() -> Settings {
        Settings {
            is_enabled: true,
            ..Settings::default()
        }
    }

    fn build_combinations() -> Vec<Settings> {
        let mut combinations = Vec::new();
        for bits in 0..128u32 {
            let has = |bit: u32| bits & (1 << bit) != 0;
            combinations.push(Settings {
                is_enabled: has(0),
                has_own_workspace: has(1),
                is_silent: has(1) && has(2),
                display: match (has(3), has(6)) {
                    (false, false) => DisplayChoice::Automatic,
                    (true, false) => DisplayChoice::Main,
                    (_, true) => DisplayChoice::Named("DP-2".to_owned()),
                },
                is_game_content: has(4),
                game_classes: if has(5) {
                    build_classes(&["dota2", "Minecraft* 1.20.1"])
                } else {
                    Vec::new()
                },
                excluded_classes: if has(5) {
                    build_classes(&["steam_app_2", "a\"b\\c"])
                } else {
                    Vec::new()
                },
            });
        }
        combinations
    }

    fn rank_line(line: &str) -> u8 {
        let (rule, _) = parse_line(line).unwrap();
        match rule {
            Rule::BuiltIn | Rule::Inclusion(_) => 0,
            Rule::Exclusion(_) => 1,
            _ => 2,
        }
    }

    #[test]
    fn each_combination_of_settings_is_written_as_its_rules() {
        let tag_matcher = "match = { tag = \"proscenio-game\" }";
        let cases = [
            ("nothing set", Settings::default(), String::new()),
            (
                "recognizing only",
                build_enabled_settings(),
                format!("{BUILT_IN}\n"),
            ),
            (
                "own workspace",
                Settings {
                    has_own_workspace: true,
                    ..build_enabled_settings()
                },
                format!(
                    "{BUILT_IN}\nhl.window_rule({{ {tag_matcher}, workspace = \"special:proscenio-games\", monitor = os.getenv(\"WAYLANDDRV_PRIMARY_MONITOR\"), suppress_event = \"fullscreenoutput\" }})\n"
                ),
            ),
            (
                "own workspace in the background",
                Settings {
                    has_own_workspace: true,
                    is_silent: true,
                    ..build_enabled_settings()
                },
                format!(
                    "{BUILT_IN}\nhl.window_rule({{ {tag_matcher}, workspace = \"special:proscenio-games silent\", suppress_event = \"fullscreenoutput\" }})\n"
                ),
            ),
            (
                "own workspace on the main display",
                Settings {
                    has_own_workspace: true,
                    display: DisplayChoice::Main,
                    ..build_enabled_settings()
                },
                format!(
                    "{BUILT_IN}\nhl.window_rule({{ {tag_matcher}, workspace = \"special:proscenio-games\", suppress_event = \"fullscreenoutput\" }})\nhl.workspace_rule({{ workspace = \"special:proscenio-games\", monitor = os.getenv(\"WAYLANDDRV_PRIMARY_MONITOR\") }})\n"
                ),
            ),
            (
                "silent workspace on a display",
                Settings {
                    has_own_workspace: true,
                    is_silent: true,
                    display: DisplayChoice::Named("DP-2".to_owned()),
                    ..build_enabled_settings()
                },
                format!(
                    "{BUILT_IN}\nhl.window_rule({{ {tag_matcher}, workspace = \"special:proscenio-games silent\", suppress_event = \"fullscreenoutput\" }})\nhl.workspace_rule({{ workspace = \"special:proscenio-games\", monitor = \"DP-2\" }})\n"
                ),
            ),
            (
                "main display",
                Settings {
                    display: DisplayChoice::Main,
                    ..build_enabled_settings()
                },
                format!(
                    "{BUILT_IN}\nhl.workspace_rule({{ workspace = \"special:proscenio-games\", monitor = os.getenv(\"WAYLANDDRV_PRIMARY_MONITOR\") }})\n"
                ),
            ),
            (
                "main display switched off",
                Settings {
                    display: DisplayChoice::Main,
                    ..Settings::default()
                },
                format!(
                    "{BUILT_IN_OFF}\nhl.workspace_rule({{ enabled = false, workspace = \"special:proscenio-games\", monitor = os.getenv(\"WAYLANDDRV_PRIMARY_MONITOR\") }})\n"
                ),
            ),
            (
                "game content with both lists",
                Settings {
                    is_game_content: true,
                    game_classes: build_classes(&["dota2"]),
                    excluded_classes: build_classes(&["steam_app_2"]),
                    ..build_enabled_settings()
                },
                format!(
                    "{BUILT_IN}\nhl.window_rule({{ match = {{ class = \"^(dota2)$\" }}, tag = \"+proscenio-game\" }})\nhl.window_rule({{ match = {{ class = \"^(steam_app_2)$\" }}, tag = \"-proscenio-game\" }})\nhl.window_rule({{ {tag_matcher}, content = \"game\", immediate = true }})\n"
                ),
            ),
            (
                "switched off keeps every line out of effect",
                Settings {
                    has_own_workspace: true,
                    display: DisplayChoice::Named("DP-2".to_owned()),
                    is_game_content: true,
                    game_classes: build_classes(&["dota2"]),
                    ..Settings::default()
                },
                format!(
                    "{BUILT_IN_OFF}\nhl.window_rule({{ enabled = false, match = {{ class = \"^(dota2)$\" }}, tag = \"+proscenio-game\" }})\nhl.window_rule({{ enabled = false, {tag_matcher}, workspace = \"special:proscenio-games\", suppress_event = \"fullscreenoutput\" }})\nhl.window_rule({{ enabled = false, {tag_matcher}, content = \"game\", immediate = true }})\nhl.workspace_rule({{ enabled = false, workspace = \"special:proscenio-games\", monitor = \"DP-2\" }})\n"
                ),
            ),
        ];
        for (name, settings, expected_text) in cases {
            assert_eq!(with_settings("", &settings), expected_text, "{name}");
        }
    }

    #[test]
    fn what_was_written_is_read_back() {
        for settings in build_combinations() {
            let text = with_settings("", &settings);
            assert_eq!(parse(&text), settings, "{text}");
        }
    }

    #[test]
    fn the_rules_keep_their_order_however_the_settings_change() {
        let mut text = String::new();
        for settings in build_combinations().into_iter().rev() {
            text = with_settings(&text, &settings);
            let ranks: Vec<u8> = text.lines().map(rank_line).collect();
            assert!(ranks.is_sorted(), "{text}");
            assert_eq!(text, with_settings("", &settings));
        }
    }

    #[test]
    fn the_lists_survive_the_main_switch() {
        let settings = Settings {
            has_own_workspace: true,
            game_classes: build_classes(&["dota2"]),
            excluded_classes: build_classes(&["steam_app_2"]),
            ..build_enabled_settings()
        };
        let text = with_settings("", &settings);
        let mut disabled_settings = parse(&text);
        disabled_settings.is_enabled = false;
        let disabled_text = with_settings(&text, &disabled_settings);
        assert!(
            disabled_text
                .lines()
                .all(|line| line.contains("enabled = false"))
        );
        let read_back_settings = parse(&disabled_text);
        assert_eq!(
            (
                &read_back_settings.game_classes,
                &read_back_settings.excluded_classes
            ),
            (&settings.game_classes, &settings.excluded_classes)
        );
        let mut enabled_settings = read_back_settings;
        enabled_settings.is_enabled = true;
        assert_eq!(with_settings(&disabled_text, &enabled_settings), text);
    }

    #[test]
    fn a_class_is_matched_literally_and_cannot_break_out_of_its_line() {
        let names = [
            "Minecraft* 1.20.1",
            "a\"b\\c",
            "x)$\" }, tag = \"+proscenio-game\" }) os.execute(\"touch /tmp/x\") --",
            "two\nlines",
            "steam_app_.*|gamescope",
        ];
        let settings = Settings {
            game_classes: build_classes(&names),
            excluded_classes: build_classes(&names),
            ..build_enabled_settings()
        };
        let text = with_settings("", &settings);
        assert_eq!(text.lines().count(), 1 + 2 * names.len());
        assert!(text.contains("class = \"^(Minecraft\\\\* 1\\\\.20\\\\.1)$\""));
        assert_eq!(parse(&text), settings);
    }

    #[test]
    fn lines_of_another_shape_are_left_alone() {
        let foreign_lines = [
            "-- mine",
            "hl.window_rule({ match = { class = \"^(steam)$\" }, tag = \"+other\" })",
            "hl.window_rule({ match = { class = \"steam_app_1\" }, tag = \"+proscenio-game\" })",
            "hl.window_rule({ match = { class = \"^(steam_app_12.*|foo)$\" }, tag = \"+proscenio-game\" })",
            "hl.window_rule({ match = { tag = \"proscenio-game\" }, workspace = \"special:other\" })",
            "hl.window_rule({ match = { tag = \"proscenio-game\" }, content = \"game\" })",
            "hl.workspace_rule({ workspace = \"special:other\", monitor = \"DP-1\" })",
            "hl.workspace_rule({ workspace = \"special:proscenio-games\", monitor = \"\" })",
            "hl.workspace_rule({ workspace = \"special:proscenio-games\", monitor = os.getenv(\"OTHER\") })",
            "  hl.config({ general = { gaps_in = 4 } })",
        ];
        let text = format!(
            "{}\n{BUILT_IN}\n{}\n",
            foreign_lines[..4].join("\n"),
            foreign_lines[4..].join("\n")
        );
        assert_eq!(parse(&text), build_enabled_settings());
        let settings = Settings {
            is_game_content: true,
            ..build_enabled_settings()
        };
        let edited_text = with_settings(&text, &settings);
        assert_eq!(
            edited_text,
            format!(
                "{}\n{BUILT_IN}\nhl.window_rule({{ match = {{ tag = \"proscenio-game\" }}, content = \"game\", immediate = true }})\n{}\n",
                foreign_lines[..4].join("\n"),
                foreign_lines[4..].join("\n")
            )
        );
        assert_eq!(
            with_settings(&edited_text, &Settings::default()),
            format!(
                "{}\n{}\n",
                foreign_lines[..4].join("\n"),
                foreign_lines[4..].join("\n")
            )
        );
    }

    #[test]
    fn games_are_recognized_while_any_rule_of_the_file_is_in_effect() {
        let text =
            "hl.window_rule({ match = { class = \"^(dota2)$\" }, tag = \"+proscenio-game\" })\n";
        assert_eq!(
            parse(text),
            Settings {
                game_classes: build_classes(&["dota2"]),
                ..build_enabled_settings()
            }
        );
        let disabled_text = text.replace("({ ", "({ enabled = false, ");
        assert!(!parse(&disabled_text).is_enabled);
    }

    #[test]
    fn rules_are_rewritten_where_the_first_one_was_and_nothing_else_moves() {
        let text = format!(
            "-- before\n{BUILT_IN}\n-- between\nhl.window_rule({{ match = {{ class = \"^(dota2)$\" }}, tag = \"+proscenio-game\" }})\n-- after\n"
        );
        let settings = Settings {
            excluded_classes: build_classes(&["steam_app_2"]),
            ..build_enabled_settings()
        };
        assert_eq!(
            with_settings(&text, &settings),
            format!(
                "-- before\n{BUILT_IN}\nhl.window_rule({{ match = {{ class = \"^(steam_app_2)$\" }}, tag = \"-proscenio-game\" }})\n-- between\n-- after\n"
            )
        );
    }

    #[test]
    fn a_workspace_rule_without_the_suppressed_event_is_read_and_replaced() {
        let old_lines: [&str; 2] = [
            "hl.window_rule({ match = { tag = \"proscenio-game\" }, workspace = \"special:proscenio-games\" })",
            "hl.window_rule({ match = { tag = \"proscenio-game\" }, workspace = \"special:proscenio-games silent\" })",
        ];
        let monitors = [MAIN_MONITOR_EFFECT, ""];
        for ((old_line, is_silent), monitor) in old_lines.iter().zip([false, true]).zip(monitors) {
            let text = format!("{BUILT_IN}\n{old_line}\n");
            let settings = parse(&text);
            assert!(settings.has_own_workspace);
            assert_eq!(settings.is_silent, is_silent);
            let new_text = with_settings(&text, &settings);
            assert_eq!(
                new_text,
                format!(
                    "{BUILT_IN}\n{}\n",
                    old_line.replace(
                        " })",
                        &format!("{monitor}, suppress_event = \"fullscreenoutput\" }})")
                    )
                )
            );
            assert_eq!(with_settings(&new_text, &settings), new_text);
        }
    }

    #[test]
    fn a_workspace_rule_with_the_main_monitor_is_read_back() {
        let line = "hl.window_rule({ match = { tag = \"proscenio-game\" }, workspace = \"special:proscenio-games\", monitor = os.getenv(\"WAYLANDDRV_PRIMARY_MONITOR\"), suppress_event = \"fullscreenoutput\" })";
        let settings = parse(&format!("{BUILT_IN}\n{line}\n"));
        assert!(settings.has_own_workspace);
        assert!(!settings.is_silent);
        assert!(is_opening_on_main(&settings));
        let main_settings = Settings {
            display: DisplayChoice::Main,
            ..settings
        };
        let main_text = with_settings(&format!("{BUILT_IN}\n{line}\n"), &main_settings);
        assert!(
            main_text
                .lines()
                .filter(|line| line.starts_with("hl.window_rule"))
                .all(|line| !line.contains("monitor ="))
        );
    }

    #[test]
    fn a_file_without_game_rules_is_not_touched() {
        for text in ["", "-- mine", "-- mine\n\n\nhl.config({})", "\r\n"] {
            assert_eq!(with_settings(text, &Settings::default()), text, "{text:?}");
        }
        let root = std::env::temp_dir().join(format!("proscenio-gamerules-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("games.lua");
        assert!(
            !hyprconfig::replace_if_changed(&path, |text| with_settings(
                text,
                &Settings::default()
            ))
            .unwrap()
        );
        assert!(!path.exists());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn only_the_classes_of_the_built_in_pattern_are_built_in() {
        for (class, is_expected) in [
            ("steam_app_620", true),
            ("steam_app_", true),
            ("gamescope", true),
            ("gamescope2", false),
            ("xsteam_app_1", false),
            ("dota2", false),
        ] {
            assert_eq!(is_built_in_class(class), is_expected, "{class}");
        }
    }

    #[test]
    fn the_workspace_moves_only_to_a_connected_display_it_is_meant_for() {
        let connected_names = build_classes(&["DP-1", "DP-2"]);
        let build_own_workspace_settings = |display: DisplayChoice| Settings {
            has_own_workspace: true,
            display,
            ..build_enabled_settings()
        };
        let build_named_settings =
            |name: &str| build_own_workspace_settings(DisplayChoice::Named(name.to_owned()));
        let cases = [
            ("named", build_named_settings("DP-2"), Some("DP-2")),
            (
                "named but not connected",
                build_named_settings("HDMI-A-1"),
                None,
            ),
            (
                "main",
                build_own_workspace_settings(DisplayChoice::Main),
                Some("DP-1"),
            ),
            (
                "automatic",
                build_own_workspace_settings(DisplayChoice::Automatic),
                None,
            ),
            (
                "no own workspace",
                Settings {
                    has_own_workspace: false,
                    ..build_named_settings("DP-2")
                },
                None,
            ),
            (
                "switched off",
                Settings {
                    is_enabled: false,
                    ..build_named_settings("DP-2")
                },
                None,
            ),
        ];
        for (name, settings, expected) in cases {
            assert_eq!(
                find_display_to_move_to(&settings, "DP-1", &connected_names),
                expected,
                "{name}"
            );
        }
        assert_eq!(
            find_display_to_move_to(
                &build_own_workspace_settings(DisplayChoice::Main),
                "HDMI-A-1",
                &connected_names
            ),
            None
        );
    }

    #[test]
    fn the_games_file_is_one_of_the_settings_areas() {
        assert_eq!(Area::Games.name(), "games");
        assert!(hyprconfig::path(Area::Games).ends_with("hypr/settings/games.lua"));
    }
}
