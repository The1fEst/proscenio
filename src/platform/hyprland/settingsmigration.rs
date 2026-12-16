use crate::platform::hyprland::hyprconfig::{
    Area, Lines, NO_DIM_FULLSCREEN, OPAQUE_FULLSCREEN, SMART_GAPS, TITLE_BARS_ON_ALL_WINDOWS,
    TITLE_BUTTONS_ON_LEFT, config_dir, prefix_for, read_for_edit, write,
};

const LEGACY_HEADER: [&str; 2] = [
    "-- Written by the settings app.",
    "-- before the files in custom/,",
];

const REMOVED_SCROLLING_LINES: [&str; 2] = [
    "proscenio_bars = { scrolling_peek = ",
    "hl.config({ scrolling = { focus_fit_method = 0 } })",
];

const OLD_BAR_LINE_START: &str = "for _, plugin in ipairs(hl.get_loaded_plugins()) do if plugin.name == \"proscenio_bars\" then hl.config({ plugin = { proscenio_bars = { ";
const OLD_BAR_LINE_END: &str = " } } }) end end";
const BAR_LINE_START: &str = "for _, plugin in ipairs(hl.get_loaded_plugins()) do if plugin.name == \"proscenio_hyprland\" then hl.config({ plugin = { proscenio_hyprland = { bars = { ";
const BAR_LINE_END: &str = " } } } }) end end";

const BAR_OPTION_NAMES: [(&str, &str); 10] = [
    ("bar_height", "height"),
    ("bar_color", "color"),
    ("inactive_bar_color", "inactive_color"),
    ("title_color", "title_color"),
    ("inactive_title_color", "inactive_title_color"),
    ("title_font", "title_font"),
    ("title_size", "title_size"),
    ("title_weight", "title_weight"),
    ("button_side", "button_side"),
    ("close_color", "close_color"),
];

const REMOVED_BAR_OPTIONS: [&str; 6] = [
    "close_icon_color",
    "minimize_color",
    "minimize_icon_color",
    "maximize_color",
    "maximize_icon_color",
    "inactive_button_color",
];

const AREAS: [Area; 11] = [
    Area::Appearance,
    Area::Displays,
    Area::Multitasking,
    Area::Keyboard,
    Area::Accessibility,
    Area::Mouse,
    Area::Devices,
    Area::Apps,
    Area::Games,
    Area::Binds,
    Area::Other,
];

fn statements(text: &str) -> Vec<String> {
    let mut statements: Vec<String> = Vec::new();
    for line in text.lines() {
        let is_continuation = line.starts_with(char::is_whitespace)
            || line.starts_with('}')
            || line.starts_with(')')
            || line.starts_with("end");
        match statements.last_mut() {
            Some(last) if is_continuation => {
                last.push('\n');
                last.push_str(line);
            }
            _ if line.trim().is_empty() => {}
            _ => statements.push(line.to_owned()),
        }
    }
    statements
}

fn option_of(statement: &str) -> Option<String> {
    let mut rest = statement.strip_prefix("hl.config({")?;
    let mut keys = Vec::new();
    loop {
        rest = rest.trim_start();
        let end =
            rest.find(|character: char| !(character.is_alphanumeric() || character == '_'))?;
        keys.push(&rest[..end]);
        rest = rest[end..].trim_start().strip_prefix('=')?.trim_start();
        match rest.strip_prefix('{') {
            Some(inner) => rest = inner,
            None => return Some(keys.join(":")),
        }
    }
}

fn area_of(statement: &str, option_area: &impl Fn(&str) -> Option<Area>) -> Option<Area> {
    let first = statement.lines().next().unwrap_or("").trim();
    if LEGACY_HEADER.iter().any(|header| first.starts_with(header)) {
        return None;
    }
    let is_in = |line_set: &Lines| line_set.lines.contains(&first);
    Some(if let Some(option) = option_of(first) {
        option_area(&option).unwrap_or(Area::Other)
    } else if first.starts_with("hl.monitor(")
        || first.starts_with("hl.env(\"WAYLANDDRV_PRIMARY_MONITOR\"")
    {
        Area::Displays
    } else if first.starts_with("hl.env(") || first.starts_with("hl.on(\"hyprland.start\"") {
        Area::Appearance
    } else if is_in(&SMART_GAPS) {
        Area::Multitasking
    } else if is_in(&NO_DIM_FULLSCREEN)
        || is_in(&OPAQUE_FULLSCREEN)
        || is_in(&TITLE_BUTTONS_ON_LEFT)
        || is_in(&TITLE_BARS_ON_ALL_WINDOWS)
    {
        Area::Appearance
    } else if first.starts_with("hl.window_rule(") {
        Area::Apps
    } else if first.starts_with("hl.device(") {
        Area::Devices
    } else if first.starts_with("hl.gesture(") {
        Area::Mouse
    } else if first.starts_with("shortcut(") {
        Area::Binds
    } else {
        Area::Other
    })
}

fn split(text: &str, option_area: &impl Fn(&str) -> Option<Area>) -> Vec<(Area, String)> {
    let mut parts: Vec<(Area, String)> = Vec::new();
    for statement in statements(text) {
        let Some(area) = area_of(&statement, option_area) else {
            continue;
        };
        match parts.iter_mut().find(|(known, _)| *known == area) {
            Some((_, part)) => {
                part.push_str(&statement);
                part.push('\n');
            }
            None => parts.push((area, format!("{statement}\n"))),
        }
    }
    parts
}

pub fn split_legacy(option_area: impl Fn(&str) -> Option<Area>) -> std::io::Result<()> {
    let legacy_path = config_dir().join("settings.lua");
    let Ok(text) = std::fs::read_to_string(&legacy_path) else {
        return Ok(());
    };
    let mut area_texts = Vec::new();
    for (area, part) in split(&text, &option_area) {
        let mut area_text = read_for_edit(area)?;
        if !area_text.is_empty() && !area_text.ends_with('\n') {
            area_text.push('\n');
        }
        area_text.push_str(&part);
        area_texts.push((area, area_text));
    }
    for (area, area_text) in area_texts {
        write(area, &area_text)?;
    }
    std::fs::rename(&legacy_path, config_dir().join("settings.lua.bak"))
}

fn rename_bar_option(option: &str) -> Option<String> {
    let (name, value) = option.split_once(" = ")?;
    let new_option = match (name, value) {
        ("windows", "\"floating\"") => "behavior = \"float\"".to_owned(),
        ("windows", "\"all\"") => "behavior = \"all\"".to_owned(),
        ("windows", "\"none\"") => "enabled = false".to_owned(),
        _ => {
            let (_, new_name) = BAR_OPTION_NAMES
                .iter()
                .find(|(old_name, _)| *old_name == name)?;
            format!("{new_name} = {value}")
        }
    };
    Some(new_option)
}

fn is_kept_bar_option(option: &str) -> bool {
    let name = option.split_once(" = ").map_or(option, |(name, _)| name);
    !REMOVED_BAR_OPTIONS.contains(&name)
}

fn format_bar_line(options: &[String]) -> String {
    if options.is_empty() {
        return String::new();
    }
    format!("{BAR_LINE_START}{}{BAR_LINE_END}", options.join(", "))
}

fn rename_bar_line(statement: &str) -> Option<String> {
    let options = statement
        .strip_prefix(OLD_BAR_LINE_START)?
        .strip_suffix(OLD_BAR_LINE_END)?;
    let new_options = options
        .split(", ")
        .filter(|option| is_kept_bar_option(option))
        .map(rename_bar_option)
        .collect::<Option<Vec<String>>>()?;
    Some(format_bar_line(&new_options))
}

fn drop_removed_bar_options(statement: &str) -> Option<String> {
    let options = statement
        .strip_prefix(BAR_LINE_START)?
        .strip_suffix(BAR_LINE_END)?;
    if options.split(", ").all(is_kept_bar_option) {
        return None;
    }
    let kept_options: Vec<String> = options
        .split(", ")
        .filter(|option| is_kept_bar_option(option))
        .map(str::to_owned)
        .collect();
    Some(format_bar_line(&kept_options))
}

fn move_lines(
    mut files: Vec<(Area, String)>,
    option_area: &impl Fn(&str) -> Option<Area>,
) -> Vec<(Area, String)> {
    let mut misplaced_lines: Vec<(Area, String, String)> = Vec::new();
    for (area, text) in files.iter_mut() {
        let mut remainder = String::new();
        for line in text.split_inclusive('\n') {
            let statement = line.trim_end_matches('\n');
            if REMOVED_SCROLLING_LINES
                .iter()
                .any(|pattern| statement.contains(pattern))
            {
                continue;
            }
            let code = statement.trim_end();
            if let Some(bar_line) = rename_bar_line(code).or_else(|| drop_removed_bar_options(code))
            {
                if !bar_line.is_empty() {
                    remainder.push_str(&bar_line);
                    remainder.push_str(&line[code.len()..]);
                }
                continue;
            }
            match option_of(statement).and_then(|option| Some((option_area(&option)?, option))) {
                Some((owner, option)) if owner != *area => {
                    misplaced_lines.push((owner, option, statement.to_owned()));
                }
                _ => remainder.push_str(line),
            }
        }
        *text = remainder;
    }
    for (owner, option, statement) in misplaced_lines {
        let index = match files.iter().position(|(area, _)| *area == owner) {
            Some(index) => index,
            None => {
                files.push((owner, String::new()));
                files.len() - 1
            }
        };
        let text = &mut files[index].1;
        let prefix = prefix_for(&option);
        if text.lines().any(|line| line.starts_with(&prefix)) {
            continue;
        }
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&statement);
        text.push('\n');
    }
    files
}

pub fn move_misplaced(option_area: impl Fn(&str) -> Option<Area>) -> std::io::Result<()> {
    let files: Vec<(Area, String)> = AREAS
        .iter()
        .map(|area| Ok((*area, read_for_edit(*area)?)))
        .collect::<std::io::Result<_>>()?;
    for (area, text) in move_lines(files.clone(), &option_area) {
        if !files.contains(&(area, text.clone())) {
            write(area, &text)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::hyprland::gamerules::{DisplayChoice, Settings, with_settings};
    use crate::platform::hyprland::hyprconfig::TITLE_BARS_OFF;

    #[test]
    fn the_single_settings_file_splits_into_its_areas() {
        let legacy_text = concat!(
            "-- Written by the settings app. Hyprland sources it after its own configuration and\n",
            "-- before the files in custom/, so anything set here can still be overridden there.\n",
            "hl.env(\"XCURSOR_SIZE\", \"36\")\n",
            "\n",
            "hl.on(\"hyprland.start\", function()\n",
            "\thl.exec_cmd(\"hyprctl setcursor Bibata 36\")\n",
            "end)\n",
            "\n",
            "hl.monitor({\n",
            "\toutput = \"DP-1\",\n",
            "\treserved_area = { top = 0, right = 0 },\n",
            "})\n",
            "hl.env(\"WAYLANDDRV_PRIMARY_MONITOR\", \"DP-1\")\n",
            "hl.config({ general = { gaps_in = 2 } })\n",
            "hl.config({ decoration = { shadow = { range = 10 } } })\n",
            "hl.config({ misc = { mystery = 1 } })\n",
            "hl.window_rule({ name = \"no-dim-fullscreen\", match = { fullscreen = true }, no_dim = true })\n",
            "hl.window_rule({ match = { class = \"^(code)$\" }, workspace = \"special:magic\" })\n",
            "hl.device({ name = \"mouse\", sensitivity = 0.5 })\n",
            "hl.gesture({\n",
            "\tfingers = 3,\n",
            "\tdirection = \"swipe\",\n",
            "})\n",
            "shortcut(\"Window: Close\", \"SUPER + X\", false)\n",
        );
        let option_area = |option: &str| match option {
            "general:gaps_in" => Some(Area::Multitasking),
            "decoration:shadow:range" => Some(Area::Appearance),
            _ => None,
        };
        let parts = split(legacy_text, &option_area);
        let part = |area| {
            parts
                .iter()
                .find(|(known, _)| *known == area)
                .map(|(_, text)| text.as_str())
                .unwrap_or("")
        };
        assert_eq!(
            part(Area::Appearance),
            "hl.env(\"XCURSOR_SIZE\", \"36\")\nhl.on(\"hyprland.start\", function()\n\thl.exec_cmd(\"hyprctl setcursor Bibata 36\")\nend)\nhl.config({ decoration = { shadow = { range = 10 } } })\nhl.window_rule({ name = \"no-dim-fullscreen\", match = { fullscreen = true }, no_dim = true })\n"
        );
        assert_eq!(
            part(Area::Displays),
            "hl.monitor({\n\toutput = \"DP-1\",\n\treserved_area = { top = 0, right = 0 },\n})\nhl.env(\"WAYLANDDRV_PRIMARY_MONITOR\", \"DP-1\")\n"
        );
        assert_eq!(
            part(Area::Multitasking),
            "hl.config({ general = { gaps_in = 2 } })\n"
        );
        assert_eq!(part(Area::Other), "hl.config({ misc = { mystery = 1 } })\n");
        assert_eq!(
            part(Area::Apps),
            "hl.window_rule({ match = { class = \"^(code)$\" }, workspace = \"special:magic\" })\n"
        );
        assert_eq!(
            part(Area::Devices),
            "hl.device({ name = \"mouse\", sensitivity = 0.5 })\n"
        );
        assert_eq!(
            part(Area::Mouse),
            "hl.gesture({\n\tfingers = 3,\n\tdirection = \"swipe\",\n})\n"
        );
        assert_eq!(
            part(Area::Binds),
            "shortcut(\"Window: Close\", \"SUPER + X\", false)\n"
        );
        assert_eq!(parts.len(), 8);
    }

    #[test]
    fn an_option_moved_to_another_page_moves_to_its_file() {
        let files = vec![
            (
                Area::Multitasking,
                "hl.config({ general = { gaps_in = 2 } })\nhl.config({ general = { border_size = 3 } })\nhl.config({ misc = { mystery = 1 } })\n".to_owned(),
            ),
            (
                Area::Appearance,
                "hl.config({ decoration = { rounding = 10 } })".to_owned(),
            ),
            (
                Area::Accessibility,
                "hl.config({ misc = { animate_manual_resizes = true } })\n".to_owned(),
            ),
            (
                Area::Displays,
                "hl.config({ misc = { animate_manual_resizes = false } })\n".to_owned(),
            ),
        ];
        let option_area = |option: &str| match option {
            "general:gaps_in" => Some(Area::Multitasking),
            "general:border_size" | "decoration:rounding" => Some(Area::Appearance),
            "misc:animate_manual_resizes" => Some(Area::Displays),
            "decoration:shadow:range" => Some(Area::Mouse),
            _ => None,
        };
        assert_eq!(
            move_lines(files, &option_area),
            vec![
                (
                    Area::Multitasking,
                    "hl.config({ general = { gaps_in = 2 } })\nhl.config({ misc = { mystery = 1 } })\n".to_owned(),
                ),
                (
                    Area::Appearance,
                    "hl.config({ decoration = { rounding = 10 } })\nhl.config({ general = { border_size = 3 } })\n".to_owned(),
                ),
                (Area::Accessibility, String::new()),
                (
                    Area::Displays,
                    "hl.config({ misc = { animate_manual_resizes = false } })\n".to_owned(),
                ),
            ]
        );
        let unchanged_files = vec![(
            Area::Mouse,
            "hl.config({ decoration = { shadow = { range = 10 } } })\n".to_owned(),
        )];
        assert_eq!(
            move_lines(unchanged_files.clone(), &option_area),
            unchanged_files
        );
    }

    #[test]
    fn the_games_rules_stay_in_their_file() {
        let settings = Settings {
            is_enabled: true,
            has_own_workspace: true,
            display: DisplayChoice::Named("DP-2".to_owned()),
            is_game_content: true,
            ..Settings::default()
        };
        let files = vec![(Area::Games, with_settings("", &settings))];
        assert_eq!(files[0].1.lines().count(), 4);
        assert_eq!(move_lines(files.clone(), &|_| Some(Area::Apps)), files);
    }

    #[test]
    fn the_title_bar_lines_stay_whole_in_the_appearance_file() {
        let cases = [
            (
                &TITLE_BUTTONS_ON_LEFT,
                "plugin:proscenio_hyprland:bars:button_side",
            ),
            (
                &TITLE_BARS_ON_ALL_WINDOWS,
                "plugin:proscenio_hyprland:bars:behavior",
            ),
        ];
        for (line_set, plugin_option) in cases {
            let line = line_set.lines[0];
            let option_area = |option: &str| (option == plugin_option).then_some(Area::Other);
            let text = format!("{line}\nhl.config({{ general = {{ gaps_in = 2 }} }})\n");
            assert_eq!(
                move_lines(vec![(Area::Appearance, text.clone())], &option_area),
                vec![(Area::Appearance, text.clone())],
                "{plugin_option}"
            );
            assert_eq!(
                split(&text, &|_| None)
                    .into_iter()
                    .find(|(area, _)| *area == Area::Appearance)
                    .map(|(_, part)| part),
                Some(format!("{line}\n")),
                "{plugin_option}"
            );
        }
    }

    #[test]
    fn the_workspace_keys_block_stays_where_it_is_when_misplaced_options_move() {
        let keys_text =
            crate::platform::hyprland::workspacekeys::with_keys("", 5, &[("DP-1".to_owned(), 1)]);
        let binds_text = format!(
            "{keys_text}hl.config({{ general = {{ gaps_in = 2 }} }})\nshortcut(\"Window: Close\", \"SUPER + Q\", false)\n"
        );
        let option_area =
            |option: &str| (option == "general:gaps_in").then_some(Area::Multitasking);
        assert_eq!(
            move_lines(vec![(Area::Binds, binds_text)], &option_area),
            vec![
                (
                    Area::Binds,
                    format!("{keys_text}shortcut(\"Window: Close\", \"SUPER + Q\", false)\n")
                ),
                (
                    Area::Multitasking,
                    "hl.config({ general = { gaps_in = 2 } })\n".to_owned()
                ),
            ]
        );
    }

    #[test]
    fn the_lines_of_the_removed_scrolling_toggle_are_dropped() {
        let peek_line = "for _, plugin in ipairs(hl.get_loaded_plugins()) do if plugin.name == \"proscenio_bars\" then hl.config({ plugin = { proscenio_bars = { scrolling_peek = 40 } } }) end end";
        let files = vec![
            (
                Area::Appearance,
                format!("hl.config({{ decoration = {{ rounding = 10 }} }})\n{peek_line}\n"),
            ),
            (
                Area::Multitasking,
                "hl.config({ scrolling = { focus_fit_method = 0 } })\nhl.config({ scrolling = { focus_fit_method = 1 } })\n".to_owned(),
            ),
        ];
        assert_eq!(
            move_lines(files, &|_| None),
            vec![
                (
                    Area::Appearance,
                    "hl.config({ decoration = { rounding = 10 } })\n".to_owned()
                ),
                (
                    Area::Multitasking,
                    "hl.config({ scrolling = { focus_fit_method = 1 } })\n".to_owned()
                ),
            ]
        );
    }

    #[test]
    fn the_title_bar_lines_of_the_old_plugin_name_take_the_new_names() {
        let build_old_line = |options: &str| {
            format!(
                "for _, plugin in ipairs(hl.get_loaded_plugins()) do if plugin.name == \"proscenio_bars\" then hl.config({{ plugin = {{ proscenio_bars = {{ {options} }} }} }}) end end"
            )
        };
        let build_new_line = |options: &str| {
            format!(
                "for _, plugin in ipairs(hl.get_loaded_plugins()) do if plugin.name == \"proscenio_hyprland\" then hl.config({{ plugin = {{ proscenio_hyprland = {{ bars = {{ {options} }} }} }} }}) end end"
            )
        };
        let toggle_layout_line = build_old_line("toggle_layout = \"monocle\"");
        let cases = [
            (
                "buttons on the left",
                build_old_line("button_side = \"left\""),
                TITLE_BUTTONS_ON_LEFT.lines[0].to_owned(),
            ),
            (
                "bars on all windows",
                build_old_line("windows = \"all\""),
                TITLE_BARS_ON_ALL_WINDOWS.lines[0].to_owned(),
            ),
            (
                "bars on floating windows",
                build_old_line("windows = \"floating\""),
                build_new_line("behavior = \"float\""),
            ),
            (
                "bars on no windows",
                build_old_line("windows = \"none\""),
                TITLE_BARS_OFF.lines[0].to_owned(),
            ),
            (
                "the bar color alone",
                build_old_line("bar_color = \"rgb(111111)\", inactive_bar_color = \"rgb(111111)\""),
                build_new_line("color = \"rgb(111111)\", inactive_color = \"rgb(111111)\""),
            ),
            (
                "every color",
                build_old_line(
                    "bar_color = \"rgb(211f26)\", inactive_bar_color = \"rgb(211f26)\", title_color = \"rgb(e6e0e9)\", inactive_title_color = \"rgb(cac4d0)\", inactive_button_color = \"rgb(36343b)\", close_color = \"rgb(f2b8b5)\", close_icon_color = \"rgb(601410)\", minimize_color = \"rgb(efb8c8)\", minimize_icon_color = \"rgb(492532)\", maximize_color = \"rgb(d0bcff)\", maximize_icon_color = \"rgb(381e72)\"",
                ),
                build_new_line(
                    "color = \"rgb(211f26)\", inactive_color = \"rgb(211f26)\", title_color = \"rgb(e6e0e9)\", inactive_title_color = \"rgb(cac4d0)\", close_color = \"rgb(f2b8b5)\"",
                ),
            ),
            (
                "height, font and title",
                build_old_line(
                    "bar_height = 36, title_font = \"Inter\", title_size = 13, title_weight = \"bold\"",
                ),
                build_new_line(
                    "height = 36, title_font = \"Inter\", title_size = 13, title_weight = \"bold\"",
                ),
            ),
            (
                "an option the plugin no longer has",
                toggle_layout_line.clone(),
                toggle_layout_line,
            ),
        ];
        for (name, old_text, new_text) in cases {
            let other_line = "hl.config({ decoration = { rounding = 10 } })";
            assert_eq!(
                move_lines(
                    vec![(Area::Appearance, format!("{other_line}\n{old_text}\n"))],
                    &|_| None
                ),
                vec![(Area::Appearance, format!("{other_line}\n{new_text}\n"))],
                "{name}"
            );
            assert_eq!(
                move_lines(vec![(Area::Appearance, format!("{old_text}\r\n"))], &|_| {
                    None
                }),
                vec![(Area::Appearance, format!("{new_text}\r\n"))],
                "{name}, with a carriage return"
            );
            assert_eq!(
                move_lines(vec![(Area::Appearance, old_text)], &|_| None),
                vec![(Area::Appearance, new_text)],
                "{name}, without a final newline"
            );
        }
    }

    #[test]
    fn the_title_bar_options_the_plugin_dropped_are_removed() {
        let build_line = |plugin: &str, options: &str| {
            let scope = if plugin == "proscenio_bars" {
                format!("{plugin} = {{ {options} }}")
            } else {
                format!("{plugin} = {{ bars = {{ {options} }} }}")
            };
            format!(
                "for _, plugin in ipairs(hl.get_loaded_plugins()) do if plugin.name == \"{plugin}\" then hl.config({{ plugin = {{ {scope} }} }}) end end"
            )
        };
        let removed_options = "inactive_button_color = \"rgb(36343b)\", close_icon_color = \"rgb(601410)\", minimize_color = \"rgb(efb8c8)\", minimize_icon_color = \"rgb(492532)\", maximize_color = \"rgb(d0bcff)\", maximize_icon_color = \"rgb(381e72)\"";
        let kept_line = build_line(
            "proscenio_hyprland",
            "color = \"rgb(211f26)\", title_color = \"rgb(e6e0e9)\", close_color = \"rgb(f2b8b5)\"",
        );
        let cases = [
            (
                "every color",
                build_line(
                    "proscenio_hyprland",
                    &format!(
                        "color = \"rgb(211f26)\", title_color = \"rgb(e6e0e9)\", {removed_options}, close_color = \"rgb(f2b8b5)\""
                    ),
                ),
                format!("{kept_line}\n"),
            ),
            (
                "only dropped colors",
                build_line("proscenio_hyprland", removed_options),
                String::new(),
            ),
            (
                "only dropped colors under the old plugin name",
                build_line("proscenio_bars", removed_options),
                String::new(),
            ),
            (
                "no dropped colors",
                kept_line.clone(),
                format!("{kept_line}\n"),
            ),
        ];
        for (name, old_line, new_text) in cases {
            let other_line = "hl.config({ decoration = { rounding = 10 } })";
            assert_eq!(
                move_lines(
                    vec![(Area::Appearance, format!("{other_line}\n{old_line}\n"))],
                    &|_| None
                ),
                vec![(Area::Appearance, format!("{other_line}\n{new_text}"))],
                "{name}"
            );
        }
    }
}
