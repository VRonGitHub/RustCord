//! Files of this computer that an AI app names: which of them it may send,
//! and where what it downloads goes.

use std::path::{Path, PathBuf};

/// Folders nobody means to send something from: keys and logins.
const SECRET_FOLDERS: [&str; 14] = [
    ".ssh", ".gnupg", ".aws", ".azure", ".kube", ".docker", ".config/gcloud", ".password-store", "keychains", "user data", "microsoft/credentials", "microsoft/protect", "leveldb", "session storage",
];
/// Names of files that hold keys and logins.
const SECRET_NAMES: [&str; 16] = [
    ".netrc", "_netrc", ".npmrc", ".pypirc", ".git-credentials", "credentials", "credentials.json", "login data", "cookies", "cookies.sqlite", "logins.json", "key4.db", "wallet.dat", "accounts.json", "ntuser.dat", "sam",
];
const SECRET_ENDINGS: [&str; 9] = ["pem", "key", "ppk", "pfx", "p12", "kdbx", "keystore", "jks", "ovpn"];

/// Whether `path` looks like it holds keys or logins.
fn is_secret(path: &Path, own_folder: Option<&Path>) -> bool {
    if own_folder.is_some_and(|own| path.starts_with(own)) {
        return true;
    }
    let plain = path.to_string_lossy().replace('\\', "/").to_lowercase();
    let name = plain.rsplit('/').next().unwrap_or_default();
    let folder = plain.strip_suffix(name).unwrap_or_default();
    SECRET_FOLDERS.iter().any(|f| folder.contains(&format!("/{f}/")))
        || SECRET_NAMES.contains(&name)
        || name == ".env"
        || name.starts_with(".env.")
        || name.ends_with(".env")
        || ["id_rsa", "id_dsa", "id_ecdsa", "id_ed25519"].iter().any(|k| name.starts_with(k))
        || Path::new(name).extension().and_then(|e| e.to_str()).is_some_and(|e| SECRET_ENDINGS.contains(&e))
}

/// A file to send: its real place and its size.
#[derive(Clone, Debug)]
pub struct File {
    pub path: PathBuf,
    pub name: String,
    pub size: u64,
}

/// The files an AI app wants to send, if they are there and may go out.
pub fn to_send(paths: &[String]) -> Result<Vec<File>, String> {
    let own = crate::paths::config_dir().and_then(|d| d.canonicalize().ok());
    paths.iter().map(|p| file(p, own.as_deref())).collect()
}

fn file(given: &str, own_folder: Option<&Path>) -> Result<File, String> {
    let path = Path::new(given.trim());
    if !path.is_absolute() {
        return Err(format!("\"{given}\" isn't a full path. RustCord runs in a folder of its own, so give the whole path of each file."));
    }
    // (Where it really is: a link in an ordinary folder may lead anywhere.)
    let real = path.canonicalize().map_err(|e| format!("There is no file at {given} ({e})."))?;
    let about = std::fs::metadata(&real).map_err(|e| format!("{given} can't be read ({e})."))?;
    if !about.is_file() {
        return Err(format!("{given} isn't a file. Put a folder into an archive to send it."));
    }
    if is_secret(&real, own_folder) || is_secret(path, own_folder) {
        return Err(format!("RustCord doesn't send {given} for an AI app: files like it hold keys and logins. Your user can attach it by hand."));
    }
    let name = path.file_name().map_or_else(|| "file".into(), |n| n.to_string_lossy().into_owned());
    Ok(File { path: shown(&real), name, size: about.len() })
}

/// A picture to use as an icon, an emoji and the like, as Discord takes it:
/// if it has more than `most` bytes, shrunk to `side` pixels.
pub async fn picture(path: &str, side: u32, most: usize) -> Result<String, String> {
    let file = to_send(&[path.to_owned()])?.remove(0);
    if file.size > 50 << 20 {
        return Err(format!("{path} is too big for a picture."));
    }
    let made = tokio::task::spawn_blocking(move || crate::ui::server_settings::prepare_image(&file.path, side, most).map(|p| p.data_uri));
    made.await.map_err(|e| e.to_string())?
}

/// `path` as people write it: Windows puts `\\?\` before a path it looked up.
pub fn shown(path: &Path) -> PathBuf {
    let s = path.to_string_lossy();
    match s.strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with("UNC\\") => PathBuf::from(rest),
        _ => path.to_path_buf(),
    }
}

/// Where a download called `name` goes: into `folder`, or else the Downloads
/// folder, under a name that isn't taken.
pub fn place_for(name: &str, folder: Option<&str>) -> Result<PathBuf, String> {
    let folder = match folder {
        Some(f) => {
            let f = PathBuf::from(f.trim());
            if !f.is_absolute() {
                return Err("`folder` has to be a full path.".into());
            }
            if !f.is_dir() {
                return Err(format!("There is no folder {}.", f.display()));
            }
            f
        }
        None => directories::UserDirs::new().and_then(|d| d.download_dir().map(Path::to_path_buf)).ok_or("RustCord found no Downloads folder: give a `folder`.")?,
    };
    // (Only the last part of it: what others call their files doesn't pick the folder.)
    let plain = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let plain: String = plain.chars().map(|c| if c.is_control() || r#"<>:"|?*"#.contains(c) { '_' } else { c }).collect();
    let plain = plain.trim_matches(['.', ' ']);
    let plain = match plain.split('.').next().unwrap_or_default().to_ascii_lowercase().as_str() {
        "" => "file".to_owned(),
        // (Windows keeps these names for itself, whatever comes after the dot.)
        "con" | "prn" | "aux" | "nul" | "com1" | "com2" | "com3" | "com4" | "lpt1" | "lpt2" | "lpt3" => format!("_{plain}"),
        _ => plain.to_owned(),
    };
    let (stem, end) = match plain.rsplit_once('.') {
        Some((stem, end)) if !stem.is_empty() => (stem.to_owned(), format!(".{end}")),
        _ => (plain.clone(), String::new()),
    };
    (0..1000)
        .map(|n| folder.join(if n == 0 { plain.clone() } else { format!("{stem} ({n}){end}") }))
        .find(|p| !p.exists())
        .ok_or_else(|| format!("{} is full of files called {plain}.", folder.display()))
}

/// Writes a file that wasn't there (one that came meanwhile stays as it is).
pub fn write_new(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    let wrong = |e: std::io::Error| format!("{} couldn't be written: {e}", path.display());
    let mut file = std::fs::File::options().write(true).create_new(true).open(path).map_err(wrong)?;
    file.write_all(bytes).map_err(wrong)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_and_logins_stay_here() {
        let own = Path::new("/home/me/.config/rustcord");
        for p in [
            "/home/me/.ssh/config", "/home/me/project/.env", "/home/me/project/.env.local", "/home/me/id_ed25519", "/home/me/server.pem", "/home/me/Passwords.kdbx",
            "C:\\Users\\me\\AppData\\Local\\Google\\Chrome\\User Data\\Default\\Login Data", "/home/me/.config/rustcord/prefs.json", "/home/me/.aws/credentials",
        ] {
            assert!(is_secret(Path::new(p), Some(own)), "{p}");
        }
        for p in ["/home/me/Pictures/crab.png", "C:\\Users\\me\\Desktop\\notes.txt", "/home/me/keyboard.jpg", "/home/me/environment.md"] {
            assert!(!is_secret(Path::new(p), Some(own)), "{p}");
        }
    }

    #[test]
    fn a_file_is_given_by_its_whole_path() {
        assert!(file("crab.png", None).unwrap_err().contains("full path"));
        let dir = std::env::temp_dir().join(format!("rustcord-mcp-files-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("crab.txt");
        std::fs::write(&path, b"crab").unwrap();
        let found = file(path.to_str().unwrap(), None).unwrap();
        assert_eq!((found.name.as_str(), found.size), ("crab.txt", 4));
        assert!(!found.path.to_string_lossy().starts_with(r"\\?\"));
        assert!(file(dir.to_str().unwrap(), None).unwrap_err().contains("isn't a file"));
        assert!(file(dir.join("nothing").to_str().unwrap(), None).unwrap_err().contains("no file"));
        // A download never replaces a file, nor picks its folder by its name.
        let folder = dir.to_str().unwrap();
        assert_eq!(place_for("../../crab.txt", Some(folder)).unwrap(), dir.join("crab (1).txt"));
        assert_eq!(place_for("a:b?.png", Some(folder)).unwrap(), dir.join("a_b_.png"));
        assert_eq!(place_for("..", Some(folder)).unwrap(), dir.join("file"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
