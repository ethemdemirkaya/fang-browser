//! The key of the vault, and what it does.
//!
//! The file is `FANGKEY1` and then what Windows made of the key.

use crate::file::{self, Sealed};
use crate::{Error, Result};
use aws_lc_rs::aead::{AES_256_GCM_SIV, Aad, NONCE_LEN, Nonce, RandomizedNonceKey};
use std::path::Path;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};
use zeroize::{Zeroize, Zeroizing};

const FILE: &str = "vault.key";
const MAGIC: &[u8; 8] = b"FANGKEY1";
const LENGTH: usize = 32;
/// Windows mixes this in. It is no secret, because everybody can read it here; it only keeps
/// programs from decrypting the key without knowing what it is.
const ENTROPY: &[u8] = b"Fang vault key 1";
/// Encrypted text is filled up to a multiple of this, so that the file does not tell how long a
/// password is.
const BLOCK: usize = 64;

pub struct Key(RandomizedNonceKey);

/// `None` if there is no key yet.
pub fn load(dir: &Path) -> Result<Option<Key>> {
    let Some(bytes) = file::load_bytes(&dir.join(FILE), 64 << 10)? else {
        return Ok(None);
    };
    let protected = bytes.strip_prefix(MAGIC).ok_or(Error::Damaged)?;
    let plain = windows(protected, Direction::Open).ok_or(Error::Locked)?;
    Key::new(&plain).map(Some)
}

/// Makes a new key. It must not replace one that is there.
pub fn create(dir: &Path) -> Result<Key> {
    let mut plain = Zeroizing::new([0; LENGTH]);
    aws_lc_rs::rand::fill(&mut *plain).map_err(|_| Error::Crypto)?;
    let protected = windows(&*plain, Direction::Protect).ok_or(Error::Crypto)?;
    let path = dir.join(FILE);
    if path.exists() {
        return Err(Error::Locked);
    }
    std::fs::create_dir_all(dir)?;
    file::replace(&path, &[MAGIC, &protected[..]].concat())?;
    Key::new(&*plain)
}

pub fn delete(dir: &Path) -> Result<()> {
    file::delete_file(&dir.join(FILE))
}

impl Key {
    fn new(plain: &[u8]) -> Result<Self> {
        let key = RandomizedNonceKey::new(&AES_256_GCM_SIV, plain);
        key.map(Self).map_err(|_| Error::Damaged)
    }

    /// `bound` is not in the result, but has to be the same when it is opened.
    pub fn seal(&self, plain: &[u8], bound: &[u8]) -> Result<Sealed> {
        let size = (plain.len() + 4).next_multiple_of(BLOCK);
        let tag = AES_256_GCM_SIV.tag_len();
        let mut text = Zeroizing::new(Vec::with_capacity(size + tag));
        text.extend((plain.len() as u32).to_le_bytes());
        text.extend(plain);
        text.resize(size, 0);
        let nonce = self
            .0
            .seal_in_place_append_tag(Aad::from(bound), &mut *text);
        let nonce = nonce.map_err(|_| Error::Crypto)?;
        let sealed = [nonce.as_ref(), text.as_slice()].concat();
        Ok(Sealed(sealed))
    }

    pub fn open(&self, sealed: &Sealed, bound: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
        let (nonce, text) = sealed.0.split_at_checked(NONCE_LEN)?;
        let nonce = Nonce::try_assume_unique_for_key(nonce).ok()?;
        let mut text = Zeroizing::new(text.to_vec());
        let plain = self
            .0
            .open_in_place(nonce, Aad::from(bound), &mut text)
            .ok()?;
        let content = crate::bytes::Reader(plain).bytes()?;
        Some(Zeroizing::new(content.to_vec()))
    }
}

#[derive(Clone, Copy)]
enum Direction {
    Protect,
    Open,
}

fn blob(bytes: &[u8]) -> CRYPT_INTEGER_BLOB {
    CRYPT_INTEGER_BLOB {
        cbData: bytes.len() as u32,
        pbData: bytes.as_ptr().cast_mut(),
    }
}

/// Lets Windows encrypt or decrypt for the current user, without ever showing a window.
fn windows(bytes: &[u8], direction: Direction) -> Option<Zeroizing<Vec<u8>>> {
    let (input, entropy) = (blob(bytes), blob(ENTROPY));
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: null_mut(),
    };
    let quiet = CRYPTPROTECT_UI_FORBIDDEN;
    // SAFETY: the blobs point to slices that live longer than the call, and Windows only reads
    // them. The output is ours if the call succeeds.
    let worked = unsafe {
        match direction {
            Direction::Protect => {
                CryptProtectData(&input, null(), &entropy, null(), null(), quiet, &mut output)
            }
            Direction::Open => CryptUnprotectData(
                &input,
                null_mut(),
                &entropy,
                null(),
                null(),
                quiet,
                &mut output,
            ),
        }
    };
    if worked == 0 || output.pbData.is_null() {
        return None;
    }
    // SAFETY: Windows has allocated this many bytes, nobody else uses them, and they are freed
    // only here.
    unsafe {
        let bytes = std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
        let copy = Zeroizing::new(bytes.to_vec());
        bytes.zeroize();
        LocalFree(output.pbData.cast());
        Some(copy)
    }
}
