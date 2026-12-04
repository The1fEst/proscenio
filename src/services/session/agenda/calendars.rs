use gtk4::glib::{self, Variant};
use std::collections::HashMap;

use super::sources::{
    Interfaces, REMOVABLE_INTERFACE, SOURCE_INTERFACE, WRITABLE_INTERFACE, lookup,
};

const WEB_PARENT: &str = "webcal-stub";
const REFRESH_INTERVAL_MINUTES: u32 = 30;
const COLORS: [&str; 8] = [
    "#62a0ea", "#57e389", "#f8e45c", "#ffa348", "#ed333b", "#c061cb", "#b5835a", "#9a9996",
];

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Local,
    Web,
    CalDav,
    Contacts,
    Weather,
    Other(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub uid: String,
    pub name: String,
    pub color: Option<String>,
    pub kind: Kind,
    pub is_enabled: bool,
    pub is_selected: bool,
    pub is_writable: bool,
    pub is_removable: bool,
}

#[derive(Debug, PartialEq)]
pub struct WebAddress {
    is_secure: bool,
    host: String,
    port: u16,
    path: String,
    query: String,
}

pub fn entries_from_managed_objects(objects: &Variant) -> Vec<Entry> {
    let Some(objects) = objects.get::<HashMap<glib::variant::ObjectPath, Interfaces>>() else {
        return Vec::new();
    };
    let mut ranked: Vec<(i64, Entry)> = objects
        .values()
        .filter_map(|interfaces| {
            let properties = interfaces.get(SOURCE_INTERFACE)?;
            let uid = properties.get("UID")?.str()?;
            let data = properties.get("Data")?.str()?;
            parse_entry(
                uid,
                data,
                interfaces.contains_key(WRITABLE_INTERFACE),
                interfaces.contains_key(REMOVABLE_INTERFACE),
            )
        })
        .collect();
    ranked.sort_by_cached_key(|(order, entry)| {
        (*order, entry.name.to_lowercase(), entry.uid.clone())
    });
    ranked.into_iter().map(|(_, entry)| entry).collect()
}

pub fn find_source(objects: &Variant, uid: &str) -> Option<(String, String)> {
    let objects = objects.get::<HashMap<glib::variant::ObjectPath, Interfaces>>()?;
    objects.into_iter().find_map(|(path, interfaces)| {
        let properties = interfaces.get(SOURCE_INTERFACE)?;
        (properties.get("UID")?.str()? == uid)
            .then(|| Some((path.to_string(), properties.get("Data")?.str()?.to_owned())))?
    })
}

fn parse_entry(
    uid: &str,
    data: &str,
    is_writable: bool,
    is_removable: bool,
) -> Option<(i64, Entry)> {
    let backend = lookup(data, "Calendar", "BackendName").filter(|backend| !backend.is_empty())?;
    let order = lookup(data, "Calendar", "Order")
        .and_then(|order| order.parse().ok())
        .unwrap_or(0);
    let name = lookup(data, "Data Source", "DisplayName")
        .map(unescape_value)
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| uid.to_owned());
    Some((
        order,
        Entry {
            uid: uid.to_owned(),
            name,
            color: lookup(data, "Calendar", "Color")
                .filter(|color| !color.is_empty())
                .map(str::to_owned),
            kind: match backend {
                "local" => Kind::Local,
                "webcal" | "http" => Kind::Web,
                "caldav" => Kind::CalDav,
                "contacts" => Kind::Contacts,
                "weather" => Kind::Weather,
                other => Kind::Other(other.to_owned()),
            },
            is_enabled: lookup(data, "Data Source", "Enabled") != Some("false"),
            is_selected: lookup(data, "Calendar", "Selected") == Some("true"),
            is_writable,
            is_removable,
        },
    ))
}

pub fn set_selected(data: &str, is_selected: bool) -> Option<String> {
    let line_value = format!("Selected={is_selected}");
    let mut lines: Vec<String> = data.split_inclusive('\n').map(str::to_owned).collect();
    let header = lines.iter().position(|line| line.trim() == "[Calendar]")?;
    let end = lines[header + 1..]
        .iter()
        .position(|line| line.trim().starts_with('['))
        .map_or(lines.len(), |offset| header + 1 + offset);
    let existing = (header + 1..end).find(|index| {
        lines[*index]
            .split_once('=')
            .is_some_and(|(name, _)| name.trim() == "Selected")
    });
    if let Some(index) = existing {
        let terminator =
            lines[index][lines[index].trim_end_matches(['\r', '\n']).len()..].to_owned();
        lines[index] = format!("{line_value}{terminator}");
        return Some(lines.concat());
    }
    let last = (header..end)
        .rev()
        .find(|index| !lines[*index].trim().is_empty())?;
    let terminator = if lines[last].ends_with("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    if !lines[last].ends_with('\n') {
        lines[last].push_str(terminator);
    }
    lines.insert(last + 1, format!("{line_value}{terminator}"));
    Some(lines.concat())
}

pub fn parse_web_address(input: &str) -> Option<WebAddress> {
    let (scheme, rest) = input.trim().split_once("://")?;
    let is_secure = match scheme.to_ascii_lowercase().as_str() {
        "https" | "webcals" => true,
        "http" | "webcal" => false,
        _ => return None,
    };
    if rest.contains(|character: char| character.is_whitespace() || character.is_control())
        || rest.contains('\\')
    {
        return None;
    }
    let rest = rest.split('#').next()?;
    let (authority, remainder) = rest.split_at(rest.find(['/', '?']).unwrap_or(rest.len()));
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) => (host, port.parse().ok().filter(|port| *port != 0)?),
        None => (authority, if is_secure { 443 } else { 80 }),
    };
    if host.is_empty()
        || !host
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || ".-_".contains(character))
    {
        return None;
    }
    let (path, query) = remainder.split_once('?').unwrap_or((remainder, ""));
    Some(WebAddress {
        is_secure,
        host: host.to_owned(),
        port,
        path: if path.is_empty() { "/" } else { path }.to_owned(),
        query: query.to_owned(),
    })
}

pub fn pick_color<'a>(used: impl Iterator<Item = &'a str>) -> &'static str {
    let used: Vec<String> = used.map(str::to_lowercase).collect();
    COLORS
        .iter()
        .find(|color| !used.iter().any(|used| used == *color))
        .copied()
        .unwrap_or(COLORS[used.len() % COLORS.len()])
}

pub fn render_web_calendar(name: &str, address: &WebAddress, color: &str) -> String {
    format!(
        "[Data Source]\nDisplayName={}\nEnabled=true\nParent={WEB_PARENT}\n\n\
         [Calendar]\nBackendName=webcal\nColor={color}\nSelected=true\n\n\
         [Authentication]\nHost={}\nPort={}\n\n\
         [Security]\nMethod={}\n\n\
         [WebDAV Backend]\nResourcePath={}\nResourceQuery={}\n\n\
         [Refresh]\nEnabled=true\nIntervalMinutes={REFRESH_INTERVAL_MINUTES}\n\n\
         [Offline]\nStaySynchronized=true\n",
        escape_value(name),
        address.host,
        address.port,
        if address.is_secure { "tls" } else { "none" },
        address.path,
        address.query,
    )
}

fn escape_value(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t")
}

fn unescape_value(value: &str) -> String {
    let mut text = String::with_capacity(value.len());
    let mut characters = value.chars();
    while let Some(character) = characters.next() {
        if character != '\\' {
            text.push(character);
            continue;
        }
        match characters.next() {
            Some('s') => text.push(' '),
            Some('n') => text.push('\n'),
            Some('t') => text.push('\t'),
            Some('r') => text.push('\r'),
            Some(other) => text.push(other),
            None => text.push('\\'),
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use gtk4::prelude::*;

    const SYSTEM_CALENDAR: &str = "[Data Source]\nDisplayName[ar]=شخصي\nDisplayName[ca@valencia]=Personal\nDisplayName[de]=Persönlich\nDisplayName[en@shaw]=𐑐𐑻𐑕𐑩𐑯𐑩𐑤\nDisplayName[ru]=Личный\nDisplayName=Personal\nEnabled=true\nParent=local-stub\n\n[Calendar]\nBackendName=local\nColor=#62a0ea\nSelected=true\nOrder=0\nGroups=\n\n[Offline]\nStaySynchronized=true\n\n[Refresh]\nEnabled=true\nEnabledOnMeteredNetwork=true\nIntervalMinutes=30\n";

    fn make_address(input: &str) -> WebAddress {
        parse_web_address(input).unwrap()
    }

    #[test]
    fn a_calendar_source_gives_its_row_and_other_sources_none() {
        let (order, entry) = parse_entry("system-calendar", SYSTEM_CALENDAR, true, false).unwrap();
        assert_eq!(order, 0);
        assert_eq!(
            entry,
            Entry {
                uid: "system-calendar".into(),
                name: "Personal".into(),
                color: Some("#62a0ea".into()),
                kind: Kind::Local,
                is_enabled: true,
                is_selected: true,
                is_writable: true,
                is_removable: false,
            }
        );
        for stub in [
            "[Data Source]\nDisplayName=CalDAV\nEnabled=true\nParent=\n",
            "[Data Source]\nEnabled=true\n[Calendar]\nBackendName=\n",
            "[Data Source]\nEnabled=true\n[Task List]\nBackendName=local\n",
        ] {
            assert_eq!(parse_entry("stub", stub, true, true), None, "{stub}");
        }
    }

    #[test]
    fn the_backend_decides_the_kind_and_the_name_falls_back_to_the_uid() {
        let kind_of = |backend: &str| {
            let data =
                SYSTEM_CALENDAR.replace("BackendName=local", &format!("BackendName={backend}"));
            parse_entry("a", &data, false, true).unwrap().1.kind
        };
        assert_eq!(kind_of("webcal"), Kind::Web);
        assert_eq!(kind_of("http"), Kind::Web);
        assert_eq!(kind_of("caldav"), Kind::CalDav);
        assert_eq!(kind_of("contacts"), Kind::Contacts);
        assert_eq!(kind_of("weather"), Kind::Weather);
        assert_eq!(kind_of("gtasks"), Kind::Other("gtasks".into()));
        let unnamed = SYSTEM_CALENDAR.replace("DisplayName=Personal\n", "");
        assert_eq!(parse_entry("a", &unnamed, true, true).unwrap().1.name, "a");
        let escaped =
            SYSTEM_CALENDAR.replace("=Personal\nEnabled", "=\\sWork\\\\Home\\n2\nEnabled");
        assert_eq!(
            parse_entry("a", &escaped, true, true).unwrap().1.name,
            " Work\\Home\n2"
        );
    }

    #[test]
    fn selecting_changes_only_the_selected_line() {
        let off = set_selected(SYSTEM_CALENDAR, false).unwrap();
        assert_eq!(
            off,
            SYSTEM_CALENDAR.replace("Selected=true", "Selected=false")
        );
        assert_eq!(set_selected(&off, true).unwrap(), SYSTEM_CALENDAR);
    }

    #[test]
    fn selecting_adds_a_missing_line_to_the_calendar_section_and_keeps_line_endings() {
        let without = SYSTEM_CALENDAR.replace("Selected=true\n", "");
        assert_eq!(
            set_selected(&without, true).unwrap(),
            SYSTEM_CALENDAR.replace(
                "Selected=true\nOrder=0\nGroups=\n",
                "Order=0\nGroups=\nSelected=true\n"
            )
        );
        assert_eq!(
            set_selected("[Calendar]\r\nSelected = true\r\nOrder=1\r\n", false).unwrap(),
            "[Calendar]\r\nSelected=false\r\nOrder=1\r\n"
        );
        assert_eq!(
            set_selected(
                "[Data Source]\nEnabled=true\n[Calendar]\nBackendName=local",
                true
            )
            .unwrap(),
            "[Data Source]\nEnabled=true\n[Calendar]\nBackendName=local\nSelected=true\n"
        );
        assert_eq!(
            set_selected("[Data Source]\nSelected=true\n[Calendar]\n", false).unwrap(),
            "[Data Source]\nSelected=true\n[Calendar]\nSelected=false\n"
        );
        assert_eq!(set_selected("[Data Source]\nSelected=true\n", false), None);
    }

    #[test]
    fn web_addresses_split_into_host_port_path_and_query() {
        let secure = |host: &str, port, path: &str, query: &str| WebAddress {
            is_secure: true,
            host: host.into(),
            port,
            path: path.into(),
            query: query.into(),
        };
        let cases = [
            (
                "https://calendar.google.com/calendar/ical/user%40gmail.com/private-abc/basic.ics",
                secure(
                    "calendar.google.com",
                    443,
                    "/calendar/ical/user%40gmail.com/private-abc/basic.ics",
                    "",
                ),
            ),
            (
                "  webcals://p01-caldav.example.com/pub/a.ics?x=1&y=%2F#top\n",
                secure("p01-caldav.example.com", 443, "/pub/a.ics", "x=1&y=%2F"),
            ),
            (
                "WEBCALS://example.org:8443",
                secure("example.org", 8443, "/", ""),
            ),
            (
                "webcal://nas.local:8080/cal.ics",
                WebAddress {
                    is_secure: false,
                    host: "nas.local".into(),
                    port: 8080,
                    path: "/cal.ics".into(),
                    query: String::new(),
                },
            ),
            (
                "http://localhost:8000/test.ics",
                WebAddress {
                    is_secure: false,
                    host: "localhost".into(),
                    port: 8000,
                    path: "/test.ics".into(),
                    query: String::new(),
                },
            ),
            (
                "http://example.org?feed=1",
                WebAddress {
                    is_secure: false,
                    host: "example.org".into(),
                    port: 80,
                    path: "/".into(),
                    query: "feed=1".into(),
                },
            ),
        ];
        for (input, expected) in cases {
            assert_eq!(parse_web_address(input), Some(expected), "{input}");
        }
    }

    #[test]
    fn text_that_is_not_a_web_calendar_address_is_refused() {
        for input in [
            "",
            "calendar.google.com/a.ics",
            "ftp://example.org/a.ics",
            "file:///home/user/a.ics",
            "https://",
            "https:///a.ics",
            "https://user:secret@example.org/a.ics",
            "https://example.org:0/a.ics",
            "https://example.org:99999/a.ics",
            "https://exa mple.org/a.ics",
            "https://example.org/a b.ics",
            "https://example.org/a\\b.ics",
            "https://[::1]/a.ics",
        ] {
            assert_eq!(parse_web_address(input), None, "{input:?}");
        }
    }

    #[test]
    fn a_new_web_calendar_is_a_read_only_webcal_source_with_a_refresh() {
        assert_eq!(
            render_web_calendar(
                "Team; \"A\\B\"\n2",
                &make_address("webcals://calendar.example.com/ical/a%40b.ics?token=1"),
                "#57e389"
            ),
            "[Data Source]\nDisplayName=Team; \"A\\\\B\"\\n2\nEnabled=true\nParent=webcal-stub\n\n\
             [Calendar]\nBackendName=webcal\nColor=#57e389\nSelected=true\n\n\
             [Authentication]\nHost=calendar.example.com\nPort=443\n\n\
             [Security]\nMethod=tls\n\n\
             [WebDAV Backend]\nResourcePath=/ical/a%40b.ics\nResourceQuery=token=1\n\n\
             [Refresh]\nEnabled=true\nIntervalMinutes=30\n\n\
             [Offline]\nStaySynchronized=true\n"
        );
        let plain = render_web_calendar(
            "Lan",
            &make_address("http://nas.local:8080/a.ics"),
            "#62a0ea",
        );
        assert!(plain.contains("[Authentication]\nHost=nas.local\nPort=8080\n"));
        assert!(plain.contains("[Security]\nMethod=none\n"));
    }

    #[test]
    fn a_rendered_calendar_reads_back_as_a_selected_web_row() {
        let data = render_web_calendar(
            "Team",
            &make_address("https://example.org/a.ics"),
            "#57e389",
        );
        let (_, entry) = parse_entry("new", &data, true, true).unwrap();
        assert_eq!(
            (
                entry.name.as_str(),
                entry.kind,
                entry.is_selected,
                entry.color
            ),
            ("Team", Kind::Web, true, Some("#57e389".into()))
        );
    }

    #[test]
    fn a_new_color_is_the_first_one_not_taken_and_cycles_when_all_are() {
        assert_eq!(pick_color(std::iter::empty()), "#62a0ea");
        assert_eq!(pick_color(["#62A0EA", "#f8e45c"].into_iter()), "#57e389");
        assert_eq!(pick_color(COLORS.into_iter().chain(["#000000"])), COLORS[1]);
    }

    fn build_objects(sources: &[(&str, &str, bool, bool)]) -> Variant {
        let map: HashMap<glib::variant::ObjectPath, Interfaces> = sources
            .iter()
            .enumerate()
            .map(|(index, (uid, data, is_writable, is_removable))| {
                let properties: HashMap<String, Variant> = [
                    ("UID".to_owned(), (*uid).to_variant()),
                    ("Data".to_owned(), (*data).to_variant()),
                ]
                .into();
                let mut interfaces: Interfaces =
                    HashMap::from([(SOURCE_INTERFACE.to_owned(), properties)]);
                if *is_writable {
                    interfaces.insert(WRITABLE_INTERFACE.to_owned(), HashMap::new());
                }
                if *is_removable {
                    interfaces.insert(REMOVABLE_INTERFACE.to_owned(), HashMap::new());
                }
                (
                    glib::variant::ObjectPath::try_from(format!("/Source_{index}")).unwrap(),
                    interfaces,
                )
            })
            .collect();
        map.to_variant()
    }

    #[test]
    fn managed_objects_give_the_calendars_by_order_then_name_with_their_capabilities() {
        let web = render_web_calendar(
            "alpha",
            &make_address("https://example.org/a.ics"),
            "#57e389",
        );
        let ordered = SYSTEM_CALENDAR.replace("Order=0", "Order=5");
        let objects = build_objects(&[
            ("web", &web, true, true),
            ("system-calendar", SYSTEM_CALENDAR, true, false),
            ("late", &ordered, false, false),
            (
                "proxy",
                "[Data Source]\nEnabled=true\n[Proxy]\nMethod=0\n",
                true,
                false,
            ),
        ]);
        let entries = entries_from_managed_objects(&objects);
        let summary: Vec<(&str, bool, bool)> = entries
            .iter()
            .map(|entry| (entry.uid.as_str(), entry.is_writable, entry.is_removable))
            .collect();
        assert_eq!(
            summary,
            [
                ("web", true, true),
                ("system-calendar", true, false),
                ("late", false, false)
            ]
        );
        let (path, data) = find_source(&objects, "late").unwrap();
        assert_eq!((path.starts_with("/Source_"), data), (true, ordered));
        assert_eq!(find_source(&objects, "missing"), None);
    }
}
