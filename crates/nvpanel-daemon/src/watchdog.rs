//! Watchdog anti-bootloop do `nvpanel-daemon`.
//!
//! Detecta modo seguro via parametro de kernel `nvpanel.safe=1` ou presenca de
//! `applying.lock` de um boot anterior interrompido durante aplicacao de perfil.

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use thiserror::Error;
use tracing::{error, warn};

pub const DEFAULT_CMDLINE_PATH: &str = "/proc/cmdline";
pub const DEFAULT_LOCK_PATH: &str = "/var/lib/nvpanel/applying.lock";
pub const DEFAULT_BOOT_PROFILE_PATH: &str = "/etc/nvpanel/boot.toml";
pub const DEFAULT_STABILIZATION_WINDOW: Duration = Duration::from_secs(20);

#[derive(Debug, Error)]
pub enum WatchdogError {
    #[error("erro de I/O no watchdog em {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchdogConfig {
    pub cmdline_path: PathBuf,
    pub lock_path: PathBuf,
    pub boot_profile_path: PathBuf,
    pub stabilization_window: Duration,
}

impl Default for WatchdogConfig {
    fn default() -> Self {
        Self {
            cmdline_path: PathBuf::from(DEFAULT_CMDLINE_PATH),
            lock_path: PathBuf::from(DEFAULT_LOCK_PATH),
            boot_profile_path: PathBuf::from(DEFAULT_BOOT_PROFILE_PATH),
            stabilization_window: DEFAULT_STABILIZATION_WINDOW,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BootDecision {
    Normal,
    SafeMode { reason: String },
}

/// Verifica se a linha de comando do kernel contem o token exato `nvpanel.safe=1`.
pub fn cmdline_has_safe_mode(cmdline: &str) -> bool {
    cmdline
        .split_whitespace()
        .any(|tok| tok == "nvpanel.safe=1")
}

/// Avalia se o boot atual deve entrar em modo seguro ou seguir normalmente.
pub fn evaluate_boot_safety(config: &WatchdogConfig) -> BootDecision {
    if let Ok(cmdline) = fs::read_to_string(&config.cmdline_path) {
        if cmdline_has_safe_mode(&cmdline) {
            return BootDecision::SafeMode {
                reason: String::from("kernel cmdline nvpanel.safe=1"),
            };
        }
    }

    if config.lock_path.exists() {
        let crashed_marker = config.lock_path.with_extension("lock.crashed");
        if let Err(rename_err) = fs::rename(&config.lock_path, &crashed_marker) {
            warn!(
                "falha ao renomear {} para {}: {rename_err}; removendo lock diretamente",
                config.lock_path.display(),
                crashed_marker.display()
            );
            if let Err(remove_err) = fs::remove_file(&config.lock_path) {
                error!(
                    "falha ao remover lock anterior {}: {remove_err}",
                    config.lock_path.display()
                );
            }
        }

        return BootDecision::SafeMode {
            reason: String::from(
                "previous boot failed during profile apply (applying.lock present)",
            ),
        };
    }

    BootDecision::Normal
}

/// Cria `applying.lock` atomicamente gravando PID e timestamp Unix.
pub fn acquire_apply_lock(lock_path: &Path) -> Result<(), WatchdogError> {
    if let Some(parent) = lock_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|source| WatchdogError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }
    }

    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let pid = std::process::id();

    let tmp_name = format!(
        ".{}.tmp.{pid}.{nanos}",
        lock_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("applying.lock")
    );
    let tmp_path = lock_path.with_file_name(tmp_name);

    let payload = format!("pid={pid}\ntimestamp_unix={now_secs}\n");
    let mut file = File::create(&tmp_path).map_err(|source| WatchdogError::Io {
        path: tmp_path.clone(),
        source,
    })?;
    file.write_all(payload.as_bytes())
        .map_err(|source| WatchdogError::Io {
            path: tmp_path.clone(),
            source,
        })?;
    file.sync_all().map_err(|source| WatchdogError::Io {
        path: tmp_path.clone(),
        source,
    })?;
    drop(file);

    fs::rename(&tmp_path, lock_path).map_err(|source| {
        let _ = fs::remove_file(&tmp_path);
        WatchdogError::Io {
            path: lock_path.to_path_buf(),
            source,
        }
    })?;

    Ok(())
}

/// Remove `applying.lock` de forma idempotente (ignora se ja nao existir).
pub fn release_apply_lock(lock_path: &Path) -> Result<(), WatchdogError> {
    match fs::remove_file(lock_path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(WatchdogError::Io {
            path: lock_path.to_path_buf(),
            source,
        }),
    }
}

/// Agenda a remocao assincrona de `applying.lock` apos a janela de estabilizacao
/// usando um `Handle` Tokio explicito, permitindo chamadas seguras a partir de
/// threads fora do Tokio (como `zruntime` do `zbus`).
pub fn schedule_lock_release_on(
    handle: &tokio::runtime::Handle,
    lock_path: PathBuf,
    stabilization_window: Duration,
) -> tokio::task::JoinHandle<()> {
    handle.spawn(async move {
        tokio::time::sleep(stabilization_window).await;
        if let Err(err) = release_apply_lock(&lock_path) {
            error!("falha ao liberar lock do watchdog apos estabilizacao: {err}");
        }
    })
}

/// Agenda a remocao assincrona de `applying.lock` no runtime Tokio atual.
/// Requer contexto Tokio ativo na thread chamadora; para chamadas vindas de
/// threads externas (ex.: `zruntime`), use `schedule_lock_release_on`.
pub fn schedule_lock_release(
    lock_path: PathBuf,
    stabilization_window: Duration,
) -> tokio::task::JoinHandle<()> {
    schedule_lock_release_on(
        &tokio::runtime::Handle::current(),
        lock_path,
        stabilization_window,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_test_dir(label: &str) -> PathBuf {
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "nvpanel_watchdog_{label}_{}_{seq}_{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn cmdline_parser_detects_exact_safe_mode_token() {
        assert!(cmdline_has_safe_mode("nvpanel.safe=1"));
        assert!(cmdline_has_safe_mode(
            "BOOT_IMAGE=/vmlinuz quiet nvpanel.safe=1 nvidia_drm.modeset=1"
        ));
        assert!(cmdline_has_safe_mode("quiet\tnvpanel.safe=1\n"));

        assert!(!cmdline_has_safe_mode(""));
        assert!(!cmdline_has_safe_mode("quiet nvidia_drm.modeset=1"));
        assert!(!cmdline_has_safe_mode("nvpanel.safe=0"));
        assert!(!cmdline_has_safe_mode("nvpanel.safe=10"));
        assert!(!cmdline_has_safe_mode("foo_nvpanel.safe=1"));
        assert!(!cmdline_has_safe_mode("nvpanel.safe=1_extra"));
    }

    #[test]
    fn evaluate_boot_safety_handles_normal_cmdline_and_stale_lock() {
        let dir = temp_test_dir("boot_safety");
        let cmdline_path = dir.join("cmdline");
        let lock_path = dir.join("applying.lock");
        let boot_profile_path = dir.join("boot.toml");

        let cfg = WatchdogConfig {
            cmdline_path: cmdline_path.clone(),
            lock_path: lock_path.clone(),
            boot_profile_path,
            stabilization_window: Duration::from_millis(20),
        };

        // 1. Normal
        fs::write(&cmdline_path, "quiet nvidia_drm.modeset=1\n").unwrap();
        assert_eq!(evaluate_boot_safety(&cfg), BootDecision::Normal);

        // 2. applying.lock pre-existente forca SafeMode e limpa o lock
        acquire_apply_lock(&lock_path).unwrap();
        assert!(lock_path.exists());
        assert_eq!(
            evaluate_boot_safety(&cfg),
            BootDecision::SafeMode {
                reason: String::from(
                    "previous boot failed during profile apply (applying.lock present)"
                ),
            }
        );
        assert!(!lock_path.exists());

        // 3. Boot seguinte sem lock volta ao normal
        assert_eq!(evaluate_boot_safety(&cfg), BootDecision::Normal);

        // 4. Kernel cmdline nvpanel.safe=1 forca SafeMode
        fs::write(&cmdline_path, "quiet nvpanel.safe=1\n").unwrap();
        assert_eq!(
            evaluate_boot_safety(&cfg),
            BootDecision::SafeMode {
                reason: String::from("kernel cmdline nvpanel.safe=1"),
            }
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn schedule_lock_release_removes_lock_after_window() {
        let dir = temp_test_dir("lock_release");
        let lock_path = dir.join("nested").join("applying.lock");

        acquire_apply_lock(&lock_path).unwrap();
        assert!(lock_path.exists());

        let handle = schedule_lock_release(lock_path.clone(), Duration::from_millis(30));
        handle.await.unwrap();

        assert!(!lock_path.exists());
        // release_apply_lock e idempotente
        release_apply_lock(&lock_path).unwrap();

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn schedule_lock_release_on_removes_lock_from_non_tokio_thread_without_panic() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("falha ao criar runtime Tokio de teste");
        let handle = rt.handle().clone();

        let dir = temp_test_dir("lock_release_non_tokio");
        let lock_path = dir.join("applying.lock");
        acquire_apply_lock(&lock_path).unwrap();
        assert!(lock_path.exists());

        let lock_path_thread = lock_path.clone();
        let join_result = std::thread::spawn(move || {
            assert!(
                tokio::runtime::Handle::try_current().is_err(),
                "thread de teste nao deve ter contexto Tokio ativo"
            );

            let _task = schedule_lock_release_on(
                &handle,
                lock_path_thread.clone(),
                Duration::from_millis(50),
            );

            std::thread::sleep(Duration::from_millis(160));
            assert!(
                !lock_path_thread.exists(),
                "applying.lock deve ser removido apos janela de estabilizacao"
            );
        })
        .join();

        let _ = fs::remove_dir_all(&dir);
        assert!(
            join_result.is_ok(),
            "thread sem contexto Tokio entrou em panico ao agendar liberacao do lock"
        );
    }
}
