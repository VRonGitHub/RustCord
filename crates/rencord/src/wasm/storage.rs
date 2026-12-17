//! Per-plugin storage: one blob per plugin in a directory, size-capped on write and on read.
//!
//! Each file starts with a header naming the plugin id it belongs to, so a file can only be
//! read back by the exact id that wrote it, even on filesystems that treat `Demo` and `demo`
//! as the same name.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// Largest blob a plugin may save. Bounds the caller's data only; the header is extra.
pub const STORAGE_CAP_BYTES: usize = 8 * 1024 * 1024;

/// Whether `plugin_id` is acceptable as a storage owner. The primary protection against
/// escaping the directory is that filenames are the hex encoding of the id (see
/// [`hex_encode`]), which must stay: it alone already prevents any escape. These checks are
/// an additional layer on top of it, rejecting ids that would be unsafe as a raw filename:
/// separators, NUL, `:` (a Windows drive prefix or alternate-stream marker), `.`/`..` and
/// Windows device names. Ids come from plugin manifests, so they are rejected rather than
/// rewritten.
fn is_valid_plugin_id(plugin_id: &str) -> bool {
    !plugin_id.is_empty()
        && !plugin_id.contains(['/', '\\', '\0', ':'])
        && plugin_id != "."
        && plugin_id != ".."
        && !is_windows_device_name(plugin_id)
}

/// Windows treats `CON.anything` and `con ` as the device `CON`: the name before the first
/// `.`, with trailing spaces ignored, compared case-insensitively.
fn is_windows_device_name(plugin_id: &str) -> bool {
    let stem = plugin_id.split('.').next().unwrap_or("").trim_end_matches(' ');
    let upper = stem.to_ascii_uppercase();
    let is_port_device = |prefix: &str| {
        upper
            .strip_prefix(prefix)
            .is_some_and(|n| n.len() == 1 && (b'1'..=b'9').contains(&n.as_bytes()[0]))
    };
    matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        || is_port_device("COM")
        || is_port_device("LPT")
}

/// Lowercase hex of the id's UTF-8 bytes. Only `0-9a-f` can appear in a filename, and
/// ids that differ in any byte (including case) get different names on every filesystem.
fn hex_encode(plugin_id: &str) -> String {
    plugin_id.bytes().map(|b| format!("{b:02x}")).collect()
}

fn storage_path(dir: &Path, plugin_id: &str) -> PathBuf {
    dir.join(format!("{}.json", hex_encode(plugin_id)))
}

/// The file contents for `data` owned by `plugin_id`: the id's length as a little-endian
/// `u32`, the id's UTF-8 bytes, then the data.
fn frame(plugin_id: &str, data: &[u8]) -> Result<Vec<u8>, String> {
    let id = plugin_id.as_bytes();
    let id_len = u32::try_from(id.len()).map_err(|_| "plugin id is too long".to_string())?;
    let mut out = Vec::with_capacity(4 + id.len() + data.len());
    out.extend_from_slice(&id_len.to_le_bytes());
    out.extend_from_slice(id);
    out.extend_from_slice(data);
    Ok(out)
}

/// Reads the data after a header, or `None` if the header names a different id, is missing,
/// or the data is over the cap. The header is compared against `id` by its length first, so
/// the id buffer is sized from the caller's id, never from the file.
fn read_owned_data(mut file: File, id: &[u8]) -> Option<Vec<u8>> {
    let mut len = [0u8; 4];
    file.read_exact(&mut len).ok()?;
    if u32::from_le_bytes(len) as usize != id.len() {
        return None;
    }
    let mut stored = vec![0u8; id.len()];
    file.read_exact(&mut stored).ok()?;
    if stored != id {
        return None;
    }
    // One byte past the cap is enough to detect an oversized file without reading all of it.
    let mut data = Vec::new();
    file.take(STORAGE_CAP_BYTES as u64 + 1).read_to_end(&mut data).ok()?;
    (data.len() <= STORAGE_CAP_BYTES).then_some(data)
}

/// The plugin's saved blob, or an empty `Vec` if the id is invalid, the file is missing or
/// unreadable, its header names a different id (including files from before headers existed),
/// or its data is over the cap.
pub fn load_storage(dir: &Path, plugin_id: &str) -> Vec<u8> {
    if !is_valid_plugin_id(plugin_id) {
        return Vec::new();
    }
    let Ok(file) = File::open(storage_path(dir, plugin_id)) else {
        return Vec::new();
    };
    read_owned_data(file, plugin_id.as_bytes()).unwrap_or_default()
}

/// Replaces the plugin's blob. The framed file is written and synced to a temp file in the
/// same directory, then renamed over the real file, so a crash leaves either the old blob or
/// the new one. Invalid ids and oversized data are rejected before anything touches the disk.
pub fn save_storage(dir: &Path, plugin_id: &str, data: &[u8]) -> Result<(), String> {
    if !is_valid_plugin_id(plugin_id) {
        return Err(format!("invalid plugin id {plugin_id:?}"));
    }
    if data.len() > STORAGE_CAP_BYTES {
        return Err(format!(
            "storage for {plugin_id} is {} bytes, over the {STORAGE_CAP_BYTES}-byte cap",
            data.len()
        ));
    }
    let framed = frame(plugin_id, data)?;
    let path = storage_path(dir, plugin_id);
    let tmp = path.with_extension("json.tmp");
    let result = write_synced(&tmp, &framed).and_then(|()| fs::rename(&tmp, &path));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result.map_err(|e| e.to_string())
}

fn write_synced(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut file = File::create(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::env;
    use std::process;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A scratch directory under the OS temp dir, removed when dropped.
    pub(crate) struct TempDir(PathBuf);

    impl TempDir {
        pub(crate) fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    pub(crate) fn tempdir() -> TempDir {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = env::temp_dir().join(format!("rencord-storage-{}-{n}", process::id()));
        fs::create_dir_all(&path).unwrap();
        TempDir(path)
    }

    #[test]
    fn storage_round_trips_through_save_and_load() {
        let dir = tempdir();
        save_storage(dir.path(), "demo", b"hello").unwrap();
        assert_eq!(load_storage(dir.path(), "demo"), b"hello");
    }

    #[test]
    fn storage_over_the_cap_is_rejected_and_old_data_kept() {
        let dir = tempdir();
        save_storage(dir.path(), "demo", b"hello").unwrap();
        let huge = vec![0u8; STORAGE_CAP_BYTES + 1];
        assert!(save_storage(dir.path(), "demo", &huge).is_err());
        assert_eq!(load_storage(dir.path(), "demo"), b"hello");
    }

    #[test]
    fn data_at_exactly_the_cap_round_trips() {
        let dir = tempdir();
        let full = vec![1u8; STORAGE_CAP_BYTES];
        save_storage(dir.path(), "demo", &full).unwrap();
        assert_eq!(load_storage(dir.path(), "demo"), full);
    }

    #[test]
    fn traversal_ids_are_rejected_and_write_nothing_outside_the_directory() {
        let dir = tempdir();
        let escape = format!("../rencord-escape-{}", process::id());
        // `dir/../<escape>.json` resolves to `<temp-dir>/rencord-escape-<pid>.json`, the spot
        // an unchecked save would have written to.
        let outside = dir.path().join(format!("{escape}.json"));

        assert!(save_storage(dir.path(), &escape, b"evil").is_err());
        assert!(!outside.exists());
        assert!(load_storage(dir.path(), &escape).is_empty());
    }

    #[test]
    fn invalid_ids_are_all_rejected() {
        let dir = tempdir();
        for id in ["", ".", "..", "../evil", "a/b", "a\\b", "a\0b", "C:evil", "a:stream"] {
            assert!(save_storage(dir.path(), id, b"x").is_err(), "saved with id {id:?}");
            assert!(load_storage(dir.path(), id).is_empty(), "loaded with id {id:?}");
        }
        // Nothing was written into the directory under any of those ids.
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn windows_device_names_are_rejected_whatever_their_case_or_extension() {
        let dir = tempdir();
        for id in ["CON", "con", "PRN", "aux", "NUL", "com1", "LPT9", "CONIN$", "conout$"] {
            assert!(save_storage(dir.path(), id, b"x").is_err(), "saved with id {id:?}");
        }
        for id in ["NUL.json", "com5.txt", "CON ", "lpt1 .x"] {
            assert!(save_storage(dir.path(), id, b"x").is_err(), "saved with id {id:?}");
        }
        // Names that only look similar are fine.
        for id in ["CONSOLE", "COM10", "LPT0", "Console"] {
            save_storage(dir.path(), id, b"x").unwrap();
            assert_eq!(load_storage(dir.path(), id), b"x", "id {id:?}");
        }
    }

    #[test]
    fn ids_differing_only_in_case_get_separate_files() {
        let dir = tempdir();
        save_storage(dir.path(), "Demo", b"upper").unwrap();
        save_storage(dir.path(), "demo", b"lower").unwrap();

        assert_ne!(storage_path(dir.path(), "Demo"), storage_path(dir.path(), "demo"));
        assert!(storage_path(dir.path(), "Demo").exists());
        assert!(storage_path(dir.path(), "demo").exists());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
        assert_eq!(load_storage(dir.path(), "Demo"), b"upper");
        assert_eq!(load_storage(dir.path(), "demo"), b"lower");
    }

    #[test]
    fn a_differently_cased_id_does_not_read_another_plugins_data() {
        let dir = tempdir();
        save_storage(dir.path(), "Demo", b"secret").unwrap();
        assert!(load_storage(dir.path(), "demo").is_empty());
        assert_eq!(load_storage(dir.path(), "Demo"), b"secret");
    }

    #[test]
    fn filenames_are_the_hex_of_the_id() {
        assert_eq!(hex_encode("Demo"), "44656d6f");
        assert_eq!(hex_encode("demo"), "64656d6f");
        let dir = tempdir();
        assert_eq!(storage_path(dir.path(), "Demo"), dir.path().join("44656d6f.json"));
    }

    #[test]
    fn a_file_whose_header_names_another_id_loads_as_empty() {
        // Written directly, so the header check is what is being tested: this file sits at the
        // `demo` path but its header names `Demo`.
        let dir = tempdir();
        fs::write(storage_path(dir.path(), "demo"), frame("Demo", b"secret").unwrap()).unwrap();
        assert!(load_storage(dir.path(), "demo").is_empty());
    }

    #[test]
    fn a_file_without_a_header_loads_as_empty() {
        let dir = tempdir();
        for contents in [&b"hello"[..], &b""[..], &b"\x04\x00"[..]] {
            fs::write(storage_path(dir.path(), "demo"), contents).unwrap();
            assert!(load_storage(dir.path(), "demo").is_empty(), "contents {contents:?}");
        }
    }

    #[test]
    fn a_leftover_temp_file_does_not_block_or_leak_into_saves() {
        let dir = tempdir();
        let tmp = storage_path(dir.path(), "demo").with_extension("json.tmp");
        fs::write(&tmp, b"half-written").unwrap();
        save_storage(dir.path(), "demo", b"fresh").unwrap();
        assert_eq!(load_storage(dir.path(), "demo"), b"fresh");
        assert!(!tmp.exists());
    }

    #[test]
    fn a_file_over_the_cap_on_disk_loads_as_empty() {
        // The header is correct, so only the size check can reject this file.
        let dir = tempdir();
        let oversized = frame("demo", &vec![7u8; STORAGE_CAP_BYTES + 1]).unwrap();
        fs::write(storage_path(dir.path(), "demo"), oversized).unwrap();
        assert!(load_storage(dir.path(), "demo").is_empty());
    }
}
