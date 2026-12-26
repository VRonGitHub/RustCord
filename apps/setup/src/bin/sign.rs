//! rustcord-sign: signs RustCord's release downloads for the auto-updater.
//!
//! An installed RustCord updates itself (apps/rustcord/src/updater.rs), and
//! installs a new version only if its download carries a signature made with
//! RustCord's update key: `<download>.sig`, published beside it (the Windows
//! installer, the Linux .tar.gz and the macOS .dmg each have one). Taking
//! over the GitHub account or a release isn't enough to push code to every
//! RustCord: the key never leaves the maintainer's PC. It's kept in a file
//! sealed to their Windows account (DPAPI), outside the repository.
//!
//! ```text
//! rustcord-sign keygen                  make the key, once (prints the public key for updater.rs)
//! rustcord-sign sign <file> <version>   write <file>.sig
//! rustcord-sign public                  print the public key
//! rustcord-sign export                  print the secret key, for a backup kept offline
//! rustcord-sign import                  seal a secret key (hex, on standard input) as the key
//! ```
//!
//! `keygen`, `public`, `export` and `import` followed by `message` do the same for the key that
//! signs the RustCord team's messages (apps/rustcord/src/team_message.rs), which signs nothing
//! else: `%USERPROFILE%\.rustcord-release\message-key`.
//!
//! The key file is `%USERPROFILE%\.rustcord-release\update-key` (not under
//! AppData, which packaged apps see a copy of), or the file
//! `RUSTCORD_UPDATE_KEY` names. build-installer.cmd signs the installer with
//! it when it's there; sign-release-downloads.ps1 signs the Linux and macOS
//! downloads that GitHub Actions attached to a draft release.

use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args.as_slice() {
        ["sign", file, version] => sign(file, version),
        [command, rest @ ..] if matches!(rest, [] | ["message"]) => {
            let which = if rest.is_empty() { Which::Update } else { Which::Message };
            match *command {
                "keygen" => keygen(which),
                "public" => load(which).map(|key| println!("{}", hex(key.verifying_key().as_bytes()))),
                "export" => load(which).map(|key| println!("{}", hex(&key.to_bytes()))),
                "import" => import(which),
                _ => Err(USAGE.into()),
            }
        }
        _ => Err(USAGE.into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("rustcord-sign: {e}");
            ExitCode::FAILURE
        }
    }
}

const USAGE: &str = "usage: rustcord-sign sign <file> <version> | keygen [message] | public [message] | export [message] | import [message]";

#[derive(Clone, Copy, PartialEq)]
enum Which {
    Update,
    Message,
}

fn key_file(which: Which) -> Result<PathBuf, String> {
    if let Some(path) = std::env::var_os("RUSTCORD_UPDATE_KEY").filter(|_| which == Which::Update) {
        return Ok(PathBuf::from(path));
    }
    let home = std::env::var_os("USERPROFILE").ok_or("USERPROFILE isn't set")?;
    Ok(PathBuf::from(home).join(".rustcord-release").join(if which == Which::Update { "update-key" } else { "message-key" }))
}

fn keygen(which: Which) -> Result<(), String> {
    let path = key_file(which)?;
    if path.exists() {
        return Err(format!("{} already exists: installed copies wouldn't accept what a new key signs", path.display()));
    }
    let mut secret = [0u8; 32];
    getrandom::getrandom(&mut secret).map_err(|e| format!("no random numbers: {e}"))?;
    save(&path, &secret)?;
    let key = ed25519_dalek::SigningKey::from_bytes(&secret);
    println!("Key saved to {}", path.display());
    let (place, without) = match which {
        Which::Update => ("UPDATE_KEY in apps/rustcord/src/updater.rs", "Back it up offline (`rustcord-sign export`): without it, installed copies can't be updated any more."),
        Which::Message => ("KEY in apps/rustcord/src/team_message.rs and website/lib/team-message.js", "Lost, or in someone else's hands: make a new one and release a RustCord with it."),
    };
    println!("Public key ({place}):");
    println!("{}", hex(key.verifying_key().as_bytes()));
    println!("{without}");
    Ok(())
}

fn import(which: Which) -> Result<(), String> {
    let path = key_file(which)?;
    if path.exists() {
        return Err(format!("{} already exists", path.display()));
    }
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).map_err(|e| e.to_string())?;
    let secret: [u8; 32] = unhex(line.trim()).and_then(|b| b.try_into().ok()).ok_or("expected 64 hex digits")?;
    save(&path, &secret)?;
    println!("Key saved to {}", path.display());
    Ok(())
}

fn save(path: &std::path::Path, secret: &[u8; 32]) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let sealed = dpapi::seal(secret).ok_or("Windows couldn't seal the key")?;
    std::fs::write(path, sealed).map_err(|e| format!("{}: {e}", path.display()))
}

fn load(which: Which) -> Result<ed25519_dalek::SigningKey, String> {
    let path = key_file(which)?;
    let sealed = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let secret: [u8; 32] = dpapi::open(&sealed).and_then(|b| b.try_into().ok()).ok_or("the key file isn't one sealed by this Windows account")?;
    Ok(ed25519_dalek::SigningKey::from_bytes(&secret))
}

fn sign(file: &str, version: &str) -> Result<(), String> {
    use ed25519_dalek::Signer;
    use sha2::Digest;
    let key = load(Which::Update)?;
    let bytes = std::fs::read(file).map_err(|e| format!("{file}: {e}"))?;
    let sha256 = hex(&sha2::Sha256::digest(&bytes));
    let signature = key.sign(update_message(version, &sha256).as_bytes());
    let out = format!("{file}.sig");
    std::fs::write(&out, format!("{}\n", hex(&signature.to_bytes()))).map_err(|e| format!("{out}: {e}"))?;
    println!("Signed {file} as RustCord {version}");
    Ok(())
}

/// What is signed: the version and the download's SHA-256 (lowercase hex),
/// so a signed download can't be published again as another version. (The
/// "RustCordSetup" prefix is the same for every download.) The
/// updater builds the same text (`update_message` in updater.rs).
fn update_message(version: &str, sha256: &str) -> String {
    format!("RustCordSetup {version} {sha256}")
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len()).step_by(2).map(|i| u8::from_str_radix(text.get(i..i + 2)?, 16).ok()).collect()
}

#[cfg(windows)]
mod dpapi {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB};

    pub fn seal(plain: &[u8]) -> Option<Vec<u8>> {
        protect(plain, true)
    }

    pub fn open(sealed: &[u8]) -> Option<Vec<u8>> {
        protect(sealed, false)
    }

    fn protect(data: &[u8], seal: bool) -> Option<Vec<u8>> {
        let input = CRYPT_INTEGER_BLOB { cbData: u32::try_from(data.len()).ok()?, pbData: data.as_ptr() as *mut u8 };
        let mut output = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
        // SAFETY: `input` describes `data` (only read); Windows allocates
        // `output`, which is copied out and freed with LocalFree as documented.
        unsafe {
            let ok = if seal {
                CryptProtectData(&input, std::ptr::null(), std::ptr::null(), std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut output)
            } else {
                CryptUnprotectData(&input, std::ptr::null_mut(), std::ptr::null(), std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut output)
            };
            if ok == 0 || output.pbData.is_null() {
                return None;
            }
            let out = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
            LocalFree(output.pbData.cast());
            Some(out)
        }
    }
}

/// (Releases are signed on Windows, where the installer is built.)
#[cfg(not(windows))]
mod dpapi {
    pub fn seal(_: &[u8]) -> Option<Vec<u8>> {
        None
    }

    pub fn open(_: &[u8]) -> Option<Vec<u8>> {
        None
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_signed_text_is_the_updaters() {
        // The same text as updater.rs's test: the two must never differ.
        assert_eq!(super::update_message("0.4.48", "ab01"), "RustCordSetup 0.4.48 ab01");
        assert_eq!(super::unhex("00ff10"), Some(vec![0, 255, 16]));
        assert_eq!(super::unhex("0"), None);
        assert_eq!(super::hex(&[0, 255, 16]), "00ff10");
    }
}
