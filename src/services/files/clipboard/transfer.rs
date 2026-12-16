use gtk4::glib::IOCondition;
use std::fs::File;
use std::io::{self, PipeReader, PipeWriter, Read, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::time::{Duration, Instant};

use super::entry::EntryId;
use super::entryfile::EntryWriter;
use super::mimetypes;
use super::storage::{EntryStorage, report};
use crate::platform::system::poll;
use crate::services::files::encryption::SegmentStream;

const READ_BYTES: usize = 64 * 1024;
// PIPE_BUF: a pipe that polls as writable takes this much without blocking, and no more is guaranteed.
const WRITE_BYTES: usize = 4096;

const RUNNING: u8 = 0;
const SOURCE_GONE: u8 = 1;
const REPLACED: u8 = 2;

#[derive(Clone, Copy)]
pub struct Timeouts {
    pub inactivity: Duration,
    pub capture: Duration,
    pub paste_inactivity: Duration,
}

pub struct StopSender {
    state: Arc<AtomicU8>,
    _writer: PipeWriter,
}

impl StopSender {
    pub fn keep_finished(self) {
        self.state.store(SOURCE_GONE, Ordering::SeqCst);
    }
}

impl Drop for StopSender {
    fn drop(&mut self) {
        let _ = self
            .state
            .compare_exchange(RUNNING, REPLACED, Ordering::SeqCst, Ordering::SeqCst);
    }
}

pub struct StopReceiver {
    state: Arc<AtomicU8>,
    reader: PipeReader,
    permission: Arc<AtomicBool>,
}

impl StopReceiver {
    fn is_replaced(&self) -> bool {
        self.state.load(Ordering::SeqCst) == REPLACED || !self.is_permitted()
    }

    fn is_permitted(&self) -> bool {
        self.permission.load(Ordering::SeqCst)
    }
}

pub fn create_stop_signal(permission: Arc<AtomicBool>) -> io::Result<(StopSender, StopReceiver)> {
    let (reader, writer) = io::pipe()?;
    let state = Arc::new(AtomicU8::new(RUNNING));
    Ok((
        StopSender {
            state: state.clone(),
            _writer: writer,
        },
        StopReceiver {
            state,
            reader,
            permission,
        },
    ))
}

#[derive(Debug, PartialEq)]
enum ReadResult {
    Complete,
    TooLarge,
    Failed,
    Stopped,
}

pub fn capture(
    offered_mime_types: &[String],
    request: impl Fn(&str) -> io::Result<PipeReader>,
    stop: &StopReceiver,
    storage: &EntryStorage,
    timeouts: &Timeouts,
) -> io::Result<Option<EntryId>> {
    if stop.is_replaced() {
        return Ok(None);
    }
    let deadline = Instant::now() + timeouts.capture;
    let mime_types = mimetypes::plan_requests(offered_mime_types);
    let clear_count = storage.clear_count();
    // The storage may be busy for longer than the source lives.
    let mut first_reader = mime_types.first().map(|name| request(name));
    let mut writer = storage.create_entry(clear_count)?;
    let mut buffer = vec![0; READ_BYTES];
    for name in mime_types {
        if stop.is_replaced() {
            return Ok(None);
        }
        if Instant::now() >= deadline {
            break;
        }
        let reader = first_reader.take().unwrap_or_else(|| request(name));
        let result = reader.and_then(|reader| {
            let timeout = timeouts.inactivity;
            read_content(
                name,
                reader,
                stop,
                &mut writer,
                &mut buffer,
                timeout,
                deadline,
            )
        });
        match report(result) {
            Some(ReadResult::Stopped) if stop.is_replaced() => return Ok(None),
            Some(ReadResult::Stopped) | None => break,
            Some(_) => {}
        }
    }
    drop(buffer);
    let Some(pending_entry) = writer.finish(offered_mime_types)? else {
        return Ok(None);
    };
    let id = pending_entry.entry.id.clone();
    let is_stored = storage.insert_if(pending_entry, || stop.is_permitted())?;
    Ok(is_stored.then_some(id))
}

fn read_content(
    mime_type: &str,
    reader: PipeReader,
    stop: &StopReceiver,
    writer: &mut EntryWriter<'_>,
    buffer: &mut [u8],
    inactivity_timeout: Duration,
    deadline: Instant,
) -> io::Result<ReadResult> {
    writer.begin_content()?;
    let result = transfer_content(reader, stop, writer, buffer, inactivity_timeout, deadline)?;
    match result {
        ReadResult::Complete => writer.finish_content(&[mime_type.to_owned()])?,
        _ => writer.discard_content()?,
    }
    Ok(result)
}

fn transfer_content(
    mut reader: PipeReader,
    stop: &StopReceiver,
    writer: &mut EntryWriter<'_>,
    buffer: &mut [u8],
    inactivity_timeout: Duration,
    deadline: Instant,
) -> io::Result<ReadResult> {
    loop {
        let remaining_time = deadline.saturating_duration_since(Instant::now());
        if remaining_time.is_zero() {
            return Ok(ReadResult::Failed);
        }
        let [is_stopped, is_readable] = poll::wait_until_ready(
            [&stop.reader, &reader].map(|reader| (reader.as_fd(), IOCondition::IN)),
            inactivity_timeout.min(remaining_time),
        )?;
        if is_stopped && (stop.is_replaced() || !is_readable) {
            return Ok(ReadResult::Stopped);
        }
        if !is_readable {
            return Ok(ReadResult::Failed);
        }
        let length = match reader.read(buffer) {
            Ok(0) => return Ok(ReadResult::Complete),
            Ok(length) => length,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return Ok(ReadResult::Failed),
        };
        if !writer.has_room_for(length) {
            return Ok(ReadResult::TooLarge);
        }
        writer.write(&buffer[..length])?;
    }
}

pub fn paste(
    mut stream: SegmentStream<'_>,
    destination: OwnedFd,
    inactivity_timeout: Duration,
) -> io::Result<()> {
    let mut destination = File::from(destination);
    while let Some(chunk) = stream.next_chunk()? {
        let mut bytes = chunk;
        while !bytes.is_empty() {
            let [is_writable] = poll::wait_until_ready(
                [(destination.as_fd(), IOCondition::OUT)],
                inactivity_timeout,
            )?;
            if !is_writable {
                return Err(io::ErrorKind::TimedOut.into());
            }
            match destination.write(&bytes[..bytes.len().min(WRITE_BYTES)]) {
                Ok(length) => bytes = &bytes[length..],
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
                    ) => {}
                Err(error) => return Err(error),
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::allocations::measure_peak_bytes;
    use super::super::entryfile::EntryReader;
    use super::super::index::Limits;
    use super::super::storage::tests::{ROOMY_LIMITS, build_storage, lock_index, read};
    use super::*;
    use crate::services::files::encryption::fakes::ScratchFolder;
    use std::cell::{Cell, RefCell};

    const LONG_TIMEOUTS: Timeouts = Timeouts {
        inactivity: Duration::from_secs(60),
        capture: Duration::from_secs(60),
        paste_inactivity: Duration::from_secs(60),
    };

    fn to_mime_types(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    fn send(bytes: Vec<u8>) -> io::Result<PipeReader> {
        let (reader, mut writer) = io::pipe()?;
        std::thread::spawn(move || writer.write_all(&bytes));
        Ok(reader)
    }

    fn send_endlessly() -> io::Result<PipeReader> {
        let (reader, mut writer) = io::pipe()?;
        std::thread::spawn(move || while writer.write_all(b"x").is_ok() {});
        Ok(reader)
    }

    fn capture_bytes(storage: &EntryStorage, name: &str, bytes: Vec<u8>) -> Option<EntryId> {
        let (_stop_sender, stop_receiver) =
            create_stop_signal(Arc::new(AtomicBool::new(true))).unwrap();
        let bytes = RefCell::new(Some(bytes));
        let request = |_: &str| send(bytes.take().unwrap());
        capture(
            &to_mime_types(&[name]),
            request,
            &stop_receiver,
            storage,
            &LONG_TIMEOUTS,
        )
        .unwrap()
    }

    #[test]
    fn a_source_that_never_writes_loses_only_that_type() {
        let scratch = ScratchFolder::new("clipboard-stalled");
        let storage = build_storage(&scratch, ROOMY_LIMITS);
        let (_stop_sender, stop_receiver) =
            create_stop_signal(Arc::new(AtomicBool::new(true))).unwrap();
        let (silent_reader, mut silent_writer) = io::pipe().unwrap();
        silent_writer.write_all(b"half").unwrap();
        let silent_reader = RefCell::new(Some(silent_reader));
        let (html_reader, mut html_writer) = io::pipe().unwrap();
        html_writer.write_all(b"<b>").unwrap();
        drop(html_writer);
        let html_reader = RefCell::new(Some(html_reader));
        let id = capture(
            &to_mime_types(&["text/plain", "text/html"]),
            |name| match name {
                "text/plain" => Ok(silent_reader.take().unwrap()),
                _ => Ok(html_reader.take().unwrap()),
            },
            &stop_receiver,
            &storage,
            &Timeouts {
                inactivity: Duration::from_millis(20),
                ..LONG_TIMEOUTS
            },
        );
        let id = id.unwrap().unwrap();
        assert_eq!(read(&storage, &id, "text/plain"), None);
        assert_eq!(read(&storage, &id, "text/html").unwrap(), b"<b>");
        assert!(silent_writer.write_all(b"more").is_err());
    }

    #[test]
    fn a_source_that_never_ends_is_left_at_the_deadline() {
        let scratch = ScratchFolder::new("clipboard-endless");
        let storage = build_storage(&scratch, ROOMY_LIMITS);
        let (_stop_sender, stop_receiver) =
            create_stop_signal(Arc::new(AtomicBool::new(true))).unwrap();
        let id = capture(
            &to_mime_types(&["text/plain", "text/html"]),
            |_| send_endlessly(),
            &stop_receiver,
            &storage,
            &Timeouts {
                capture: Duration::from_millis(20),
                ..LONG_TIMEOUTS
            },
        );
        assert_eq!(id.unwrap(), None);
        assert!(scratch.list_files().is_empty());
    }

    #[test]
    fn nothing_more_is_read_or_stored_once_the_permission_is_gone() {
        let scratch = ScratchFolder::new("clipboard-forbidden");
        let storage = build_storage(&scratch, ROOMY_LIMITS);
        for names in [&["text/plain"][..], &["text/plain", "text/html"]] {
            let permission = Arc::new(AtomicBool::new(true));
            let (_stop_sender, stop_receiver) = create_stop_signal(permission.clone()).unwrap();
            let request_count = Cell::new(0);
            let request = |_: &str| {
                request_count.set(request_count.get() + 1);
                let (reader, mut writer) = io::pipe()?;
                let permission = permission.clone();
                std::thread::spawn(move || {
                    if writer.write_all(&vec![b'a'; 1 << 20]).is_ok() {
                        permission.store(false, Ordering::SeqCst);
                    }
                });
                Ok(reader)
            };
            let id = capture(
                &to_mime_types(names),
                request,
                &stop_receiver,
                &storage,
                &LONG_TIMEOUTS,
            );
            assert_eq!(id.unwrap(), None);
            assert_eq!(request_count.get(), 1);
            assert!(scratch.list_files().is_empty());
        }
    }

    #[test]
    fn a_replaced_selection_is_dropped_and_a_lost_one_keeps_what_is_complete() {
        for is_lost in [false, true] {
            let scratch = ScratchFolder::new("clipboard-stopped");
            let storage = build_storage(&scratch, ROOMY_LIMITS);
            let (stop_sender, stop_receiver) =
                create_stop_signal(Arc::new(AtomicBool::new(true))).unwrap();
            let stop_sender = RefCell::new(Some(stop_sender));
            let (silent_reader, _silent_writer) = io::pipe().unwrap();
            let silent_reader = RefCell::new(Some(silent_reader));
            let request = |name: &str| {
                if name == "text/plain" {
                    return send(b"complete".to_vec());
                }
                let stop_sender = stop_sender.take().unwrap();
                if is_lost {
                    stop_sender.keep_finished();
                }
                Ok(silent_reader.take().unwrap())
            };
            let mime_types = to_mime_types(&["text/plain", "text/html", "image/png"]);
            let id = capture(
                &mime_types,
                request,
                &stop_receiver,
                &storage,
                &LONG_TIMEOUTS,
            )
            .unwrap();
            assert_eq!(id.is_some(), is_lost);
            let entries = storage.list().unwrap();
            if is_lost {
                assert_eq!(entries[0].mime_types, ["text/plain"]);
            } else {
                assert!(entries.is_empty() && scratch.list_files().is_empty());
            }
        }
    }

    #[test]
    fn a_copy_waiting_for_the_storage_while_it_is_cleared_stays_out() {
        let scratch = ScratchFolder::new("clipboard-cleared");
        let storage = build_storage(&scratch, ROOMY_LIMITS);
        let (_stop_sender, stop_receiver) =
            create_stop_signal(Arc::new(AtomicBool::new(true))).unwrap();
        let request = |_: &str| {
            storage.clear().unwrap();
            send(b"text".to_vec())
        };
        let mime_types = to_mime_types(&["text/plain"]);
        let id = capture(
            &mime_types,
            request,
            &stop_receiver,
            &storage,
            &LONG_TIMEOUTS,
        );
        assert_eq!(id.unwrap(), None);
        assert!(storage.list().unwrap().is_empty());
    }

    #[test]
    fn a_copy_replaced_before_its_capture_began_is_not_requested() {
        let scratch = ScratchFolder::new("clipboard-outdated");
        let storage = build_storage(&scratch, ROOMY_LIMITS);
        let (stop_sender, stop_receiver) =
            create_stop_signal(Arc::new(AtomicBool::new(true))).unwrap();
        drop(stop_sender);
        let request = |_: &str| panic!("an outdated copy is requested");
        let mime_types = to_mime_types(&["text/plain"]);
        let id = capture(
            &mime_types,
            request,
            &stop_receiver,
            &storage,
            &LONG_TIMEOUTS,
        );
        assert_eq!(id.unwrap(), None);
    }

    #[test]
    fn the_first_type_is_requested_while_the_storage_is_busy() {
        let scratch = ScratchFolder::new("clipboard-busy");
        let storage = build_storage(&scratch, ROOMY_LIMITS);
        let (_stop_sender, stop_receiver) =
            create_stop_signal(Arc::new(AtomicBool::new(true))).unwrap();
        let (name_sender, name_receiver) = std::sync::mpsc::channel();
        let request = move |name: &str| {
            name_sender.send(name.to_owned()).unwrap();
            send(b"text".to_vec())
        };
        let mime_types = to_mime_types(&["text/plain"]);
        let id = std::thread::scope(|scope| {
            let guard = lock_index(&storage);
            let capture = scope.spawn(|| {
                capture(
                    &mime_types,
                    request,
                    &stop_receiver,
                    &storage,
                    &LONG_TIMEOUTS,
                )
            });
            let name = name_receiver.recv_timeout(Duration::from_secs(10));
            drop(guard);
            assert_eq!(name.as_deref(), Ok("text/plain"));
            capture.join().unwrap()
        });
        assert!(id.unwrap().is_some());
    }

    #[test]
    fn an_error_in_one_type_keeps_the_ones_before_it() {
        let scratch = ScratchFolder::new("clipboard-partial");
        let storage = build_storage(&scratch, ROOMY_LIMITS);
        let (_stop_sender, stop_receiver) =
            create_stop_signal(Arc::new(AtomicBool::new(true))).unwrap();
        let request = |name: &str| match name {
            "text/plain" => send(b"complete".to_vec()),
            _ => Err(io::ErrorKind::StorageFull.into()),
        };
        let mime_types = to_mime_types(&["text/plain", "image/png"]);
        let id = capture(
            &mime_types,
            request,
            &stop_receiver,
            &storage,
            &LONG_TIMEOUTS,
        );
        assert!(id.unwrap().is_some());
        assert_eq!(storage.list().unwrap()[0].mime_types, ["text/plain"]);
    }

    #[test]
    fn content_that_arrived_before_its_source_was_gone_is_kept() {
        let scratch = ScratchFolder::new("clipboard-drained");
        let storage = build_storage(&scratch, ROOMY_LIMITS);
        let (stop_sender, stop_receiver) =
            create_stop_signal(Arc::new(AtomicBool::new(true))).unwrap();
        let stop_sender = RefCell::new(Some(stop_sender));
        let request = |_: &str| {
            let (reader, mut writer) = io::pipe()?;
            writer.write_all(b"complete")?;
            if let Some(stop_sender) = stop_sender.take() {
                stop_sender.keep_finished();
            }
            Ok(reader)
        };
        let mime_types = to_mime_types(&["text/plain"]);
        let id = capture(
            &mime_types,
            request,
            &stop_receiver,
            &storage,
            &LONG_TIMEOUTS,
        );
        let id = id.unwrap().unwrap();
        assert_eq!(read(&storage, &id, "text/plain").unwrap(), b"complete");
    }

    #[test]
    fn a_type_over_the_limit_is_left_out_and_equal_ones_count_once() {
        let scratch = ScratchFolder::new("clipboard-oversized");
        let limits = Limits {
            entry_bytes: 100_000,
            ..ROOMY_LIMITS
        };
        let storage = build_storage(&scratch, limits);
        let (_stop_sender, stop_receiver) =
            create_stop_signal(Arc::new(AtomicBool::new(true))).unwrap();
        let request = |name: &str| match name {
            "image/png" => send_endlessly(),
            "image/bmp" => send(vec![2; 30_000]),
            "image/tiff" => send(vec![4; 10_000]),
            _ => send(vec![b'x'; 80_000]),
        };
        let mime_types = to_mime_types(&[
            "text/plain",
            "image/png",
            "image/bmp",
            "image/tiff",
            "UTF8_STRING",
        ]);
        let id = capture(
            &mime_types,
            request,
            &stop_receiver,
            &storage,
            &LONG_TIMEOUTS,
        )
        .unwrap();
        assert!(id.is_some());
        let [entry] = storage.list().unwrap().try_into().unwrap();
        assert_eq!(
            entry.mime_types,
            ["text/plain", "image/tiff", "UTF8_STRING"]
        );
        assert_eq!(entry.size_bytes, 90_000);
        assert_eq!(capture_bytes(&storage, "a/b", vec![3; 100_001]), None);
    }

    fn open(storage: &EntryStorage, id: &EntryId) -> EntryReader {
        storage.open_entry(id).unwrap().unwrap()
    }

    #[test]
    fn a_large_copy_passes_through_small_buffers_in_both_directions() {
        const LARGE_BYTES: usize = 8 * 1024 * 1024;
        const BUFFER_BYTES: usize = 512 * 1024;
        let scratch = ScratchFolder::new("clipboard-large");
        let storage = build_storage(&scratch, ROOMY_LIMITS);
        let bytes: Vec<u8> = (0..LARGE_BYTES).map(|index| (index / 251) as u8).collect();
        let (source_reader, mut source_writer) = io::pipe().unwrap();
        let (paste_reader, paste_writer) = io::pipe().unwrap();
        let source_bytes = bytes.clone();
        std::thread::spawn(move || source_writer.write_all(&source_bytes));
        let receiver = std::thread::spawn(move || {
            let mut pasted_bytes = Vec::new();
            (&paste_reader).read_to_end(&mut pasted_bytes).unwrap();
            pasted_bytes
        });

        let (_stop_sender, stop_receiver) =
            create_stop_signal(Arc::new(AtomicBool::new(true))).unwrap();
        let source_reader = RefCell::new(Some(source_reader));
        let mime_types = to_mime_types(&["application/x-large"]);
        let mut id = None;
        let peak_bytes = measure_peak_bytes(|| {
            let request = |_: &str| Ok(source_reader.take().unwrap());
            id = capture(
                &mime_types,
                request,
                &stop_receiver,
                &storage,
                &LONG_TIMEOUTS,
            )
            .unwrap();
        });
        assert!(peak_bytes < BUFFER_BYTES, "{peak_bytes}");
        let reader = open(&storage, &id.unwrap());
        let peak_bytes = measure_peak_bytes(|| {
            let stream = reader.stream(&mime_types[0]).unwrap().unwrap();
            paste(stream, paste_writer.into(), LONG_TIMEOUTS.paste_inactivity).unwrap();
        });
        assert!(peak_bytes < BUFFER_BYTES, "{peak_bytes}");
        assert!(receiver.join().unwrap() == bytes);
    }

    #[test]
    fn a_paste_nobody_reads_ends_and_a_closed_one_fails() {
        let scratch = ScratchFolder::new("clipboard-unread");
        let storage = build_storage(&scratch, ROOMY_LIMITS);
        let id = capture_bytes(&storage, "a/b", vec![1; 1_000_000]).unwrap();
        let reader = open(&storage, &id);
        let paste_into = |destination: PipeWriter| {
            let stream = reader.stream("a/b").unwrap().unwrap();
            let error = paste(stream, destination.into(), Duration::from_millis(20)).unwrap_err();
            error.kind()
        };
        let (_unread_reader, writer) = io::pipe().unwrap();
        assert_eq!(paste_into(writer), io::ErrorKind::TimedOut);
        let (closed_reader, writer) = io::pipe().unwrap();
        drop(closed_reader);
        assert_eq!(paste_into(writer), io::ErrorKind::BrokenPipe);
    }
}
