//! Repositorio persistente de perfis TOML com validacao estrita de nomes e
//! escrita atomica via arquivo temporario + rename no mesmo diretorio.

use nvpanel_core::{CoreError, GpuProfile};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
use thiserror::Error;

pub const DEFAULT_PROFILES_DIR: &str = "/etc/nvpanel/profiles";
pub const DEFAULT_BOOT_PROFILE_PATH: &str = "/etc/nvpanel/boot.toml";

static TMP_FILE_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Error)]
pub enum ProfileStoreError {
    #[error("nome de perfil invalido '{0}': permitido apenas [a-zA-Z0-9_-] com 1..=64 caracteres")]
    InvalidName(String),
    #[error("nome interno do perfil '{actual}' diverge do arquivo esperado '{expected}'")]
    NameMismatch { expected: String, actual: String },
    #[error("perfil '{0}' nao encontrado")]
    NotFound(String),
    #[error("erro de validacao/TOML do perfil: {0}")]
    Core(#[from] CoreError),
    #[error("erro de I/O em {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

/// Valida o nome de um perfil contra path traversal e caracteres invalidos.
pub fn validate_profile_name(name: &str) -> Result<(), ProfileStoreError> {
    nvpanel_core::validate_profile_name(name)
        .map_err(|_| ProfileStoreError::InvalidName(name.to_owned()))
}

#[derive(Debug, Clone)]
pub struct ProfileStore {
    profiles_dir: PathBuf,
    boot_profile_path: PathBuf,
}

impl Default for ProfileStore {
    fn default() -> Self {
        Self::new(
            PathBuf::from(DEFAULT_PROFILES_DIR),
            PathBuf::from(DEFAULT_BOOT_PROFILE_PATH),
        )
    }
}

impl ProfileStore {
    pub fn new(profiles_dir: impl Into<PathBuf>, boot_profile_path: impl Into<PathBuf>) -> Self {
        Self {
            profiles_dir: profiles_dir.into(),
            boot_profile_path: boot_profile_path.into(),
        }
    }

    fn profile_path(&self, name: &str) -> Result<PathBuf, ProfileStoreError> {
        validate_profile_name(name)?;
        Ok(self.profiles_dir.join(format!("{name}.toml")))
    }

    /// Lista em ordem alfabetica todos os nomes de perfis validos salvos.
    pub fn list(&self) -> Result<Vec<String>, ProfileStoreError> {
        let entries = match fs::read_dir(&self.profiles_dir) {
            Ok(rd) => rd,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(source) => {
                return Err(ProfileStoreError::Io {
                    path: self.profiles_dir.clone(),
                    source,
                });
            }
        };

        let mut names = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|source| ProfileStoreError::Io {
                path: self.profiles_dir.clone(),
                source,
            })?;
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("toml") {
                continue;
            }
            if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                if validate_profile_name(stem).is_ok() {
                    names.push(stem.to_owned());
                }
            }
        }

        names.sort();
        Ok(names)
    }

    /// Carrega e valida um perfil pelo nome, garantindo que o campo `name` interno
    /// corresponda exatamente ao nome do arquivo solicitado.
    pub fn load(&self, name: &str) -> Result<GpuProfile, ProfileStoreError> {
        let path = self.profile_path(name)?;
        let content = match fs::read_to_string(&path) {
            Ok(c) => c,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Err(ProfileStoreError::NotFound(name.to_owned()));
            }
            Err(source) => return Err(ProfileStoreError::Io { path, source }),
        };
        let profile = GpuProfile::from_toml_str(&content)?;
        if profile.name != name {
            return Err(ProfileStoreError::NameMismatch {
                expected: name.to_owned(),
                actual: profile.name,
            });
        }
        Ok(profile)
    }

    /// Valida e salva um perfil atomicamente em `<profiles_dir>/<name>.toml`.
    pub fn save(&self, profile: &GpuProfile) -> Result<(), ProfileStoreError> {
        let path = self.profile_path(&profile.name)?;
        profile.validate()?;
        let toml_body = profile.to_toml_string()?;
        atomic_write_string(&path, &toml_body)
    }

    /// Remove um perfil salvo pelo nome.
    pub fn delete(&self, name: &str) -> Result<(), ProfileStoreError> {
        let path = self.profile_path(name)?;
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                Err(ProfileStoreError::NotFound(name.to_owned()))
            }
            Err(source) => Err(ProfileStoreError::Io { path, source }),
        }
    }

    /// Carrega o perfil exclusivo de boot (`/etc/nvpanel/boot.toml`), se existir.
    pub fn load_boot_profile(&self) -> Result<Option<GpuProfile>, ProfileStoreError> {
        let content = match fs::read_to_string(&self.boot_profile_path) {
            Ok(c) => c,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(source) => {
                return Err(ProfileStoreError::Io {
                    path: self.boot_profile_path.clone(),
                    source,
                });
            }
        };
        Ok(Some(GpuProfile::from_toml_str(&content)?))
    }

    /// Salva atomicamente o perfil exclusivo de boot.
    pub fn save_boot_profile(&self, profile: &GpuProfile) -> Result<(), ProfileStoreError> {
        validate_profile_name(&profile.name)?;
        profile.validate()?;
        let toml_body = profile.to_toml_string()?;
        atomic_write_string(&self.boot_profile_path, &toml_body)
    }
}

fn atomic_write_string(path: &Path, content: &str) -> Result<(), ProfileStoreError> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|source| ProfileStoreError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }
    }

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let pid = std::process::id();
    let seq = TMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_name = format!(
        ".{}.tmp.{pid}.{seq}.{nanos}",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("profile.toml")
    );
    let tmp_path = path.with_file_name(tmp_name);

    let write_res = (|| -> std::io::Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)?;
        file.write_all(content.as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp_path, path)?;
        Ok(())
    })();

    if let Err(source) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(ProfileStoreError::Io {
            path: path.to_path_buf(),
            source,
        });
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_store(label: &str) -> (ProfileStore, PathBuf) {
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "nvpanel_profiles_{label}_{}_{seq}_{nanos}",
            std::process::id()
        ));
        let store = ProfileStore::new(root.join("profiles"), root.join("boot.toml"));
        (store, root)
    }

    #[test]
    fn blocks_path_traversal_and_invalid_profile_names() {
        let (store, root) = temp_store("invalid_names");

        let too_long = "a".repeat(65);
        for bad in [
            "",
            ".",
            "..",
            "../evil",
            "../etc/passwd",
            "a/b",
            "a\\b",
            "bad\0name",
            "bad name",
            "perfil.toml",
            too_long.as_str(),
        ] {
            assert!(
                matches!(
                    validate_profile_name(bad),
                    Err(ProfileStoreError::InvalidName(_))
                ),
                "esperava rejeicao para {bad:?}"
            );
            assert!(matches!(
                store.load(bad),
                Err(ProfileStoreError::InvalidName(_))
            ));
            assert!(matches!(
                store.delete(bad),
                Err(ProfileStoreError::InvalidName(_))
            ));

            let mut prof = GpuProfile::stock_default();
            prof.name = bad.to_owned();
            assert!(matches!(
                store.save(&prof),
                Err(ProfileStoreError::InvalidName(_))
            ));
        }

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn atomic_save_load_list_delete_and_boot_profile() {
        let (store, root) = temp_store("crud");

        assert!(store.list().unwrap().is_empty());
        assert!(store.load_boot_profile().unwrap().is_none());

        let mut p1 = GpuProfile::stock_default();
        p1.name = String::from("gaming_01");
        p1.power_limit_mw = 135_000;
        p1.mem_offset_mhz = 150;

        let mut p2 = GpuProfile::stock_default();
        p2.name = String::from("silent-desktop");
        p2.power_limit_mw = 90_000;

        store.save(&p1).unwrap();
        store.save(&p2).unwrap();

        assert_eq!(
            store.list().unwrap(),
            vec![String::from("gaming_01"), String::from("silent-desktop")]
        );
        assert_eq!(store.load("gaming_01").unwrap(), p1);
        assert_eq!(store.load("silent-desktop").unwrap(), p2);

        store.save_boot_profile(&p2).unwrap();
        assert_eq!(store.load_boot_profile().unwrap(), Some(p2.clone()));

        store.delete("gaming_01").unwrap();
        assert_eq!(store.list().unwrap(), vec![String::from("silent-desktop")]);
        assert!(matches!(
            store.load("gaming_01"),
            Err(ProfileStoreError::NotFound(_))
        ));
        assert!(matches!(
            store.delete("gaming_01"),
            Err(ProfileStoreError::NotFound(_))
        ));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn load_rejects_internal_name_mismatch_and_save_enforces_full_profile_validation() {
        let (store, root) = temp_store("mismatch");

        let mut mismatch = GpuProfile::stock_default();
        mismatch.name = String::from("other-name");
        fs::create_dir_all(root.join("profiles")).unwrap();
        fs::write(
            root.join("profiles").join("expected-name.toml"),
            mismatch.to_toml_string().unwrap(),
        )
        .unwrap();

        assert!(matches!(
            store.load("expected-name"),
            Err(ProfileStoreError::NameMismatch { expected, actual })
                if expected == "expected-name" && actual == "other-name"
        ));

        let mut bad_fan = GpuProfile::stock_default();
        bad_fan.name = String::from("bad-fan");
        bad_fan.fan.speed_percent = 105;
        assert!(matches!(
            store.save(&bad_fan),
            Err(ProfileStoreError::Core(CoreError::InvalidFanSpeed(105)))
        ));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn store_loads_legacy_unversioned_toml_persists_schema_v1_and_rejects_future_schema() {
        let (store, root) = temp_store("schema_v1");
        fs::create_dir_all(root.join("profiles")).unwrap();

        let legacy = r#"
name = "legacy_boot"
power_limit_mw = 120000
mem_offset_mhz = 100
[core]
mode = "NvmlOffset"
offset_mhz = 45
locked_max_clock_mhz = 0
[core.point_offsets_khz]
[fan]
mode = "Auto"
speed_percent = 0
[fan_curve]
hysteresis_c = 3
critical_temp_c = 85
[[fan_curve.points]]
temp_c = 40
speed_percent = 30
"#;
        fs::write(root.join("profiles").join("legacy_boot.toml"), legacy).unwrap();
        let loaded = store.load("legacy_boot").unwrap();
        assert_eq!(loaded.name, "legacy_boot");

        store.save(&loaded).unwrap();
        let saved_raw = fs::read_to_string(root.join("profiles").join("legacy_boot.toml")).unwrap();
        assert!(saved_raw.contains("schema_version = 1"));

        let future = format!("schema_version = 2\n{legacy}");
        fs::write(root.join("profiles").join("legacy_boot.toml"), future).unwrap();
        assert!(matches!(
            store.load("legacy_boot"),
            Err(ProfileStoreError::Core(
                CoreError::UnsupportedProfileSchemaVersion {
                    found: 2,
                    max_supported: nvpanel_core::CURRENT_PROFILE_SCHEMA_VERSION,
                }
            ))
        ));

        let _ = fs::remove_dir_all(&root);
    }
}
