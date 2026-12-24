//! Servico Session D-Bus `org.nvpanel.Kde` para gerenciamento de display,
//! perfis ICC, calibracao de cor, rollback automatico de 15s e Digital Vibrance na sessao KDE.

use crate::color::{ColorController, ColorError};
use crate::color_state::{reapply_saved_color_on, ColorStateError, ColorStateStore};
use crate::edid::{read_output_edid_limits, validate_custom_mode_against_edid, EdidRangeLimits};
use crate::icc::{IccError, IccStore};
use crate::kscreen::{validate_mode_id, KScreenBridge, KScreenError};
use crate::rollback::{DisplayRollbackManager, RevertPlan, RollbackError};
use nvpanel_core::{
    validate_output_name, ColorCalibration, ColorProfileTarget, ColorRangeKind, ColorSpaceKind,
    CustomModeRequest, DisplayOutputInfo, KdeDiagnostics, LogRingBuffer, PendingDisplayChange,
};
use std::sync::Arc;
use tokio::runtime::Handle;
use tracing::{info, warn};
use zbus::fdo;

pub type EdidReader = Arc<dyn Fn(&str) -> Option<EdidRangeLimits> + Send + Sync>;

pub struct KdeState {
    bridge: Arc<KScreenBridge>,
    rollback: Arc<DisplayRollbackManager>,
    color: Arc<ColorController>,
    color_store: Arc<ColorStateStore>,
    icc_store: Arc<IccStore>,
    logs: Arc<LogRingBuffer>,
    edid_reader: EdidReader,
    runtime: Handle,
    apply_lock: tokio::sync::Mutex<()>,
    color_lock: tokio::sync::Mutex<()>,
    session_type_override: Option<String>,
}

impl KdeState {
    pub fn new(
        bridge: Arc<KScreenBridge>,
        rollback: Arc<DisplayRollbackManager>,
        color: Arc<ColorController>,
        color_store: Arc<ColorStateStore>,
        icc_store: Arc<IccStore>,
        runtime: Handle,
    ) -> Self {
        Self {
            bridge,
            rollback,
            color,
            color_store,
            icc_store,
            logs: Arc::new(LogRingBuffer::default()),
            edid_reader: Arc::new(read_output_edid_limits),
            runtime,
            apply_lock: tokio::sync::Mutex::new(()),
            color_lock: tokio::sync::Mutex::new(()),
            session_type_override: None,
        }
    }

    pub fn with_edid_reader(mut self, reader: EdidReader) -> Self {
        self.edid_reader = reader;
        self
    }

    pub fn get_recent_logs(&self) -> Vec<(u64, String, String)> {
        self.logs.snapshot()
    }

    pub fn runtime(&self) -> &Handle {
        &self.runtime
    }

    pub fn with_session_type(mut self, session_type: impl Into<String>) -> Self {
        self.session_type_override = Some(session_type.into());
        self
    }

    pub async fn list_outputs(&self) -> fdo::Result<Vec<DisplayOutputInfo>> {
        let mut outputs = self
            .bridge
            .list_outputs()
            .await
            .map_err(kscreen_err_to_fdo)?;

        if self.color.is_available() {
            let color = Arc::clone(&self.color);
            match self
                .runtime
                .spawn_blocking(move || color.get_all_display_colors())
                .await
            {
                Ok(Ok(readings)) => {
                    for output in &mut outputs {
                        if let Some(reading) = readings.get(&output.name) {
                            output.vibrance = reading.vibrance;
                            output.color_space = reading.color_space;
                            output.color_range = reading.color_range;
                        }
                    }
                }
                Ok(Err(err)) => {
                    warn!("falha ao ler cores em lote no NVKMS: {err}");
                    self.logs
                        .push("NVKMS", format!("falha ao ler cores em lote: {err}"));
                }
                Err(err) => {
                    let msg = format!("task bloqueante de leitura NVKMS falhou: {err}");
                    warn!("{msg}");
                    self.logs.push("NVKMS", msg);
                }
            }
        }

        Ok(outputs)
    }

    pub fn get_diagnostics(&self) -> KdeDiagnostics {
        let session_type = self
            .session_type_override
            .clone()
            .unwrap_or_else(|| std::env::var("XDG_SESSION_TYPE").unwrap_or_default());

        KdeDiagnostics {
            kscreen_available: self.bridge.is_available(),
            nvkms_available: self.color.is_available(),
            nvkms_abi_status: self.color.abi_status().to_owned(),
            nvkms_driver_version: self.color.driver_version().to_owned(),
            session_type,
        }
    }

    pub fn get_pending_change(&self) -> PendingDisplayChange {
        self.rollback.pending()
    }

    pub async fn add_custom_mode(&self, req: CustomModeRequest) -> fdo::Result<()> {
        req.validate()
            .map_err(|err| fdo::Error::InvalidArgs(err.to_string()))?;

        let reader = Arc::clone(&self.edid_reader);
        let out_name = req.output_name.clone();
        let limits = match self
            .runtime
            .spawn_blocking(move || (reader)(&out_name))
            .await
        {
            Ok(limits) => limits,
            Err(err) => {
                let msg = format!(
                    "falha interna ao consultar limites EDID de '{}': {err}",
                    req.output_name
                );
                warn!("{msg}");
                self.logs.push("Aviso", msg.clone());
                return Err(fdo::Error::Failed(msg));
            }
        };

        if let Some(edid_limits) = limits {
            if let Err(msg) = validate_custom_mode_against_edid(&req, &edid_limits) {
                warn!("{msg}");
                self.logs.push("Aviso", msg.clone());
                return Err(fdo::Error::InvalidArgs(msg));
            }
        }

        self.bridge
            .add_custom_mode(&req)
            .await
            .map_err(kscreen_err_to_fdo)?;
        let msg = format!(
            "AddCustomMode {}: {}x{}@{}mHz ({})",
            req.output_name,
            req.width,
            req.height,
            req.refresh_mhz,
            req.timing.as_kscreen_str()
        );
        info!("{msg}");
        self.logs.push("IPC", msg);
        Ok(())
    }

    pub async fn remove_custom_mode(&self, output_name: &str, mode_index: u32) -> fdo::Result<()> {
        self.bridge
            .remove_custom_mode(output_name, mode_index)
            .await
            .map_err(kscreen_err_to_fdo)?;
        let msg = format!("RemoveCustomMode {output_name} #{mode_index}");
        info!("{msg}");
        self.logs.push("IPC", msg);
        Ok(())
    }

    pub async fn apply_mode(
        &self,
        output_name: &str,
        mode_id: &str,
    ) -> fdo::Result<PendingDisplayChange> {
        validate_output_name(output_name)
            .map_err(|err| fdo::Error::InvalidArgs(err.to_string()))?;
        validate_mode_id(mode_id).map_err(kscreen_err_to_fdo)?;

        let _guard = self.apply_lock.lock().await;

        let current_pending = self.rollback.pending();
        if current_pending.active {
            return Err(rollback_err_to_fdo(RollbackError::ChangeAlreadyPending {
                token: current_pending.token,
                output_name: current_pending.output_name,
            }));
        }

        let outputs = self
            .bridge
            .list_outputs()
            .await
            .map_err(kscreen_err_to_fdo)?;

        let output = outputs
            .iter()
            .find(|o| o.name == output_name)
            .ok_or_else(|| {
                fdo::Error::InvalidArgs(format!(
                    "saida de video '{output_name}' nao encontrada no kscreen-doctor"
                ))
            })?;

        if output.current_mode_id.is_empty() {
            return Err(fdo::Error::Failed(format!(
                "saida '{output_name}' nao possui currentModeId ativo; abortando troca para manter seguranca de rollback"
            )));
        }

        let previous_mode_id = output.current_mode_id.clone();

        self.bridge
            .apply_mode(output_name, mode_id)
            .await
            .map_err(kscreen_err_to_fdo)?;

        if let Err(err) = self.bridge.verify_current_mode(output_name, mode_id).await {
            let msg = format!("ApplyMode falhou verificacao: {err}");
            warn!("{msg}");
            self.logs.push("Aviso", msg);
            return Err(kscreen_err_to_fdo(err));
        }

        let summary = format!("saida {output_name}: modo {previous_mode_id} -> {mode_id}");
        info!("ApplyMode aplicado: {summary}");
        self.logs.push("IPC", format!("ApplyMode {summary}"));
        self.rollback
            .arm(
                RevertPlan {
                    output_name: output_name.to_owned(),
                    previous_mode_id,
                },
                summary,
            )
            .map_err(rollback_err_to_fdo)
    }

    pub fn confirm_display_change(&self, token: &str) -> fdo::Result<()> {
        self.rollback.confirm(token).map_err(rollback_err_to_fdo)?;
        self.logs
            .push("IPC", format!("ConfirmDisplayChange token={token}"));
        Ok(())
    }

    pub async fn revert_display_change(&self) -> fdo::Result<()> {
        let _guard = self.apply_lock.lock().await;
        self.rollback
            .revert_now()
            .await
            .map_err(rollback_err_to_fdo)?;
        self.logs.push("IPC", "RevertDisplayChange executado");
        Ok(())
    }

    pub async fn set_icc_profile(
        &self,
        output_name: &str,
        target: ColorProfileTarget,
        icc_path: &str,
    ) -> fdo::Result<()> {
        let _guard = self.color_lock.lock().await;
        self.bridge
            .set_icc_profile(output_name, target, icc_path)
            .await
            .map_err(kscreen_err_to_fdo)?;
        let msg = format!("SetIccProfile {output_name} target={target:?} path='{icc_path}'");
        info!("{msg}");
        self.logs.push("IPC", msg);
        Ok(())
    }

    pub async fn set_vibrance(&self, output_name: &str, value: i32) -> fdo::Result<()> {
        let _guard = self.color_lock.lock().await;
        let color = Arc::clone(&self.color);
        let store = Arc::clone(&self.color_store);
        let logs = Arc::clone(&self.logs);
        let output = output_name.to_owned();

        // Executa ioctl NVKMS + fsync/rename fora da thread `zruntime` via runtime Tokio injetado.
        self.runtime
            .spawn_blocking(move || {
                color.set_vibrance(&output, value).map_err(color_err_to_fdo)?;
                if let Err(err) = store.set_output_vibrance(&output, value) {
                    let msg = format!(
                        "Digital Vibrance aplicado no hardware ({output}={value}), mas falhou ao persistir estado em '{}': {err}",
                        store.path().display()
                    );
                    warn!("{msg}");
                    logs.push("Aviso", msg);
                }
                Ok::<(), fdo::Error>(())
            })
            .await
            .map_err(|err| {
                fdo::Error::Failed(format!("falha interna ao aplicar Digital Vibrance: {err}"))
            })??;
        let msg = format!("SetVibrance {output_name} = {value}");
        info!("{msg}");
        self.logs.push("NVKMS", msg);
        Ok(())
    }

    pub async fn set_color_output(
        &self,
        output_name: &str,
        color_space: ColorSpaceKind,
        color_range: ColorRangeKind,
    ) -> fdo::Result<()> {
        validate_output_name(output_name)
            .map_err(|err| fdo::Error::InvalidArgs(err.to_string()))?;
        let _guard = self.color_lock.lock().await;
        let color = Arc::clone(&self.color);
        let output = output_name.to_owned();
        self.runtime
            .spawn_blocking(move || color.set_color_output(&output, color_space, color_range))
            .await
            .map_err(|err| {
                fdo::Error::Failed(format!("falha interna ao ajustar saida de cor: {err}"))
            })?
            .map_err(color_err_to_fdo)?;
        let msg = format!(
            "SetColorOutput {output_name}: space={} range={}",
            color_space.as_str(),
            color_range.as_str()
        );
        info!("{msg}");
        self.logs.push("NVKMS", msg);
        Ok(())
    }

    pub async fn apply_color_calibration(
        &self,
        output_name: &str,
        target: ColorProfileTarget,
        calibration: ColorCalibration,
    ) -> fdo::Result<String> {
        validate_output_name(output_name)
            .map_err(|err| fdo::Error::InvalidArgs(err.to_string()))?;
        calibration
            .validate()
            .map_err(|err| fdo::Error::InvalidArgs(err.to_string()))?;

        let _guard = self.color_lock.lock().await;

        if calibration.is_identity() {
            self.bridge
                .set_icc_profile(output_name, target, "")
                .await
                .map_err(kscreen_err_to_fdo)?;
            let icc_store = Arc::clone(&self.icc_store);
            let store = Arc::clone(&self.color_store);
            let out_owned = output_name.to_owned();
            let persist_res = self
                .runtime
                .spawn_blocking(move || {
                    icc_store.cleanup_old_profiles(&out_owned, target, None);
                    store.set_output_calibration(&out_owned, target, &calibration)
                })
                .await;
            match persist_res {
                Ok(Ok(_)) => {}
                Ok(Err(err)) => {
                    let msg = format!(
                        "calibracao ICC resetada no KWin ({output_name} target={target:?}), mas falhou ao persistir estado: {err}"
                    );
                    warn!("{msg}");
                    self.logs.push("Aviso", msg);
                    return Err(color_state_err_to_fdo(err));
                }
                Err(err) => {
                    let msg = format!(
                        "calibracao ICC resetada no KWin ({output_name} target={target:?}), mas task de persistencia falhou: {err}"
                    );
                    warn!("{msg}");
                    self.logs.push("Aviso", msg.clone());
                    return Err(fdo::Error::Failed(msg));
                }
            }
            let msg = format!("ApplyColorCalibration {output_name} target={target:?} reset");
            info!("{msg}");
            self.logs.push("IPC", msg);
            return Ok(String::new());
        }

        if target == ColorProfileTarget::Hdr {
            let outputs = match self.bridge.list_outputs().await {
                Ok(list) => list,
                Err(err) => {
                    let msg = format!(
                        "falha ao verificar estado HDR da saida '{output_name}' antes de aplicar ICC: {err}"
                    );
                    warn!("{msg}");
                    self.logs.push("Aviso", msg);
                    return Err(kscreen_err_to_fdo(err));
                }
            };
            if let Some(out) = outputs.iter().find(|o| o.name == output_name) {
                if !out.hdr_enabled {
                    let msg = format!(
                        "HDR esta desativado na saida '{output_name}'. O perfil HDR ICC so entra em efeito com HDR habilitado no KDE."
                    );
                    warn!("{msg}");
                    self.logs.push("Aviso", msg.clone());
                    return Err(fdo::Error::Failed(msg));
                }
            }
        }

        let icc_store = Arc::clone(&self.icc_store);
        let output_owned = output_name.to_owned();
        let generated_path = self
            .runtime
            .spawn_blocking(move || {
                icc_store.write_calibration_profile(&output_owned, target, &calibration)
            })
            .await
            .map_err(|err| {
                fdo::Error::Failed(format!("falha interna ao gravar perfil ICC: {err}"))
            })?
            .map_err(icc_err_to_fdo)?;

        let path_str = generated_path
            .to_str()
            .ok_or_else(|| {
                fdo::Error::Failed(String::from(
                    "caminho do perfil ICC gerado nao e UTF-8 valido",
                ))
            })?
            .to_owned();

        self.bridge
            .set_icc_profile(output_name, target, &path_str)
            .await
            .map_err(kscreen_err_to_fdo)?;

        let icc_store_cleanup = Arc::clone(&self.icc_store);
        let store = Arc::clone(&self.color_store);
        let out_cleanup = output_name.to_owned();
        let keep = generated_path.clone();
        let persist_res = self
            .runtime
            .spawn_blocking(move || {
                icc_store_cleanup.cleanup_old_profiles(&out_cleanup, target, Some(&keep));
                store.set_output_calibration(&out_cleanup, target, &calibration)
            })
            .await;
        match persist_res {
            Ok(Ok(_)) => {}
            Ok(Err(err)) => {
                let msg = format!(
                    "calibracao ICC aplicada no KWin ({output_name} target={target:?}), mas falhou ao persistir estado: {err}"
                );
                warn!("{msg}");
                self.logs.push("Aviso", msg);
                return Err(color_state_err_to_fdo(err));
            }
            Err(err) => {
                let msg = format!(
                    "calibracao ICC aplicada no KWin ({output_name} target={target:?}), mas task de persistencia falhou: {err}"
                );
                warn!("{msg}");
                self.logs.push("Aviso", msg.clone());
                return Err(fdo::Error::Failed(msg));
            }
        }

        let msg = format!("ApplyColorCalibration {output_name} target={target:?} -> {path_str}");
        info!("{msg}");
        self.logs.push("IPC", msg);
        Ok(path_str)
    }

    pub async fn reapply_saved_color(&self) -> fdo::Result<u32> {
        let _guard = self.color_lock.lock().await;
        let count = reapply_saved_color_on(
            &self.runtime,
            Arc::clone(&self.color_store),
            Arc::clone(&self.icc_store),
            &self.bridge,
            Arc::clone(&self.color),
        )
        .await
        .map_err(color_state_err_to_fdo)?;
        let msg = format!("ReapplySavedColor reaplicado em {count} item(ns)");
        info!("{msg}");
        self.logs.push("IPC", msg);
        Ok(count)
    }
}

/// Interface Session D-Bus exposta em `/org/nvpanel/Kde`.
pub struct KdeService {
    state: Arc<KdeState>,
}

impl KdeService {
    pub fn new(state: Arc<KdeState>) -> Self {
        Self { state }
    }
}

#[zbus::interface(name = "org.nvpanel.Kde")]
impl KdeService {
    async fn list_outputs(&self) -> fdo::Result<Vec<DisplayOutputInfo>> {
        self.state.list_outputs().await
    }

    async fn get_diagnostics(&self) -> fdo::Result<KdeDiagnostics> {
        Ok(self.state.get_diagnostics())
    }

    async fn get_pending_change(&self) -> fdo::Result<PendingDisplayChange> {
        Ok(self.state.get_pending_change())
    }

    async fn add_custom_mode(&self, req: CustomModeRequest) -> fdo::Result<()> {
        self.state.add_custom_mode(req).await
    }

    async fn remove_custom_mode(&self, output_name: String, mode_index: u32) -> fdo::Result<()> {
        self.state
            .remove_custom_mode(&output_name, mode_index)
            .await
    }

    async fn apply_mode(
        &self,
        output_name: String,
        mode_id: String,
    ) -> fdo::Result<PendingDisplayChange> {
        self.state.apply_mode(&output_name, &mode_id).await
    }

    async fn confirm_display_change(&self, token: String) -> fdo::Result<()> {
        self.state.confirm_display_change(&token)
    }

    async fn revert_display_change(&self) -> fdo::Result<()> {
        self.state.revert_display_change().await
    }

    async fn set_icc_profile(
        &self,
        output_name: String,
        target: ColorProfileTarget,
        icc_path: String,
    ) -> fdo::Result<()> {
        self.state
            .set_icc_profile(&output_name, target, &icc_path)
            .await
    }

    async fn set_vibrance(&self, output_name: String, value: i32) -> fdo::Result<()> {
        self.state.set_vibrance(&output_name, value).await
    }

    async fn apply_color_calibration(
        &self,
        output_name: String,
        target: ColorProfileTarget,
        calibration: ColorCalibration,
    ) -> fdo::Result<String> {
        self.state
            .apply_color_calibration(&output_name, target, calibration)
            .await
    }

    async fn reapply_saved_color(&self) -> fdo::Result<u32> {
        self.state.reapply_saved_color().await
    }

    async fn set_color_output(
        &self,
        output_name: String,
        color_space: ColorSpaceKind,
        color_range: ColorRangeKind,
    ) -> fdo::Result<()> {
        self.state
            .set_color_output(&output_name, color_space, color_range)
            .await
    }

    async fn get_recent_logs(&self) -> fdo::Result<Vec<(u64, String, String)>> {
        Ok(self.state.get_recent_logs())
    }
}

fn kscreen_err_to_fdo(err: KScreenError) -> fdo::Error {
    match err {
        KScreenError::Core(_)
        | KScreenError::InvalidModeId(_)
        | KScreenError::InvalidIccPath(_)
        | KScreenError::InvalidIccExtension(_) => fdo::Error::InvalidArgs(err.to_string()),
        KScreenError::IccFileNotFound(_) => fdo::Error::FileNotFound(err.to_string()),
        KScreenError::Timeout { .. } => fdo::Error::TimedOut(err.to_string()),
        KScreenError::SpawnFailed(_)
        | KScreenError::CommandFailed { .. }
        | KScreenError::JsonParse(_)
        | KScreenError::IccVerificationFailed(_)
        | KScreenError::ModeVerificationFailed(_) => fdo::Error::Failed(err.to_string()),
    }
}

fn rollback_err_to_fdo(err: RollbackError) -> fdo::Error {
    match err {
        RollbackError::ChangeAlreadyPending { .. } | RollbackError::RevertFailed(_) => {
            fdo::Error::Failed(err.to_string())
        }
        RollbackError::NoPendingChange | RollbackError::InvalidToken => {
            fdo::Error::InvalidArgs(err.to_string())
        }
    }
}

fn color_err_to_fdo(err: ColorError) -> fdo::Error {
    match err {
        ColorError::Core(_) | ColorError::UnknownOutput(_) => {
            fdo::Error::InvalidArgs(err.to_string())
        }
        ColorError::BackendUnavailable => fdo::Error::NotSupported(err.to_string()),
        ColorError::BackendFailed(_) => fdo::Error::Failed(err.to_string()),
    }
}

fn icc_err_to_fdo(err: IccError) -> fdo::Error {
    match err {
        IccError::Core(_) | IccError::UnsafePath(_) => fdo::Error::InvalidArgs(err.to_string()),
        IccError::NoPrivateDir | IccError::Io { .. } => fdo::Error::Failed(err.to_string()),
    }
}

fn color_state_err_to_fdo(err: ColorStateError) -> fdo::Error {
    match err {
        ColorStateError::Core(_) => fdo::Error::InvalidArgs(err.to_string()),
        ColorStateError::KScreen(inner) => kscreen_err_to_fdo(inner),
        ColorStateError::Io { .. }
        | ColorStateError::NoPrivateDir
        | ColorStateError::ReapplyFailed { .. }
        | ColorStateError::TomlSerialize(_)
        | ColorStateError::TomlDeserialize(_)
        | ColorStateError::LockPoisoned => fdo::Error::Failed(err.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::tests::MockVibranceBackend;
    use crate::color::{StubNvkmsBackend, VibranceBackend};
    use crate::kscreen::tests::{
        block_on_without_tokio, sample_plasma6_json_with_ansi, MockKScreenRunner,
    };
    use crate::kscreen::KScreenRunner;
    use nvpanel_core::dbus::{KDE_BUS_NAME, KDE_INTERFACE};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Duration;
    use zbus::object_server::Interface;

    static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempStores {
        root: PathBuf,
        color_store: Arc<ColorStateStore>,
        icc_store: Arc<IccStore>,
    }

    impl TempStores {
        fn new(label: &str) -> Self {
            let root = std::env::temp_dir().join(format!(
                "nvpanel-kde-dbus-{label}-{}-{}",
                std::process::id(),
                TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            let color_store = Arc::new(ColorStateStore::new(root.join("kde-color.toml")));
            let icc_store = Arc::new(IccStore::new(root.join("icc")));
            Self {
                root,
                color_store,
                icc_store,
            }
        }
    }

    impl Drop for TempStores {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn kde_state_apply_mode_arms_rollback_rejects_second_and_auto_reverts() {
        let stores = TempStores::new("rollback");
        let handle = Handle::current();
        let runner = MockKScreenRunner::new(sample_plasma6_json_with_ansi());
        let bridge = Arc::new(KScreenBridge::new(
            Arc::clone(&runner) as Arc<dyn KScreenRunner>
        ));
        let rollback = Arc::new(DisplayRollbackManager::new(
            Arc::clone(&bridge),
            Duration::from_millis(50),
            handle.clone(),
        ));
        let color = Arc::new(ColorController::new(Arc::new(StubNvkmsBackend::new())));
        let state = KdeState::new(
            bridge,
            rollback,
            color,
            Arc::clone(&stores.color_store),
            Arc::clone(&stores.icc_store),
            handle,
        )
        .with_session_type("wayland");

        let pending = state.apply_mode("DP-1", "1").await.unwrap();
        assert!(pending.active);
        assert_eq!(pending.output_name, "DP-1");
        assert!(pending.summary.contains("2 -> 1"));

        // Segunda chamada simultanea enquanto ha pendencia deve falhar sem acionar kscreen-doctor
        let calls_before_second = runner.calls().len();
        assert!(state.apply_mode("DP-1", "99").await.is_err());
        assert_eq!(runner.calls().len(), calls_before_second);

        // Expirando o timeout, deve reverter para o modo anterior ("2")
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while state.get_pending_change().active && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(15));
        }
        assert!(!state.get_pending_change().active);

        let calls = runner.calls();
        assert_eq!(
            calls,
            vec![
                vec![String::from("--json")],
                vec![String::from("-o")],
                vec![String::from("output.DP-1.mode.1")],
                vec![String::from("--json")],
                vec![String::from("-o")],
                vec![String::from("output.DP-1.mode.2")],
            ]
        );
    }

    #[tokio::test]
    async fn kde_state_integrates_vibrance_backend_and_diagnostics() {
        let stores = TempStores::new("vibrance");
        let handle = Handle::current();
        let runner = MockKScreenRunner::new(sample_plasma6_json_with_ansi());
        let bridge = Arc::new(KScreenBridge::new(
            Arc::clone(&runner) as Arc<dyn KScreenRunner>
        ));
        let rollback = Arc::new(DisplayRollbackManager::new(
            Arc::clone(&bridge),
            Duration::from_secs(15),
            handle.clone(),
        ));
        let vibrance = MockVibranceBackend::available("580.196.11");
        let color = Arc::new(ColorController::new(
            Arc::clone(&vibrance) as Arc<dyn VibranceBackend>
        ));
        let state = KdeState::new(
            bridge,
            rollback,
            color,
            Arc::clone(&stores.color_store),
            Arc::clone(&stores.icc_store),
            handle,
        )
        .with_session_type("wayland");

        state.set_vibrance("DP-1", 320).await.unwrap();
        assert!(state.set_vibrance("DP-1", 2000).await.is_err());

        // Verifica persistencia automatica em disco
        let saved = stores.color_store.load().unwrap();
        assert_eq!(saved.vibrance.get("DP-1"), Some(&320));

        let outputs = state.list_outputs().await.unwrap();
        assert_eq!(outputs[0].name, "DP-1");
        assert_eq!(outputs[0].vibrance, 320);

        let diag = state.get_diagnostics();
        assert!(diag.kscreen_available);
        assert!(diag.nvkms_available);
        assert_eq!(diag.nvkms_abi_status, "matched_580xx");
        assert_eq!(diag.nvkms_driver_version, "580.196.11");
        assert_eq!(diag.session_type, "wayland");
    }

    #[tokio::test]
    async fn kde_state_apply_color_calibration_and_reapply_saved_color() {
        let stores = TempStores::new("calibration");
        let handle = Handle::current();
        let runner = MockKScreenRunner::new(sample_plasma6_json_with_ansi());
        let bridge = Arc::new(KScreenBridge::new(
            Arc::clone(&runner) as Arc<dyn KScreenRunner>
        ));
        let rollback = Arc::new(DisplayRollbackManager::new(
            Arc::clone(&bridge),
            Duration::from_secs(15),
            handle.clone(),
        ));
        let vibrance = MockVibranceBackend::available("580.196.11");
        let color = Arc::new(ColorController::new(
            Arc::clone(&vibrance) as Arc<dyn VibranceBackend>
        ));
        let state = KdeState::new(
            bridge,
            rollback,
            color,
            Arc::clone(&stores.color_store),
            Arc::clone(&stores.icc_store),
            handle,
        );

        // Calibracao invalida falha antes de gerar arquivo ou acionar kscreen-doctor
        let invalid = ColorCalibration {
            brightness_milli: 999,
            ..ColorCalibration::identity()
        };
        assert!(state
            .apply_color_calibration("DP-1", ColorProfileTarget::Sdr, invalid)
            .await
            .is_err());
        assert!(runner.calls().is_empty());

        // Perfil customizado gera .icc atomico e aplica via kscreen-doctor
        let custom = ColorCalibration {
            brightness_milli: 50,
            contrast_milli: 1100,
            gamma_r_milli: 1200,
            gamma_g_milli: 1000,
            gamma_b_milli: 950,
        };
        let icc_path = state
            .apply_color_calibration("DP-1", ColorProfileTarget::Sdr, custom)
            .await
            .unwrap();
        assert!(Path::new(&icc_path).is_file());
        assert!(icc_path.contains("DP-1_sdr_"));
        assert!(icc_path.ends_with(".icc"));

        // Identidade reseta para sRGB e retorna string vazia
        let reset_path = state
            .apply_color_calibration(
                "DP-1",
                ColorProfileTarget::Sdr,
                ColorCalibration::identity(),
            )
            .await
            .unwrap();
        assert!(reset_path.is_empty());

        // Persistencia e reaplicacao de Digital Vibrance
        state.set_vibrance("DP-1", 400).await.unwrap();
        vibrance.set_calls.lock().unwrap().clear();

        let reapplied = state.reapply_saved_color().await.unwrap();
        assert_eq!(reapplied, 1);
        assert_eq!(
            *vibrance.set_calls.lock().unwrap(),
            vec![(String::from("DP-1"), 400)]
        );

        assert_eq!(
            runner.calls(),
            vec![
                vec![
                    format!("output.DP-1.iccprofile.{icc_path}"),
                    String::from("output.DP-1.colorProfileSource.ICC"),
                ],
                vec![String::from("-o")],
                vec![
                    String::from("output.DP-1.iccprofile."),
                    String::from("output.DP-1.colorProfileSource.sRGB"),
                ],
                vec![String::from("-o")],
                vec![String::from("--json")],
                vec![String::from("-o")],
            ]
        );
    }

    #[test]
    fn systemd_user_unit_matches_core_kde_dbus_constants() {
        assert_eq!(KdeService::name().as_str(), KDE_INTERFACE);

        let workspace_root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();

        let unit =
            std::fs::read_to_string(workspace_root.join("system/systemd/user/nvpanel-kde.service"))
                .expect("falha ao ler system/systemd/user/nvpanel-kde.service");

        assert!(unit.contains(&format!("BusName={KDE_BUS_NAME}")));
        assert!(unit.contains("Type=dbus"));
        assert!(unit.contains("ExecStart=/usr/bin/nvpanel-kde"));
        assert!(unit.contains("PartOf=graphical-session.target"));
        assert!(unit.contains("After=graphical-session.target"));
        assert!(unit.contains("WantedBy=graphical-session.target"));
        assert!(unit.contains("NoNewPrivileges=yes"));
    }

    #[test]
    fn kde_state_methods_run_from_non_tokio_thread_without_panic() {
        let stores = TempStores::new("non-tokio");
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("falha ao criar runtime Tokio de teste");
        let handle = rt.handle().clone();

        let runner = MockKScreenRunner::new(sample_plasma6_json_with_ansi());
        let bridge = Arc::new(KScreenBridge::new(
            Arc::clone(&runner) as Arc<dyn KScreenRunner>
        ));
        let rollback = Arc::new(DisplayRollbackManager::new(
            Arc::clone(&bridge),
            Duration::from_millis(50),
            handle.clone(),
        ));
        let vibrance = MockVibranceBackend::available("580.196.11");
        let color = Arc::new(ColorController::new(
            Arc::clone(&vibrance) as Arc<dyn VibranceBackend>
        ));
        let state = Arc::new(
            KdeState::new(
                bridge,
                rollback,
                color,
                Arc::clone(&stores.color_store),
                Arc::clone(&stores.icc_store),
                handle,
            )
            .with_session_type("wayland"),
        );

        let state_thread = Arc::clone(&state);
        let runner_thread = Arc::clone(&runner);
        let vibrance_thread = Arc::clone(&vibrance);

        let join_result = std::thread::spawn(move || {
            assert!(Handle::try_current().is_err());

            let pending = block_on_without_tokio(state_thread.apply_mode("DP-1", "1"))
                .expect("apply_mode nao deve falhar fora do contexto Tokio");
            assert!(pending.active);
            assert_eq!(pending.output_name, "DP-1");

            std::thread::sleep(Duration::from_millis(150));
            assert!(!state_thread.get_pending_change().active);

            let cal = ColorCalibration {
                brightness_milli: 20,
                contrast_milli: 1050,
                gamma_r_milli: 1100,
                gamma_g_milli: 1000,
                gamma_b_milli: 1000,
            };
            let icc_path = block_on_without_tokio(state_thread.apply_color_calibration(
                "DP-1",
                ColorProfileTarget::Hdr,
                cal,
            ))
            .expect("apply_color_calibration nao deve falhar fora do contexto Tokio");
            assert!(Path::new(&icc_path).is_file());

            block_on_without_tokio(state_thread.set_vibrance("DP-1", 150))
                .expect("set_vibrance deve executar via spawn_blocking fora do Tokio");
            vibrance_thread.set_calls.lock().unwrap().clear();
            let count = block_on_without_tokio(state_thread.reapply_saved_color())
                .expect("reapply_saved_color nao deve falhar fora do contexto Tokio");
            assert_eq!(count, 2);
            assert_eq!(
                *vibrance_thread.set_calls.lock().unwrap(),
                vec![(String::from("DP-1"), 150)]
            );
            assert!(runner_thread.calls().len() >= 5);
        })
        .join();

        assert!(
            join_result.is_ok(),
            "metodos de KdeState entraram em panico em thread sem contexto Tokio"
        );
    }

    #[tokio::test]
    async fn hdr_calibration_fails_when_hdr_disabled_and_logs_are_recorded() {
        let stores = TempStores::new("hdr-guard-logs");
        let handle = Handle::current();
        let hdr_off_json =
            sample_plasma6_json_with_ansi().replace("\"hdr\": true", "\"hdr\": false");
        let runner = MockKScreenRunner::new(hdr_off_json);
        let bridge = Arc::new(KScreenBridge::new(
            Arc::clone(&runner) as Arc<dyn KScreenRunner>
        ));
        let rollback = Arc::new(DisplayRollbackManager::new(
            Arc::clone(&bridge),
            Duration::from_secs(15),
            handle.clone(),
        ));
        let vibrance = MockVibranceBackend::available("580.196.11");
        let color = Arc::new(ColorController::new(
            Arc::clone(&vibrance) as Arc<dyn VibranceBackend>
        ));
        let state = KdeState::new(
            bridge,
            rollback,
            color,
            Arc::clone(&stores.color_store),
            Arc::clone(&stores.icc_store),
            handle,
        );

        let cal = ColorCalibration {
            brightness_milli: 0,
            contrast_milli: 1000,
            gamma_r_milli: 1200,
            gamma_g_milli: 1000,
            gamma_b_milli: 1000,
        };
        let err = state
            .apply_color_calibration("DP-1", ColorProfileTarget::Hdr, cal)
            .await
            .unwrap_err();
        assert!(
            err.to_string().contains("HDR esta desativado"),
            "mensagem inesperada: {err}"
        );

        state.set_vibrance("DP-1", 120).await.unwrap();
        let logs = state.get_recent_logs();
        assert!(logs
            .iter()
            .any(|(_, cat, msg)| cat == "Aviso" && msg.contains("HDR")));
        assert!(logs
            .iter()
            .any(|(_, cat, msg)| cat == "NVKMS" && msg.contains("SetVibrance")));
    }
}
