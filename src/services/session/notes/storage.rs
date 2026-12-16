use serde_json::{Value, json};
use std::collections::HashSet;
use std::io;

use crate::services::files::encryption::{FileGroup, Listing};

pub const FOLDER: &str = "state/notes";
pub const INDEX: &str = "state/notes/index.json";
pub const MAX_NOTE_BYTES: u64 = 2 * 1024 * 1024;
pub const MAX_TITLE_CHARS: usize = 60;
const MAX_ID: u64 = u32::MAX as u64;
const INDEX_NAME: &str = "index.json";
const NOTE_EXTENSION: &str = ".txt";

pub const FILE_GROUPS: [FileGroup; 2] = [
    FileGroup {
        folder: FOLDER,
        contains: |file_name| file_name == INDEX_NAME,
        merge: Some(merge_index_files),
    },
    FileGroup {
        folder: FOLDER,
        contains: |file_name| parse_note_file_name(file_name).is_some(),
        merge: Some(merge_note_files),
    },
];

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub id: u64,
    pub custom_title: Option<String>,
    pub derived_title: Option<String>,
    pub cursor: usize,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Index {
    pub active_id: u64,
    pub next_id: u64,
    pub entries: Vec<Entry>,
}

#[derive(Debug, PartialEq)]
pub enum Content {
    Text(String),
    Absence,
    Overflow,
    Failure,
}

pub fn note_name(id: u64) -> String {
    format!("{FOLDER}/{}", note_file_name(id))
}

fn note_file_name(id: u64) -> String {
    format!("{id}{NOTE_EXTENSION}")
}

fn parse_note_file_name(name: &str) -> Option<u64> {
    let id: u64 = name.strip_suffix(NOTE_EXTENSION)?.parse().ok()?;
    (id <= MAX_ID && note_file_name(id) == name).then_some(id)
}

pub fn clamp_title(title: &str) -> String {
    title
        .trim()
        .chars()
        .take(MAX_TITLE_CHARS)
        .collect::<String>()
        .trim_end()
        .to_owned()
}

pub fn derive_title(text: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(clamp_title)
}

pub fn serialize_index(index: &Index) -> String {
    let notes: Vec<Value> = index
        .entries
        .iter()
        .map(|entry| {
            let mut note = json!({ "id": entry.id, "cursor": entry.cursor });
            if let Some(title) = &entry.custom_title {
                note["title"] = Value::from(title.as_str());
            }
            if let Some(title) = &entry.derived_title {
                note["derived"] = Value::from(title.as_str());
            }
            note
        })
        .collect();
    let root = json!({ "active": index.active_id, "next": index.next_id, "notes": notes });
    serde_json::to_string_pretty(&root).unwrap_or_default() + "\n"
}

pub fn parse_index(text: &str) -> Option<Index> {
    let root: Value = serde_json::from_str(text).ok()?;
    let mut listed_ids = HashSet::new();
    let entries: Vec<Entry> = root
        .get("notes")?
        .as_array()?
        .iter()
        .filter_map(|item| {
            let id = item.get("id")?.as_u64().filter(|id| *id <= MAX_ID)?;
            if !listed_ids.insert(id) {
                return None;
            }
            let title = |key: &str| {
                item.get(key)
                    .and_then(Value::as_str)
                    .map(clamp_title)
                    .filter(|title| !title.is_empty())
            };
            Some(Entry {
                id,
                custom_title: title("title"),
                derived_title: title("derived"),
                cursor: item.get("cursor").and_then(Value::as_u64).unwrap_or(0) as usize,
            })
        })
        .collect();
    let first_free_id = entries
        .iter()
        .map(|entry| entry.id.saturating_add(1))
        .max()
        .unwrap_or(0);
    let active_id = root
        .get("active")
        .and_then(Value::as_u64)
        .filter(|id| listed_ids.contains(id))
        .or_else(|| entries.first().map(|entry| entry.id))
        .unwrap_or(0);
    Some(Index {
        active_id,
        next_id: root
            .get("next")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            .min(MAX_ID)
            .max(first_free_id),
        entries,
    })
}

pub fn restore_index(contents: Option<&[u8]>, listing: &Listing) -> Index {
    let mut index = contents.and_then(parse_index_bytes).unwrap_or_default();
    let mut listed_ids: HashSet<u64> = index.entries.iter().map(|entry| entry.id).collect();
    let mut orphan_ids: Vec<u64> = collect_note_ids(&listing.readable_names)
        .filter(|id| listed_ids.insert(*id))
        .collect();
    orphan_ids.sort_unstable();
    for id in collect_note_ids(&listing.other_names).chain(orphan_ids.iter().copied()) {
        index.next_id = index.next_id.max(id.saturating_add(1));
    }
    index.entries.extend(orphan_ids.into_iter().map(|id| Entry {
        id,
        custom_title: None,
        derived_title: None,
        cursor: 0,
    }));
    if !listed_ids.contains(&index.active_id) {
        index.active_id = index.entries.first().map_or(0, |entry| entry.id);
    }
    index
}

pub fn collect_note_ids(file_names: &[String]) -> impl Iterator<Item = u64> {
    file_names
        .iter()
        .filter_map(|file_name| parse_note_file_name(file_name))
}

fn parse_index_bytes(bytes: &[u8]) -> Option<Index> {
    parse_index(&String::from_utf8_lossy(bytes))
}

fn merge_index_files(stored_bytes: &[u8], recent_bytes: &[u8]) -> Vec<u8> {
    let Some(stored_index) = parse_index_bytes(stored_bytes) else {
        return recent_bytes.to_vec();
    };
    let Some(mut recent_index) = parse_index_bytes(recent_bytes) else {
        return stored_bytes.to_vec();
    };
    recent_index.entries.retain(has_content);
    let recent_ids: HashSet<u64> = recent_index.entries.iter().map(|entry| entry.id).collect();
    let mut entries = stored_index.entries;
    entries.retain(|entry| !recent_ids.contains(&entry.id));
    entries.extend(recent_index.entries);
    let index = Index {
        active_id: if recent_ids.contains(&recent_index.active_id) {
            recent_index.active_id
        } else {
            stored_index.active_id
        },
        next_id: stored_index.next_id.max(recent_index.next_id),
        entries,
    };
    serialize_index(&index).into_bytes()
}

fn has_content(entry: &Entry) -> bool {
    entry.custom_title.is_some() || entry.derived_title.is_some() || entry.cursor > 0
}

fn merge_note_files(stored_bytes: &[u8], recent_bytes: &[u8]) -> Vec<u8> {
    if stored_bytes == recent_bytes || recent_bytes.is_empty() {
        return stored_bytes.to_vec();
    }
    if stored_bytes.is_empty() {
        return recent_bytes.to_vec();
    }
    [stored_bytes, b"\n\n", recent_bytes].concat()
}

pub fn parse_note(result: io::Result<Option<Vec<u8>>>) -> Content {
    match result {
        Ok(Some(bytes)) if bytes.contains(&0) => Content::Failure,
        Ok(Some(bytes)) => String::from_utf8(bytes).map_or(Content::Failure, Content::Text),
        Ok(None) => Content::Absence,
        Err(error) if error.kind() == io::ErrorKind::FileTooLarge => Content::Overflow,
        Err(_) => Content::Failure,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_listing(readable_names: &[&str], other_names: &[&str]) -> Listing {
        let to_names = |names: &[&str]| names.iter().map(|name| (*name).to_owned()).collect();
        Listing {
            readable_names: to_names(readable_names),
            other_names: to_names(other_names),
        }
    }

    fn make_entry(
        id: u64,
        custom_title: Option<&str>,
        derived_title: Option<&str>,
        cursor: usize,
    ) -> Entry {
        Entry {
            id,
            custom_title: custom_title.map(str::to_owned),
            derived_title: derived_title.map(str::to_owned),
            cursor,
        }
    }

    #[test]
    fn the_title_is_the_first_line_with_text_cut_to_the_limit() {
        let long = "x".repeat(MAX_TITLE_CHARS + 20);
        let cases = [
            ("Shopping\nmilk", Some("Shopping")),
            ("\n  \n   Padded title  \nsecond", Some("Padded title")),
            ("", None),
            (" \n\t\n", None),
            (long.as_str(), Some(&long[..MAX_TITLE_CHARS])),
            ("日本語のメモ\n二行目", Some("日本語のメモ")),
        ];
        for (text, title) in cases {
            assert_eq!(derive_title(text).as_deref(), title, "{text:?}");
        }
        let spaced = format!("{}{}tail", "a".repeat(MAX_TITLE_CHARS - 1), " ");
        assert_eq!(derive_title(&spaced), Some("a".repeat(MAX_TITLE_CHARS - 1)));
    }

    #[test]
    fn the_index_survives_a_round_trip() {
        let index = Index {
            active_id: 4,
            next_id: 9,
            entries: vec![
                make_entry(2, None, Some("Groceries"), 14),
                make_entry(4, Some("Plans \"2027\""), Some("Plans"), 0),
                make_entry(8, None, None, 3),
            ],
        };
        assert_eq!(parse_index(&serialize_index(&index)), Some(index));
    }

    #[test]
    fn an_index_is_repaired_where_it_contradicts_itself() {
        let index = parse_index(
            r#"{"active": 77, "next": 1, "notes": [
                {"id": 5, "cursor": "far"}, {"id": 5, "title": "again"}, {"id": 6, "title": ""}, {"title": "no id"}, 3
            ]}"#,
        )
        .unwrap();
        assert_eq!(
            index,
            Index {
                active_id: 5,
                next_id: 7,
                entries: vec![make_entry(5, None, None, 0), make_entry(6, None, None, 0)],
            }
        );
    }

    #[test]
    fn ids_too_large_to_count_on_are_ignored() {
        let index = parse_index(
            r#"{"active": 1, "next": 18446744073709551615, "notes": [
                {"id": 1}, {"id": 18446744073709551615}
            ]}"#,
        )
        .unwrap();
        assert_eq!(index.entries, vec![make_entry(1, None, None, 0)]);
        assert_eq!(index.next_id, MAX_ID);
        let listing = make_listing(&["18446744073709551615.txt"], &[]);
        assert_eq!(restore_index(None, &listing), Index::default());
    }

    #[test]
    fn text_that_is_not_an_index_is_refused() {
        for text in ["", "not json", "[]", r#"{"notes": 3}"#, r#"{"active": 1}"#] {
            assert_eq!(parse_index(text), None, "{text:?}");
        }
    }

    #[test]
    fn a_missing_or_broken_index_is_rebuilt_from_the_note_files() {
        assert_eq!(restore_index(None, &Listing::default()), Index::default());
        let listing = make_listing(
            &[
                "3.txt",
                "11.txt",
                "7.txt",
                "007.txt",
                "notes.txt",
                "4.txt.tmp",
                "index.json",
            ],
            &[],
        );
        let expected = Index {
            active_id: 3,
            next_id: 12,
            entries: vec![
                make_entry(3, None, None, 0),
                make_entry(7, None, None, 0),
                make_entry(11, None, None, 0),
            ],
        };
        assert_eq!(restore_index(None, &listing), expected);
        assert_eq!(restore_index(Some(b"{ broken"), &listing), expected);
    }

    #[test]
    fn a_note_file_the_index_does_not_list_is_kept() {
        let listed = Index {
            active_id: 2,
            next_id: 3,
            entries: vec![make_entry(2, Some("Kept"), None, 5)],
        };
        let index = restore_index(
            Some(serialize_index(&listed).as_bytes()),
            &make_listing(&["2.txt", "9.txt"], &[]),
        );
        assert_eq!(index.active_id, 2);
        assert_eq!(index.next_id, 10);
        assert_eq!(
            index.entries,
            vec![
                make_entry(2, Some("Kept"), None, 5),
                make_entry(9, None, None, 0)
            ]
        );
    }

    #[test]
    fn a_new_note_never_takes_the_id_of_a_file_that_cannot_be_read() {
        let index = restore_index(None, &make_listing(&["1.txt"], &["14.txt", "2.txt"]));
        assert_eq!(index.entries, vec![make_entry(1, None, None, 0)]);
        assert_eq!(index.next_id, 15);
    }

    #[test]
    fn two_indexes_become_one_with_every_note() {
        let stored_index = Index {
            active_id: 1,
            next_id: 9,
            entries: vec![
                make_entry(1, Some("First"), None, 4),
                make_entry(2, None, Some("Old title"), 0),
            ],
        };
        let recent_index = Index {
            active_id: 3,
            next_id: 4,
            entries: vec![
                make_entry(2, None, Some("New title"), 7),
                make_entry(3, None, None, 2),
            ],
        };
        let (stored_text, recent_text) = (
            serialize_index(&stored_index),
            serialize_index(&recent_index),
        );
        let merged_bytes = merge_index_files(stored_text.as_bytes(), recent_text.as_bytes());
        assert_eq!(
            parse_index_bytes(&merged_bytes),
            Some(Index {
                active_id: 3,
                next_id: 9,
                entries: vec![
                    make_entry(1, Some("First"), None, 4),
                    make_entry(2, None, Some("New title"), 7),
                    make_entry(3, None, None, 2),
                ],
            })
        );
        for (stored_bytes, recent_bytes) in [
            (stored_text.as_bytes(), &b"{ broken"[..]),
            (b"{ broken", stored_text.as_bytes()),
        ] {
            assert_eq!(
                merge_index_files(stored_bytes, recent_bytes),
                stored_text.as_bytes()
            );
        }
    }

    #[test]
    fn the_empty_note_of_a_start_without_a_keyring_is_not_added() {
        let stored_index = Index {
            active_id: 1,
            next_id: 2,
            entries: vec![make_entry(1, None, Some("Kept"), 4)],
        };
        let recent_index = Index {
            active_id: 2,
            next_id: 3,
            entries: vec![make_entry(2, None, None, 0)],
        };
        let merged_bytes = merge_index_files(
            serialize_index(&stored_index).as_bytes(),
            serialize_index(&recent_index).as_bytes(),
        );
        assert_eq!(
            parse_index_bytes(&merged_bytes),
            Some(Index {
                next_id: 3,
                ..stored_index
            })
        );
    }

    #[test]
    fn two_texts_of_one_note_are_both_kept() {
        let cases = [
            ("stored", "recent", "stored\n\nrecent"),
            ("same", "same", "same"),
            ("", "recent", "recent"),
            ("stored", "", "stored"),
        ];
        for (stored_text, recent_text, merged_text) in cases {
            assert_eq!(
                merge_note_files(stored_text.as_bytes(), recent_text.as_bytes()),
                merged_text.as_bytes(),
                "{stored_text:?} {recent_text:?}"
            );
        }
    }

    #[test]
    fn a_note_reads_as_text_or_tells_why_not() {
        let text = "строка\n日本語";
        let cases = [
            (
                Ok(Some(text.as_bytes().to_vec())),
                Content::Text(text.to_owned()),
            ),
            (Ok(None), Content::Absence),
            (Ok(Some(vec![0xff, 0xfe, b'a'])), Content::Failure),
            (Ok(Some(b"before\0after".to_vec())), Content::Failure),
            (Err(io::ErrorKind::FileTooLarge.into()), Content::Overflow),
            (Err(io::ErrorKind::InvalidData.into()), Content::Failure),
            (Err(io::ErrorKind::IsADirectory.into()), Content::Failure),
        ];
        for (result, content) in cases {
            assert_eq!(parse_note(result), content);
        }
    }
}
