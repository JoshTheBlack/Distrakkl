//! Passkeys: sign-in for installations that have no provider.
//!
//! This is the part of the Web Authentication standard that passkeys need, and no more. No
//! statement about who made the authenticator is asked for, since any will do. The browser hands
//! over the public key in its usual form, so nothing here has to take apart CBOR.

use crate::{
    crypto,
    error::{Fail, Res},
    ids::now,
};
use aws_lc_rs::{digest, signature as sig};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::HashMap, sync::Mutex};

const ES256: i64 = -7;
const EDDSA: i64 = -8;
const RS256: i64 = -257;
const LIFE: i64 = 5 * 60;

/// What is kept about a passkey, in its `data` column.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Key {
    pub alg: i64,
    pub key: String,
    pub count: u32,
}

/// Questions we have asked and not yet had answered. Each can be answered once.
#[derive(Default)]
pub struct Challenges(Mutex<HashMap<String, i64>>);

impl Challenges {
    pub fn ask(&self) -> String {
        let mut open = self.0.lock().unwrap_or_else(|e| e.into_inner());
        open.retain(|_, expires| *expires > now());
        // Far more than people could be using; a flood only makes others press the button again.
        if open.len() >= 5_000 {
            open.clear();
        }
        let c = crypto::token();
        open.insert(c.clone(), now() + LIFE);
        c
    }

    fn answered(&self, challenge: &str) -> bool {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).remove(challenge).is_some_and(|e| e > now())
    }
}

/// What the browser sends back, all in base64 without padding.
#[derive(Deserialize)]
pub struct Reply {
    pub id: String,
    pub client: String,
    pub auth: String,
    #[serde(default)]
    pub signature: String,
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub alg: i64,
}

/// What the site is, as the browser sees it.
pub struct Site<'a> {
    pub host: &'a str,
    pub origin: &'a str,
}

pub fn create_options(site: &Site, challenge: &str, person: i64, name: &str, have: &[String]) -> Value {
    let kinds = [ES256, EDDSA, RS256].map(|a| json!({"type": "public-key", "alg": a}));
    json!({
        "challenge": challenge,
        "rp": {"id": site.host, "name": "Distrakkl"},
        "user": {"id": B64.encode(format!("person-{person}")), "name": name, "displayName": name},
        "pubKeyCredParams": kinds,
        "authenticatorSelection": {"residentKey": "required", "userVerification": "required"},
        "excludeCredentials": have.iter().map(|id| json!({"type": "public-key", "id": id})).collect::<Vec<_>>(),
        "attestation": "none",
        "timeout": LIFE * 1000,
    })
}

pub fn get_options(site: &Site, challenge: &str) -> Value {
    json!({"challenge": challenge, "rpId": site.host, "userVerification": "required", "timeout": LIFE * 1000})
}

fn refused(why: &str) -> Fail {
    Fail::new(400, "That passkey couldn't be used. Please try again.").detail(why)
}

/// Checks everything the browser and the authenticator say about where and when this happened, and
/// returns the raw parts.
fn check(site: &Site, asked: &Challenges, r: &Reply, kind: &str) -> Res<(Vec<u8>, Vec<u8>)> {
    let client = B64.decode(&r.client).map_err(|_| refused("the browser's data isn't base64"))?;
    let auth = B64.decode(&r.auth).map_err(|_| refused("the authenticator's data isn't base64"))?;
    let said: Value = serde_json::from_slice(&client).map_err(|_| refused("the browser's data isn't JSON"))?;
    if said["type"] != kind || said["origin"] != site.origin || said["crossOrigin"] == true {
        return Err(refused("made for another site or purpose"));
    }
    if !asked.answered(said["challenge"].as_str().unwrap_or_default()) {
        return Err(refused("the question expired or was already answered"));
    }
    if auth.len() < 37 || auth[..32] != *digest::digest(&digest::SHA256, site.host.as_bytes()).as_ref() {
        return Err(refused("the authenticator answered for another site"));
    }
    // The person was there, and proved it was them with a fingerprint, face or PIN.
    if auth[32] & 0b101 != 0b101 {
        return Err(refused("the authenticator didn't check who was there"));
    }
    Ok((client, auth))
}

fn count(auth: &[u8]) -> u32 {
    u32::from_be_bytes([auth[33], auth[34], auth[35], auth[36]])
}

/// A new passkey: returns its number and what to keep.
pub fn register(site: &Site, asked: &Challenges, r: &Reply) -> Res<(String, Key)> {
    let (_, auth) = check(site, asked, r, "webauthn.create")?;
    let id = B64.decode(&r.id).map_err(|_| refused("the passkey's number isn't base64"))?;
    let named = auth.get(53..55).map(|l| u16::from_be_bytes([l[0], l[1]]) as usize).and_then(|n| auth.get(55..55 + n));
    if auth[32] & 0b0100_0000 == 0 || named != Some(&id[..]) || r.id.len() > 191 {
        return Err(refused("the authenticator named a different passkey"));
    }
    if ![ES256, EDDSA, RS256].contains(&r.alg) || r.key.len() > 2_000 || B64.decode(&r.key).is_err() {
        return Err(refused("the key is of a kind we didn't ask for"));
    }
    Ok((r.id.clone(), Key { alg: r.alg, key: r.key.clone(), count: count(&auth) }))
}

/// Someone signing in with a passkey: returns its new use count.
pub fn verify(site: &Site, asked: &Challenges, r: &Reply, key: &Key) -> Res<u32> {
    let (client, mut signed) = check(site, asked, r, "webauthn.get")?;
    let now = count(&signed);
    signed.extend(digest::digest(&digest::SHA256, &client).as_ref());
    let method: &dyn sig::VerificationAlgorithm = match key.alg {
        ES256 => &sig::ECDSA_P256_SHA256_ASN1,
        EDDSA => &sig::ED25519,
        RS256 => &sig::RSA_PKCS1_2048_8192_SHA256,
        _ => return Err(refused("unknown kind of key")),
    };
    let public = B64.decode(&key.key).map_err(|_| refused("the stored key can't be read"))?;
    let signature = B64.decode(&r.signature).map_err(|_| refused("the signature isn't base64"))?;
    sig::UnparsedPublicKey::new(method, public).verify(&signed, &signature).map_err(|_| refused("the signature is wrong"))?;
    // Authenticators that count at all only ever count up. Going back means there are two of it.
    if (now > 0 || key.count > 0) && now <= key.count {
        return Err(refused("this passkey appears to have been copied"));
    }
    Ok(now)
}

/// Converts a key the previous version kept in the authenticators' own form. It only ever takes
/// two shapes in practice, so those are recognised whole.
pub fn from_cose(raw: &[u8], count: u32) -> Option<Key> {
    let keep = |alg, bytes: &[u8]| Some(Key { alg, key: B64.encode(bytes), count });
    if raw.len() == 77 && raw.starts_with(&[0xa5, 1, 2, 3, 0x26, 0x20, 1, 0x21, 0x58, 32]) && raw[42..45] == [0x22, 0x58, 32] {
        return keep(ES256, &[&[4], &raw[10..42], &raw[45..]].concat());
    }
    if raw.len() == 42 && raw.starts_with(&[0xa4, 1, 1, 3, 0x27, 0x20, 6, 0x21, 0x58, 32]) {
        return keep(EDDSA, &raw[10..]);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use aws_lc_rs::{encoding::AsDer, rand::SystemRandom, signature::KeyPair};

    const SITE: Site = Site { host: "tv.test", origin: "https://tv.test" };

    /// A pretend browser and authenticator.
    struct Device {
        pair: sig::EcdsaKeyPair,
        count: u32,
    }

    impl Device {
        fn new() -> Self {
            Self { pair: sig::EcdsaKeyPair::generate(&sig::ECDSA_P256_SHA256_ASN1_SIGNING).unwrap(), count: 0 }
        }

        fn auth(&self, flags: u8) -> Vec<u8> {
            let mut a = digest::digest(&digest::SHA256, SITE.host.as_bytes()).as_ref().to_vec();
            a.push(flags);
            a.extend(self.count.to_be_bytes());
            a
        }

        fn create(&self, c: &Challenges) -> Reply {
            let mut auth = self.auth(0b0100_0101);
            auth.extend([0; 16]);
            auth.extend([0, 4]);
            auth.extend(b"key1");
            let client = json!({"type": "webauthn.create", "challenge": c.ask(), "origin": SITE.origin});
            let der = self.pair.public_key().as_der().unwrap();
            Reply {
                id: B64.encode("key1"),
                client: B64.encode(client.to_string()),
                auth: B64.encode(auth),
                signature: String::new(),
                key: B64.encode(der.as_ref()),
                alg: ES256,
            }
        }

        fn sign(&mut self, challenge: &str, origin: &str, flags: u8) -> Reply {
            self.count += 1;
            let client = json!({"type": "webauthn.get", "challenge": challenge, "origin": origin}).to_string();
            let auth = self.auth(flags);
            let signed = [&auth[..], digest::digest(&digest::SHA256, client.as_bytes()).as_ref()].concat();
            let signature = self.pair.sign(&SystemRandom::new(), &signed).unwrap();
            Reply {
                id: B64.encode("key1"),
                client: B64.encode(client),
                auth: B64.encode(auth),
                signature: B64.encode(signature.as_ref()),
                key: String::new(),
                alg: 0,
            }
        }
    }

    #[test]
    fn a_new_passkey_signs_in_once_per_question() {
        let (c, mut d) = (Challenges::default(), Device::new());
        let (id, key) = register(&SITE, &c, &d.create(&c)).unwrap();
        assert_eq!(id, B64.encode("key1"));
        let q = c.ask();
        let r = d.sign(&q, SITE.origin, 5);
        assert_eq!(verify(&SITE, &c, &r, &key).unwrap(), 1);
        assert!(verify(&SITE, &c, &r, &key).is_err(), "the same answer again");
    }

    #[test]
    fn forged_or_misdirected_answers_are_refused() {
        let (c, mut d) = (Challenges::default(), Device::new());
        let (_, key) = register(&SITE, &c, &d.create(&c)).unwrap();
        assert!(verify(&SITE, &c, &d.sign("made up", SITE.origin, 5), &key).is_err(), "a question we never asked");
        assert!(verify(&SITE, &c, &d.sign(&c.ask(), "https://evil.test", 5), &key).is_err(), "another site");
        assert!(verify(&SITE, &c, &d.sign(&c.ask(), SITE.origin, 1), &key).is_err(), "nobody proved who they were");
        assert!(verify(&SITE, &c, &Device::new().sign(&c.ask(), SITE.origin, 5), &key).is_err(), "another passkey");
        let copied = Key { count: 99, ..key.clone() };
        assert!(verify(&SITE, &c, &d.sign(&c.ask(), SITE.origin, 5), &copied).is_err(), "its count went back");
        let mut r = d.create(&c);
        r.id = B64.encode("key2");
        assert!(register(&SITE, &c, &r).is_err(), "a number that isn't the authenticator's");
    }

    #[test]
    fn keys_from_the_previous_version_still_verify() {
        let (c, mut d) = (Challenges::default(), Device::new());
        let point = d.pair.public_key().as_ref().to_vec();
        let cose = [&[0xa5, 1, 2, 3, 0x26, 0x20, 1, 0x21, 0x58, 32][..], &point[1..33], &[0x22, 0x58, 32], &point[33..]].concat();
        let key = from_cose(&cose, 0).unwrap();
        assert!(verify(&SITE, &c, &d.sign(&c.ask(), SITE.origin, 5), &key).is_ok());
        assert_eq!(from_cose(b"something else", 0), None);
    }
}
