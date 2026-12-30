use aes_gcm::{aead::{Aead, KeyInit}, Aes256Gcm, Nonce};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use hmac::{Hmac, Mac};
use rand::RngCore;
use sha2::{Digest, Sha256};
use std::path::Path;

pub fn load_or_create_key(data_dir: &Path) -> [u8; 32] {
    let p = data_dir.join("secret.key");
    if let Ok(bytes) = std::fs::read(&p) {
        if bytes.len() == 32 {
            let mut k = [0u8; 32];
            k.copy_from_slice(&bytes);
            return k;
        }
    }
    let mut k = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut k);
    std::fs::write(&p, k).ok();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600)).ok();
    }
    k
}

pub fn seal(key: &[u8; 32], plain: &str) -> Result<String, String> {
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|e| e.to_string())?;
    let mut nonce = [0u8; 12];
    rand::rngs::OsRng.fill_bytes(&mut nonce);
    let ct = cipher.encrypt(Nonce::from_slice(&nonce), plain.as_bytes()).map_err(|e| e.to_string())?;
    let mut out = nonce.to_vec();
    out.extend_from_slice(&ct);
    Ok(B64.encode(out))
}

pub fn open(key: &[u8; 32], b64: &str) -> Result<String, String> {
    let data = B64.decode(b64).map_err(|e| e.to_string())?;
    if data.len() < 13 { return Err("invalid ciphertext".into()); }
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|e| e.to_string())?;
    let pt = cipher.decrypt(Nonce::from_slice(&data[..12]), &data[12..]).map_err(|_| "decrypt failed".to_string())?;
    String::from_utf8(pt).map_err(|e| e.to_string())
}

pub fn sha256_hex(data: &[u8]) -> String { hex::encode(Sha256::digest(data)) }

pub fn hmac_sha256_hex(key: &[u8], body: &[u8]) -> String {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(key).expect("hmac key");
    mac.update(body);
    hex::encode(mac.finalize().into_bytes())
}

/// 常量时间比较，防时序侧信道
pub fn ct_eq(a: &str, b: &str) -> bool {
    if a.len() != b.len() { return false; }
    let mut diff = 0u8;
    for (x, y) in a.bytes().zip(b.bytes()) { diff |= x ^ y; }
    diff == 0
}

pub fn verify_github_signature(secret: &str, body: &[u8], sig_header: Option<&str>) -> bool {
    let Some(sig) = sig_header else { return false; };
    let expected = format!("sha256={}", hmac_sha256_hex(secret.as_bytes(), body));
    ct_eq(&expected, sig)
}

pub fn hash_password(password: &str, salt_hex: &str) -> String {
    // PBKDF2-HMAC-SHA256, 10k 迭代
    let salt = hex::decode(salt_hex).unwrap_or_default();
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(password.as_bytes()).expect("pw key");
    mac.update(&salt);
    mac.update(&1u32.to_be_bytes());
    let mut u: Vec<u8> = mac.finalize().into_bytes().to_vec();
    let mut out = u.clone();
    for _ in 1..10_000 {
        let mut m = <Hmac<Sha256> as Mac>::new_from_slice(password.as_bytes()).expect("pw key");
        m.update(&u);
        u = m.finalize().into_bytes().to_vec();
        for (a, b) in out.iter_mut().zip(&u) { *a ^= *b; }
    }
    hex::encode(out)
}

pub fn mask_secrets(line: &str, secrets: &[String]) -> String {
    let mut s = line.to_string();
    for sec in secrets {
        if sec.len() >= 3 { s = s.replace(sec, "***"); }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn roundtrip_and_hmac() {
        let key = [7u8; 32];
        let enc = seal(&key, "s3cr3t-value").unwrap();
        assert_eq!(open(&key, &enc).unwrap(), "s3cr3t-value");
        assert_ne!(enc, seal(&key, "s3cr3t-value").unwrap());
        assert!(!verify_github_signature("k", b"{}", None));
    }

    #[test]
    fn hmac_and_mask() {
        let sig = format!("sha256={}", hmac_sha256_hex(b"key", b"payload"));
        assert!(verify_github_signature("key", b"payload", Some(&sig)));
        assert!(!verify_github_signature("key", b"other", Some(&sig)));
        assert_eq!(mask_secrets("token=abc12345 ok", &["abc12345".to_string()]), "token=*** ok");
        let h = hash_password("pw", "00112233445566778899aabbccddeeff");
        assert_eq!(h, hash_password("pw", "00112233445566778899aabbccddeeff"));
        assert_ne!(h, hash_password("pw2", "00112233445566778899aabbccddeeff"));
    }
}
