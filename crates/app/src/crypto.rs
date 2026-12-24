//! Encryption at rest, random tokens and hashing.
//!
//! AES-256-GCM is used because a quantum computer only halves the effective strength of a
//! symmetric key, which still leaves 128 bits. Connections get their quantum resistance from
//! rustls, which offers the X25519MLKEM768 key exchange by default.

use aws_lc_rs::{
    aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey},
    digest, rand,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};

pub struct Vault {
    key: LessSafeKey,
    /// Keys used before this one. They still open what they sealed.
    previous: Vec<LessSafeKey>,
}

impl Vault {
    pub fn new(secret: &str) -> Self {
        Self { key: Self::key(secret), previous: vec![] }
    }

    pub fn with_previous(mut self, secrets: &[String]) -> Self {
        self.previous = secrets.iter().map(|s| Self::key(s)).collect();
        self
    }

    pub fn has_previous(&self) -> bool {
        !self.previous.is_empty()
    }

    fn key(secret: &str) -> LessSafeKey {
        // The secret is already high-entropy, so it only needs shaping to 32 bytes, not stretching.
        let key = digest::digest(&digest::SHA256, format!("distrakkl/vault/v1\0{secret}").as_bytes());
        LessSafeKey::new(UnboundKey::new(&AES_256_GCM, key.as_ref()).expect("SHA-256 output is 32 bytes"))
    }

    /// `purpose` is authenticated, so a value sealed for one use cannot be moved to another.
    pub fn seal(&self, purpose: &str, plain: &str) -> String {
        let nonce: [u8; 12] = random();
        let mut data = plain.as_bytes().to_vec();
        self.key
            .seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), Aad::from(purpose), &mut data)
            .expect("values are far below the AES-GCM size limit");
        B64.encode([&nonce[..], &data].concat())
    }

    pub fn open(&self, purpose: &str, sealed: &str) -> Option<String> {
        std::iter::once(&self.key).chain(&self.previous).find_map(|k| Self::open_with(k, purpose, sealed))
    }

    /// The same value under the current key, if it was sealed with an earlier one.
    pub fn renew(&self, purpose: &str, sealed: &str) -> Option<String> {
        if Self::open_with(&self.key, purpose, sealed).is_some() {
            return None;
        }
        self.open(purpose, sealed).map(|v| self.seal(purpose, &v))
    }

    fn open_with(key: &LessSafeKey, purpose: &str, sealed: &str) -> Option<String> {
        let raw = B64.decode(sealed).ok()?;
        let (nonce, data) = raw.split_at_checked(12)?;
        let mut data = data.to_vec();
        let nonce = Nonce::try_assume_unique_for_key(nonce).ok()?;
        let plain = key.open_in_place(nonce, Aad::from(purpose), &mut data).ok()?;
        String::from_utf8(plain.to_vec()).ok()
    }
}

fn random<const N: usize>() -> [u8; N] {
    let mut out = [0; N];
    rand::fill(&mut out).expect("the operating system provides randomness");
    out
}

/// 256 bits of randomness, safe in URLs and cookies.
pub fn token() -> String {
    B64.encode(random::<32>())
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Tokens are stored only as hashes, so a leaked database cannot be used to sign in.
/// A fast hash is fine because the inputs are random, not human-chosen.
pub fn hash(value: &str) -> String {
    hash_bytes(value.as_bytes())
}

pub fn hash_bytes(value: &[u8]) -> String {
    hex(digest::digest(&digest::SHA256, value).as_ref())
}

pub fn pkce_challenge(verifier: &str) -> String {
    B64.encode(digest::digest(&digest::SHA256, verifier.as_bytes()))
}

pub fn same(a: &str, b: &str) -> bool {
    aws_lc_rs::constant_time::verify_slices_are_equal(a.as_bytes(), b.as_bytes()).is_ok()
}

/// Writes a secret differently every time. Pages are compressed, and someone who could slip their
/// own text into one and see how large it gets could otherwise guess a secret piece by piece.
pub fn disguise(secret: &str) -> String {
    let mut pad = random::<64>()[..secret.len().min(64)].to_vec();
    let mixed: Vec<u8> = pad.iter().zip(secret.bytes()).map(|(a, b)| a ^ b).collect();
    pad.extend(mixed);
    B64.encode(pad)
}

pub fn undisguise(text: &str) -> Option<String> {
    let all = B64.decode(text).ok()?;
    let (pad, mixed) = all.split_at(all.len() / 2);
    String::from_utf8(pad.iter().zip(mixed).map(|(a, b)| a ^ b).collect()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_disguised_secret_looks_different_every_time() {
        let t = token();
        let (a, b) = (disguise(&t), disguise(&t));
        assert_ne!(a, b);
        assert_eq!((undisguise(&a), undisguise(&b)), (Some(t.clone()), Some(t)));
        assert_eq!((undisguise("?"), undisguise("")), (None, Some(String::new())));
    }

    #[test]
    fn sealed_values_round_trip_and_reject_tampering() {
        let v = Vault::new("0123456789abcdef0123456789abcdef");
        let s = v.seal("a", "secret");
        assert_eq!(v.open("a", &s).as_deref(), Some("secret"));
        assert_eq!(v.open("b", &s), None, "wrong purpose");
        assert_eq!(Vault::new("another-key-another-key-another-").open("a", &s), None);
        let mut raw = B64.decode(&s).unwrap();
        *raw.last_mut().unwrap() ^= 1;
        assert_eq!(v.open("a", &B64.encode(raw)), None);
        assert_eq!(v.open("a", ""), None);
        assert_ne!(s, v.seal("a", "secret"), "nonces must differ");
    }

    #[test]
    fn a_new_key_takes_over_from_the_old_one() {
        let (old, new) = ("0123456789abcdef0123456789abcdef", "another-key-another-key-another-");
        let s = Vault::new(old).seal("a", "secret");
        let v = Vault::new(new).with_previous(&[old.into()]);
        assert_eq!(v.open("a", &s).as_deref(), Some("secret"));
        let renewed = v.renew("a", &s).unwrap();
        assert_eq!(Vault::new(new).open("a", &renewed).as_deref(), Some("secret"), "the old key is no longer needed");
        assert_eq!((v.renew("a", &renewed), v.renew("b", &s)), (None, None));
    }
}
