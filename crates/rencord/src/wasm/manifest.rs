//! `manifest.json`: the metadata and settings a WASM plugin declares next to
//! its `.wasm` module.

use crate::settings::{SettingDef, SettingKind};
use crate::PluginMeta;
use serde::Deserialize;
use std::path::Path;

#[derive(Debug, Deserialize)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    pub description: String,
    pub author: String,
    pub version: String,
    #[serde(default)]
    pub storage: bool,
    #[serde(default)]
    settings: Vec<ManifestSetting>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum ManifestSetting {
    Bool {
        key: String,
        label: String,
        #[serde(default)]
        description: String,
        default: bool,
    },
    Text {
        key: String,
        label: String,
        #[serde(default)]
        description: String,
        #[serde(default)]
        default: String,
        #[serde(default)]
        placeholder: String,
        #[serde(default)]
        multiline: bool,
    },
    Number {
        key: String,
        label: String,
        #[serde(default)]
        description: String,
        default: f64,
        min: f64,
        max: f64,
    },
    Select {
        key: String,
        label: String,
        #[serde(default)]
        description: String,
        default: String,
        options: Vec<SelectOption>,
    },
}

#[derive(Debug, Deserialize)]
struct SelectOption {
    value: String,
    label: String,
}

/// Plugin metadata lives as long as the process, so its strings are leaked
/// once (the `PluginMeta` and `SettingDef` types borrow `'static` data).
fn leak_str(s: &str) -> &'static str {
    Box::leak(s.to_owned().into_boxed_str())
}

impl Manifest {
    pub fn load(path: &Path) -> Result<Manifest, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("couldn't read {}: {e}", path.display()))?;
        serde_json::from_str(&text).map_err(|e| format!("invalid manifest {}: {e}", path.display()))
    }

    pub fn setting_defs(&self) -> Vec<SettingDef> {
        self.settings
            .iter()
            .map(|s| match s {
                ManifestSetting::Bool { key, label, description, default } => SettingDef {
                    key: leak_str(key),
                    label: leak_str(label),
                    description: leak_str(description),
                    kind: SettingKind::Bool { default: *default },
                },
                ManifestSetting::Text { key, label, description, default, placeholder, multiline } => SettingDef {
                    key: leak_str(key),
                    label: leak_str(label),
                    description: leak_str(description),
                    kind: SettingKind::Text {
                        default: leak_str(default),
                        multiline: *multiline,
                        placeholder: leak_str(placeholder),
                    },
                },
                ManifestSetting::Number { key, label, description, default, min, max } => SettingDef {
                    key: leak_str(key),
                    label: leak_str(label),
                    description: leak_str(description),
                    kind: SettingKind::Number { default: *default, min: *min, max: *max },
                },
                ManifestSetting::Select { key, label, description, default, options } => {
                    let options: Vec<(&'static str, &'static str)> =
                        options.iter().map(|o| (leak_str(&o.value), leak_str(&o.label))).collect();
                    SettingDef {
                        key: leak_str(key),
                        label: leak_str(label),
                        description: leak_str(description),
                        kind: SettingKind::Select {
                            default: leak_str(default),
                            options: Box::leak(options.into_boxed_slice()),
                        },
                    }
                }
            })
            .collect()
    }

    /// A WASM plugin isn't a Vencord port, and it starts disabled: the user
    /// turns it on once they've reviewed it.
    pub fn to_plugin_meta(&self) -> PluginMeta {
        PluginMeta {
            id: leak_str(&self.id),
            name: leak_str(&self.name),
            description: leak_str(&self.description),
            authors: Box::leak(Box::new([leak_str(&self.author)])),
            vencord_equivalent: None,
            default_enabled: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{
  "id": "OpenSteamLinksInApp",
  "name": "Open Steam Links In App",
  "description": "Opens steam: links in Steam instead of the browser.",
  "author": "you",
  "version": "1.0.0",
  "settings": [
    { "kind": "bool", "key": "enabled", "label": "Enabled", "description": "", "default": true }
  ]
}"#;

    #[test]
    fn loads_a_manifest_from_json() {
        let m: Manifest = serde_json::from_str(SAMPLE).unwrap();
        assert_eq!(m.id, "OpenSteamLinksInApp");
        assert_eq!(m.setting_defs().len(), 1);
    }

    #[test]
    fn a_missing_required_field_is_a_load_error() {
        assert!(serde_json::from_str::<Manifest>(r#"{"name": "no id"}"#).is_err());
    }

    #[test]
    fn to_plugin_meta_leaks_the_strings_and_fills_in_the_rest() {
        let m: Manifest = serde_json::from_str(SAMPLE).unwrap();
        let meta = m.to_plugin_meta();
        assert_eq!(meta.id, "OpenSteamLinksInApp");
        assert_eq!(meta.name, "Open Steam Links In App");
        assert_eq!(meta.authors, &["you"]);
        assert_eq!(meta.vencord_equivalent, None);
        assert!(!meta.default_enabled);
    }

    #[test]
    fn setting_defs_map_each_kind() {
        let m: Manifest = serde_json::from_str(
            r#"{
  "id": "x", "name": "x", "description": "x", "author": "x", "version": "1",
  "settings": [
    { "kind": "bool", "key": "b", "label": "B", "default": true },
    { "kind": "text", "key": "t", "label": "T", "default": "hi", "placeholder": "p", "multiline": true },
    { "kind": "number", "key": "n", "label": "N", "default": 2.5, "min": 0, "max": 10 },
    { "kind": "select", "key": "s", "label": "S", "default": "a",
      "options": [ { "value": "a", "label": "A" }, { "value": "b", "label": "B" } ] }
  ]
}"#,
        )
        .unwrap();
        let defs = m.setting_defs();
        assert_eq!(defs.len(), 4);
        assert!(matches!(defs[0].kind, SettingKind::Bool { default: true }));
        match &defs[1].kind {
            SettingKind::Text { default, multiline, placeholder } => {
                assert_eq!((*default, *multiline, *placeholder), ("hi", true, "p"));
            }
            other => panic!("expected text, got {other:?}"),
        }
        assert!(matches!(defs[2].kind, SettingKind::Number { default, min, max } if default == 2.5 && min == 0.0 && max == 10.0));
        match &defs[3].kind {
            SettingKind::Select { default, options } => {
                assert_eq!(*default, "a");
                assert_eq!(*options, &[("a", "A"), ("b", "B")]);
            }
            other => panic!("expected select, got {other:?}"),
        }
    }

    #[test]
    fn load_reads_a_manifest_file_and_reports_missing_files() {
        let dir = std::env::temp_dir().join(format!("rencord-manifest-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("manifest.json");
        std::fs::write(&path, SAMPLE).unwrap();
        assert_eq!(Manifest::load(&path).unwrap().version, "1.0.0");
        std::fs::remove_dir_all(&dir).unwrap();

        assert!(Manifest::load(&dir.join("missing.json")).is_err());
    }
}
