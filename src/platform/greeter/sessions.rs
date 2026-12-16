use gtk4::glib;
use std::path::Path;

const HYPRLAND_ENTRY_PATH: &str = "/usr/share/wayland-sessions/hyprland.desktop";
const FALLBACK_PROGRAM: &str = "start-hyprland";
const FALLBACK_DESKTOP: &str = "Hyprland";
const ENTRY_GROUP: &str = "Desktop Entry";

#[derive(Debug, PartialEq)]
pub struct WaylandSession {
    pub command: Vec<String>,
    pub environment: Vec<String>,
}

impl WaylandSession {
    pub fn read_hyprland() -> Self {
        Self::read(Path::new(HYPRLAND_ENTRY_PATH)).unwrap_or_else(|| {
            eprintln!(
                "greeter: no command read from {HYPRLAND_ENTRY_PATH}, starting {FALLBACK_PROGRAM}"
            );
            Self::new(vec![FALLBACK_PROGRAM.to_owned()], FALLBACK_DESKTOP)
        })
    }

    fn read(path: &Path) -> Option<Self> {
        Self::parse(&std::fs::read_to_string(path).ok()?)
    }

    fn parse(text: &str) -> Option<Self> {
        let entry = glib::KeyFile::new();
        entry.load_from_data(text, glib::KeyFileFlags::NONE).ok()?;
        let exec = entry.string(ENTRY_GROUP, "Exec").ok()?;
        let desktop_names: Vec<String> = entry
            .string(ENTRY_GROUP, "DesktopNames")
            .map(|names| {
                names
                    .split(';')
                    .filter(|name| !name.is_empty())
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let command = parse_exec(&exec)?;
        let desktop = if desktop_names.is_empty() {
            FALLBACK_DESKTOP.to_owned()
        } else {
            desktop_names.join(":")
        };
        Some(Self::new(command, &desktop))
    }

    fn new(command: Vec<String>, desktop: &str) -> Self {
        let primary_desktop = desktop.split(':').next().unwrap_or_default();
        WaylandSession {
            environment: vec![
                "XDG_SESSION_TYPE=wayland".to_owned(),
                format!("XDG_CURRENT_DESKTOP={desktop}"),
                format!("XDG_SESSION_DESKTOP={primary_desktop}"),
            ],
            command,
        }
    }
}

// greetd joins the words with spaces and hands the line to sh (greetd/src/session/worker.rs).
fn parse_exec(exec: &str) -> Option<Vec<String>> {
    let words = glib::shell_parse_argv(exec).ok()?;
    let command: Vec<String> = words
        .iter()
        .filter_map(|word| word.to_str())
        .filter_map(strip_field_codes)
        .map(|word| quote_word(&word))
        .collect();
    (!command.is_empty()).then_some(command)
}

fn strip_field_codes(word: &str) -> Option<String> {
    let mut characters = word.chars();
    let mut stripped_word = String::new();
    while let Some(character) = characters.next() {
        if character != '%' || characters.next() == Some('%') {
            stripped_word.push(character);
        }
    }
    (word.is_empty() || !stripped_word.is_empty()).then_some(stripped_word)
}

fn quote_word(word: &str) -> String {
    let is_plain = !word.is_empty()
        && word
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "/._-=:+,@".contains(character));
    if is_plain {
        word.to_owned()
    } else {
        glib::shell_quote(word).to_string_lossy().into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn create_environment(desktop: &str, primary_desktop: &str) -> Vec<String> {
        vec![
            "XDG_SESSION_TYPE=wayland".to_owned(),
            format!("XDG_CURRENT_DESKTOP={desktop}"),
            format!("XDG_SESSION_DESKTOP={primary_desktop}"),
        ]
    }

    #[test]
    fn a_session_entry_gives_the_command_and_its_environment() {
        let cases = [
            (
                "[Desktop Entry]\nName=Hyprland\nExec=/usr/bin/start-hyprland\nType=Application\nDesktopNames=Hyprland\nKeywords=tiling;wayland;\n",
                vec!["/usr/bin/start-hyprland"],
                create_environment("Hyprland", "Hyprland"),
            ),
            (
                "[Desktop Entry]\nExec=env A=b \"/opt/my wm/start\" %U --title=%c 100%% \"\"\nDesktopNames=One;Two;\n[Desktop Action x]\nExec=other\n",
                vec![
                    "env",
                    "A=b",
                    "'/opt/my wm/start'",
                    "--title=",
                    "'100%'",
                    "''",
                ],
                create_environment("One:Two", "One"),
            ),
            (
                "[Desktop Entry]\nExec=sh -c \"a; b\"\n",
                vec!["sh", "-c", "'a; b'"],
                create_environment("Hyprland", "Hyprland"),
            ),
        ];
        for (text, command, environment) in cases {
            assert_eq!(
                WaylandSession::parse(text),
                Some(WaylandSession {
                    command: command.into_iter().map(str::to_owned).collect(),
                    environment,
                }),
                "{text}"
            );
        }
    }

    #[test]
    fn an_entry_without_a_command_gives_no_session() {
        for text in [
            "",
            "not an entry",
            "[Desktop Entry]\nName=Hyprland\n",
            "[Desktop Entry]\nExec=\n",
            "[Desktop Entry]\nExec=\"unclosed\n",
            "[Desktop Entry]\nExec=%U\n",
        ] {
            assert_eq!(WaylandSession::parse(text), None, "{text}");
        }
    }
}
