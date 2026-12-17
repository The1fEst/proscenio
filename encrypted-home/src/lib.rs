// The release profile aborts on panic, which would take the login program down.
#![cfg_attr(
    not(test),
    deny(
        clippy::expect_used,
        clippy::indexing_slicing,
        clippy::panic,
        clippy::string_slice,
        clippy::unwrap_used
    )
)]

pub mod account;
mod commands;
mod enrollment;
pub mod holders;
mod home;
mod login;
pub mod logout;
mod pam;
mod recovery_key;
pub mod runner;
pub mod volume;

#[cfg(test)]
mod fakes;

pub use home::{EncryptedHome, HomeError, SystemPaths};

pub type Secret = zeroize::Zeroizing<Vec<u8>>;
