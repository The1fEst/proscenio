use chacha20poly1305::aead::AeadInOut;
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use sha2::{Digest, Sha256};
use std::io;

use super::keysource::{KEY_BYTES, Key};

const VERSION: &[u8; 9] = b"PROSCENC\x01";
const CHUNKED_VERSION: &[u8; 9] = b"PROSCENC\x02";
const KEY_ID_BYTES: usize = 8;
const KEY_ID_CONTEXT: &[u8] = b"proscenio key id";
pub const HEADER_BYTES: usize = VERSION.len() + KEY_ID_BYTES;
pub(super) const NONCE_BYTES: usize = 24;
pub(super) const TAG_BYTES: usize = 16;
const DIGEST_BYTES: usize = 32;
pub const OVERHEAD_BYTES: u64 = (HEADER_BYTES + NONCE_BYTES + DIGEST_BYTES + TAG_BYTES) as u64;

pub type SourceDigest = [u8; DIGEST_BYTES];

pub const NO_SOURCE: SourceDigest = [0; DIGEST_BYTES];

#[derive(Debug, PartialEq)]
pub struct OpenedFile {
    pub bytes: Vec<u8>,
    pub source_digest: SourceDigest,
}

pub struct FileCipher {
    key: Key,
    header: [u8; HEADER_BYTES],
    chunked_header: [u8; HEADER_BYTES],
}

impl FileCipher {
    pub fn new(key: Key) -> Self {
        let key_digest = Sha256::new_with_prefix(KEY_ID_CONTEXT)
            .chain_update(key.as_bytes())
            .finalize();
        let build_header = |version: &[u8; VERSION.len()]| {
            let mut header = [0; HEADER_BYTES];
            header[..VERSION.len()].copy_from_slice(version);
            header[VERSION.len()..].copy_from_slice(&key_digest[..KEY_ID_BYTES]);
            header
        };
        FileCipher {
            key,
            header: build_header(VERSION),
            chunked_header: build_header(CHUNKED_VERSION),
        }
    }

    pub fn has_sealed(&self, file_start: &[u8]) -> bool {
        file_start.starts_with(&self.header) || file_start.starts_with(&self.chunked_header)
    }

    pub fn chunked_header(&self) -> &[u8; HEADER_BYTES] {
        &self.chunked_header
    }

    pub fn derive_key(&self, purpose: &str) -> [u8; KEY_BYTES] {
        let mut key = [0; KEY_BYTES];
        Hkdf::<Sha256>::new(None, self.key.as_bytes())
            .expand(purpose.as_bytes(), &mut key)
            .expect("the length is valid for SHA-256");
        key
    }

    pub fn seal(
        &self,
        identity: &str,
        bytes: &[u8],
        source_digest: &SourceDigest,
    ) -> io::Result<Vec<u8>> {
        let mut nonce = [0; NONCE_BYTES];
        getrandom::fill(&mut nonce).map_err(io::Error::other)?;
        let mut body = Vec::with_capacity(DIGEST_BYTES + bytes.len() + TAG_BYTES);
        body.extend_from_slice(source_digest);
        body.extend_from_slice(bytes);
        self.build_cipher()
            .encrypt_in_place(
                &XNonce::from(nonce),
                &self.build_associated_data(identity),
                &mut body,
            )
            .map_err(|_| io::Error::other("encryption failed"))?;
        Ok([self.header.as_slice(), &nonce, &body].concat())
    }

    pub fn open(&self, identity: &str, sealed_bytes: &[u8]) -> Option<OpenedFile> {
        let (nonce, body) = sealed_bytes
            .strip_prefix(&self.header)?
            .split_first_chunk::<NONCE_BYTES>()?;
        let mut body = body.to_vec();
        self.build_cipher()
            .decrypt_in_place(
                &XNonce::from(*nonce),
                &self.build_associated_data(identity),
                &mut body,
            )
            .ok()?;
        let source_digest = *body.first_chunk::<DIGEST_BYTES>()?;
        body.drain(..DIGEST_BYTES);
        Some(OpenedFile {
            bytes: body,
            source_digest,
        })
    }

    fn build_associated_data(&self, identity: &str) -> Vec<u8> {
        [self.header.as_slice(), identity.as_bytes()].concat()
    }

    pub(super) fn build_chunk_associated_data(&self, identity: &str) -> Vec<u8> {
        [self.chunked_header.as_slice(), identity.as_bytes()].concat()
    }

    pub(super) fn build_cipher(&self) -> XChaCha20Poly1305 {
        XChaCha20Poly1305::new(self.key.as_bytes().into())
    }
}

pub fn compute_digest(bytes: &[u8]) -> SourceDigest {
    Sha256::digest(bytes).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAME: &str = "state/notes/1.txt";

    fn build_file_cipher(byte: u8) -> FileCipher {
        FileCipher::new(Key::from_secret(&[byte; 32]).unwrap())
    }

    #[test]
    fn a_sealed_file_opens_to_the_same_bytes_and_hides_them() {
        let cipher = build_file_cipher(1);
        let digest = compute_digest(b"plain");
        for bytes in [b"".as_slice(), b"the secret text", &[7; 100_000]] {
            let sealed_bytes = cipher.seal(NAME, bytes, &digest).unwrap();
            assert_eq!(
                sealed_bytes.len() as u64,
                bytes.len() as u64 + OVERHEAD_BYTES
            );
            assert!(sealed_bytes.starts_with(b"PROSCENC\x01"));
            assert!(
                bytes.is_empty() || !sealed_bytes.windows(bytes.len()).any(|part| part == bytes)
            );
            assert_eq!(
                cipher.open(NAME, &sealed_bytes),
                Some(OpenedFile {
                    bytes: bytes.to_vec(),
                    source_digest: digest
                })
            );
        }
    }

    #[test]
    fn a_changed_byte_anywhere_is_refused() {
        let cipher = build_file_cipher(1);
        let sealed_bytes = cipher.seal(NAME, b"text", &NO_SOURCE).unwrap();
        for index in 0..sealed_bytes.len() {
            let mut tampered_bytes = sealed_bytes.clone();
            tampered_bytes[index] ^= 1;
            assert_eq!(cipher.open(NAME, &tampered_bytes), None, "{index}");
        }
    }

    #[test]
    fn a_truncated_file_is_refused_at_every_length() {
        let cipher = build_file_cipher(1);
        let sealed_bytes = cipher.seal(NAME, b"text", &NO_SOURCE).unwrap();
        for length in 0..sealed_bytes.len() {
            assert_eq!(cipher.open(NAME, &sealed_bytes[..length]), None, "{length}");
        }
    }

    #[test]
    fn another_files_contents_and_another_key_are_refused() {
        let cipher = build_file_cipher(1);
        let sealed_bytes = cipher.seal(NAME, b"text", &NO_SOURCE).unwrap();
        assert_eq!(cipher.open("state/notes/2.txt", &sealed_bytes), None);
        assert_eq!(cipher.open("cache/notes/1.txt", &sealed_bytes), None);
        let other_cipher = build_file_cipher(2);
        assert_eq!(other_cipher.open(NAME, &sealed_bytes), None);
        assert!(cipher.has_sealed(&sealed_bytes) && !other_cipher.has_sealed(&sealed_bytes));
        let relabeled_bytes = [
            other_cipher.header.as_slice(),
            &sealed_bytes[HEADER_BYTES..],
        ]
        .concat();
        assert_eq!(other_cipher.open(NAME, &relabeled_bytes), None);
    }

    #[test]
    fn every_write_takes_a_new_nonce() {
        let cipher = build_file_cipher(1);
        let nonces: std::collections::HashSet<Vec<u8>> = (0..1000)
            .map(|_| {
                let sealed_bytes = cipher.seal(NAME, b"text", &NO_SOURCE).unwrap();
                sealed_bytes[HEADER_BYTES..HEADER_BYTES + NONCE_BYTES].to_vec()
            })
            .collect();
        assert_eq!(nonces.len(), 1000);
    }
}
