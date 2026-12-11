use std::{io::Read, os::unix::fs::PermissionsExt, path::Path};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use rand::{TryRngCore, rngs::OsRng};
use ring::{aead, hmac};

use super::Error;

pub struct Key(aead::LessSafeKey);

impl Key {
    pub fn from_file(path: &Path) -> anyhow::Result<Self> {
        let file = std::fs::File::open(path)?;
        let metadata = file.metadata()?;
        anyhow::ensure!(
            metadata.is_file() && metadata.permissions().mode() & 0o007 == 0,
            "AB_MFA_KEY_FILE must be a restricted regular file"
        );
        let mut contents = String::new();
        file.take(256).read_to_string(&mut contents)?;
        anyhow::ensure!(contents.len() < 256, "AB_MFA_KEY_FILE is too large");
        let key = URL_SAFE_NO_PAD.decode(contents.trim())?;
        let key = aead::UnboundKey::new(&aead::AES_256_GCM, &key)
            .map_err(|_| anyhow::anyhow!("AB_MFA_KEY_FILE must contain a base64url 32-byte key"))?;
        Ok(Self(aead::LessSafeKey::new(key)))
    }

    pub fn enroll(&self, user: uuid::Uuid) -> Result<(String, Vec<u8>), Error> {
        let mut secret = random::<20>()?;
        let display = base32(&secret);
        let nonce = random::<12>()?;
        let tag = self
            .0
            .seal_in_place_separate_tag(
                aead::Nonce::assume_unique_for_key(nonce),
                aead::Aad::from(user.as_bytes()),
                &mut secret,
            )
            .map_err(|_| Error::Entropy)?;
        let mut sealed = Vec::from(nonce);
        sealed.extend_from_slice(&secret);
        sealed.extend_from_slice(tag.as_ref());
        Ok((display, sealed))
    }

    pub fn step(
        &self,
        user: uuid::Uuid,
        sealed: &[u8],
        code: &str,
        now: i64,
        last: i64,
    ) -> Result<i64, Error> {
        let (nonce, ciphertext) = sealed.split_at_checked(12).ok_or(Error::Schema)?;
        let mut ciphertext = ciphertext.to_vec();
        let secret = self
            .0
            .open_in_place(
                aead::Nonce::try_assume_unique_for_key(nonce).map_err(|_| Error::Schema)?,
                aead::Aad::from(user.as_bytes()),
                &mut ciphertext,
            )
            .map_err(|_| Error::MfaKey)?;
        let key = hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, secret);
        let step = now.div_euclid(30);
        // Current step only. An accepted code is never valid twice for this account.
        if step <= last || !totp_matches(&key, step, code) {
            return Err(Error::SecondFactor);
        }
        Ok(step)
    }
}

fn totp_matches(key: &hmac::Key, step: i64, code: &str) -> bool {
    let mac = hmac::sign(key, &step.to_be_bytes());
    let bytes = mac.as_ref();
    let offset = usize::from(bytes[19] & 15);
    let slice = bytes[offset..offset + 4]
        .try_into()
        .expect("HMAC-SHA1 truncation");
    let expected = (u32::from_be_bytes(slice) & 0x7fff_ffff) % 1_000_000;
    // The comparisons below operate on a fixed length without exiting on a mismatch.
    let formatted = format!("{expected:06}");
    code.len() == 6
        && formatted
            .bytes()
            .zip(code.bytes())
            .fold(0, |diff, (a, b)| diff | (a ^ b))
            == 0
}

fn base32(secret: &[u8; 20]) -> String {
    const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let mut result = String::with_capacity(32);
    for chunk in secret.chunks_exact(5) {
        let bits = u64::from_be_bytes([0, 0, 0, chunk[0], chunk[1], chunk[2], chunk[3], chunk[4]]);
        for shift in (0..8).rev() {
            result.push(ALPHABET[((bits >> (shift * 5)) & 31) as usize] as char);
        }
    }
    result
}

fn random<const N: usize>() -> Result<[u8; N], Error> {
    let mut bytes = [0; N];
    OsRng
        .try_fill_bytes(&mut bytes)
        .map_err(|_| Error::Entropy)?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc_6238_sha1_vector_and_lifetime() {
        let key = hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, b"12345678901234567890");
        assert!(totp_matches(&key, 1, "287082"));
        assert!(!totp_matches(&key, 2, "287082"));
        assert_eq!(
            base32(b"12345678901234567890"),
            "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ"
        );
    }
}
