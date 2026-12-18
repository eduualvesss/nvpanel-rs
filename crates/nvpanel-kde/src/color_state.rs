//! Persistencia leve de Digital Vibrance por saida em TOML, reaplicacao
//! seletiva nas saidas conectadas e agendador com debounce seguro para `zruntime`.

use crate::color::ColorController;
use crate::kscreen::{KScreenBridge, KScreenError};
use nvpanel_core::{validate_output_name, validate_vibrance, CoreError};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::fs::{self, OpenOptions};
use std::future::Future;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use thiserror::Error;
use tokio::runtime::Handle;
use tokio::task::JoinHandle;
use tracing::{debug, info, warn};

pub const DEFAULT_REAPPLY_DEBOUNCE: Duration = Duration::from_millis(800);

static TMP_STATE_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Error)]
pub enum ColorStateError {
    #[error(transparent)]
    Core(#[from] CoreError),
    #[error("falha de E/S no estado de cor '{path}': {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("falha ao serializar estado de cor TOML: {0}")]
    TomlSerialize(String),
    #[error("falha ao desserializar estado de cor TOML: {0}")]
    TomlDeserialize(String),
    #[error("falha ao consultar saidas conectadas durante reaplicacao: {0}")]
    KScreen(#[from] KScreenError),
    #[error("mutex do ColorStateStore envenenado")]
    LockPoisoned,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedColorState {
    #[serde(default)]
    pub vibrance: BTreeMap<String, i32>,
}

impl PersistedColorState {
    pub fn validate(&self) -> Result<(), ColorStateError> {
        for (output_name, &value) in &self.vibrance {
            validate_output_name(output_name)?;
            validate_vibrance(value)?;
        }
        Ok(())
    }
}

/// Repositorio TOML atomico em `$XDG_CONFIG_HOME/nvpanel/kde-color.toml`.
pub struct ColorStateStore {
    path: PathBuf,
    io_lock: Mutex<()>,
}

impl ColorStateStore {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            io_lock: Mutex::new(()),
        }
    }

    pub fn default_path() -> PathBuf {
        if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
            if !xdg.is_empty() {
                return PathBuf::from(xdg).join("nvpanel").join("kde-color.toml");
            }
        }
        if let Some(home) = std::env::var_os("HOME") {
            if !home.is_empty() {
                return PathBuf::from(home)
                    .join(".config")
                    .join("nvpanel")
                    .join("kde-color.toml");
            }
        }
        PathBuf::from("/tmp/nvpanel/kde-color.toml")
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn exists(&self) -> bool {
        self.path.is_file()
    }

    /// Carrega o estado salvo. Quando o arquivo ainda nao existe, retorna estado
    /// vazio sem criar arquivo em disco.
    pub fn load(&self) -> Result<PersistedColorState, ColorStateError> {
        let _guard = self
            .io_lock
            .lock()
            .map_err(|_| ColorStateError::LockPoisoned)?;
        self.load_unlocked()
    }

    /// Valida e grava o estado atomicamente via arquivo temporario no mesmo diretorio + `rename`.
    pub fn save(&self, state: &PersistedColorState) -> Result<(), ColorStateError> {
        let _guard = self
            .io_lock
            .lock()
            .map_err(|_| ColorStateError::LockPoisoned)?;
        self.save_unlocked(state)
    }

    /// Atualiza e persiste o valor de Digital Vibrance de uma saida de forma atomica.
    pub fn set_output_vibrance(
        &self,
        output_name: &str,
        value: i32,
    ) -> Result<PersistedColorState, ColorStateError> {
        validate_output_name(output_name)?;
        validate_vibrance(value)?;

        let _guard = self
            .io_lock
            .lock()
            .map_err(|_| ColorStateError::LockPoisoned)?;

        let mut state = self.load_unlocked()?;
        state.vibrance.insert(output_name.to_owned(), value);
        self.save_unlocked(&state)?;
        Ok(state)
    }

    fn load_unlocked(&self) -> Result<PersistedColorState, ColorStateError> {
        let contents = match fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Ok(PersistedColorState::default());
            }
            Err(source) => {
                return Err(ColorStateError::Io {
                    path: self.path.clone(),
                    source,
                });
            }
        };

        let state: PersistedColorState = toml::from_str(&contents)
            .map_err(|err| ColorStateError::TomlDeserialize(err.to_string()))?;
        state.validate()?;
        Ok(state)
    }

    fn save_unlocked(&self, state: &PersistedColorState) -> Result<(), ColorStateError> {
        state.validate()?;

        let parent = self
            .path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();
        fs::create_dir_all(&parent).map_err(|source| ColorStateError::Io {
            path: parent.clone(),
            source,
        })?;

        let serialized = toml::to_string_pretty(state)
            .map_err(|err| ColorStateError::TomlSerialize(err.to_string()))?;

        let seq = TMP_STATE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let file_name = self
            .path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("kde-color.toml");
        let tmp_path = parent.join(format!(".{file_name}.tmp.{}.{seq}", std::process::id()));

        let write_res = (|| -> std::io::Result<()> {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&tmp_path)?;
            file.write_all(serialized.as_bytes())?;
            file.sync_all()?;
            fs::rename(&tmp_path, &self.path)?;
            Ok(())
        })();

        if let Err(source) = write_res {
            let _ = fs::remove_file(&tmp_path);
            return Err(ColorStateError::Io {
                path: self.path.clone(),
                source,
            });
        }

        Ok(())
    }
}

/// Reaplica os valores salvos de Digital Vibrance apenas nas saidas atualmente
/// conectadas reportadas pelo `KScreenBridge`, tratando backend indisponivel sem panico.
pub async fn reapply_saved_vibrance(
    store: &ColorStateStore,
    bridge: &KScreenBridge,
    color: &ColorController,
) -> Result<u32, ColorStateError> {
    let saved = store.load()?;
    if saved.vibrance.is_empty() {
        return Ok(0);
    }

    if !color.is_available() {
        warn!(
            abi_status = %color.abi_status(),
            "reaplicacao de Digital Vibrance ignorada: backend NVKMS indisponivel"
        );
        return Ok(0);
    }

    let outputs = bridge.list_outputs().await?;
    let connected_names: HashSet<&str> = outputs
        .iter()
        .filter(|out| out.connected)
        .map(|out| out.name.as_str())
        .collect();

    let mut reapplied = 0u32;
    for (output_name, value) in &saved.vibrance {
        if !connected_names.contains(output_name.as_str()) {
            debug!(
                output = %output_name,
                "saida salva nao esta conectada no momento; ignorando reaplicacao"
            );
            continue;
        }

        match color.set_vibrance(output_name, *value) {
            Ok(()) => {
                reapplied += 1;
            }
            Err(err) => {
                warn!(
                    output = %output_name,
                    value,
                    "falha ao reaplicar Digital Vibrance salvo: {err}"
                );
            }
        }
    }

    Ok(reapplied)
}

type ReapplyAction =
    Arc<dyn Fn() -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync>;

struct DebounceInner {
    generation: u64,
    pending_task: Option<JoinHandle<()>>,
}

/// Agendador com debounce sobre `tokio::runtime::Handle` injetado para coalescer
/// rajadas de eventos DRM netlink e `login1` em uma unica reaplicacao.
pub struct DebouncedReapplier {
    runtime: Handle,
    delay: Duration,
    inner: Arc<Mutex<DebounceInner>>,
    action: ReapplyAction,
}

impl DebouncedReapplier {
    pub fn new<F, Fut>(runtime: Handle, delay: Duration, action: F) -> Self
    where
        F: Fn() -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        let boxed_action: ReapplyAction = Arc::new(move || Box::pin(action()));
        Self {
            runtime,
            delay,
            inner: Arc::new(Mutex::new(DebounceInner {
                generation: 0,
                pending_task: None,
            })),
            action: boxed_action,
        }
    }

    pub fn for_kde(
        runtime: Handle,
        delay: Duration,
        store: Arc<ColorStateStore>,
        bridge: Arc<KScreenBridge>,
        color: Arc<ColorController>,
    ) -> Self {
        Self::new(runtime, delay, move || {
            let store = Arc::clone(&store);
            let bridge = Arc::clone(&bridge);
            let color = Arc::clone(&color);
            async move {
                match reapply_saved_vibrance(&store, &bridge, &color).await {
                    Ok(count) if count > 0 => {
                        info!(count, "Digital Vibrance salvo reaplicado apos evento do sistema");
                    }
                    Ok(_) => {
                        debug!("reaplicacao agendada concluida sem saidas alteradas");
                    }
                    Err(err) => {
                        warn!("falha na reaplicacao automatica de Digital Vibrance: {err}");
                    }
                }
            }
        })
    }

    /// Agenda (ou reagenda) a execucao apos `delay`, cancelando o timer anterior.
    /// Seguro para chamada a partir de qualquer thread, inclusive fora do Tokio (`zruntime`).
    pub fn trigger(&self, reason: &'static str) {
        let mut inner = match self.inner.lock() {
            Ok(guard) => guard,
            Err(_) => {
                warn!("mutex interno do DebouncedReapplier envenenado");
                return;
            }
        };

        if let Some(prev) = inner.pending_task.take() {
            prev.abort();
        }
        inner.generation = inner.generation.wrapping_add(1);
        let expected_gen = inner.generation;

        let delay = self.delay;
        let inner_ref = Arc::clone(&self.inner);
        let action = Arc::clone(&self.action);

        let handle = self.runtime.spawn(async move {
            tokio::time::sleep(delay).await;
            let should_run = match inner_ref.lock() {
                Ok(mut guard) => {
                    if guard.generation == expected_gen {
                        guard.pending_task = None;
                        true
                    } else {
                        false
                    }
                }
                Err(_) => false,
            };

            if should_run {
                debug!(reason, "disparando reaplicacao de cor apos debounce");
                (action)().await;
            }
        });

        inner.pending_task = Some(handle);
    }

    /// Cancela qualquer reaplicacao pendente no encerramento do servico.
    pub fn cancel(&self) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.generation = inner.generation.wrapping_add(1);
            if let Some(task) = inner.pending_task.take() {
                task.abort();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::tests::MockVibranceBackend;
    use crate::color::{StubNvkmsBackend, VibranceBackend};
    use crate::kscreen::tests::MockKScreenRunner;
    use crate::kscreen::KScreenRunner;
    use std::sync::atomic::AtomicUsize;

    fn temp_store_path(tag: &str) -> PathBuf {
        std::env::temp_dir()
            .join(format!(
                "nvpanel-color-state-{tag}-{}-{}",
                std::process::id(),
                TMP_STATE_COUNTER.fetch_add(1, Ordering::Relaxed)
            ))
            .join("kde-color.toml")
    }

    fn two_outputs_json_one_connected() -> String {
        r#"{
            "outputs": [
                {
                    "id": 1,
                    "name": "DP-1",
                    "enabled": true,
                    "connected": true,
                    "currentModeId": "2",
                    "scale": 1.0,
                    "hdr": false,
                    "modes": [
                        {"id": "2", "size": {"width": 1920, "height": 1080}, "refreshRate": 180.0}
                    ]
                },
                {
                    "id": 2,
                    "name": "HDMI-A-1",
                    "enabled": false,
                    "connected": false,
                    "currentModeId": "",
                    "scale": 1.0,
                    "hdr": false,
                    "modes": []
                }
            ]
        }"#
        .to_owned()
    }

    #[test]
    fn color_state_store_roundtrip_validation_and_missing_file_behavior() {
        let path = temp_store_path("roundtrip");
        let store = ColorStateStore::new(path.clone());

        // Arquivo ausente retorna estado vazio sem criar arquivo
        let empty = store.load().unwrap();
        assert!(empty.vibrance.is_empty());
        assert!(!path.exists());

        store.set_output_vibrance("DP-1", 320).unwrap();
        store.set_output_vibrance("HDMI-A-1", -128).unwrap();
        assert!(path.is_file());

        let loaded = store.load().unwrap();
        assert_eq!(loaded.vibrance.get("DP-1"), Some(&320));
        assert_eq!(loaded.vibrance.get("HDMI-A-1"), Some(&-128));

        // Valores ou nomes invalidos sao rejeitados na gravacao
        assert!(matches!(
            store.set_output_vibrance("DP-1", 1024),
            Err(ColorStateError::Core(CoreError::InvalidVibrance(1024)))
        ));
        assert!(matches!(
            store.set_output_vibrance("../DP-1", 100),
            Err(ColorStateError::Core(CoreError::InvalidOutputName(_)))
        ));

        // Arquivo corrompido com valor fora da faixa e rejeitado na carga
        fs::write(&path, "[vibrance]\n\"DP-1\" = 5000\n").unwrap();
        assert!(matches!(
            store.load(),
            Err(ColorStateError::Core(CoreError::InvalidVibrance(5000)))
        ));

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[tokio::test]
    async fn reapply_saved_vibrance_applies_only_to_connected_outputs_and_handles_unavailable_backend()
    {
        let path = temp_store_path("reapply");
        let store = ColorStateStore::new(path.clone());
        store.set_output_vibrance("DP-1", 256).unwrap();
        store.set_output_vibrance("HDMI-A-1", 512).unwrap();

        let runner = MockKScreenRunner::new(two_outputs_json_one_connected());
        let bridge = KScreenBridge::new(Arc::clone(&runner) as Arc<dyn KScreenRunner>);

        // Backend indisponivel nao entra em panico e retorna 0
        let unavailable_color = ColorController::new(Arc::new(StubNvkmsBackend::new()));
        let count_unavail = reapply_saved_vibrance(&store, &bridge, &unavailable_color)
            .await
            .unwrap();
        assert_eq!(count_unavail, 0);
        assert!(runner.calls().is_empty());

        // Backend disponivel aplica apenas na saida conectada (DP-1)
        let mock_backend = MockVibranceBackend::available("580.196.11");
        let color = ColorController::new(Arc::clone(&mock_backend) as Arc<dyn VibranceBackend>);
        let count = reapply_saved_vibrance(&store, &bridge, &color)
            .await
            .unwrap();
        assert_eq!(count, 1);
        assert_eq!(
            *mock_backend.set_calls.lock().unwrap(),
            vec![(String::from("DP-1"), 256)]
        );

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn debounced_reapplier_coalesces_burst_even_from_non_tokio_thread() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();

        let executions = Arc::new(AtomicUsize::new(0));
        let executions_cb = Arc::clone(&executions);

        let reapplier = Arc::new(DebouncedReapplier::new(
            rt.handle().clone(),
            Duration::from_millis(70),
            move || {
                let counter = Arc::clone(&executions_cb);
                async move {
                    counter.fetch_add(1, Ordering::SeqCst);
                }
            },
        ));

        let reapplier_thread = Arc::clone(&reapplier);
        std::thread::spawn(move || {
            assert!(
                Handle::try_current().is_err(),
                "teste exige execucao fora do contexto Tokio"
            );
            for _ in 0..5 {
                reapplier_thread.trigger("burst_test");
                std::thread::sleep(Duration::from_millis(12));
            }
        })
        .join()
        .expect("thread fora do Tokio nao deve entrar em panico");

        std::thread::sleep(Duration::from_millis(180));
        assert_eq!(executions.load(Ordering::SeqCst), 1);
        reapplier.cancel();
    }
}
