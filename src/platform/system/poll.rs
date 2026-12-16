use gtk4::glib::ffi::{self, GPollFD};
use gtk4::glib::{IOCondition, translate::IntoGlib};
use std::io;
use std::os::fd::{AsRawFd, BorrowedFd};
use std::time::{Duration, Instant};

pub fn wait_until_ready<const COUNT: usize>(
    descriptors: [(BorrowedFd<'_>, IOCondition); COUNT],
    timeout: Duration,
) -> io::Result<[bool; COUNT]> {
    let deadline = Instant::now() + timeout;
    let mut poll_descriptors = descriptors.map(|(descriptor, condition)| GPollFD {
        fd: descriptor.as_raw_fd(),
        events: condition.into_glib() as u16,
        revents: 0,
    });
    loop {
        let remaining_time = deadline.saturating_duration_since(Instant::now());
        let remaining_ms = remaining_time
            .as_micros()
            .div_ceil(1000)
            .min(i32::MAX as u128) as i32;
        let result =
            unsafe { ffi::g_poll(poll_descriptors.as_mut_ptr(), COUNT as u32, remaining_ms) };
        if result >= 0 {
            return Ok(poll_descriptors.map(|descriptor| descriptor.revents != 0));
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::os::fd::AsFd;

    #[test]
    fn data_and_a_closed_writer_make_a_pipe_ready_and_silence_does_not() {
        let (silent_reader, silent_writer) = io::pipe().unwrap();
        let (reader, mut writer) = io::pipe().unwrap();
        let wait = |timeout_ms| {
            let descriptors =
                [&silent_reader, &reader].map(|reader| (reader.as_fd(), IOCondition::IN));
            wait_until_ready(descriptors, Duration::from_millis(timeout_ms)).unwrap()
        };
        assert_eq!(wait(1), [false, false]);
        writer.write_all(b"x").unwrap();
        assert_eq!(wait(10_000), [false, true]);
        drop(silent_writer);
        assert_eq!(wait(10_000), [true, true]);
    }
}
