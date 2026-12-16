use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::ops::RangeInclusive;

use crate::platform::hyprland::hyprconfig::lua_string;

pub const FILE: &str = "appearance.json";
pub const SIZE_LIMIT_BYTES: u64 = 256 * 1024;
pub const CLOCK_ENABLE: &str = "/background/widgets/clock/enable";
pub const QUOTE_TEXT: &str = "/background/widgets/clock/quote/text";
pub const QUOTE_ENABLE: &str = "/background/widgets/clock/quote/enable";
const WALLPAPER_LIMIT: usize = 16;
const MONITOR_LIMIT: usize = 16;
const MONITOR_NAME_LIMIT: usize = 64;
const XKB_TEXT_LIMIT: usize = 256;
const FONT_NAME_LIMIT: usize = 64;
const LANGUAGE_CODE_LIMIT: usize = 16;
const IMAGE_NAME_STEM_LENGTH: usize = 64;

enum SettingKind {
    Flag,
    Number(RangeInclusive<f64>),
    Text(usize),
    Font,
    Language,
}

impl SettingKind {
    fn accepts(&self, value: &Value) -> bool {
        match self {
            SettingKind::Flag => value.is_boolean(),
            SettingKind::Number(range) => {
                value.as_f64().is_some_and(|number| range.contains(&number))
            }
            SettingKind::Text(limit) => value.as_str().is_some_and(|text| {
                text.chars().count() <= *limit
                    && !text
                        .chars()
                        .any(|character| character.is_control() && character != '\n')
            }),
            SettingKind::Font => value.as_str().is_some_and(|name| {
                name.chars().count() <= FONT_NAME_LIMIT
                    && !name
                        .chars()
                        .any(|character| character.is_control() || "\"\\".contains(character))
            }),
            SettingKind::Language => value
                .as_str()
                .is_some_and(|code| is_plain(code, LANGUAGE_CODE_LIMIT, "_")),
        }
    }
}

const SETTINGS: [(&str, SettingKind); 47] = [
    ("/appearance/extraBackgroundTint", SettingKind::Flag),
    ("/appearance/fonts/expressive", SettingKind::Font),
    ("/appearance/fonts/iconNerd", SettingKind::Font),
    ("/appearance/fonts/main", SettingKind::Font),
    ("/appearance/fonts/monospace", SettingKind::Font),
    ("/appearance/fonts/reading", SettingKind::Font),
    ("/appearance/fonts/title", SettingKind::Font),
    ("/appearance/transparency/automatic", SettingKind::Flag),
    (
        "/appearance/transparency/backgroundTransparency",
        SettingKind::Number(0.0..=1.0),
    ),
    (
        "/appearance/transparency/contentTransparency",
        SettingKind::Number(0.0..=1.0),
    ),
    ("/appearance/transparency/enable", SettingKind::Flag),
    (
        "/background/widgets/clock/cookie/constantlyRotate",
        SettingKind::Flag,
    ),
    (
        "/background/widgets/clock/cookie/dateStyle",
        SettingKind::Text(16),
    ),
    (
        "/background/widgets/clock/cookie/dialNumberStyle",
        SettingKind::Text(16),
    ),
    (
        "/background/widgets/clock/cookie/hourHandStyle",
        SettingKind::Text(16),
    ),
    (
        "/background/widgets/clock/cookie/hourMarks",
        SettingKind::Flag,
    ),
    (
        "/background/widgets/clock/cookie/minuteHandStyle",
        SettingKind::Text(16),
    ),
    (
        "/background/widgets/clock/cookie/secondHandStyle",
        SettingKind::Text(16),
    ),
    (
        "/background/widgets/clock/cookie/sides",
        SettingKind::Number(0.0..=64.0),
    ),
    (
        "/background/widgets/clock/cookie/timeIndicators",
        SettingKind::Flag,
    ),
    (
        "/background/widgets/clock/cookie/useSineCookie",
        SettingKind::Flag,
    ),
    (
        "/background/widgets/clock/digital/adaptiveAlignment",
        SettingKind::Flag,
    ),
    (
        "/background/widgets/clock/digital/animateChange",
        SettingKind::Flag,
    ),
    (
        "/background/widgets/clock/digital/font/family",
        SettingKind::Font,
    ),
    (
        "/background/widgets/clock/digital/font/roundness",
        SettingKind::Number(0.0..=100.0),
    ),
    (
        "/background/widgets/clock/digital/font/size",
        SettingKind::Number(10.0..=1000.0),
    ),
    (
        "/background/widgets/clock/digital/font/weight",
        SettingKind::Number(1.0..=1000.0),
    ),
    (
        "/background/widgets/clock/digital/font/width",
        SettingKind::Number(25.0..=200.0),
    ),
    (
        "/background/widgets/clock/digital/showDate",
        SettingKind::Flag,
    ),
    (
        "/background/widgets/clock/digital/vertical",
        SettingKind::Flag,
    ),
    (CLOCK_ENABLE, SettingKind::Flag),
    (
        "/background/widgets/clock/placementStrategy",
        SettingKind::Text(32),
    ),
    (QUOTE_ENABLE, SettingKind::Flag),
    (QUOTE_TEXT, SettingKind::Text(400)),
    (
        "/background/widgets/clock/styleLocked",
        SettingKind::Text(16),
    ),
    (
        "/background/widgets/clock/x",
        SettingKind::Number(-16384.0..=16384.0),
    ),
    (
        "/background/widgets/clock/y",
        SettingKind::Number(-16384.0..=16384.0),
    ),
    ("/battery/low", SettingKind::Number(0.0..=100.0)),
    ("/language/ui", SettingKind::Language),
    ("/lock/blur/enable", SettingKind::Flag),
    ("/lock/blur/extraZoom", SettingKind::Number(0.01..=2.0)),
    ("/lock/centerClock", SettingKind::Flag),
    ("/lock/materialShapeChars", SettingKind::Flag),
    ("/lock/security/requirePasswordToPower", SettingKind::Flag),
    ("/time/dateFormat", SettingKind::Text(64)),
    ("/time/format", SettingKind::Text(64)),
    ("/time/secondPrecision", SettingKind::Flag),
];

pub fn set_setting(root: &mut Value, pointer: &str, value: Value) {
    let mut node = root;
    for key in pointer.split('/').skip(1) {
        if !node.is_object() {
            *node = Value::Object(Map::new());
        }
        node = &mut node[key];
    }
    *node = value;
}

pub fn select_settings(root: &Value) -> Value {
    let mut settings = Value::Object(Map::new());
    for (pointer, kind) in &SETTINGS {
        if let Some(value) = root.pointer(pointer).filter(|value| kind.accepts(value)) {
            set_setting(&mut settings, pointer, value.clone());
        }
    }
    settings
}

#[derive(Clone, Debug, PartialEq)]
pub struct MonitorLayout {
    pub name: String,
    pub width: i64,
    pub height: i64,
    pub refresh_rate: f64,
    pub x: i64,
    pub y: i64,
    pub scale: f64,
    pub transform: i64,
}

impl MonitorLayout {
    fn parse(value: &Value) -> Option<Self> {
        let integer = |key: &str, range: RangeInclusive<i64>| {
            value
                .get(key)?
                .as_i64()
                .filter(|number| range.contains(number))
        };
        let number = |key: &str, range: RangeInclusive<f64>| {
            value
                .get(key)?
                .as_f64()
                .filter(|number| range.contains(number))
        };
        Some(MonitorLayout {
            name: parse_monitor_name(value.get("name")?)?,
            width: integer("width", 320..=16384)?,
            height: integer("height", 200..=16384)?,
            refresh_rate: number("refreshRate", 10.0..=1000.0)?,
            x: integer("x", -65536..=65536)?,
            y: integer("y", -65536..=65536)?,
            scale: number("scale", 0.25..=8.0)?,
            transform: integer("transform", 0..=7)?,
        })
    }

    fn to_json(&self) -> Value {
        json!({
            "name": self.name,
            "width": self.width,
            "height": self.height,
            "refreshRate": self.refresh_rate,
            "x": self.x,
            "y": self.y,
            "scale": self.scale,
            "transform": self.transform,
        })
    }

    fn to_lua(&self) -> String {
        format!(
            "hl.monitor({{ output = {}, mode = \"{}x{}@{}\", position = \"{}x{}\", scale = {}, transform = {} }})\n",
            lua_string(&self.name),
            self.width,
            self.height,
            self.refresh_rate,
            self.x,
            self.y,
            self.scale,
            self.transform
        )
    }
}

pub const KEYBOARD_OPTIONS: [(&str, &str); 5] = [
    ("kb_layout", "XKBLAYOUT"),
    ("kb_variant", "XKBVARIANT"),
    ("kb_options", "XKBOPTIONS"),
    ("kb_model", "XKBMODEL"),
    ("kb_rules", "XKBRULES"),
];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Keyboard {
    options: BTreeMap<&'static str, String>,
}

impl Keyboard {
    pub fn from_options(find_text: impl Fn(&str) -> Option<String>) -> Self {
        Keyboard {
            options: KEYBOARD_OPTIONS
                .iter()
                .filter_map(|(option, _)| Some((*option, find_text(option)?)))
                .filter(|(_, text)| is_plain(text, XKB_TEXT_LIMIT, " _,:+()-."))
                .collect(),
        }
    }

    pub fn parse_console(text: &str) -> Self {
        Keyboard::from_options(|option| {
            let (_, variable) = KEYBOARD_OPTIONS.iter().find(|(name, _)| *name == option)?;
            text.lines().find_map(|line| {
                let value = line.trim().strip_prefix(variable)?.strip_prefix('=')?;
                Some(value.trim_matches(['"', '\'']).to_owned())
            })
        })
    }

    pub fn has_layout(&self) -> bool {
        self.options.contains_key("kb_layout")
    }

    pub fn to_lua(&self) -> String {
        self.options
            .iter()
            .map(|(option, text)| {
                format!(
                    "hl.config({{ input = {{ {option} = {} }} }})\n",
                    lua_string(text)
                )
            })
            .collect()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Wallpaper {
    pub monitor: String,
    pub file: String,
    pub width: f64,
    pub height: f64,
    pub zoom: f64,
    pub is_blurred: bool,
}

impl Wallpaper {
    fn parse(value: &Value) -> Option<Self> {
        let number = |key: &str, range: RangeInclusive<f64>| {
            value
                .get(key)?
                .as_f64()
                .filter(|number| range.contains(number))
        };
        Some(Wallpaper {
            monitor: parse_monitor_name(value.get("monitor")?)?,
            file: value
                .get("file")?
                .as_str()
                .filter(|file| is_image_name(file))?
                .to_owned(),
            width: number("width", 1.0..=65536.0)?,
            height: number("height", 1.0..=65536.0)?,
            zoom: number("zoom", 0.05..=4.0)?,
            is_blurred: value.get("isBlurred")?.as_bool()?,
        })
    }

    fn to_json(&self) -> Value {
        json!({
            "monitor": self.monitor,
            "file": self.file,
            "width": self.width,
            "height": self.height,
            "zoom": self.zoom,
            "isBlurred": self.is_blurred,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Appearance {
    pub settings: Value,
    pub palette: BTreeMap<String, String>,
    pub monitors: Vec<MonitorLayout>,
    pub keyboard: Keyboard,
    pub wallpapers: Option<Vec<Wallpaper>>,
}

impl Default for Appearance {
    fn default() -> Self {
        Appearance {
            settings: Value::Object(Map::new()),
            palette: BTreeMap::new(),
            monitors: Vec::new(),
            keyboard: Keyboard::default(),
            wallpapers: None,
        }
    }
}

impl Appearance {
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let value: Value = serde_json::from_slice(bytes).ok()?;
        Some(Appearance {
            settings: select_settings(value.get("settings").unwrap_or(&Value::Null)),
            palette: value
                .get("palette")
                .and_then(Value::as_object)
                .into_iter()
                .flatten()
                .filter_map(|(role, color)| {
                    let color = color.as_str().filter(|color| is_color(color))?;
                    Some((role.clone(), color.to_owned()))
                })
                .collect(),
            monitors: value
                .get("monitors")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .take(MONITOR_LIMIT)
                .filter_map(MonitorLayout::parse)
                .collect(),
            keyboard: Keyboard::from_options(|option| {
                Some(value.get("keyboard")?.get(option)?.as_str()?.to_owned())
            }),
            wallpapers: value
                .get("wallpapers")
                .and_then(Value::as_array)
                .and_then(|items| parse_wallpapers(items)),
        })
    }

    pub fn to_json(&self) -> String {
        json!({
            "settings": self.settings,
            "palette": self.palette,
            "monitors": self.monitors.iter().map(MonitorLayout::to_json).collect::<Vec<_>>(),
            "keyboard": self.keyboard.options,
            "wallpapers": self.wallpapers.as_ref().map(|wallpapers| {
                wallpapers.iter().map(Wallpaper::to_json).collect::<Vec<_>>()
            }),
        })
        .to_string()
    }

    pub fn to_hyprland_lua(&self) -> String {
        let monitor_rules: String = self.monitors.iter().map(MonitorLayout::to_lua).collect();
        monitor_rules + &self.keyboard.to_lua()
    }
}

fn parse_wallpapers(items: &[Value]) -> Option<Vec<Wallpaper>> {
    let wallpapers: Vec<Wallpaper> = items
        .iter()
        .take(WALLPAPER_LIMIT)
        .filter_map(Wallpaper::parse)
        .collect();
    (items.is_empty() || !wallpapers.is_empty()).then_some(wallpapers)
}

pub fn find_wallpaper<'a>(wallpapers: &'a [Wallpaper], monitor: &str) -> Option<&'a Wallpaper> {
    wallpapers
        .iter()
        .find(|wallpaper| wallpaper.monitor == monitor)
        .or(wallpapers.first())
}

fn is_plain(text: &str, limit: usize, punctuation: &str) -> bool {
    !text.is_empty()
        && text.chars().count() <= limit
        && text
            .chars()
            .all(|character| character.is_alphanumeric() || punctuation.contains(character))
}

fn is_color(text: &str) -> bool {
    text.strip_prefix('#').is_some_and(|digits| {
        digits.len() == 6 && digits.bytes().all(|digit| digit.is_ascii_hexdigit())
    })
}

fn is_image_name(name: &str) -> bool {
    name.strip_suffix(".ppm").is_some_and(|stem| {
        stem.len() == IMAGE_NAME_STEM_LENGTH && stem.bytes().all(|byte| byte.is_ascii_hexdigit())
    })
}

fn parse_monitor_name(value: &Value) -> Option<String> {
    value
        .as_str()
        .filter(|name| is_plain(name, MONITOR_NAME_LIMIT, "-_."))
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn create_image_name(digit: &str) -> String {
        format!("{}.ppm", digit.repeat(IMAGE_NAME_STEM_LENGTH))
    }

    fn create_appearance() -> Appearance {
        Appearance {
            settings: json!({
                "language": { "ui": "de_DE" },
                "lock": { "blur": { "enable": true, "extraZoom": 1.1 } },
                "time": { "format": "hh:mm" },
            }),
            palette: BTreeMap::from([("primary".to_owned(), "#cbc4cb".to_owned())]),
            monitors: vec![MonitorLayout {
                name: "DP-1".to_owned(),
                width: 2560,
                height: 1440,
                refresh_rate: 143.998,
                x: -2560,
                y: 0,
                scale: 1.25,
                transform: 1,
            }],
            keyboard: Keyboard {
                options: BTreeMap::from([
                    ("kb_layout", "us, ru".to_owned()),
                    ("kb_options", "grp:alt_shift_toggle".to_owned()),
                ]),
            },
            wallpapers: Some(vec![Wallpaper {
                monitor: "DP-1".to_owned(),
                file: create_image_name("a"),
                width: 2739.0,
                height: 1541.0,
                zoom: 1.07,
                is_blurred: true,
            }]),
        }
    }

    #[test]
    fn an_exported_appearance_parses_back_unchanged() {
        let appearance = create_appearance();
        assert_eq!(
            Appearance::parse(appearance.to_json().as_bytes()),
            Some(appearance)
        );
    }

    #[test]
    fn only_settings_the_screen_needs_are_selected() {
        let root = json!({
            "bar": { "pinned": ["secret-app"] },
            "lock": { "centerClock": false, "wallpaperPath": "/home/mia/me.png" },
            "time": { "format": "hh:mm", "dateFormat": 7 },
            "search": { "prefix": { "app": ">" } },
        });
        assert_eq!(
            select_settings(&root),
            json!({ "lock": { "centerClock": false }, "time": { "format": "hh:mm" } })
        );
    }

    #[test]
    fn hostile_values_are_dropped_one_by_one() {
        let monitor = |name: &str, scale: f64| {
            json!({
                "name": name, "width": 1920, "height": 1080, "refreshRate": 60.0,
                "x": 0, "y": 0, "scale": scale, "transform": 0,
            })
        };
        let create_wallpaper = |file: &str, zoom: f64| {
            json!({
                "monitor": "DP-1", "file": file, "width": 1920.0, "height": 1080.0,
                "zoom": zoom, "isBlurred": false,
            })
        };
        let hostile = json!({
            "settings": {
                "appearance": { "fonts": { "main": "x\"; } * { color: red", "title": "M+ 1p" } },
                "background": { "widgets": { "clock": {
                    "cookie": { "sides": 1e9 },
                    "quote": { "text": "a".repeat(401) },
                } } },
                "language": { "ui": "../../../etc/shadow" },
                "lock": "nothing",
            },
            "palette": { "primary": "url(x)", "error": "#12345g", "surface": "#102030" },
            "monitors": [
                monitor("DP-1\" }) os.exit() --", 1.0),
                monitor("DP-2", 0.0),
                monitor("DP-3", 1.0),
                "DP-4",
            ],
            "keyboard": { "kb_layout": "us\nexec", "kb_variant": "dvorak", "kb_file": "/x" },
            "wallpapers": [
                create_wallpaper("../../../etc/shadow", 1.0),
                create_wallpaper(&create_image_name("g"), 1.0),
                create_wallpaper(&create_image_name("a"), 0.0),
                create_wallpaper(&create_image_name("b"), 1.0),
            ],
        });
        let appearance = Appearance::parse(hostile.to_string().as_bytes()).unwrap();
        assert_eq!(
            appearance.settings,
            json!({ "appearance": { "fonts": { "title": "M+ 1p" } } })
        );
        assert_eq!(
            appearance.palette,
            BTreeMap::from([("surface".to_owned(), "#102030".to_owned())])
        );
        assert_eq!(appearance.monitors.len(), 1);
        assert_eq!(appearance.monitors[0].name, "DP-3");
        assert_eq!(
            appearance.keyboard.options,
            BTreeMap::from([("kb_variant", "dvorak".to_owned())])
        );
        let wallpapers = appearance.wallpapers.unwrap();
        assert_eq!(wallpapers.len(), 1);
        assert_eq!(wallpapers[0].file, create_image_name("b"));
    }

    #[test]
    fn broken_parts_of_an_export_leave_the_others_usable() {
        assert_eq!(Appearance::parse(b""), None);
        assert_eq!(Appearance::parse(b"\xff\xfe"), None);
        for text in [
            "[]",
            "7",
            r#"{"settings":[],"monitors":{},"palette":"x","wallpapers":"none"}"#,
        ] {
            assert_eq!(
                Appearance::parse(text.as_bytes()),
                Some(Appearance::default()),
                "{text}"
            );
        }
        for (wallpapers, parsed_wallpapers) in [("[]", Some(Vec::new())), ("[7]", None)] {
            let text = format!(r#"{{"keyboard":{{"kb_layout":"ru"}},"wallpapers":{wallpapers}}}"#);
            let appearance = Appearance::parse(text.as_bytes()).unwrap();
            assert!(appearance.keyboard.has_layout(), "{text}");
            assert_eq!(appearance.wallpapers, parsed_wallpapers, "{text}");
        }
    }

    #[test]
    fn the_layout_becomes_hyprland_rules() {
        assert_eq!(
            create_appearance().to_hyprland_lua(),
            "hl.monitor({ output = \"DP-1\", mode = \"2560x1440@143.998\", position = \"-2560x0\", scale = 1.25, transform = 1 })\n\
             hl.config({ input = { kb_layout = \"us, ru\" } })\n\
             hl.config({ input = { kb_options = \"grp:alt_shift_toggle\" } })\n"
        );
        assert_eq!(Appearance::default().to_hyprland_lua(), "");
    }

    #[test]
    fn the_console_settings_name_the_layout() {
        let keyboard =
            Keyboard::parse_console("KEYMAP=de\nXKBLAYOUT=\"us,de\"\nXKBOPTIONS=grp:caps_toggle\n");
        assert!(keyboard.has_layout());
        assert_eq!(
            keyboard.options,
            BTreeMap::from([
                ("kb_layout", "us,de".to_owned()),
                ("kb_options", "grp:caps_toggle".to_owned()),
            ])
        );
        assert!(!Keyboard::parse_console("KEYMAP=de\n").has_layout());
    }

    #[test]
    fn an_unknown_monitor_shows_the_first_wallpaper() {
        let wallpapers = create_appearance().wallpapers.unwrap();
        for monitor in ["DP-1", "HDMI-A-1"] {
            assert_eq!(find_wallpaper(&wallpapers, monitor), wallpapers.first());
        }
        assert_eq!(find_wallpaper(&[], "DP-1"), None);
    }
}
