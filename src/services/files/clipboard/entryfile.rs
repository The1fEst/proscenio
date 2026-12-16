use hkdf::hmac::{HmacReset, Mac};
use sha2::Sha256;
use std::io;

use super::entry::{
    ContentDigest, Entry, EntryId, StoredContent, parse_metadata, serialize_metadata,
};
use super::mimetypes;
use super::storage::{EntryStorage, SCRATCH_FOLDER};
use super::thumbnail::{self, Thumbnail};
use crate::services::files::encryption::{
    SealedFile, Segment, SegmentReader, SegmentStream, SegmentWriter,
};

pub const PREVIEW_CHARACTERS: usize = 100;

struct DigestedContent {
    content: StoredContent,
    digest: ContentDigest,
}

#[derive(Default)]
pub struct Description {
    pub preview: String,
    pub thumbnail: Thumbnail,
}

pub struct EntryWriter<'a> {
    storage: &'a EntryStorage,
    id: EntryId,
    time_ms: u64,
    clear_count: u64,
    max_bytes: u64,
    writer: SegmentWriter,
    contents: Vec<DigestedContent>,
    stored_bytes: u64,
    digester: HmacReset<Sha256>,
    current_bytes: u64,
}

impl<'a> EntryWriter<'a> {
    pub fn new(
        storage: &'a EntryStorage,
        id: EntryId,
        time_ms: u64,
        clear_count: u64,
        max_bytes: u64,
    ) -> io::Result<Self> {
        Ok(EntryWriter {
            writer: storage.disk.create_segments(&storage.build_name(&id))?,
            storage,
            id,
            time_ms,
            clear_count,
            max_bytes,
            contents: Vec::new(),
            stored_bytes: 0,
            digester: storage.build_digester(),
            current_bytes: 0,
        })
    }

    pub fn begin_content(&mut self) -> io::Result<()> {
        self.digester = self.storage.build_digester();
        self.current_bytes = 0;
        self.writer.begin()
    }

    pub fn has_room_for(&self, byte_count: usize) -> bool {
        self.current_bytes + byte_count as u64 <= self.max_bytes
    }

    pub fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.digester.update(bytes);
        self.current_bytes += bytes.len() as u64;
        self.writer.write(bytes)
    }

    pub fn discard_content(&mut self) -> io::Result<()> {
        self.writer.discard()
    }

    pub fn finish_content(&mut self, mime_types: &[String]) -> io::Result<()> {
        let digest: ContentDigest = self.digester.finalize_reset().into_bytes().into();
        if let Some(equal_content) = self
            .contents
            .iter_mut()
            .find(|content| content.digest == digest)
        {
            equal_content
                .content
                .mime_types
                .extend_from_slice(mime_types);
            return self.writer.discard();
        }
        let is_kept =
            self.current_bytes > 0 && self.stored_bytes + self.current_bytes <= self.max_bytes;
        if !is_kept {
            return self.writer.discard();
        }
        self.stored_bytes += self.current_bytes;
        self.contents.push(DigestedContent {
            content: StoredContent {
                segment: self.writer.finish()?,
                mime_types: mime_types.to_vec(),
            },
            digest,
        });
        Ok(())
    }

    pub fn finish(self, offered_mime_types: &[String]) -> io::Result<Option<PendingEntry>> {
        let description = self.describe()?;
        self.seal(offered_mime_types, description)
    }

    fn describe(&self) -> io::Result<Description> {
        let Some((name, content)) = self.find_primary() else {
            return Ok(Description::default());
        };
        let segment = &content.content.segment;
        if mimetypes::is_image(name) {
            let scratch_path = self
                .storage
                .disk
                .runtime_folder()
                .join(SCRATCH_FOLDER)
                .join(self.id.to_string());
            let thumbnail = thumbnail::create(self.writer.stream(segment)?, &scratch_path)
                .unwrap_or_else(|error| {
                    eprintln!("clipboard thumbnail: {error}");
                    Thumbnail::default()
                });
            return Ok(Description {
                thumbnail,
                ..Description::default()
            });
        }
        if !mimetypes::is_text(name) {
            return Ok(Description::default());
        }
        let mut stream = self.writer.stream(segment)?;
        let start = stream.next_chunk()?.unwrap_or_default();
        Ok(Description {
            preview: build_preview(&String::from_utf8_lossy(start)),
            ..Description::default()
        })
    }

    fn find_primary(&self) -> Option<(&str, &DigestedContent)> {
        let mime_types: Vec<String> = self
            .contents
            .iter()
            .flat_map(|content| content.content.mime_types.iter().cloned())
            .collect();
        let name = mimetypes::find_primary(&mime_types)?;
        self.contents.iter().find_map(|content| {
            let mime_type = content
                .content
                .mime_types
                .iter()
                .find(|other_name| *other_name == name)?;
            Some((mime_type.as_str(), content))
        })
    }

    pub fn seal(
        self,
        offered_mime_types: &[String],
        description: Description,
    ) -> io::Result<Option<PendingEntry>> {
        let Some((_, primary_content)) = self.find_primary() else {
            return Ok(None);
        };
        let Description { preview, thumbnail } = description;
        let digest = primary_content.digest;
        let contents: Vec<StoredContent> = self
            .contents
            .into_iter()
            .map(|content| content.content)
            .collect();
        let thumbnail_bytes = thumbnail.png.as_ref().map_or(0, Vec::len) as u64;
        let mut mime_types: Vec<String> = Vec::new();
        for name in offered_mime_types {
            let is_stored = contents
                .iter()
                .any(|content| content.mime_types.contains(name));
            if is_stored && !mime_types.contains(name) {
                mime_types.push(name.clone());
            }
        }
        let entry = Entry {
            id: self.id,
            time_ms: self.time_ms,
            mime_types,
            size_bytes: self.stored_bytes + thumbnail_bytes,
            preview,
            image_size: thumbnail.image_size,
            has_thumbnail: thumbnail.png.is_some(),
            digest,
        };
        let metadata = serialize_metadata(&entry, &contents);
        Ok(Some(PendingEntry {
            file: self.writer.seal(&metadata)?,
            entry,
            thumbnail_png: thumbnail.png,
            clear_count: self.clear_count,
        }))
    }
}

fn build_preview(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(PREVIEW_CHARACTERS) {
        Some((end, _)) => format!("{}…", &line[..end]),
        None => line,
    }
}

pub struct PendingEntry {
    pub file: SealedFile,
    pub entry: Entry,
    pub thumbnail_png: Option<Vec<u8>>,
    pub clear_count: u64,
}

pub struct EntryReader {
    pub reader: SegmentReader,
    pub entry: Entry,
    pub contents: Vec<StoredContent>,
}

impl EntryReader {
    pub fn new(reader: SegmentReader) -> io::Result<Self> {
        let metadata = reader.read_metadata()?;
        let (entry, contents) = parse_metadata(&metadata).ok_or(io::ErrorKind::InvalidData)?;
        Ok(EntryReader {
            reader,
            entry,
            contents,
        })
    }

    pub fn stream(&self, mime_type: &str) -> io::Result<Option<SegmentStream<'_>>> {
        let segment: Option<&Segment> = self
            .contents
            .iter()
            .find(|content| content.mime_types.iter().any(|name| name == mime_type))
            .map(|content| &content.segment);
        segment
            .map(|segment| self.reader.stream(segment))
            .transpose()
    }
}
