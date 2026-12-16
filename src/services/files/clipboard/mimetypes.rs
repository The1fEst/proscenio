pub const SECRET_HINT: &str = "x-kde-passwordManagerHint";
pub const OWN_MARKER: &str = "application/x-proscenio-clipboard-entry";

const MAX_TYPE_COUNT: usize = 64;
const MAX_TYPE_BYTES: usize = 255;

// Asking for SAVE_TARGETS or DELETE makes an X11 source act instead of sending data (ICCCM 2.6.3), and the
// key of a file transfer portal is void once the program that started the transfer exits.
const SKIPPED_TYPES: [&str; 10] = [
    "TARGETS",
    "MULTIPLE",
    "TIMESTAMP",
    "SAVE_TARGETS",
    "DELETE",
    "INSERT_SELECTION",
    "INSERT_PROPERTY",
    "application/vnd.portal.filetransfer",
    "application/vnd.portal.files",
    OWN_MARKER,
];

pub const PLAIN_TEXT_TYPES: [&str; 5] = [
    "text/plain;charset=utf-8",
    "UTF8_STRING",
    "text/plain",
    "STRING",
    "TEXT",
];

pub fn is_secret(mime_types: &[String]) -> bool {
    mime_types.iter().any(|name| name == SECRET_HINT)
}

pub fn is_own(mime_types: &[String]) -> bool {
    mime_types.iter().any(|name| name == OWN_MARKER)
}

pub fn plan_requests(mime_types: &[String]) -> Vec<&str> {
    let mut names: Vec<&str> = Vec::new();
    for name in mime_types {
        let is_usable = !name.is_empty()
            && name.len() <= MAX_TYPE_BYTES
            && !SKIPPED_TYPES.contains(&name.as_str())
            && !names.contains(&name.as_str());
        if is_usable {
            names.push(name);
        }
    }
    names.sort_by_key(|name| compute_rank(name));
    names.truncate(MAX_TYPE_COUNT);
    names
}

pub fn find_primary(mime_types: &[String]) -> Option<&str> {
    mime_types
        .iter()
        .map(String::as_str)
        .min_by_key(|name| compute_rank(name))
}

pub fn is_text(name: &str) -> bool {
    name.starts_with("text/") || find_plain_text_rank(name).is_some()
}

pub fn is_image(name: &str) -> bool {
    name.starts_with("image/")
}

fn find_plain_text_rank(name: &str) -> Option<usize> {
    PLAIN_TEXT_TYPES
        .iter()
        .position(|text_type| text_type.eq_ignore_ascii_case(name))
}

fn compute_rank(name: &str) -> usize {
    if let Some(rank) = find_plain_text_rank(name) {
        return rank;
    }
    let group = match name {
        "image/png" => 0,
        _ if is_image(name) => 1,
        _ if is_text(name) => 2,
        _ if name.contains('/') => 3,
        _ => 4,
    };
    PLAIN_TEXT_TYPES.len() + group
}

#[cfg(test)]
mod tests {
    use super::*;

    fn to_mime_types(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn text_is_requested_first_and_what_is_no_data_never() {
        let mime_types = to_mime_types(&[
            "SAVE_TARGETS",
            "COMPOUND_TEXT",
            "image/bmp",
            "text/html",
            "application/vnd.portal.filetransfer",
            "image/png",
            "TEXT",
            "application/x-custom",
            "text/plain",
            "text/plain;charset=utf-8",
            "text/plain",
            "",
        ]);
        assert_eq!(
            plan_requests(&mime_types),
            [
                "text/plain;charset=utf-8",
                "text/plain",
                "TEXT",
                "image/png",
                "image/bmp",
                "text/html",
                "application/x-custom",
                "COMPOUND_TEXT",
            ]
        );
        let long_name = format!("text/{}", "x".repeat(MAX_TYPE_BYTES));
        assert!(plan_requests(&[long_name]).is_empty());
        let many_types: Vec<String> = (0..200).map(|index| format!("a/{index}")).collect();
        assert_eq!(plan_requests(&many_types).len(), MAX_TYPE_COUNT);
    }

    #[test]
    fn the_primary_type_is_what_the_user_sees() {
        let find = |names: &[&str]| find_primary(&to_mime_types(names)).map(str::to_owned);
        let image_types = ["text/html", "image/jpeg", "image/png"];
        assert_eq!(find(&image_types).as_deref(), Some("image/png"));
        let text_types = ["image/png", "text/html", "UTF8_STRING"];
        assert_eq!(find(&text_types).as_deref(), Some("UTF8_STRING"));
        let file_types = ["x-special/gnome-copied-files", "text/uri-list"];
        assert_eq!(find(&file_types).as_deref(), Some("text/uri-list"));
        assert_eq!(
            find(&["image/png", "utf8_string"]).as_deref(),
            Some("utf8_string")
        );
        assert!(is_text("utf8_string"));
        assert_eq!(find(&[]), None);
    }

    #[test]
    fn markers_are_recognized_among_other_types() {
        assert!(is_secret(&to_mime_types(&["text/plain", SECRET_HINT])));
        assert!(!is_secret(&to_mime_types(&["text/plain"])));
        assert!(is_own(&to_mime_types(&["text/plain", OWN_MARKER])));
        assert!(!is_own(&to_mime_types(&["text/plain"])));
    }
}
