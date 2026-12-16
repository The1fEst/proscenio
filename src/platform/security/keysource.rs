use std::io;

use super::pam;

pub const KEY_BYTES: usize = 32;

pub struct Key([u8; KEY_BYTES]);

impl Key {
    pub fn generate() -> io::Result<Self> {
        let mut key = Key([0; KEY_BYTES]);
        getrandom::fill(&mut key.0).map_err(io::Error::other)?;
        Ok(key)
    }

    pub fn from_secret(secret: &[u8]) -> Option<Self> {
        secret.try_into().ok().map(Key)
    }

    pub fn as_bytes(&self) -> &[u8; KEY_BYTES] {
        &self.0
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        pam::wipe(&mut self.0);
    }
}

pub enum KeyLookup {
    Unlocked {
        keys: Vec<Key>,
        has_locked_collection: bool,
    },
    Locked,
}

pub trait KeySource: Send + Sync {
    fn is_absent(&self) -> bool;
    fn look_up(&self) -> KeyLookup;
    fn store(&self, key: &Key) -> io::Result<()>;
    fn watch(&self, on_change: Box<dyn Fn()>);
}
