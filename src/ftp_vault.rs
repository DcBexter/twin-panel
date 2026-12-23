//! Portable password storage for a saved connection. The unlock phrase is
//! never written to settings. Each record gets an independent salt and nonce.
use super::{hex, unhex, Entry};
use ring::{
    aead, pbkdf2,
    rand::{SecureRandom, SystemRandom},
};
use std::num::NonZeroU32;
use zeroize::Zeroizing;

pub(super) const PREFIX: &str = "vault1:";
const SALT: usize = 16;
const NONCE: usize = 12;

fn key(phrase: &str, salt: &[u8]) -> Result<aead::LessSafeKey, ()> {
    let mut raw = Zeroizing::new([0u8; 32]);
    pbkdf2::derive(
        pbkdf2::PBKDF2_HMAC_SHA256,
        NonZeroU32::new(600_000).unwrap(),
        salt,
        phrase.as_bytes(),
        raw.as_mut(),
    );
    let key = aead::UnboundKey::new(&aead::AES_256_GCM, raw.as_ref()).map_err(|_| ())?;
    Ok(aead::LessSafeKey::new(key))
}

fn binding(e: &Entry) -> aead::Aad<Vec<u8>> {
    aead::Aad::from(format!("Twin Panel/v1\0{}\0{}\0{}\0{}", e.host, e.port, e.ssl, e.user).into_bytes())
}

pub(super) fn seal(e: &Entry, password: &str, phrase: &str) -> Result<String, ()> {
    let rng = SystemRandom::new();
    let mut salt = [0; SALT];
    let mut iv = [0; NONCE];
    rng.fill(&mut salt).map_err(|_| ())?;
    rng.fill(&mut iv).map_err(|_| ())?;
    let mut data = Zeroizing::new(password.as_bytes().to_vec());
    key(phrase, &salt)?
        .seal_in_place_append_tag(aead::Nonce::assume_unique_for_key(iv), binding(e), &mut *data)
        .map_err(|_| ())?;
    Ok(format!("{PREFIX}{}{}{}", hex(&salt), hex(&iv), hex(&data)))
}

pub(super) fn open(e: &Entry, phrase: &str) -> Result<String, ()> {
    let mut raw = Zeroizing::new(unhex(e.pass.strip_prefix(PREFIX).ok_or(())?).ok_or(())?);
    if raw.len() < SALT + NONCE + aead::AES_256_GCM.tag_len() {
        return Err(());
    }
    let (salt, rest) = raw.split_at_mut(SALT);
    let (iv, data) = rest.split_at_mut(NONCE);
    let nonce = aead::Nonce::try_assume_unique_for_key(iv).map_err(|_| ())?;
    let plain = key(phrase, salt)?.open_in_place(nonce, binding(e), data).map_err(|_| ())?;
    std::str::from_utf8(plain).map(str::to_owned).map_err(|_| ())
}
