//! Optional Ed25519 manifest signature verification using `ring`.
//!
//! When `OAG_UPDATE_PUBKEY_HEX` (64 hex chars / 32-byte Ed25519 public key) is
//! baked at compile time, callers verify the detached signature over the raw
//! `version.json` bytes before trusting any version URL or SHA-256 checksum.

use ring::signature::{UnparsedPublicKey, ED25519};

pub fn configured_pubkey_hex() -> Option<&'static str> {
    option_env!("OAG_UPDATE_PUBKEY_HEX").filter(|s| !s.trim().is_empty())
}

pub fn verify_ed25519_hex(
    payload: &[u8],
    pubkey_hex: &str,
    sig_hex: &str,
) -> Result<(), String> {
    let pubkey = hex::decode(pubkey_hex.trim())
        .map_err(|_| "некорректный hex публичного ключа обновления".to_owned())?;
    let sig = hex::decode(sig_hex.trim())
        .map_err(|_| "некорректный hex подписи манифеста".to_owned())?;
    if pubkey.len() != 32 {
        return Err("публичный ключ Ed25519 должен быть длиной 32 байта".to_owned());
    }
    if sig.len() != 64 {
        return Err("подпись Ed25519 должна быть длиной 64 байта".to_owned());
    }
    UnparsedPublicKey::new(&ED25519, &pubkey)
        .verify(payload, &sig)
        .map_err(|_| "подпись манифеста обновления не прошла проверку Ed25519".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::rand::SystemRandom;
    use ring::signature::{Ed25519KeyPair, KeyPair};

    #[test]
    fn verifies_valid_and_rejects_tampered_ed25519_manifest() {
        let rng = SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).expect("keygen");
        let kp = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).expect("parse");
        let payload = br#"{"version":"2.0.0","sha256":"abc"}"#;
        let sig = kp.sign(payload);
        let pub_hex = hex::encode(kp.public_key().as_ref());
        let sig_hex = hex::encode(sig.as_ref());

        assert!(verify_ed25519_hex(payload, &pub_hex, &sig_hex).is_ok());
        assert!(verify_ed25519_hex(br#"{"version":"2.0.1","sha256":"abc"}"#, &pub_hex, &sig_hex).is_err());
        assert!(verify_ed25519_hex(payload, "deadbeef", &sig_hex).is_err());
        assert!(verify_ed25519_hex(payload, &pub_hex, "00").is_err());
    }
}
