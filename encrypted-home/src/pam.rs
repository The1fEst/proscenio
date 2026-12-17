use std::ffi::{CStr, CString, c_char, c_int, c_void};

use crate::account::find_by_name;
use crate::enrollment::change_password;
use crate::login::{Conversation, LoginError, OpenOutcome, open, prepare_session};
use crate::runner::SystemRunner;
use crate::{EncryptedHome, HomeError, Secret, SystemPaths};

const PAM_SUCCESS: c_int = 0;
pub(crate) const PAM_AUTH_ERR: c_int = 7;
const PAM_AUTHINFO_UNAVAIL: c_int = 9;
const PAM_SESSION_ERR: c_int = 14;
const PAM_IGNORE: c_int = 25;

const PAM_AUTHTOK: c_int = 6;
const PAM_OLDAUTHTOK: c_int = 7;

const PAM_PROMPT_ECHO_OFF: c_int = 1;
const PAM_ERROR_MSG: c_int = 3;

const PAM_SILENT: c_int = 0x8000;
const PAM_UPDATE_AUTHTOK: c_int = 0x2000;

#[repr(C)]
pub struct PamHandle {
    _opaque: [u8; 0],
}

#[link(name = "pam")]
unsafe extern "C" {
    fn pam_get_user(
        handle: *mut PamHandle,
        user: *mut *const c_char,
        prompt: *const c_char,
    ) -> c_int;
    fn pam_get_item(handle: *const PamHandle, kind: c_int, item: *mut *const c_void) -> c_int;
    fn pam_prompt(
        handle: *mut PamHandle,
        style: c_int,
        response: *mut *mut c_char,
        format: *const c_char,
        ...
    ) -> c_int;
    fn pam_syslog(handle: *const PamHandle, priority: c_int, format: *const c_char, ...);
}

struct PamConversation {
    handle: *mut PamHandle,
    is_silent: bool,
}

impl PamConversation {
    fn new(handle: *mut PamHandle, flags: c_int) -> Self {
        Self {
            handle,
            is_silent: flags & PAM_SILENT != 0,
        }
    }
}

impl Conversation for PamConversation {
    fn ask_secret(&mut self, prompt: &str) -> Option<Secret> {
        let prompt = CString::new(prompt).ok()?;
        let mut response: *mut c_char = std::ptr::null_mut();
        let status = unsafe {
            pam_prompt(
                self.handle,
                PAM_PROMPT_ECHO_OFF,
                &mut response,
                c"%s".as_ptr(),
                prompt.as_ptr(),
            )
        };
        if response.is_null() {
            return None;
        }
        let secret = unsafe { copy_secret(response) };
        unsafe {
            libc::explicit_bzero(response.cast(), libc::strlen(response));
            libc::free(response.cast());
        }
        (status == PAM_SUCCESS).then_some(secret)
    }

    fn show_error(&mut self, text: &str) {
        write_log(self.handle, text);
        if self.is_silent {
            return;
        }
        if let Ok(text) = CString::new(text) {
            unsafe {
                pam_prompt(
                    self.handle,
                    PAM_ERROR_MSG,
                    std::ptr::null_mut::<*mut c_char>(),
                    c"%s".as_ptr(),
                    text.as_ptr(),
                )
            };
        }
    }
}

unsafe fn copy_secret(text: *const c_char) -> Secret {
    Secret::new(unsafe { CStr::from_ptr(text) }.to_bytes().to_vec())
}

fn read_secret(handle: *mut PamHandle, kind: c_int) -> Option<Secret> {
    let mut item: *const c_void = std::ptr::null();
    let status = unsafe { pam_get_item(handle, kind, &mut item) };
    if status != PAM_SUCCESS || item.is_null() {
        return None;
    }
    Some(unsafe { copy_secret(item.cast()) }).filter(|secret| !secret.is_empty())
}

fn write_log(handle: *mut PamHandle, text: &str) {
    for line in text.lines().filter_map(|line| CString::new(line).ok()) {
        unsafe { pam_syslog(handle, libc::LOG_ERR, c"%s".as_ptr(), line.as_ptr()) };
    }
}

fn find_home(handle: *mut PamHandle) -> Result<Option<EncryptedHome>, HomeError> {
    // A lock screen checks the password as the user, and can't start a session.
    if unsafe { libc::geteuid() } != 0 {
        return Ok(None);
    }
    let mut user: *const c_char = std::ptr::null();
    let status = unsafe { pam_get_user(handle, &mut user, std::ptr::null()) };
    if status != PAM_SUCCESS || user.is_null() {
        return Ok(None);
    }
    let Some(account) = find_by_name(unsafe { CStr::from_ptr(user) })? else {
        return Ok(None);
    };
    EncryptedHome::find(SystemPaths::default(), account)
}

fn authenticate(handle: *mut PamHandle, flags: c_int) -> Result<Option<OpenOutcome>, LoginError> {
    let Some(home) = find_home(handle)? else {
        return Ok(None);
    };
    let on_failure = |text: &str| write_log(handle, text);
    open(
        &home,
        &SystemRunner::new(&on_failure),
        &mut PamConversation::new(handle, flags),
        read_secret(handle, PAM_AUTHTOK),
    )
    .map(Some)
}

fn open_session(handle: *mut PamHandle) -> Result<bool, HomeError> {
    let Some(home) = find_home(handle)? else {
        return Ok(true);
    };
    let on_failure = |text: &str| write_log(handle, text);
    Ok(prepare_session(&home, &SystemRunner::new(&on_failure))?)
}

fn update_password(handle: *mut PamHandle) -> Result<(), HomeError> {
    let Some(home) = find_home(handle)? else {
        return Ok(());
    };
    let on_failure = |text: &str| write_log(handle, text);
    change_password(
        &home,
        &SystemRunner::new(&on_failure),
        read_secret(handle, PAM_OLDAUTHTOK),
        read_secret(handle, PAM_AUTHTOK),
    )
}

fn map_status(result: &Result<Option<OpenOutcome>, LoginError>) -> c_int {
    match result {
        Ok(None | Some(OpenOutcome::AlreadyOpen)) => PAM_IGNORE,
        Ok(Some(OpenOutcome::Opened)) => PAM_SUCCESS,
        Err(LoginError::Denied) => PAM_AUTH_ERR,
        Err(LoginError::Home(_)) => PAM_AUTHINFO_UNAVAIL,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn pam_sm_authenticate(
    handle: *mut PamHandle,
    flags: c_int,
    _argument_count: c_int,
    _arguments: *const *const c_char,
) -> c_int {
    let result = authenticate(handle, flags);
    if let Err(LoginError::Home(error)) = &result {
        let text = format!("Your encrypted home could not be opened: {error}.");
        PamConversation::new(handle, flags).show_error(&text);
    }
    map_status(&result)
}

#[unsafe(no_mangle)]
pub extern "C" fn pam_sm_setcred(
    _handle: *mut PamHandle,
    _flags: c_int,
    _argument_count: c_int,
    _arguments: *const *const c_char,
) -> c_int {
    PAM_IGNORE
}

#[unsafe(no_mangle)]
pub extern "C" fn pam_sm_acct_mgmt(
    _handle: *mut PamHandle,
    _flags: c_int,
    _argument_count: c_int,
    _arguments: *const *const c_char,
) -> c_int {
    PAM_IGNORE
}

#[unsafe(no_mangle)]
pub extern "C" fn pam_sm_open_session(
    handle: *mut PamHandle,
    flags: c_int,
    _argument_count: c_int,
    _arguments: *const *const c_char,
) -> c_int {
    let text = match open_session(handle) {
        Ok(true) => return PAM_IGNORE,
        Ok(false) => {
            "Your encrypted home is closed. Wait half a minute, then log in again. Only a login on \
                      the computer itself opens the home."
                .to_owned()
        }
        Err(error) => format!("Your encrypted home could not be checked: {error}."),
    };
    PamConversation::new(handle, flags).show_error(&text);
    PAM_SESSION_ERR
}

#[unsafe(no_mangle)]
pub extern "C" fn pam_sm_close_session(
    _handle: *mut PamHandle,
    _flags: c_int,
    _argument_count: c_int,
    _arguments: *const *const c_char,
) -> c_int {
    PAM_IGNORE
}

#[unsafe(no_mangle)]
pub extern "C" fn pam_sm_chauthtok(
    handle: *mut PamHandle,
    flags: c_int,
    _argument_count: c_int,
    _arguments: *const *const c_char,
) -> c_int {
    if flags & PAM_UPDATE_AUTHTOK == 0 {
        return PAM_IGNORE;
    }
    if let Err(error) = update_password(handle) {
        let text = format!(
            "The encrypted home may still have the previous password: {error}. The next login may \
             ask for it."
        );
        PamConversation::new(handle, flags).show_error(&text);
    }
    PAM_IGNORE
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_home_that_stays_closed_fails_the_login() {
        let statuses = [
            Ok(None),
            Ok(Some(OpenOutcome::AlreadyOpen)),
            Ok(Some(OpenOutcome::Opened)),
            Err(LoginError::Denied),
            Err(LoginError::Home(HomeError::MissingDevice)),
        ]
        .map(|result| map_status(&result));
        assert_eq!(statuses, [25, 25, 0, 7, 9]);
    }
}
