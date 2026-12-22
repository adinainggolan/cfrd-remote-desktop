use hmac::{Hmac, Mac};
use rand::RngCore;
use sha2::{Digest, Sha256};

type HmacSha256 = Hmac<Sha256>;

const KEY_DOMAIN_PREFIX: &[u8] = b"cfrd-auth-v2-pbkdf2:";
const PBKDF2_ITERATIONS: u32 = 60_000;

/// Generate a cryptographically secure 32-byte random challenge nonce.
pub fn generate_nonce() -> [u8; 32] {
    let mut nonce = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut nonce);
    nonce
}

/// Generate a human-friendly strong random password (e.g. `abcd-efgh-ijkl-mnop`)
/// when the user does not specify one explicitly.
pub fn generate_password() -> String {
    // Unambiguous alphanumeric charset (excludes 0/O, 1/I/l)
    const CHARSET: &[u8] = b"23456789abcdefghjkmnpqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ";
    let mut rng = rand::thread_rng();
    let mut raw = [0u8; 16];
    rng.fill_bytes(&mut raw);

    let mut out = String::with_capacity(19);
    for (i, b) in raw.iter().enumerate() {
        if i > 0 && i % 4 == 0 {
            out.push('-');
        }
        let idx = (*b as usize) % CHARSET.len();
        out.push(CHARSET[idx] as char);
    }
    out
}

/// Derive a 32-byte key from the shared password using PBKDF2-HMAC-SHA256.
fn derive_key(password: &str) -> [u8; 32] {
    // Domain-separated salt: prefix || sha256(prefix || password_len)
    let mut salt_hasher = Sha256::new();
    salt_hasher.update(KEY_DOMAIN_PREFIX);
    salt_hasher.update((password.len() as u64).to_le_bytes());
    let salt = salt_hasher.finalize();

    // PBKDF2-HMAC-SHA256 (single 32-byte block, block index = 1)
    let mut prf_init = HmacSha256::new_from_slice(password.as_bytes())
        .expect("HMAC accepts any key length");
    let mut u = {
        let mut mac = prf_init.clone();
        mac.update(&salt);
        mac.update(&1u32.to_be_bytes());
        mac.finalize().into_bytes()
    };
    let mut dk = u;
    for _ in 1..PBKDF2_ITERATIONS {
        let mut mac = prf_init.clone();
        mac.update(&u);
        u = mac.finalize().into_bytes();
        for (dst, src) in dk.iter_mut().zip(u.iter()) {
            *dst ^= *src;
        }
    }
    let _ = &mut prf_init;

    let mut key = [0u8; 32];
    key.copy_from_slice(&dk);
    key
}

/// Compute HMAC-SHA256 challenge response from the shared password and server nonce.
pub fn compute_auth_response(password: &str, nonce: &[u8; 32]) -> [u8; 32] {
    let key = derive_key(password);
    let mut mac = HmacSha256::new_from_slice(&key).expect("HMAC accepts any key length");
    mac.update(nonce);
    let result = mac.finalize().into_bytes();
    let mut out = [0u8; 32];
    out.copy_from_slice(&result);
    out
}

/// Constant-time verification of the client's HMAC-SHA256 challenge response.
pub fn verify_auth_response(password: &str, nonce: &[u8; 32], response: &[u8; 32]) -> bool {
    let key = derive_key(password);
    let mut mac = HmacSha256::new_from_slice(&key).expect("HMAC accepts any key length");
    mac.update(nonce);
    mac.verify_slice(response).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auth_roundtrip_succeeds_and_rejects_wrong_password() {
        let nonce = generate_nonce();
        let resp = compute_auth_response("secret-pass-123", &nonce);
        assert!(verify_auth_response("secret-pass-123", &nonce, &resp));
        assert!(!verify_auth_response("wrong-pass", &nonce, &resp));

        let mut tampered = resp;
        tampered[0] ^= 0xFF;
        assert!(!verify_auth_response("secret-pass-123", &nonce, &tampered));
    }

    #[test]
    fn generated_password_has_expected_format() {
        let pwd = generate_password();
        assert_eq!(pwd.len(), 19);
        assert_eq!(pwd.matches('-').count(), 3);
    }
}
