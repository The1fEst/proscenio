use std::ffi::{CStr, c_char, c_int};
use std::io;

const INITIAL_BUFFER_SIZE: usize = 1024;
const MAX_BUFFER_SIZE: usize = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    pub name: String,
    pub uid: u32,
    pub home_directory: String,
}

pub fn find_by_name(name: &CStr) -> io::Result<Option<Account>> {
    look_up(|entry, buffer, size, result| unsafe {
        libc::getpwnam_r(name.as_ptr(), entry, buffer, size, result)
    })
}

pub fn find_by_uid(uid: u32) -> io::Result<Option<Account>> {
    look_up(|entry, buffer, size, result| unsafe {
        libc::getpwuid_r(uid, entry, buffer, size, result)
    })
}

fn look_up(
    query: impl Fn(*mut libc::passwd, *mut c_char, usize, *mut *mut libc::passwd) -> c_int,
) -> io::Result<Option<Account>> {
    let mut size = INITIAL_BUFFER_SIZE;
    loop {
        let mut buffer: Vec<c_char> = vec![0; size];
        let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
        let mut result: *mut libc::passwd = std::ptr::null_mut();
        let status = query(&mut entry, buffer.as_mut_ptr(), size, &mut result);
        match status {
            0 if result.is_null() => return Ok(None),
            libc::ENOENT | libc::ESRCH => return Ok(None),
            0 => {
                return Ok(Some(Account {
                    name: unsafe { copy_text(entry.pw_name) },
                    uid: entry.pw_uid,
                    home_directory: unsafe { copy_text(entry.pw_dir) },
                }));
            }
            libc::EINTR => {}
            libc::ERANGE if size < MAX_BUFFER_SIZE => size *= 2,
            error => return Err(io::Error::from_raw_os_error(error)),
        }
    }
}

unsafe fn copy_text(text: *const c_char) -> String {
    if text.is_null() {
        return String::new();
    }
    unsafe { CStr::from_ptr(text) }
        .to_string_lossy()
        .into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_lookups_find_root_and_miss_unknown_users() {
        let root = Account {
            name: "root".to_owned(),
            uid: 0,
            home_directory: "/root".to_owned(),
        };
        assert_eq!(find_by_name(c"root").unwrap(), Some(root.clone()));
        assert_eq!(find_by_uid(0).unwrap(), Some(root));
        assert_eq!(find_by_name(c"no-such-user-here").unwrap(), None);
    }
}
