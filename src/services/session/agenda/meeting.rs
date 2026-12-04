pub fn find_meeting_url(texts: &[&str]) -> Option<String> {
    texts.iter().find_map(|text| {
        let lowercase_text = text.to_ascii_lowercase();
        let mut scanned_end = 0;
        lowercase_text.match_indices("http").find_map(|(start, _)| {
            let follows_word = text[..start]
                .chars()
                .next_back()
                .is_some_and(char::is_alphanumeric);
            if start < scanned_end || follows_word {
                return None;
            }
            let (url, length) = extract_url(&text[start..], &lowercase_text[start..])?;
            scanned_end = start + length;
            is_meeting_url(&url).then_some(url)
        })
    })
}

fn extract_url(text: &str, lowercase_text: &str) -> Option<(String, usize)> {
    if !lowercase_text.starts_with("http://") && !lowercase_text.starts_with("https://") {
        return None;
    }
    let end = text
        .find(|character: char| {
            character.is_whitespace() || matches!(character, '<' | '>' | '"' | '\'' | '\\')
        })
        .unwrap_or(text.len());
    let raw = &text[..end];
    let entity_start = ["&lt;", "&gt;", "&quot;", "&#39;"]
        .iter()
        .filter_map(|entity| raw.find(entity))
        .min()
        .unwrap_or(raw.len());
    let url = raw[..entity_start].replace("&amp;", "&");
    let url = url.trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '}']);
    Some((url.to_owned(), end))
}

fn is_meeting_url(url: &str) -> bool {
    let Some((_, rest)) = url.split_once("://") else {
        return false;
    };
    let (authority, path) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
    if authority.contains('@') {
        return false;
    }
    let host = authority
        .split(':')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let is_below = |domain: &str| {
        host.strip_suffix(domain)
            .is_some_and(|name| name.ends_with('.'))
    };
    let path = path.to_ascii_lowercase();
    match host.as_str() {
        "meet.google.com" => path.starts_with("/lookup/") || is_google_meet_code(&path),
        "meet.jit.si" => path.len() > 1 && path.starts_with('/'),
        "teams.live.com" => path.starts_with("/meet/"),
        "teams.microsoft.com" => path.starts_with("/l/meetup-join") || path.starts_with("/meet/"),
        "zoom.us" => is_zoom_path(&path),
        "webex.com" => is_webex_path(&path),
        _ if is_below("zoom.us") => is_zoom_path(&path),
        _ if is_below("webex.com") => is_webex_path(&path),
        _ => false,
    }
}

fn is_zoom_path(path: &str) -> bool {
    path.starts_with("/j/") || path.starts_with("/my/")
}

fn is_webex_path(path: &str) -> bool {
    ["/meet/", "/join/", "/wbxmjs/"]
        .iter()
        .any(|prefix| path.starts_with(prefix))
        || path.contains("/j.php")
}

fn is_google_meet_code(path: &str) -> bool {
    let code = path.strip_prefix('/').unwrap_or_default();
    let code = &code[..code.find(['/', '?', '#']).unwrap_or(code.len())];
    let parts: Vec<&str> = code.split('-').collect();
    matches!(parts.as_slice(), [first, second, third]
    if [(first, 3), (second, 4), (third, 3)].iter().all(|(part, length)| {
        part.len() == *length && part.chars().all(|character| character.is_ascii_lowercase())
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::icalendar;

    const GOOGLE_INVITE: &str = "BEGIN:VEVENT\r\nUID:a@google.com\r\nDTSTART:20261204T100000Z\r\nSUMMARY:Planning\r\nDESCRIPTION:Join with Google Meet: https://meet.google.com/abc-defg-hij\\n\r\n \\nLearn more about Meet at: https://support.google.com/a/users/answer/9282720\r\n \\n\\nPlease do not edit this section.\\n\r\nEND:VEVENT\r\n";

    fn description_of(invite: &str) -> String {
        icalendar::parse(invite)[0]
            .property("DESCRIPTION")
            .unwrap()
            .text()
    }

    #[test]
    fn a_google_invite_description_gives_its_meet_link_through_folded_lines() {
        assert_eq!(
            find_meeting_url(&[&description_of(GOOGLE_INVITE)]).as_deref(),
            Some("https://meet.google.com/abc-defg-hij")
        );
        let folded = "BEGIN:VEVENT\r\nDESCRIPTION:Join: https://meet.goo\r\n gle.com/abc-defg\r\n -hij.\\nBye\r\nEND:VEVENT\r\n";
        assert_eq!(
            find_meeting_url(&[&description_of(folded)]).as_deref(),
            Some("https://meet.google.com/abc-defg-hij")
        );
    }

    #[test]
    fn meeting_links_of_every_supported_service_are_found_in_free_text() {
        let cases = [
            (
                "https://meet.google.com/abc-defg-hij?authuser=0",
                "https://meet.google.com/abc-defg-hij?authuser=0",
            ),
            (
                "Room: https://us02web.zoom.us/j/123456789?pwd=abc.",
                "https://us02web.zoom.us/j/123456789?pwd=abc",
            ),
            ("https://zoom.us/my/someone", "https://zoom.us/my/someone"),
            (
                "(https://teams.microsoft.com/l/meetup-join/19%3ameeting_x%40thread.v2/0?context=%7b%7d)",
                "https://teams.microsoft.com/l/meetup-join/19%3ameeting_x%40thread.v2/0?context=%7b%7d",
            ),
            (
                "<a href=\"https://teams.live.com/meet/9876543210\">Join</a>",
                "https://teams.live.com/meet/9876543210",
            ),
            (
                "see http://meet.jit.si/DailyStandup, ok",
                "http://meet.jit.si/DailyStandup",
            ),
            (
                "https://acme.webex.com/meet/jane.doe;",
                "https://acme.webex.com/meet/jane.doe",
            ),
            (
                "HTTPS://x https://MEET.GOOGLE.COM/abc-defg-hij",
                "https://MEET.GOOGLE.COM/abc-defg-hij",
            ),
        ];
        for (text, expected) in cases {
            assert_eq!(
                find_meeting_url(&[text]).as_deref(),
                Some(expected),
                "{text}"
            );
        }
    }

    #[test]
    fn other_links_and_lookalike_hosts_are_not_meetings() {
        for text in [
            "",
            "https://example.com/agenda",
            "https://calendar.google.com/calendar/event?eid=abc",
            "https://meet.google.com/",
            "https://meet.google.com",
            "https://meet.google.com/landing",
            "https://meet.google.com/new",
            "https://help.webex.com/article/xyz",
            "https://www.webex.com/downloads.html",
            "https://teams.live.com/",
            "https://teams.microsoft.com/downloads",
            "https://zoom.us/pricing",
            "https://us02web.zoom.us/signup",
            "https://notzoom.us/j/123",
            "https://zoom.us.example.com/j/123",
            "https://example.com/?next=https://evil.example/zoom.us/j/1",
            "https://example.com/redirect?next=https://zoom.us/j/1",
            "Xhttps://zoom.us/j/1",
            "https://meet.google.com@example.com/abc",
            "https://teams.microsoft.com/l/channel/1",
            "https://webex.com/",
            "meet.google.com/abc-defg-hij",
            "proscenio://note/7",
        ] {
            assert_eq!(find_meeting_url(&[text]), None, "{text}");
        }
    }

    #[test]
    fn the_first_text_with_a_meeting_link_wins() {
        let meet = "https://meet.google.com/abc-defg-hij";
        let zoom = "https://zoom.us/j/1";
        assert_eq!(
            find_meeting_url(&["", "https://example.com/info", zoom, meet]).as_deref(),
            Some(zoom)
        );
        assert_eq!(
            find_meeting_url(&["Room 4, https://example.com/map", "", meet]).as_deref(),
            Some(meet)
        );
        assert_eq!(find_meeting_url(&[]), None);
    }
}
