//! Encrypted Vault support powered by Windows CNG (`bcrypt.dll`).
//! Uses PBKDF2-HMAC-SHA256 (120k iterations) + AES-256-GCM authenticated encryption.
//! Zero extra Cargo dependencies; works identically offline.

use std::{
    ffi::c_void,
    fs::File,
    io::{Read, Write},
    path::Path,
    ptr::{null, null_mut},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub const PBKDF2_ITERS: u64 = 120_000;
const VERIFIER_PLAIN: &[u8] = b"SORELA-VAULT-OK-V1";
const TEXT_PREFIX: &str = "SV1:";
const FILE_MAGIC: &[u8; 4] = b"SVF1";
pub const FILE_CHUNK_SIZE: usize = 1024 * 1024; // 1 MiB

#[derive(Clone, Debug, PartialEq)]
pub struct VaultConfig {
    pub salt: Vec<u8>,
    pub nonce: Vec<u8>,
    pub ct: Vec<u8>,
    pub tag: Vec<u8>,
    pub iterations: u64,
}

#[repr(C)]
struct BcryptAuthCipherModeInfo {
    cb_size: u32,
    dw_info_version: u32,
    pb_nonce: *mut u8,
    cb_nonce: u32,
    pb_auth_data: *mut u8,
    cb_auth_data: u32,
    pb_tag: *mut u8,
    cb_tag: u32,
    pb_mac_context: *mut u8,
    cb_mac_context: u32,
    cb_aad: u32,
    cb_data: u64,
    dw_flags: u32,
}

const BCRYPT_USE_SYSTEM_PREFERRED_RNG: u32 = 0x0000_0002;
const BCRYPT_ALG_HANDLE_HMAC_FLAG: u32 = 0x0000_0008;
const BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO_VERSION: u32 = 1;

#[link(name = "bcrypt")]
unsafe extern "system" {
    fn BCryptGenRandom(h_algorithm: *mut c_void, pb_buffer: *mut u8, cb_buffer: u32, dw_flags: u32) -> i32;
    fn BCryptOpenAlgorithmProvider(
        ph_algorithm: *mut *mut c_void,
        psz_alg_id: *const u16,
        psz_implementation: *const u16,
        dw_flags: u32,
    ) -> i32;
    fn BCryptCloseAlgorithmProvider(h_algorithm: *mut c_void, dw_flags: u32) -> i32;
    fn BCryptSetProperty(
        h_object: *mut c_void,
        psz_property: *const u16,
        pb_input: *const u8,
        cb_input: u32,
        dw_flags: u32,
    ) -> i32;
    fn BCryptDeriveKeyPBKDF2(
        h_prf: *mut c_void,
        pb_password: *const u8,
        cb_password: u32,
        pb_salt: *const u8,
        cb_salt: u32,
        c_iterations: u64,
        pb_derived_key: *mut u8,
        cb_derived_key: u32,
        dw_flags: u32,
    ) -> i32;
    fn BCryptGenerateSymmetricKey(
        h_algorithm: *mut c_void,
        ph_key: *mut *mut c_void,
        pb_key_object: *mut u8,
        cb_key_object: u32,
        pb_secret: *const u8,
        cb_secret: u32,
        dw_flags: u32,
    ) -> i32;
    fn BCryptDestroyKey(h_key: *mut c_void) -> i32;
    fn BCryptEncrypt(
        h_key: *mut c_void,
        pb_input: *const u8,
        cb_input: u32,
        p_padding_info: *mut c_void,
        pb_iv: *mut u8,
        cb_iv: u32,
        pb_output: *mut u8,
        cb_output: u32,
        pcb_result: *mut u32,
        dw_flags: u32,
    ) -> i32;
    fn BCryptDecrypt(
        h_key: *mut c_void,
        pb_input: *const u8,
        cb_input: u32,
        p_padding_info: *mut c_void,
        pb_iv: *mut u8,
        cb_iv: u32,
        pb_output: *mut u8,
        cb_output: u32,
        pcb_result: *mut u32,
        dw_flags: u32,
    ) -> i32;
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

struct AlgGuard(*mut c_void);
impl Drop for AlgGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                BCryptCloseAlgorithmProvider(self.0, 0);
            }
        }
    }
}

struct KeyGuard(*mut c_void);
impl Drop for KeyGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                BCryptDestroyKey(self.0);
            }
        }
    }
}

pub fn random_bytes(out: &mut [u8]) -> Result<()> {
    let rc = unsafe { BCryptGenRandom(null_mut(), out.as_mut_ptr(), out.len() as u32, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    if rc != 0 {
        return Err(format!("Gagal menghasilkan angka acak kriptografis (0x{:08X}).", rc as u32).into());
    }
    Ok(())
}

pub fn derive_key(password: &str, salt: &[u8], iterations: u64) -> Result<[u8; 32]> {
    let alg_name = wide("SHA256");
    let mut alg: *mut c_void = null_mut();
    let rc = unsafe { BCryptOpenAlgorithmProvider(&mut alg, alg_name.as_ptr(), null(), BCRYPT_ALG_HANDLE_HMAC_FLAG) };
    if rc != 0 {
        return Err(format!("CNG SHA256 gagal (0x{:08X}).", rc as u32).into());
    }
    let _ag = AlgGuard(alg);
    let mut key = [0u8; 32];
    let pw = password.as_bytes();
    let rc = unsafe {
        BCryptDeriveKeyPBKDF2(
            alg,
            pw.as_ptr(),
            pw.len() as u32,
            salt.as_ptr(),
            salt.len() as u32,
            iterations.max(10_000),
            key.as_mut_ptr(),
            key.len() as u32,
            0,
        )
    };
    if rc != 0 {
        return Err(format!("PBKDF2 gagal (0x{:08X}).", rc as u32).into());
    }
    Ok(key)
}

fn open_aes_gcm() -> Result<AlgGuard> {
    let alg_name = wide("AES");
    let mut alg: *mut c_void = null_mut();
    let rc = unsafe { BCryptOpenAlgorithmProvider(&mut alg, alg_name.as_ptr(), null(), 0) };
    if rc != 0 {
        return Err(format!("CNG AES gagal (0x{:08X}).", rc as u32).into());
    }
    let guard = AlgGuard(alg);
    let prop = wide("ChainingMode");
    let mode = wide("ChainingModeGCM");
    let mode_bytes = unsafe { std::slice::from_raw_parts(mode.as_ptr() as *const u8, mode.len() * 2) };
    let rc = unsafe {
        BCryptSetProperty(
            guard.0,
            prop.as_ptr(),
            mode_bytes.as_ptr(),
            mode_bytes.len() as u32,
            0,
        )
    };
    if rc != 0 {
        return Err(format!("AES-GCM tidak didukung (0x{:08X}).", rc as u32).into());
    }
    Ok(guard)
}

fn make_key(alg: &AlgGuard, key: &[u8; 32]) -> Result<KeyGuard> {
    let mut h_key: *mut c_void = null_mut();
    let rc = unsafe {
        BCryptGenerateSymmetricKey(alg.0, &mut h_key, null_mut(), 0, key.as_ptr(), key.len() as u32, 0)
    };
    if rc != 0 {
        return Err(format!("Gagal membuat kunci AES (0x{:08X}).", rc as u32).into());
    }
    Ok(KeyGuard(h_key))
}

fn gcm_encrypt_with_key(h_key: &KeyGuard, nonce: &[u8; 12], plain: &[u8]) -> Result<(Vec<u8>, [u8; 16])> {
    let mut nonce_buf = *nonce;
    let mut tag = [0u8; 16];
    let mut info = BcryptAuthCipherModeInfo {
        cb_size: std::mem::size_of::<BcryptAuthCipherModeInfo>() as u32,
        dw_info_version: BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO_VERSION,
        pb_nonce: nonce_buf.as_mut_ptr(),
        cb_nonce: nonce_buf.len() as u32,
        pb_auth_data: null_mut(),
        cb_auth_data: 0,
        pb_tag: tag.as_mut_ptr(),
        cb_tag: tag.len() as u32,
        pb_mac_context: null_mut(),
        cb_mac_context: 0,
        cb_aad: 0,
        cb_data: 0,
        dw_flags: 0,
    };
    let mut ct = vec![0u8; plain.len()];
    let mut out_len: u32 = 0;
    let rc = unsafe {
        BCryptEncrypt(
            h_key.0,
            plain.as_ptr(),
            plain.len() as u32,
            &mut info as *mut _ as *mut c_void,
            null_mut(),
            0,
            ct.as_mut_ptr(),
            ct.len() as u32,
            &mut out_len,
            0,
        )
    };
    if rc != 0 {
        return Err(format!("Enkripsi AES-GCM gagal (0x{:08X}).", rc as u32).into());
    }
    ct.truncate(out_len as usize);
    Ok((ct, tag))
}

fn gcm_decrypt_with_key(h_key: &KeyGuard, nonce: &[u8; 12], ct: &[u8], tag: &[u8; 16]) -> Result<Vec<u8>> {
    let mut nonce_buf = *nonce;
    let mut tag_buf = *tag;
    let mut info = BcryptAuthCipherModeInfo {
        cb_size: std::mem::size_of::<BcryptAuthCipherModeInfo>() as u32,
        dw_info_version: BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO_VERSION,
        pb_nonce: nonce_buf.as_mut_ptr(),
        cb_nonce: nonce_buf.len() as u32,
        pb_auth_data: null_mut(),
        cb_auth_data: 0,
        pb_tag: tag_buf.as_mut_ptr(),
        cb_tag: tag_buf.len() as u32,
        pb_mac_context: null_mut(),
        cb_mac_context: 0,
        cb_aad: 0,
        cb_data: 0,
        dw_flags: 0,
    };
    let mut plain = vec![0u8; ct.len()];
    let mut out_len: u32 = 0;
    let rc = unsafe {
        BCryptDecrypt(
            h_key.0,
            ct.as_ptr(),
            ct.len() as u32,
            &mut info as *mut _ as *mut c_void,
            null_mut(),
            0,
            plain.as_mut_ptr(),
            plain.len() as u32,
            &mut out_len,
            0,
        )
    };
    if rc != 0 {
        return Err("Password salah atau data Vault rusak.".into());
    }
    plain.truncate(out_len as usize);
    Ok(plain)
}

pub fn create_config(password: &str) -> Result<(VaultConfig, [u8; 32])> {
    if password.chars().count() < 4 {
        return Err("Password Vault minimal 4 karakter.".into());
    }
    let mut salt = [0u8; 16];
    let mut nonce = [0u8; 12];
    random_bytes(&mut salt)?;
    random_bytes(&mut nonce)?;
    let key = derive_key(password, &salt, PBKDF2_ITERS)?;
    let alg = open_aes_gcm()?;
    let h_key = make_key(&alg, &key)?;
    let (ct, tag) = gcm_encrypt_with_key(&h_key, &nonce, VERIFIER_PLAIN)?;
    Ok((
        VaultConfig {
            salt: salt.to_vec(),
            nonce: nonce.to_vec(),
            ct,
            tag: tag.to_vec(),
            iterations: PBKDF2_ITERS,
        },
        key,
    ))
}

pub fn verify_password(cfg: &VaultConfig, password: &str) -> Result<[u8; 32]> {
    if cfg.nonce.len() != 12 || cfg.tag.len() != 16 || cfg.salt.is_empty() {
        return Err("Konfigurasi Vault tidak valid.".into());
    }
    let key = derive_key(password, &cfg.salt, cfg.iterations)?;
    let alg = open_aes_gcm()?;
    let h_key = make_key(&alg, &key)?;
    let mut nonce = [0u8; 12];
    let mut tag = [0u8; 16];
    nonce.copy_from_slice(&cfg.nonce);
    tag.copy_from_slice(&cfg.tag);
    let plain = gcm_decrypt_with_key(&h_key, &nonce, &cfg.ct, &tag)
        .map_err(|_| "Password Vault salah.")?;
    if plain.as_slice() != VERIFIER_PLAIN {
        return Err("Password Vault salah.".into());
    }
    Ok(key)
}

pub fn seal_text(key: &[u8; 32], plain: &str) -> Result<String> {
    let mut nonce = [0u8; 12];
    random_bytes(&mut nonce)?;
    let alg = open_aes_gcm()?;
    let h_key = make_key(&alg, key)?;
    let (ct, tag) = gcm_encrypt_with_key(&h_key, &nonce, plain.as_bytes())?;
    let mut raw = Vec::with_capacity(12 + 16 + ct.len());
    raw.extend_from_slice(&nonce);
    raw.extend_from_slice(&tag);
    raw.extend_from_slice(&ct);
    Ok(format!("{TEXT_PREFIX}{}", b64_encode(&raw)))
}

pub fn open_text(key: &[u8; 32], blob: &str) -> Result<String> {
    let Some(enc) = blob.strip_prefix(TEXT_PREFIX) else {
        return Ok(blob.to_string());
    };
    let raw = b64_decode(enc)?;
    if raw.len() < 28 {
        return Err("Data terenkripsi tidak lengkap.".into());
    }
    let mut nonce = [0u8; 12];
    let mut tag = [0u8; 16];
    nonce.copy_from_slice(&raw[..12]);
    tag.copy_from_slice(&raw[12..28]);
    let ct = &raw[28..];
    let alg = open_aes_gcm()?;
    let h_key = make_key(&alg, key)?;
    let plain = gcm_decrypt_with_key(&h_key, &nonce, ct, &tag)?;
    Ok(String::from_utf8(plain)?)
}

#[allow(dead_code)]
pub fn is_sealed_text(s: &str) -> bool {
    s.starts_with(TEXT_PREFIX)
}

/// Encrypt a file in 1 MiB AES-256-GCM chunks so even 100 MiB attachments use minimal RAM.
pub fn seal_file(key: &[u8; 32], src: &Path, dst: &Path) -> Result<()> {
    let mut fin = File::open(src)?;
    let mut fout = File::create(dst)?;
    fout.write_all(FILE_MAGIC)?;
    fout.write_all(&(FILE_CHUNK_SIZE as u32).to_le_bytes())?;
    let alg = open_aes_gcm()?;
    let h_key = make_key(&alg, key)?;
    let mut buf = vec![0u8; FILE_CHUNK_SIZE];
    loop {
        let n = fin.read(&mut buf)?;
        if n == 0 {
            break;
        }
        let mut nonce = [0u8; 12];
        random_bytes(&mut nonce)?;
        let (ct, tag) = gcm_encrypt_with_key(&h_key, &nonce, &buf[..n])?;
        fout.write_all(&(ct.len() as u32).to_le_bytes())?;
        fout.write_all(&nonce)?;
        fout.write_all(&tag)?;
        fout.write_all(&ct)?;
    }
    fout.flush()?;
    Ok(())
}

/// Encrypt in-memory bytes directly into a chunked `SVF1` file.
pub fn seal_bytes_to_file(key: &[u8; 32], plain: &[u8], dst: &Path) -> Result<()> {
    let mut fout = File::create(dst)?;
    fout.write_all(FILE_MAGIC)?;
    fout.write_all(&(FILE_CHUNK_SIZE as u32).to_le_bytes())?;
    let alg = open_aes_gcm()?;
    let h_key = make_key(&alg, key)?;
    for chunk in plain.chunks(FILE_CHUNK_SIZE) {
        let mut nonce = [0u8; 12];
        random_bytes(&mut nonce)?;
        let (ct, tag) = gcm_encrypt_with_key(&h_key, &nonce, chunk)?;
        fout.write_all(&(ct.len() as u32).to_le_bytes())?;
        fout.write_all(&nonce)?;
        fout.write_all(&tag)?;
        fout.write_all(&ct)?;
    }
    fout.flush()?;
    Ok(())
}

pub fn open_file_to_vec(key: &[u8; 32], src: &Path, max_bytes: usize) -> Result<Vec<u8>> {
    let mut fin = File::open(src)?;
    let mut magic = [0u8; 4];
    fin.read_exact(&mut magic)?;
    if &magic != FILE_MAGIC {
        return Err("Format lampiran terenkripsi tidak dikenali.".into());
    }
    let mut chunk_hdr = [0u8; 4];
    fin.read_exact(&mut chunk_hdr)?;
    let alg = open_aes_gcm()?;
    let h_key = make_key(&alg, key)?;
    let mut out = Vec::new();
    let mut len_buf = [0u8; 4];
    let mut nonce = [0u8; 12];
    let mut tag = [0u8; 16];
    let mut ct = Vec::new();
    loop {
        match fin.read_exact(&mut len_buf) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(e.into()),
        }
        let clen = u32::from_le_bytes(len_buf) as usize;
        if clen > FILE_CHUNK_SIZE + 64 || out.len().saturating_add(clen) > max_bytes {
            return Err("Ukuran lampiran melebihi batas pratinjau.".into());
        }
        fin.read_exact(&mut nonce)?;
        fin.read_exact(&mut tag)?;
        ct.resize(clen, 0);
        fin.read_exact(&mut ct)?;
        let plain = gcm_decrypt_with_key(&h_key, &nonce, &ct, &tag)?;
        out.extend_from_slice(&plain);
    }
    Ok(out)
}

pub fn open_file_to_path(key: &[u8; 32], src: &Path, dst: &Path) -> Result<()> {
    let mut fin = File::open(src)?;
    let mut magic = [0u8; 4];
    fin.read_exact(&mut magic)?;
    if &magic != FILE_MAGIC {
        return Err("Format lampiran terenkripsi tidak dikenali.".into());
    }
    let mut chunk_hdr = [0u8; 4];
    fin.read_exact(&mut chunk_hdr)?;
    let mut fout = File::create(dst)?;
    let alg = open_aes_gcm()?;
    let h_key = make_key(&alg, key)?;
    let mut len_buf = [0u8; 4];
    let mut nonce = [0u8; 12];
    let mut tag = [0u8; 16];
    let mut ct = Vec::new();
    loop {
        match fin.read_exact(&mut len_buf) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(e.into()),
        }
        let clen = u32::from_le_bytes(len_buf) as usize;
        if clen > FILE_CHUNK_SIZE + 64 {
            return Err("Chunk lampiran Vault rusak.".into());
        }
        fin.read_exact(&mut nonce)?;
        fin.read_exact(&mut tag)?;
        ct.resize(clen, 0);
        fin.read_exact(&mut ct)?;
        let plain = gcm_decrypt_with_key(&h_key, &nonce, &ct, &tag)?;
        fout.write_all(&plain)?;
    }
    fout.flush()?;
    Ok(())
}

const B64_CHARS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn b64_encode(input: &[u8]) -> String {
    let mut out = String::with_capacity((input.len() + 2) / 3 * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64_CHARS[((n >> 18) & 63) as usize] as char);
        out.push(B64_CHARS[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 { B64_CHARS[((n >> 6) & 63) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { B64_CHARS[(n & 63) as usize] as char } else { '=' });
    }
    out
}

fn b64_val(b: u8) -> Option<u32> {
    match b {
        b'A'..=b'Z' => Some((b - b'A') as u32),
        b'a'..=b'z' => Some((b - b'a' + 26) as u32),
        b'0'..=b'9' => Some((b - b'0' + 52) as u32),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

fn b64_decode(s: &str) -> Result<Vec<u8>> {
    let bytes: Vec<u8> = s.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if bytes.len() % 4 != 0 {
        return Err("Base64 tidak valid.".into());
    }
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    for chunk in bytes.chunks_exact(4) {
        let a = b64_val(chunk[0]).ok_or("Base64 tidak valid.")?;
        let b = b64_val(chunk[1]).ok_or("Base64 tidak valid.")?;
        let pad_c = chunk[2] == b'=';
        let pad_d = chunk[3] == b'=';
        let c = if pad_c { 0 } else { b64_val(chunk[2]).ok_or("Base64 tidak valid.")? };
        let d = if pad_d { 0 } else { b64_val(chunk[3]).ok_or("Base64 tidak valid.")? };
        let n = (a << 18) | (b << 12) | (c << 6) | d;
        out.push(((n >> 16) & 0xFF) as u8);
        if !pad_c {
            out.push(((n >> 8) & 0xFF) as u8);
        }
        if !pad_d {
            out.push((n & 0xFF) as u8);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vault_config_seal_and_tamper_rejected() {
        assert!(create_config("abc").is_err());
        let (cfg, key) = create_config("rahasia123").unwrap();
        assert_eq!(verify_password(&cfg, "rahasia123").unwrap(), key);
        assert!(verify_password(&cfg, "salah999").is_err());

        let ct = seal_text(&key, "Catatan penting 🔒 Sorela!").unwrap();
        assert!(is_sealed_text(&ct));
        assert!(!ct.contains("Catatan penting"));
        assert_eq!(open_text(&key, &ct).unwrap(), "Catatan penting 🔒 Sorela!");

        let mut wrong_key = key;
        wrong_key[0] ^= 0xFF;
        assert!(open_text(&wrong_key, &ct).is_err());
    }

    #[test]
    fn vault_chunked_file_roundtrip() {
        let dir = std::env::temp_dir().join(format!("sorela-vault-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let (_, key) = create_config("pass-file-test").unwrap();
        let plain: Vec<u8> = (0..(FILE_CHUNK_SIZE + 12345)).map(|i| (i % 251) as u8).collect();
        let enc_path = dir.join("enc.svf");
        let dec_path = dir.join("dec.bin");
        seal_bytes_to_file(&key, &plain, &enc_path).unwrap();
        assert_eq!(open_file_to_vec(&key, &enc_path, plain.len() + 64).unwrap(), plain);
        open_file_to_path(&key, &enc_path, &dec_path).unwrap();
        assert_eq!(std::fs::read(&dec_path).unwrap(), plain);

        let mut bad_key = key;
        bad_key[3] ^= 1;
        assert!(open_file_to_vec(&bad_key, &enc_path, plain.len() + 64).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
