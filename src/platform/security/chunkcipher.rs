use chacha20poly1305::aead::AeadInOut;
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use std::io;

use super::filecipher::{FileCipher, NONCE_BYTES, TAG_BYTES};

pub const CHUNK_BYTES: usize = 64 * 1024;
pub const CHUNK_OVERHEAD_BYTES: usize = TAG_BYTES;
pub const NONCE_PREFIX_BYTES: usize = NONCE_BYTES - size_of::<u32>() - 1;

pub type NoncePrefix = [u8; NONCE_PREFIX_BYTES];

// The STREAM construction (Hoang, Reyhanitabar, Rogaway, Vizár 2015) in the layout of RustCrypto's StreamBE32:
// nonce = prefix || big-endian chunk index || 1 for the last chunk, else 0.
struct ChunkNonces {
    prefix: NoncePrefix,
    next_index: u32,
}

impl ChunkNonces {
    fn advance(&mut self, is_last: bool) -> io::Result<XNonce> {
        let index = self.next_index;
        self.next_index = index
            .checked_add(1)
            .ok_or_else(|| io::Error::other("too many chunks"))?;
        let mut nonce = [0; NONCE_BYTES];
        nonce[..NONCE_PREFIX_BYTES].copy_from_slice(&self.prefix);
        nonce[NONCE_PREFIX_BYTES..NONCE_BYTES - 1].copy_from_slice(&index.to_be_bytes());
        nonce[NONCE_BYTES - 1] = u8::from(is_last);
        Ok(XNonce::from(nonce))
    }
}

pub struct ChunkSealer {
    cipher: XChaCha20Poly1305,
    associated_data: Vec<u8>,
    nonces: ChunkNonces,
}

impl ChunkSealer {
    pub fn new(cipher: &FileCipher, identity: &str) -> io::Result<Self> {
        let mut prefix = [0; NONCE_PREFIX_BYTES];
        getrandom::fill(&mut prefix).map_err(io::Error::other)?;
        Ok(ChunkSealer {
            cipher: cipher.build_cipher(),
            associated_data: cipher.build_chunk_associated_data(identity),
            nonces: ChunkNonces {
                prefix,
                next_index: 0,
            },
        })
    }

    pub fn nonce_prefix(&self) -> &NoncePrefix {
        &self.nonces.prefix
    }

    pub fn seal(&mut self, chunk: &mut Vec<u8>, is_last: bool) -> io::Result<()> {
        let nonce = self.nonces.advance(is_last)?;
        self.cipher
            .encrypt_in_place(&nonce, &self.associated_data, chunk)
            .map_err(|_| io::Error::other("encryption failed"))
    }
}

pub struct ChunkOpener {
    cipher: XChaCha20Poly1305,
    associated_data: Vec<u8>,
    nonces: ChunkNonces,
}

impl ChunkOpener {
    pub fn new(cipher: &FileCipher, identity: &str, prefix: NoncePrefix) -> Self {
        ChunkOpener {
            cipher: cipher.build_cipher(),
            associated_data: cipher.build_chunk_associated_data(identity),
            nonces: ChunkNonces {
                prefix,
                next_index: 0,
            },
        }
    }

    pub fn open(&mut self, chunk: &mut Vec<u8>, is_last: bool) -> io::Result<()> {
        let nonce = self.nonces.advance(is_last)?;
        self.cipher
            .decrypt_in_place(&nonce, &self.associated_data, chunk)
            .map_err(|_| io::ErrorKind::InvalidData.into())
    }
}

#[cfg(test)]
mod tests {
    use super::super::keysource::Key;
    use super::*;

    const NAME: &str = "cache/clipboard/1";

    fn build_file_cipher(byte: u8) -> FileCipher {
        FileCipher::new(Key::from_secret(&[byte; 32]).unwrap())
    }

    fn seal(cipher: &FileCipher, chunks: &[&[u8]]) -> (NoncePrefix, Vec<Vec<u8>>) {
        let mut sealer = ChunkSealer::new(cipher, NAME).unwrap();
        let sealed_chunks = chunks
            .iter()
            .enumerate()
            .map(|(index, chunk)| {
                let mut chunk = chunk.to_vec();
                sealer.seal(&mut chunk, index + 1 == chunks.len()).unwrap();
                chunk
            })
            .collect();
        (*sealer.nonce_prefix(), sealed_chunks)
    }

    fn open(
        cipher: &FileCipher,
        name: &str,
        prefix: NoncePrefix,
        chunks: &[Vec<u8>],
    ) -> Option<Vec<u8>> {
        let mut opener = ChunkOpener::new(cipher, name, prefix);
        let mut bytes = Vec::new();
        for (index, chunk) in chunks.iter().enumerate() {
            let mut chunk = chunk.clone();
            opener.open(&mut chunk, index + 1 == chunks.len()).ok()?;
            bytes.extend(chunk);
        }
        Some(bytes)
    }

    #[test]
    fn chunks_open_only_whole_in_order_and_under_their_own_name_and_key() {
        let cipher = build_file_cipher(1);
        let (prefix, chunks) = seal(&cipher, &[b"one", b"two", b"three"]);
        let open_chunks = |chunks: &[Vec<u8>]| open(&cipher, NAME, prefix, chunks);
        assert_eq!(open_chunks(&chunks).as_deref(), Some(&b"onetwothree"[..]));

        let [one, two, three] = [0, 1, 2].map(|index| chunks[index].clone());
        assert_eq!(
            open_chunks(&[two.clone(), one.clone(), three.clone()]),
            None
        );
        assert_eq!(open_chunks(&[one.clone(), three.clone()]), None);
        assert_eq!(open_chunks(&[one.clone(), two.clone()]), None);
        assert_eq!(open_chunks(std::slice::from_ref(&one)), None);
        assert_eq!(
            open_chunks(&[one, two, three.clone(), three]),
            None,
            "a chunk after the last one"
        );
        assert_eq!(open(&cipher, "cache/clipboard/2", prefix, &chunks), None);
        let other_cipher = build_file_cipher(2);
        assert_eq!(open(&other_cipher, NAME, prefix, &chunks), None);
        assert!(cipher.has_sealed(cipher.chunked_header()));
        assert!(!other_cipher.has_sealed(cipher.chunked_header()));
        let (other_prefix, other_chunks) = seal(&cipher, &[b"one", b"two", b"three"]);
        assert_ne!(prefix, other_prefix);
        assert_eq!(
            open_chunks(&[
                chunks[0].clone(),
                other_chunks[1].clone(),
                chunks[2].clone()
            ]),
            None
        );
    }

    #[test]
    fn the_index_never_wraps_around_to_a_used_nonce() {
        let mut nonces = ChunkNonces {
            prefix: [0; NONCE_PREFIX_BYTES],
            next_index: u32::MAX - 1,
        };
        assert!(nonces.advance(false).is_ok());
        assert!(nonces.advance(false).is_err());
        assert!(nonces.advance(false).is_err());
    }
}
