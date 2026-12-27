//! Windows 11 Start Menu pinned items and folders (`start2.bin`).
use smooth_core::start::{parse_windows_pins, StartPin};
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
use windows::Win32::Security::Cryptography::{
    BCryptCloseAlgorithmProvider, BCryptDecrypt, BCryptDestroyKey, BCryptGenerateSymmetricKey, BCryptOpenAlgorithmProvider, BCryptSetProperty, BCRYPT_AES_ALGORITHM, BCRYPT_ALG_HANDLE,
    BCRYPT_BLOCK_PADDING, BCRYPT_CHAINING_MODE, BCRYPT_CHAIN_MODE_CBC, BCRYPT_KEY_HANDLE,
};
use windows::Win32::Storage::FileSystem::{FindCloseChangeNotification, FindFirstChangeNotificationW, FindNextChangeNotification, FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE};
use windows::Win32::System::Threading::{WaitForSingleObject, INFINITE};

const START_HOST_PKG: &str = "Microsoft.Windows.StartMenuExperienceHost_cw5n1h2txyewy";
const SEED_XOR_SYM: u32 = 0x3b21_d91e;
const SEED_XOR_PAD: u32 = 0x00af_4d97;

struct Mt19937 {
    mt: [u32; 624],
    idx: usize,
}

impl Mt19937 {
    fn new(seed: u32) -> Self {
        let mut mt = [0u32; 624];
        mt[0] = seed;
        for i in 1..624 {
            let s = mt[i - 1] ^ (mt[i - 1] >> 30);
            mt[i] = 1812433253u32.wrapping_mul(s).wrapping_add(i as u32);
        }
        Self { mt, idx: 624 }
    }
    fn twist(&mut self) {
        for i in 0..624 {
            let y = (self.mt[i] & 0x8000_0000) | (self.mt[(i + 1) % 624] & 0x7fff_ffff);
            self.mt[i] = self.mt[(i + 397) % 624] ^ (y >> 1) ^ if y & 1 != 0 { 0x9908_b0df } else { 0 };
        }
        self.idx = 0;
    }
    fn next(&mut self) -> u32 {
        if self.idx >= 624 {
            self.twist();
        }
        let mut y = self.mt[self.idx];
        self.idx += 1;
        y ^= y >> 11;
        y ^= (y << 7) & 0x9d2c_5680;
        y ^= (y << 15) & 0xefc6_0000;
        y ^= y >> 18;
        y
    }
    fn discard(&mut self, n: usize) {
        for _ in 0..n {
            self.next();
        }
    }
}

fn uniform_uint(mt: &mut Mt19937, range: u32) -> u32 {
    if range == 0 {
        return 0;
    }
    if range == u32::MAX {
        return mt.next();
    }
    let bound = range + 1;
    loop {
        let v = mt.next();
        if !((u32::MAX / bound) <= (v / bound) && (u32::MAX % bound) != range) {
            return v % bound;
        }
    }
}

fn alpha_numeric(seed: u32, len: usize) -> Vec<u8> {
    let mut mt = Mt19937::new(seed);
    let mut v;
    loop {
        v = mt.next();
        if v / 0x3e9 <= 0x41_7873 {
            break;
        }
    }
    mt.discard((v % 0x3e9) as usize);
    let mut out = Vec::with_capacity(len);
    for _ in 0..len {
        loop {
            v = mt.next();
            if v / 0x60 <= 0x02aa_aaa9 {
                break;
            }
        }
        out.push(((v % 0x60) + 0x20) as u8);
    }
    out
}

struct AlgGuard(BCRYPT_ALG_HANDLE);
impl Drop for AlgGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = BCryptCloseAlgorithmProvider(self.0, 0);
        }
    }
}

struct KeyGuard(BCRYPT_KEY_HANDLE);
impl Drop for KeyGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = BCryptDestroyKey(self.0);
        }
    }
}

fn aes_cbc_decrypt(ct: &[u8], key: &[u8], iv: &[u8]) -> Option<Vec<u8>> {
    unsafe {
        let mut alg = BCRYPT_ALG_HANDLE::default();
        BCryptOpenAlgorithmProvider(&mut alg, BCRYPT_AES_ALGORITHM, None, Default::default()).ok().ok()?;
        let _alg = AlgGuard(alg);

        let mode = BCRYPT_CHAIN_MODE_CBC.as_wide();
        let mode_bytes = std::slice::from_raw_parts(mode.as_ptr() as *const u8, (mode.len() + 1) * 2);
        BCryptSetProperty(alg.into(), BCRYPT_CHAINING_MODE, mode_bytes, 0).ok().ok()?;

        let mut kh = BCRYPT_KEY_HANDLE::default();
        BCryptGenerateSymmetricKey(alg, &mut kh, None, key, 0).ok().ok()?;
        let _kh = KeyGuard(kh);

        let mut iv_mut = iv.to_vec();
        let mut len = 0u32;
        BCryptDecrypt(kh, Some(ct), None, Some(iv_mut.as_mut_slice()), None, &mut len, BCRYPT_BLOCK_PADDING).ok().ok()?;

        let mut iv_mut = iv.to_vec();
        let mut out = vec![0u8; len as usize];
        BCryptDecrypt(kh, Some(ct), None, Some(iv_mut.as_mut_slice()), Some(out.as_mut_slice()), &mut len, BCRYPT_BLOCK_PADDING).ok().ok()?;
        out.truncate(len as usize);
        Some(out)
    }
}

/// Decrypt the Windows 11 `start2.bin` container into its UTF-8 JSON payload.
pub fn decrypt_start2(buf: &[u8]) -> Option<Vec<u8>> {
    if buf.len() < 44 {
        return None;
    }
    let ft_low = u32::from_le_bytes(buf[0x20..0x24].try_into().ok()?);
    let ft_high = u32::from_le_bytes(buf[0x24..0x28].try_into().ok()?);
    let total_len = u32::from_le_bytes(buf[0x28..0x2c].try_into().ok()?) as usize;
    if total_len <= 0x200 || !(total_len - 0x200).is_multiple_of(16) || 44 + total_len > buf.len() {
        return None;
    }
    let ct_len = total_len - 0x200;
    let pre_pad = (Mt19937::new(SEED_XOR_PAD ^ ft_low).next() & 0x1ff) as usize;
    let start = 0x2c + pre_pad;
    let end = start.checked_add(ct_len)?;
    if end > buf.len() {
        return None;
    }
    let mut sym_mt = Mt19937::new(ft_high ^ ft_low ^ SEED_XOR_SYM);
    let key_seed = sym_mt.next();
    let key_len = 64 + uniform_uint(&mut sym_mt, 64) as usize;
    let iv_seed = sym_mt.next();
    let key = alpha_numeric(key_seed, key_len);
    let iv = alpha_numeric(iv_seed, 16);
    if key.len() < 32 || iv.len() != 16 {
        return None;
    }
    aes_cbc_decrypt(&buf[start..end], &key[..32], &iv)
}

/// Path to the active user's `start2.bin`, if present.
pub fn start2_path() -> Option<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA")?;
    let pkg = PathBuf::from(local).join("Packages").join(START_HOST_PKG);
    for dir in ["LocalState", "TempState", "RoamingState"] {
        let p = pkg.join(dir).join("start2.bin");
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

/// Pinned apps and folders from the Windows 11 Start Menu. `None` if unavailable or unreadable.
pub fn pins() -> Option<Vec<StartPin>> {
    let path = start2_path()?;
    let bytes = std::fs::read(path).ok()?;
    let plain = decrypt_start2(&bytes)?;
    parse_windows_pins(&plain)
}

/// Notifies whenever Windows writes `start2.bin`.
pub fn watch(post: crate::Post<()>) {
    let Some(dir) = start2_path().and_then(|p| p.parent().map(Path::to_path_buf)) else {
        return;
    };
    crate::util::thread("start-watch", move || unsafe {
        let Ok(h) = FindFirstChangeNotificationW(&windows::core::HSTRING::from(dir.as_os_str()), false, FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_LAST_WRITE) else {
            return;
        };
        if h.is_invalid() {
            return;
        }
        struct DirGuard(HANDLE);
        impl Drop for DirGuard {
            fn drop(&mut self) {
                unsafe {
                    let _ = FindCloseChangeNotification(self.0);
                }
            }
        }
        let _guard = DirGuard(h);
        loop {
            if WaitForSingleObject(h, INFINITE) != WAIT_OBJECT_0 {
                break;
            }
            if FindNextChangeNotification(h).is_err() {
                break;
            }
            post(());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use smooth_core::start::StartFolder;

    #[test]
    fn reads_local_windows_start2_if_present() {
        if let Some(p) = start2_path() {
            let bytes = std::fs::read(p).unwrap();
            let plain = decrypt_start2(&bytes).expect("decrypt local start2.bin");
            let parsed = parse_windows_pins(&plain).expect("parse local start2.bin JSON");
            // Sanity: at least verify valid JSON structure parsed.
            assert!(std::str::from_utf8(&plain).unwrap().contains("pinnedList"));
            let _ = parsed;
        }
    }

    #[test]
    fn rejects_corrupt_or_short_start2_buffers() {
        assert!(decrypt_start2(&[]).is_none());
        assert!(decrypt_start2(&[0u8; 44]).is_none());
        let mut bad = vec![0u8; 600];
        bad[0x28..0x2c].copy_from_slice(&512u32.to_le_bytes());
        assert!(decrypt_start2(&bad).is_none());
        bad[0x28..0x2c].copy_from_slice(&528u32.to_le_bytes());
        assert!(decrypt_start2(&bad).is_none());
    }

    #[test]
    fn mt19937_matches_reference_first_outputs() {
        let mut mt = Mt19937::new(5489);
        assert_eq!(mt.next(), 3499211612);
        assert_eq!(mt.next(), 581869302);
        assert_eq!(mt.next(), 3890346734);
    }

    #[test]
    fn keeps_folders_from_parsed_payload() {
        let json = br#"{"pinnedList":[{"id":"{1}","pinType":2,"name":"Tools","items":[{"id":"W~cmd.exe"}]}]}"#;
        assert_eq!(parse_windows_pins(json), Some(vec![StartPin::Folder(StartFolder { id: "{1}".into(), name: "Tools".into(), items: vec!["cmd.exe".into()] })]));
    }
}
