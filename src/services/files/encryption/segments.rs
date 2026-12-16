use std::fs::File;
use std::io;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::disk::{
    STAGING_SUFFIX, create_private_file, prepare_parent, remove_if_present, with_suffix,
};
use crate::platform::security::chunkcipher::{
    CHUNK_BYTES, CHUNK_OVERHEAD_BYTES, ChunkOpener, ChunkSealer, NONCE_PREFIX_BYTES,
};
use crate::platform::security::filecipher::{FileCipher, HEADER_BYTES};

const METADATA_NUMBER: u32 = u32::MAX;
const MAX_METADATA_BYTES: u64 = 1024 * 1024;
const FOOTER_BYTES: u64 = size_of::<u64>() as u64;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Segment {
    pub number: u32,
    pub offset: u64,
    pub length: u64,
}

struct SegmentFile {
    file: File,
    name: String,
    cipher: Option<Arc<FileCipher>>,
}

impl SegmentFile {
    fn build_identity(&self, number: u32) -> String {
        format!("{}#{number}", self.name)
    }

    fn header_bytes(&self) -> u64 {
        self.cipher.as_ref().map_or(0, |_| HEADER_BYTES as u64)
    }

    fn stream(&self, segment: &Segment) -> io::Result<SegmentStream<'_>> {
        let mut position = segment.offset;
        let opener = match &self.cipher {
            Some(cipher) => {
                let mut prefix = [0; NONCE_PREFIX_BYTES];
                self.read_exact(&mut prefix, position)?;
                position += NONCE_PREFIX_BYTES as u64;
                let identity = self.build_identity(segment.number);
                Some(ChunkOpener::new(cipher, &identity, prefix))
            }
            None => None,
        };
        Ok(SegmentStream {
            file: self,
            opener,
            position,
            remaining_bytes: segment.length,
            has_ended: false,
            is_damaged: false,
            buffer: Vec::new(),
        })
    }

    fn read_exact(&self, buffer: &mut [u8], offset: u64) -> io::Result<()> {
        self.file
            .read_exact_at(buffer, offset)
            .map_err(|error| match error.kind() {
                io::ErrorKind::UnexpectedEof | io::ErrorKind::InvalidInput => {
                    io::ErrorKind::InvalidData.into()
                }
                _ => error,
            })
    }
}

pub struct SegmentStream<'a> {
    file: &'a SegmentFile,
    opener: Option<ChunkOpener>,
    position: u64,
    remaining_bytes: u64,
    has_ended: bool,
    is_damaged: bool,
    buffer: Vec<u8>,
}

impl SegmentStream<'_> {
    pub fn next_chunk(&mut self) -> io::Result<Option<&[u8]>> {
        if self.is_damaged {
            return Err(io::ErrorKind::InvalidData.into());
        }
        if self.has_ended {
            return Ok(None);
        }
        let is_last = self.remaining_bytes <= CHUNK_BYTES as u64;
        let length = self.remaining_bytes.min(CHUNK_BYTES as u64) as usize;
        let overhead_bytes = self.opener.as_ref().map_or(0, |_| CHUNK_OVERHEAD_BYTES);
        self.buffer.resize(length + overhead_bytes, 0);
        self.file.read_exact(&mut self.buffer, self.position)?;
        let sealed_bytes = self.buffer.len() as u64;
        if let Some(opener) = &mut self.opener {
            self.is_damaged = true;
            opener.open(&mut self.buffer, is_last)?;
            self.is_damaged = false;
        }
        self.position += sealed_bytes;
        self.remaining_bytes -= length as u64;
        self.has_ended = is_last;
        Ok(Some(&self.buffer))
    }
}

struct StagingFile {
    staging_path: PathBuf,
    path: PathBuf,
}

impl Drop for StagingFile {
    fn drop(&mut self) {
        let _ = remove_if_present(&self.staging_path);
    }
}

struct OpenSegment {
    segment: Segment,
    sealer: Option<ChunkSealer>,
    buffer: Vec<u8>,
}

pub struct SegmentWriter {
    file: SegmentFile,
    staging_file: StagingFile,
    end: u64,
    next_number: u32,
    open_segment: Option<OpenSegment>,
}

impl SegmentWriter {
    pub(super) fn create(
        path: PathBuf,
        name: &str,
        cipher: Option<Arc<FileCipher>>,
    ) -> io::Result<Self> {
        prepare_parent(&path)?;
        let staging_path = with_suffix(&path, STAGING_SUFFIX);
        let file = SegmentFile {
            file: create_private_file(&staging_path)?,
            name: name.to_owned(),
            cipher,
        };
        let staging_file = StagingFile { staging_path, path };
        if let Some(cipher) = &file.cipher {
            file.file.write_all_at(cipher.chunked_header(), 0)?;
        }
        Ok(SegmentWriter {
            end: file.header_bytes(),
            file,
            staging_file,
            next_number: 0,
            open_segment: None,
        })
    }

    pub fn begin(&mut self) -> io::Result<()> {
        self.discard()?;
        let number = self.next_number;
        self.next_number += 1;
        self.begin_numbered(number)
    }

    fn begin_numbered(&mut self, number: u32) -> io::Result<()> {
        let offset = self.end;
        let sealer = match &self.file.cipher {
            Some(cipher) => {
                let sealer = ChunkSealer::new(cipher, &self.file.build_identity(number))?;
                self.file.file.write_all_at(sealer.nonce_prefix(), offset)?;
                self.end += NONCE_PREFIX_BYTES as u64;
                Some(sealer)
            }
            None => None,
        };
        self.open_segment = Some(OpenSegment {
            segment: Segment {
                number,
                offset,
                length: 0,
            },
            sealer,
            buffer: Vec::with_capacity(CHUNK_BYTES + CHUNK_OVERHEAD_BYTES),
        });
        Ok(())
    }

    pub fn write(&mut self, mut bytes: &[u8]) -> io::Result<()> {
        while !bytes.is_empty() {
            let open_segment = self
                .open_segment
                .as_mut()
                .ok_or(io::ErrorKind::InvalidInput)?;
            let free_bytes = CHUNK_BYTES - open_segment.buffer.len();
            if free_bytes == 0 {
                self.write_chunk(false)?;
                continue;
            }
            let (start, rest) = bytes.split_at(free_bytes.min(bytes.len()));
            open_segment.buffer.extend_from_slice(start);
            bytes = rest;
        }
        Ok(())
    }

    pub fn finish(&mut self) -> io::Result<Segment> {
        self.write_chunk(true)?;
        let open_segment = self.open_segment.take();
        Ok(open_segment.ok_or(io::ErrorKind::InvalidInput)?.segment)
    }

    pub fn discard(&mut self) -> io::Result<()> {
        if let Some(open_segment) = self.open_segment.take() {
            self.end = open_segment.segment.offset;
            self.file.file.set_len(self.end)?;
        }
        Ok(())
    }

    pub fn stream(&self, segment: &Segment) -> io::Result<SegmentStream<'_>> {
        self.file.stream(segment)
    }

    pub fn seal(mut self, metadata: &[u8]) -> io::Result<SealedFile> {
        if metadata.len() as u64 > MAX_METADATA_BYTES {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        self.discard()?;
        self.begin_numbered(METADATA_NUMBER)?;
        self.write(metadata)?;
        let segment = self.finish()?;
        let file = &self.file.file;
        file.write_all_at(&segment.offset.to_le_bytes(), self.end)?;
        file.set_len(self.end + FOOTER_BYTES)?;
        file.sync_all()?;
        Ok(SealedFile {
            staging_file: self.staging_file,
        })
    }

    fn write_chunk(&mut self, is_last: bool) -> io::Result<()> {
        let mut open_segment = self
            .open_segment
            .take()
            .ok_or(io::ErrorKind::InvalidInput)?;
        let result = self.append_chunk(&mut open_segment, is_last);
        self.open_segment = Some(open_segment);
        if result.is_err() {
            let _ = self.discard();
        }
        result
    }

    fn append_chunk(&mut self, open_segment: &mut OpenSegment, is_last: bool) -> io::Result<()> {
        let buffer = &mut open_segment.buffer;
        open_segment.segment.length += buffer.len() as u64;
        if let Some(sealer) = &mut open_segment.sealer {
            sealer.seal(buffer, is_last)?;
        }
        self.file.file.write_all_at(buffer, self.end)?;
        self.end += buffer.len() as u64;
        buffer.clear();
        Ok(())
    }
}

pub struct SealedFile {
    staging_file: StagingFile,
}

impl SealedFile {
    pub fn publish(self) -> io::Result<()> {
        let StagingFile { staging_path, path } = &self.staging_file;
        std::fs::rename(staging_path, path)?;
        let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
        File::open(parent)?.sync_all()
    }
}

pub struct SegmentReader {
    file: SegmentFile,
}

impl SegmentReader {
    pub(super) fn open(
        path: &Path,
        name: &str,
        cipher: Option<Arc<FileCipher>>,
    ) -> io::Result<Option<Self>> {
        let file = match File::open(path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            result => result?,
        };
        let file = SegmentFile {
            file,
            name: name.to_owned(),
            cipher,
        };
        if let Some(cipher) = &file.cipher {
            let mut header = [0; HEADER_BYTES];
            file.read_exact(&mut header, 0)?;
            if header != *cipher.chunked_header() {
                return Err(io::ErrorKind::InvalidData.into());
            }
        }
        Ok(Some(SegmentReader { file }))
    }

    pub fn read_metadata(&self) -> io::Result<Vec<u8>> {
        let segment = self.find_metadata()?;
        let mut stream = self.stream(&segment)?;
        let mut metadata = Vec::new();
        while let Some(chunk) = stream.next_chunk()? {
            metadata.extend_from_slice(chunk);
        }
        Ok(metadata)
    }

    pub fn stream(&self, segment: &Segment) -> io::Result<SegmentStream<'_>> {
        self.file.stream(segment)
    }

    fn find_metadata(&self) -> io::Result<Segment> {
        let file_bytes = self.file.file.metadata()?.len();
        let end = file_bytes
            .checked_sub(FOOTER_BYTES)
            .ok_or(io::ErrorKind::InvalidData)?;
        let mut footer = [0; FOOTER_BYTES as usize];
        self.file.read_exact(&mut footer, end)?;
        let offset = u64::from_le_bytes(footer);
        let stored_bytes = end.checked_sub(offset).ok_or(io::ErrorKind::InvalidData)?;
        let length = match self.file.cipher {
            Some(_) => measure_contents(stored_bytes),
            None => Some(stored_bytes),
        };
        Ok(Segment {
            number: METADATA_NUMBER,
            offset,
            length: length
                .filter(|length| *length <= MAX_METADATA_BYTES)
                .ok_or(io::ErrorKind::InvalidData)?,
        })
    }
}

fn measure_contents(sealed_bytes: u64) -> Option<u64> {
    let chunked_bytes = sealed_bytes.checked_sub(NONCE_PREFIX_BYTES as u64)?;
    let chunk_count = chunked_bytes.div_ceil((CHUNK_BYTES + CHUNK_OVERHEAD_BYTES) as u64);
    chunked_bytes.checked_sub(chunk_count * CHUNK_OVERHEAD_BYTES as u64)
}

#[cfg(test)]
mod tests {
    use super::super::disk::Disk;
    use super::super::fakes::ScratchFolder;
    use super::*;
    use crate::platform::security::keysource::Key;

    const NAME: &str = "cache/parts/1";
    const PATH: &str = "cache/parts/1.enc";

    fn build_disk(scratch: &ScratchFolder) -> Disk {
        let cipher = FileCipher::new(Key::from_secret(&[1; 32]).unwrap());
        Disk::new(scratch.folders(), Some(cipher), Arc::default())
    }

    fn write(disk: &Disk, name: &str, contents: &[&[u8]], metadata: &[u8]) -> Vec<Segment> {
        let mut writer = disk.create_segments(name).unwrap();
        let segments = contents
            .iter()
            .map(|bytes| {
                writer.begin().unwrap();
                for part in bytes.chunks(10_007) {
                    writer.write(part).unwrap();
                }
                let segment = writer.finish().unwrap();
                let mut stream = writer.stream(&segment).unwrap();
                let start = stream.next_chunk().unwrap().unwrap();
                assert!(bytes.starts_with(start));
                segment
            })
            .collect();
        writer.seal(metadata).unwrap().publish().unwrap();
        segments
    }

    fn read(reader: &SegmentReader, segment: &Segment) -> io::Result<Vec<u8>> {
        let mut stream = reader.stream(segment)?;
        let mut bytes = Vec::new();
        while let Some(chunk) = stream.next_chunk()? {
            assert!(chunk.len() <= CHUNK_BYTES);
            bytes.extend_from_slice(chunk);
        }
        Ok(bytes)
    }

    fn open(disk: &Disk, name: &str) -> SegmentReader {
        disk.open_segments(name).unwrap().unwrap()
    }

    #[test]
    fn segments_of_every_length_read_back_sealed_and_plain() {
        let contents = [0, 1, CHUNK_BYTES - 1, CHUNK_BYTES, CHUNK_BYTES + 1, 200_000]
            .map(|length| vec![b'x'; length]);
        let contents: Vec<&[u8]> = contents.iter().map(Vec::as_slice).collect();
        let scratch = ScratchFolder::new("segments");
        let disk = build_disk(&scratch);
        for (disk, is_text_visible) in [(disk.clone(), false), (disk.to_plain(), true)] {
            let segments = write(&disk, NAME, &contents, b"the metadata");
            let reader = open(&disk, NAME);
            assert_eq!(reader.read_metadata().unwrap(), b"the metadata");
            for (segment, bytes) in segments.iter().zip(&contents) {
                assert_eq!(segment.length, bytes.len() as u64);
                assert_eq!(read(&reader, segment).unwrap(), *bytes);
            }
            assert_eq!(scratch.contains_text("the metadata"), is_text_visible);
        }
        assert_eq!(scratch.list_files(), ["cache/parts/1", PATH]);
        assert!(disk.open_segments("cache/parts/2").unwrap().is_none());
    }

    #[test]
    fn a_discarded_segment_leaves_nothing_behind() {
        let scratch = ScratchFolder::new("discarded-segment");
        let disk = build_disk(&scratch);
        let mut writer = disk.create_segments(NAME).unwrap();
        writer.begin().unwrap();
        writer.write(&[1; 200_000]).unwrap();
        writer.discard().unwrap();
        writer.begin().unwrap();
        writer.write(b"kept").unwrap();
        let segment = writer.finish().unwrap();
        writer.seal(b"").unwrap().publish().unwrap();
        assert_eq!(segment.number, 1, "a number is never used twice");
        assert_eq!(read(&open(&disk, NAME), &segment).unwrap(), b"kept");
        assert!(scratch.read(PATH).len() < 200);
    }

    #[test]
    fn a_segment_ends_with_a_failed_write_and_the_next_one_is_whole() {
        let scratch = ScratchFolder::new("failed-write");
        let disk = build_disk(&scratch);
        let mut writer = disk.create_segments(NAME).unwrap();
        writer.begin().unwrap();
        writer.write(&[1; 2 * CHUNK_BYTES]).unwrap();
        let read_only_file = File::open(scratch.path("cache/parts/1.enc.tmp")).unwrap();
        let file = std::mem::replace(&mut writer.file.file, read_only_file);
        assert!(writer.write(b"x").is_err());
        writer.file.file = file;
        assert!(writer.write(b"x").is_err() && writer.finish().is_err());
        assert_eq!(writer.end, HEADER_BYTES as u64);

        writer.file.file.set_len(300_000).unwrap();
        writer.begin().unwrap();
        writer.write(b"whole").unwrap();
        let segment = writer.finish().unwrap();
        writer.seal(b"metadata").unwrap().publish().unwrap();
        let reader = open(&disk, NAME);
        assert_eq!(read(&reader, &segment).unwrap(), b"whole");
        assert_eq!(reader.read_metadata().unwrap(), b"metadata");
    }

    #[test]
    fn metadata_too_large_to_read_is_not_written() {
        let scratch = ScratchFolder::new("large-metadata");
        let disk = build_disk(&scratch);
        let seal = |length: u64| {
            let writer = disk.create_segments(NAME).unwrap();
            writer.seal(&vec![b'x'; length as usize])
        };
        seal(MAX_METADATA_BYTES).unwrap().publish().unwrap();
        let metadata = open(&disk, NAME).read_metadata().unwrap();
        assert_eq!(metadata.len() as u64, MAX_METADATA_BYTES);
        assert!(seal(MAX_METADATA_BYTES + 1).is_err());
    }

    #[test]
    fn an_unpublished_file_is_removed() {
        let scratch = ScratchFolder::new("unpublished");
        let disk = build_disk(&scratch);
        let mut writer = disk.create_segments(NAME).unwrap();
        writer.begin().unwrap();
        assert_eq!(scratch.list_files(), ["cache/parts/1.enc.tmp"]);
        drop(writer);
        drop(disk.create_segments(NAME).unwrap().seal(b"").unwrap());
        assert!(scratch.list_files().is_empty());
    }

    #[test]
    fn tampering_is_detected_before_a_chunk_is_handed_out() {
        let scratch = ScratchFolder::new("tampered-segments");
        let disk = build_disk(&scratch);
        let contents: [Vec<u8>; 2] = [1, 2].map(|byte| vec![byte; 3 * CHUNK_BYTES]);
        let segments = write(&disk, NAME, &[&contents[0], &contents[1]], b"metadata");
        let sealed_bytes = scratch.read(PATH);
        let find_chunk = |segment: usize, index: usize| {
            let sealed_chunk_bytes = CHUNK_BYTES + CHUNK_OVERHEAD_BYTES;
            let start =
                segments[segment].offset as usize + NONCE_PREFIX_BYTES + index * sealed_chunk_bytes;
            start..start + sealed_chunk_bytes
        };
        let copy_range = |bytes: &mut [u8], source: std::ops::Range<usize>, target_start: usize| {
            let length = source.len();
            bytes[target_start..target_start + length].copy_from_slice(&sealed_bytes[source]);
        };
        let count_good_chunks = |bytes: &[u8]| {
            scratch.write(PATH, bytes);
            let reader = open(&disk, NAME);
            let mut stream = reader.stream(&segments[0]).unwrap();
            for count in 0.. {
                match stream.next_chunk() {
                    Ok(Some(chunk)) => assert_eq!(chunk, &contents[0][..CHUNK_BYTES]),
                    Ok(None) => return (count, None),
                    Err(error) => {
                        assert!(stream.next_chunk().is_err());
                        return (count, Some(error.kind()));
                    }
                }
            }
            unreachable!()
        };
        let damage_error = Some(io::ErrorKind::InvalidData);
        assert_eq!(count_good_chunks(&sealed_bytes), (3, None));

        let mut reordered_bytes = sealed_bytes.clone();
        copy_range(
            &mut reordered_bytes,
            find_chunk(0, 1),
            find_chunk(0, 0).start,
        );
        copy_range(
            &mut reordered_bytes,
            find_chunk(0, 0),
            find_chunk(0, 1).start,
        );
        assert_eq!(count_good_chunks(&reordered_bytes), (0, damage_error));

        let mut swapped_bytes = sealed_bytes.clone();
        copy_range(&mut swapped_bytes, find_chunk(1, 1), find_chunk(0, 1).start);
        assert_eq!(count_good_chunks(&swapped_bytes), (1, damage_error));

        let mut swapped_segments = sealed_bytes.clone();
        let [first_offset, second_offset] = [0, 1].map(|index| segments[index].offset as usize);
        copy_range(
            &mut swapped_segments,
            second_offset..second_offset + (second_offset - first_offset),
            first_offset,
        );
        assert_eq!(count_good_chunks(&swapped_segments), (0, damage_error));

        let truncated_bytes = &sealed_bytes[..find_chunk(0, 2).start];
        assert_eq!(count_good_chunks(truncated_bytes), (2, damage_error));
        let reader = open(&disk, NAME);
        assert_eq!(
            reader.read_metadata().unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        let shortened_segment = Segment {
            length: 2 * CHUNK_BYTES as u64,
            ..segments[0]
        };
        scratch.write(PATH, &sealed_bytes);
        let unreachable_segment = Segment {
            offset: u64::MAX,
            ..segments[0]
        };
        for segment in [shortened_segment, unreachable_segment] {
            let error = read(&open(&disk, NAME), &segment).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        }
    }

    #[test]
    fn a_changed_footer_or_a_file_under_another_name_is_refused() {
        let scratch = ScratchFolder::new("swapped-segments");
        let disk = build_disk(&scratch);
        write(&disk, NAME, &[b"one"], b"metadata");
        write(&disk, "cache/parts/2", &[b"two"], b"metadata");
        let sealed_bytes = scratch.read(PATH);
        scratch.write("cache/parts/2.enc", &sealed_bytes);
        let read_metadata_error = |name: &str| {
            let error = open(&disk, name).read_metadata().unwrap_err();
            error.kind()
        };
        assert_eq!(
            read_metadata_error("cache/parts/2"),
            io::ErrorKind::InvalidData
        );
        for offset in [0, 17, 18, sealed_bytes.len() as u64, u64::MAX] {
            let mut tampered_bytes = sealed_bytes.clone();
            let footer_start = tampered_bytes.len() - FOOTER_BYTES as usize;
            tampered_bytes[footer_start..].copy_from_slice(&offset.to_le_bytes());
            scratch.write(PATH, &tampered_bytes);
            assert_eq!(read_metadata_error(NAME), io::ErrorKind::InvalidData);
        }
        for length in 0..HEADER_BYTES + FOOTER_BYTES as usize {
            scratch.write(PATH, &sealed_bytes[..length]);
            let is_refused = match disk.open_segments(NAME) {
                Ok(reader) => reader.unwrap().read_metadata().is_err(),
                Err(error) => error.kind() == io::ErrorKind::InvalidData,
            };
            assert!(is_refused, "{length}");
        }
    }
}
