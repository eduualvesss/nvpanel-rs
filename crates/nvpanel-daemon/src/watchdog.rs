//! Watchdog anti-bootloop do `nvpanel-daemon`.
//!
//! Detecta modo seguro via parametro de kernel `nvpanel.safe=1` ou presenca de
//! `applying.lock` de um boot anterior interrompido durante aplicacao de perfil.

use crate::profiles::ProfileStore;
use nvpanel_core::GpuProfile;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use thiserror::Error;
use tracing::{error, info, warn};

static LOCK_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootStartupPlan {
    pub safe_mode_active: bool,
    pub safe_mode_reason: String,
    pub boot_profile_to_apply: Option<GpuProfile>,
}

/// Avalia modo seguro no startup ANTES de carregar `boot.toml` e decide com
/// degradacao segura qual perfil (ou stock) deve ser aplicado no boot.
pub fn resolve_boot_startup(config: &WatchdogConfig, profiles: &ProfileStore) -> BootStartupPlan {
    match evaluate_boot_safety(config) {
        BootDecision::SafeMode { reason } => {
            warn!("modo seguro ativado no boot: {reason}");
            info!("boot.toml ignorado devido ao modo seguro ativo; mantendo stock");
            BootStartupPlan {
                safe_mode_active: true,
                safe_mode_reason: reason,
                boot_profile_to_apply: None,
            }
        }
        BootDecision::Normal => match profiles.load_boot_profile() {
            Ok(Some(profile)) => BootStartupPlan {
                safe_mode_active: false,
                safe_mode_reason: String::new(),
                boot_profile_to_apply: Some(profile),
            },
            Ok(None) => {
                info!("nenhum perfil de boot configurado; iniciando em stock");
                BootStartupPlan {
                    safe_mode_active: false,
                    safe_mode_reason: String::new(),
                    boot_profile_to_apply: None,
                }
            }
            Err(err) => {
                error!("falha ao carregar boot.toml: {err}; mantendo stock");
                BootStartupPlan {
                    safe_mode_active: false,
                    safe_mode_reason: String::new(),
                    boot_profile_to_apply: None,
                }
            }
        },
    }
}

/// Decide se `nvpanel-daemon --reset` (ExecStopPost) deve remover `applying.lock`.
///
/// Retorna `true` apenas em encerramento limpo (`SERVICE_RESULT=success`) ou invocacao
/// manual explicita (`SERVICE_RESULT` ausente). Em falhas de userspace (`signal`,
/// `core-dump`, `oom-kill`, `exit-code`, `timeout`, etc.), preserva o lock para que o
/// proximo start entre em modo seguro e evite loop de crash com `boot.toml`.
pub fn should_clear_lock_on_reset(service_result: Option<&str>) -> bool {
    matches!(service_result, None | Some("success"))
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
    let seq = LOCK_TMP_SEQ.fetch_add(1, Ordering::Relaxed);

    let tmp_name = format!(
        ".{}.tmp.{pid}.{seq}.{nanos}",
        lock_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("applying.lock")
    );
    let tmp_path = lock_path.with_file_name(tmp_name);

    let payload = format!("pid={pid}\ntimestamp_unix={now_secs}\n");
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp_path)
        .map_err(|source| WatchdogError::Io {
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

#[derive(Default)]
struct CoordinatorInner {
    generation: u64,
    pending_task: Option<tokio::task::JoinHandle<()>>,
}

/// Coordena criacao, cancelamento e remocao atrasada de `applying.lock` com geracao
/// monotona, garantindo que uma segunda aplicacao aborte o timer anterior e que
/// nenhum timer antigo remova o lock de uma aplicacao mais recente.
#[derive(Clone)]
pub struct ApplyLockCoordinator {
    runtime: tokio::runtime::Handle,
    lock_path: PathBuf,
    stabilization_window: Duration,
    inner: Arc<Mutex<CoordinatorInner>>,
}

impl ApplyLockCoordinator {
    pub fn new(
        runtime: tokio::runtime::Handle,
        lock_path: PathBuf,
        stabilization_window: Duration,
    ) -> Self {
        Self {
            runtime,
            lock_path,
            stabilization_window,
            inner: Arc::new(Mutex::new(CoordinatorInner::default())),
        }
    }

    pub fn cancel_pending(&self) {
        let mut guard = match self.inner.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.generation = guard.generation.wrapping_add(1);
        if let Some(prev) = guard.pending_task.take() {
            prev.abort();
        }
    }

    pub fn acquire(&self) -> Result<(), WatchdogError> {
        self.cancel_pending();
        acquire_apply_lock(&self.lock_path)
    }

    pub fn release_now(&self) -> Result<(), WatchdogError> {
        self.cancel_pending();
        release_apply_lock(&self.lock_path)
    }

    pub fn schedule_release(&self) {
        let mut guard = match self.inner.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };

        if let Some(prev) = guard.pending_task.take() {
            prev.abort();
        }
        guard.generation = guard.generation.wrapping_add(1);
        let expected_gen = guard.generation;

        let inner_ref = Arc::clone(&self.inner);
        let lock_path = self.lock_path.clone();
        let window = self.stabilization_window;

        let task = self.runtime.spawn(async move {
            tokio::time::sleep(window).await;
            let should_release = {
                let mut st = match inner_ref.lock() {
                    Ok(g) => g,
                    Err(poisoned) => poisoned.into_inner(),
                };
                if st.generation == expected_gen {
                    st.pending_task = None;
                    true
                } else {
                    false
                }
            };

            if should_release {
                if let Err(err) = release_apply_lock(&lock_path) {
                    error!("falha ao liberar lock do watchdog apos estabilizacao: {err}");
                }
            }
        });

        guard.pending_task = Some(task);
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

/// Agenda a remocao assincrona de `applying.lock` no runtime Tokio atual (somente testes).
#[cfg(test)]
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

    #[test]
    fn orphan_applying_lock_activates_safe_mode_and_archives_lock_before_boot_profile() {
        let dir = temp_test_dir("orphan_lock");
        let cmdline_path = dir.join("cmdline");
        let lock_path = dir.join("applying.lock");
        let boot_profile_path = dir.join("boot.toml");
        fs::write(&cmdline_path, "quiet nvidia_drm.modeset=1\n").unwrap();

        let profiles = ProfileStore::new(dir.join("profiles"), &boot_profile_path);
        let mut valid_boot = GpuProfile::stock_default();
        valid_boot.name = String::from("boot-oc");
        valid_boot.power_limit_mw = 135_000;
        profiles.save_boot_profile(&valid_boot).unwrap();

        // Simula applying.lock orfao de boot anterior interrompido.
        acquire_apply_lock(&lock_path).unwrap();
        let original_lock_content = fs::read_to_string(&lock_path).unwrap();
        assert!(original_lock_content.contains("pid="));
        assert!(original_lock_content.contains("timestamp_unix="));

        let cfg = WatchdogConfig {
            cmdline_path,
            lock_path: lock_path.clone(),
            boot_profile_path,
            stabilization_window: Duration::from_millis(20),
        };

        let plan = resolve_boot_startup(&cfg, &profiles);
        assert!(plan.safe_mode_active);
        assert!(plan.safe_mode_reason.contains("applying.lock"));
        assert!(plan.boot_profile_to_apply.is_none());

        // Lock foi movido para evidencia `.lock.crashed` apos decidir modo seguro.
        assert!(!lock_path.exists());
        let crashed_marker = lock_path.with_extension("lock.crashed");
        assert!(crashed_marker.is_file());
        assert_eq!(
            fs::read_to_string(&crashed_marker).unwrap(),
            original_lock_content
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_or_corrupted_boot_toml_falls_back_safely_to_stock_without_panic() {
        let dir = temp_test_dir("boot_fallback");
        let cmdline_path = dir.join("cmdline");
        let lock_path = dir.join("applying.lock");
        let boot_profile_path = dir.join("boot.toml");
        fs::write(&cmdline_path, "quiet\n").unwrap();

        let profiles = ProfileStore::new(dir.join("profiles"), &boot_profile_path);
        let cfg = WatchdogConfig {
            cmdline_path,
            lock_path,
            boot_profile_path: boot_profile_path.clone(),
            stabilization_window: Duration::from_millis(20),
        };

        // 1. boot.toml ausente -> normal, fallback stock (None)
        let missing_plan = resolve_boot_startup(&cfg, &profiles);
        assert!(!missing_plan.safe_mode_active);
        assert!(missing_plan.boot_profile_to_apply.is_none());

        // 2. boot.toml com TOML corrompido -> fallback stock sem panico
        fs::write(&boot_profile_path, "name = [invalid toml\n").unwrap();
        let corrupt_plan = resolve_boot_startup(&cfg, &profiles);
        assert!(!corrupt_plan.safe_mode_active);
        assert!(corrupt_plan.boot_profile_to_apply.is_none());

        // 3. boot.toml sintaticamente valido mas com curva de fan invalida -> fallback stock
        let mut bad_curve = GpuProfile::stock_default();
        bad_curve.fan_curve.points.clear();
        let raw_toml = bad_curve.to_toml_string().unwrap();
        fs::write(&boot_profile_path, raw_toml).unwrap();
        let invalid_curve_plan = resolve_boot_startup(&cfg, &profiles);
        assert!(!invalid_curve_plan.safe_mode_active);
        assert!(invalid_curve_plan.boot_profile_to_apply.is_none());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn apply_lock_write_is_atomic_and_release_is_idempotent() {
        let dir = temp_test_dir("atomic_idempotent");
        let lock_path = dir.join("applying.lock");

        acquire_apply_lock(&lock_path).unwrap();
        assert!(lock_path.is_file());

        // Nenhum arquivo temporario .tmp pode restar apos o rename atomico.
        let entries: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries, vec![String::from("applying.lock")]);

        // Chamar release_apply_lock duas vezes consecutivas deve ser idempotente.
        release_apply_lock(&lock_path).unwrap();
        assert!(!lock_path.exists());
        release_apply_lock(&lock_path).unwrap();
        assert!(!lock_path.exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn should_clear_lock_on_reset_only_for_clean_exit_or_manual_invocation() {
        assert!(should_clear_lock_on_reset(None));
        assert!(should_clear_lock_on_reset(Some("success")));

        for abnormal in [
            "signal",
            "core-dump",
            "oom-kill",
            "exit-code",
            "timeout",
            "watchdog",
            "protocol",
            "",
        ] {
            assert!(
                !should_clear_lock_on_reset(Some(abnormal)),
                "esperado preservar applying.lock para SERVICE_RESULT={abnormal:?}"
            );
        }
    }
}
