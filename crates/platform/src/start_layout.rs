//! Read-only reader for the pinned area of the Windows 11 Start menu.
//!
//! Windows keeps it in `start2.bin` under the current user's
//! `StartMenuExperienceHost` package. The file is an undocumented container:
//! AES-256-CBC encrypted UTF-8 JSON (`pinnedList`), with key material derived
//! from the FILETIME in its header. Nothing here writes to the file.
use aes::cipher::generic_array::GenericArray;
use aes::cipher::{BlockDecrypt, KeyInit};
use aes::Aes256;
use serde_json::Value;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

/// One item in the default Start menu's pinned area.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StartPinned {
    /// Raw Windows id as kept by start2.bin (`W~…` or `P~…`).
    App(String),
    Folder {
        id: String,
        name: String,
        apps: Vec<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowsStartLayout {
    pub path: PathBuf,
    pub items: Vec<StartPinned>,
    /// Entries in the Windows file that could not be represented.
    pub skipped: Vec<String>,
}

const PACKAGE_PREFIX: &str = "Microsoft.Windows.StartMenuExperienceHost_";

/// Find `start2.bin` in the current user's Start menu host package, preferring
/// the newest copy if Windows left more than one state folder behind.
pub fn find_start_layout() -> Option<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA")?;
    let packages = PathBuf::from(local).join("Packages");
    let mut best: Option<(SystemTime, PathBuf)> = None;
    for entry in std::fs::read_dir(&packages).ok()?.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if !name.starts_with(PACKAGE_PREFIX) {
            continue;
        }
        let root = entry.path();
        let mut stack = vec![root];
        while let Some(dir) = stack.pop() {
            let Ok(children) = std::fs::read_dir(&dir) else { continue };
            for child in children.flatten() {
                let path = child.path();
                if path.is_dir() {
                    stack.push(path);
                } else if path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.eq_ignore_ascii_case("start2.bin")) {
                    let modified = child.metadata().and_then(|m| m.modified()).unwrap_or(UNIX_EPOCH);
                    if best.as_ref().is_none_or(|(t, _)| modified > *t) {
                        best = Some((modified, path));
                    }
                }
            }
        }
    }
    best.map(|(_, path)| path)
}

/// Read and decode the current Windows Start menu layout without changing it.
pub fn read_windows_start() -> Result<WindowsStartLayout, String> {
    let path = find_start_layout().ok_or_else(|| "start2.bin was not found".to_string())?;
    let bytes = std::fs::read(&path).map_err(|e| format!("start2.bin: {e}"))?;
    let plain = decrypt(&bytes).map_err(|e| format!("start2.bin: {e}"))?;
    let root: Value = serde_json::from_slice(&plain).map_err(|e| format!("start2.bin JSON: {e}"))?;
    let list = root.get("pinnedList").and_then(Value::as_array).ok_or_else(|| "start2.bin has no pinnedList".to_string())?;
    let mut items = Vec::new();
    let mut skipped = Vec::new();
    for (index, entry) in list.iter().enumerate() {
        let Some(obj) = entry.as_object() else {
            skipped.push(format!("pinnedList[{index}]"));
            continue;
        };
        let folder = obj.get("pinType").and_then(Value::as_u64) == Some(2) || obj.get("items").and_then(Value::as_array).is_some();
        if folder {
            let id = obj.get("id").and_then(Value::as_str).unwrap_or_default().to_string();
            let name = obj.get("name").and_then(Value::as_str).unwrap_or_default().to_string();
            let mut apps = Vec::new();
            if let Some(list) = obj.get("items").and_then(Value::as_array) {
                for item in list {
                    let nested = item.get("pinType").and_then(Value::as_u64) == Some(2) || item.get("items").and_then(Value::as_array).is_some();
                    if nested {
                        skipped.push(item.get("id").and_then(Value::as_str).unwrap_or("nested folder").to_string());
                    } else if let Some(id) = item.get("id").and_then(Value::as_str).filter(|id| !id.is_empty()) {
                        apps.push(id.to_string());
                    } else {
                        skipped.push(format!("{} item", if name.is_empty() { "folder" } else { &name }));
                    }
                }
            }
            items.push(StartPinned::Folder { id, name, apps });
        } else if let Some(id) = obj.get("id").and_then(Value::as_str).filter(|id| !id.is_empty()) {
            items.push(StartPinned::App(id.to_string()));
        } else {
            skipped.push(format!("pinnedList[{index}]"));
        }
    }
    Ok(WindowsStartLayout { path, items, skipped })
}

struct Mt19937 {
    mt: [u32; 624],
    index: usize,
}

impl Mt19937 {
    fn new(seed: u32) -> Self {
        let mut mt = [0u32; 624];
        mt[0] = seed;
        for i in 1..624 {
            let s = mt[i - 1] ^ (mt[i - 1] >> 30);
            mt[i] = 1_812_433_253u32.wrapping_mul(s).wrapping_add(i as u32);
        }
        Self { mt, index: 624 }
    }
    fn twist(&mut self) {
        for i in 0..624 {
            let y = (self.mt[i] & 0x8000_0000) | (self.mt[(i + 1) % 624] & 0x7fff_ffff);
            self.mt[i] = self.mt[(i + 397) % 624] ^ (y >> 1) ^ if y & 1 != 0 { 0x9908_b0df } else { 0 };
        }
        self.index = 0;
    }
    fn next(&mut self) -> u32 {
        if self.index >= 624 {
            self.twist();
        }
        let mut y = self.mt[self.index];
        self.index += 1;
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

fn uniform(mt: &mut Mt19937, r: u32) -> u32 {
    if r == 0 {
        return 0;
    }
    if r == u32::MAX {
        return mt.next();
    }
    let b = (r as u64 + 1) as u32;
    let max = u32::MAX as u64;
    loop {
        let v = mt.next() as u64;
        if !(max / b as u64 <= v / b as u64 && max % b as u64 != r as u64) {
            return (v % b as u64) as u32;
        }
    }
}

fn alpha_numeric(seed: u32, len: usize) -> Vec<u8> {
    let mut mt = Mt19937::new(seed);
    let mut v;
    loop {
        v = mt.next();
        if (v as u64 / 0x3e9) <= 0x417873 {
            break;
        }
    }
    mt.discard((v % 0x3e9) as usize);
    let mut out = Vec::with_capacity(len);
    for _ in 0..len {
        loop {
            v = mt.next();
            if (v as u64 / 0x60) <= 0x2aaaaa9 {
                break;
            }
        }
        out.push((v % 0x60) as u8 + 0x20);
    }
    out
}

fn key_and_iv(low: u32, high: u32) -> ([u8; 32], [u8; 16]) {
    let mut mt = Mt19937::new(high ^ low ^ 0x3b21_d91e);
    let key_seed = mt.next();
    let key_len = 64 + uniform(&mut mt, 64) as usize;
    let iv_seed = mt.next();
    let key = alpha_numeric(key_seed, key_len);
    let iv = alpha_numeric(iv_seed, 16);
    let mut k = [0u8; 32];
    let mut i = [0u8; 16];
    k.copy_from_slice(&key[..32]);
    i.copy_from_slice(&iv[..16]);
    (k, i)
}

fn decrypt(data: &[u8]) -> Result<Vec<u8>, String> {
    if data.len() < 44 {
        return Err("file is too short".into());
    }
    let low = u32::from_le_bytes(data[0x20..0x24].try_into().unwrap());
    let high = u32::from_le_bytes(data[0x24..0x28].try_into().unwrap());
    let total = u32::from_le_bytes(data[0x28..0x2c].try_into().unwrap()) as usize;
    let ct_len = total.checked_sub(0x200).ok_or("invalid ciphertext length")?;
    if 44 + total != data.len() {
        return Err("unexpected file size".into());
    }
    if ct_len == 0 || ct_len % 16 != 0 {
        return Err("invalid AES block length".into());
    }
    let mut pad = Mt19937::new(0x00af_4d97 ^ low);
    let pre_pad = (pad.next() & 0x1ff) as usize;
    let start = 0x2c + pre_pad;
    let end = start.checked_add(ct_len).ok_or("invalid ciphertext range")?;
    let ct = data.get(start..end).ok_or("ciphertext outside the file")?;

    let (key, iv) = key_and_iv(low, high);
    let cipher = Aes256::new(GenericArray::from_slice(&key));
    let mut previous = [0u8; 16];
    previous.copy_from_slice(&iv);
    let mut plain = Vec::with_capacity(ct.len());
    for chunk in ct.chunks_exact(16) {
        let mut block = GenericArray::clone_from_slice(chunk);
        cipher.decrypt_block(&mut block);
        for i in 0..16 {
            plain.push(block[i] ^ previous[i]);
        }
        previous.copy_from_slice(chunk);
    }
    let pad_len = *plain.last().ok_or("empty plaintext")? as usize;
    if pad_len == 0 || pad_len > 16 || pad_len > plain.len() || !plain[plain.len() - pad_len..].iter().all(|&b| b as usize == pad_len) {
        return Err("invalid padding".into());
    }
    plain.truncate(plain.len() - pad_len);
    Ok(plain)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &str = "00112233445566778899aabbccddeeffffeeddccbbaa9988776655443322110000006dc64717da0130030000c896f866836a98d2d4cd31dc4001e6262b0aa3f8725d62b0f8f1edbddcec0d08250da06fc2596133b95f25c135b0ed1dbeb85965b7bf3c7b70d310c505f4df6cf6b1bcb63eee3c0a80e5d07fa3bb3462f0f89f1541f60a157332f868602d4d81b300d2d83eefd21fab04694e3d84c5c8df045d9bba6ed43411f1f7d3bfa4c67307332f56945dc381e93e7bd1f0f0a19b2be8e3c6481b1a5c4769acc3d5f69b0e4f5ede93d6891d83a917a3f8f231cf4203168ef3e03a2c00c7c43d45cd232303626dc1561d4b958b04ec23e2f786ab4001dbb43dd1bea1adbfb23ff7596fae9af43e74256497d3b5e97c30feaeafb752bc4657b615bdc5f2d50381046b0515184c47df6e4e00a6895afb1bbc6e0e3e278fd4cde728b0b1b5f6d26e69301c05c6b84f78e932b8c95148087cd89791ae7ec2d4ef210ff0c1d1b8c68a7e8d42b06ab28b79e2a0cdf5a4ea41608d596878a6033b831702247c1c968811eb8ebd888531d743e746a55b7bf5ec1359e6649f9a5b542e11de3909c55525910234577864ba01a4f6a11d91d205d19594769439fbc61fe9bb15a1b0784baa80a5c55a783f408cf851e29e8f8f65cf6b9f7c8111a3ad4c3634896569a54c73db0d78e4d24d327177ae7482b31d5d8c4ec2731e9a5a6f2693cbbd85b50ea652857e7a5b7a3cbf77234e599c53e19bbdf37ab5c23adce9d2e77cf036013122f5b10b724a7f346b46866a5e9b3e9e7932578b72488973f6e46fd62a51adec2b46b5a69a8665ca8603708838dae4a32d94a848860f396fc702d567d02f4a42d6a4f10918c5f76de846e9899e6042ac0825f3396e867d21f422998a2dfcc21c4df49bcc6f32ce85151b03dfd9b04455ca1992d0391ffb96fb7a067fee99d747e9c5252d22021bb6ac0d95ff74bcc7efb09136df9d3faac813a332b55a2b7efcc14bf743614103bf77864d1363d4295ab785b5a651be031d138471b75660f6174f123d53317c5680724226d7fb60f29edc13e125b8064fde597f04d334055e52880c9ba2d87b1160d6bd71cae0019eb0c763a8fbcb60d9dab306ea20b1e94adc9852707756b939046293d995e25a6a1f44318f9f47f92883b27887a60ca87af11bd3e84d7dfeb59984ac2040fbf168ebaf44911dcc89c3db";

    fn unhex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }

    #[test]
    fn decrypts_the_start2_container() {
        let bytes = unhex(FIXTURE);
        let plain = decrypt(&bytes).unwrap();
        let text = String::from_utf8(plain).unwrap();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["other"], "kept");
        assert_eq!(v["pinnedList"][1]["name"], "Работа");
        assert_eq!(v["pinnedList"][1]["items"][1]["id"], r"W~C:\\Tools\\two.exe");
    }

    #[test]
    fn rejects_changed_or_truncated_files() {
        let mut bytes = unhex(FIXTURE);
        assert!(decrypt(&bytes).is_ok());
        bytes[0x28] ^= 1;
        assert!(decrypt(&bytes).is_err());
        let mut short = unhex(FIXTURE);
        short.truncate(40);
        assert!(decrypt(&short).is_err());
    }
}
