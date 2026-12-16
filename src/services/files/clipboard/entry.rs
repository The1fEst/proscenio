use serde_json::{Value, json};
use std::fmt;
use std::io;

use super::mimetypes;
use crate::services::files::encryption::Segment;

const ID_BYTES: usize = 16;
const DIGEST_BYTES: usize = 32;

pub type ContentDigest = [u8; DIGEST_BYTES];

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct EntryId(String);

impl EntryId {
    pub fn generate() -> io::Result<Self> {
        let mut bytes = [0; ID_BYTES];
        getrandom::fill(&mut bytes).map_err(io::Error::other)?;
        Ok(EntryId(format_hex(&bytes)))
    }

    pub fn parse(text: &str) -> Option<Self> {
        let is_valid = text.len() == 2 * ID_BYTES
            && text
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
        is_valid.then(|| EntryId(text.to_owned()))
    }
}

impl fmt::Display for EntryId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub id: EntryId,
    pub time_ms: u64,
    pub mime_types: Vec<String>,
    pub size_bytes: u64,
    pub preview: String,
    pub image_size: Option<(u32, u32)>,
    pub has_thumbnail: bool,
    pub digest: ContentDigest,
}

impl Entry {
    pub fn is_image(&self) -> bool {
        self.image_size.is_some()
    }

    pub fn label(&self) -> String {
        if !self.preview.is_empty() {
            return self.preview.clone();
        }
        let mime_type = mimetypes::find_primary(&self.mime_types).unwrap_or_default();
        match self.image_size {
            Some((width, height)) => {
                let format = mime_type.trim_start_matches("image/");
                format!("{format} {width}x{height}")
            }
            None => mime_type.to_owned(),
        }
    }

    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id.0,
            "time": self.time_ms,
            "types": self.mime_types,
            "size": self.size_bytes,
            "preview": self.preview,
            "imageSize": self.image_size.map(|(width, height)| [width, height]),
            "hasThumbnail": self.has_thumbnail,
            "digest": format_hex(&self.digest),
        })
    }

    pub fn from_json(value: &Value) -> Option<Self> {
        let image_size = match &value["imageSize"] {
            Value::Null => None,
            size => Some((parse_u32(&size[0])?, parse_u32(&size[1])?)),
        };
        Some(Entry {
            id: EntryId::parse(value["id"].as_str()?)?,
            time_ms: value["time"].as_u64()?,
            mime_types: parse_strings(&value["types"])?,
            size_bytes: value["size"].as_u64()?,
            preview: value["preview"].as_str()?.to_owned(),
            image_size,
            has_thumbnail: value["hasThumbnail"].as_bool()?,
            digest: parse_digest(value["digest"].as_str()?)?,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct StoredContent {
    pub segment: Segment,
    pub mime_types: Vec<String>,
}

pub fn serialize_metadata(entry: &Entry, contents: &[StoredContent]) -> Vec<u8> {
    let contents: Vec<Value> = contents
        .iter()
        .map(|content| {
            json!({
                "number": content.segment.number,
                "offset": content.segment.offset,
                "length": content.segment.length,
                "types": content.mime_types,
            })
        })
        .collect();
    json!({ "entry": entry.to_json(), "contents": contents })
        .to_string()
        .into_bytes()
}

pub fn parse_metadata(bytes: &[u8]) -> Option<(Entry, Vec<StoredContent>)> {
    let value: Value = serde_json::from_slice(bytes).ok()?;
    let contents = value["contents"]
        .as_array()?
        .iter()
        .map(|content| {
            Some(StoredContent {
                segment: Segment {
                    number: parse_u32(&content["number"])?,
                    offset: content["offset"].as_u64()?,
                    length: content["length"].as_u64()?,
                },
                mime_types: parse_strings(&content["types"])?,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    Some((Entry::from_json(&value["entry"])?, contents))
}

fn parse_u32(value: &Value) -> Option<u32> {
    value.as_u64()?.try_into().ok()
}

fn parse_strings(value: &Value) -> Option<Vec<String>> {
    value
        .as_array()?
        .iter()
        .map(|item| item.as_str().map(str::to_owned))
        .collect()
}

fn format_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn parse_digest(text: &str) -> Option<ContentDigest> {
    if text.len() != 2 * DIGEST_BYTES || !text.is_ascii() {
        return None;
    }
    let mut digest = [0; DIGEST_BYTES];
    for (index, byte) in digest.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[2 * index..2 * index + 2], 16).ok()?;
    }
    Some(digest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metadata_survives_a_round_trip_and_damage_is_refused() {
        let entry = Entry {
            id: EntryId::generate().unwrap(),
            time_ms: 1_700_000_000_000,
            mime_types: vec!["image/png".to_owned(), "text/html".to_owned()],
            size_bytes: 12,
            preview: "line \"one\"\n".to_owned(),
            image_size: Some((640, 480)),
            has_thumbnail: true,
            digest: [0xa5; DIGEST_BYTES],
        };
        let contents = vec![StoredContent {
            segment: Segment {
                number: 3,
                offset: 17,
                length: 12,
            },
            mime_types: vec!["image/png".to_owned()],
        }];
        let metadata = serialize_metadata(&entry, &contents);
        assert_eq!(parse_metadata(&metadata), Some((entry.clone(), contents)));
        assert_eq!(parse_metadata(&metadata[1..]), None);
        assert_eq!(parse_metadata(b"{}"), None);
    }

    #[test]
    fn only_generated_ids_are_taken_for_ids() {
        let id = EntryId::generate().unwrap();
        assert_eq!(EntryId::parse(&id.to_string()), Some(id.clone()));
        assert_ne!(EntryId::generate().unwrap(), id);
        let foreign_names = [
            "",
            "index.json",
            "../0123456789abcdef0123456789abc",
            "0123456789ABCDEF0123456789ABCDEF",
        ];
        for name in foreign_names {
            assert_eq!(EntryId::parse(name), None, "{name}");
        }
    }
}
