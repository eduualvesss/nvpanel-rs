//! Servico Session D-Bus `org.nvpanel.Kde` para gerenciamento de display,
//! perfis ICC, rollback automatico de 15s e Digital Vibrance na sessao KDE.

use crate::color::{ColorController, ColorError};
use crate::kscreen::{validate_mode_id, KScreenBridge, KScreenError};
use crate::rollback::{DisplayRollbackManager, RevertPlan, RollbackError};
use nvpanel_core::{
    validate_output_name, ColorProfileTarget, CustomModeRequest, DisplayOutputInfo, KdeDiagnostics,
    PendingDisplayChange,
};
use std::sync::Arc;
use tracing::debug;
use zbus::fdo;

pub struct KdeState {
    bridge: Arc<KScreenBridge>,
    rollback: Arc<DisplayRollbackManager>,
    color: ColorController,
    apply_lock: tokio::sync::Mutex<()>,
    session_type_override: Option<String>,
}

impl KdeState {
    pub fn new(
        bridge: Arc<KScreenBridge>,
        rollback: Arc<DisplayRollbackManager>,
        color: ColorController,
    ) -> Self {
        Self {
            bridge,
            rollback,
            color,
            apply_lock: tokio::sync::Mutex::new(()),
            session_type_override: None,
        }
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
            for output in &mut outputs {
                match self.color.get_vibrance(&output.name) {
                    Ok(value) => output.vibrance = value,
                    Err(err) => {
                        debug!(
                            output = %output.name,
                            "falha ao ler Digital Vibrance da saida: {err}"
                        );
                    }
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
        self.bridge
            .add_custom_mode(&req)
            .await
            .map_err(kscreen_err_to_fdo)
    }

    pub async fn remove_custom_mode(&self, output_name: &str, mode_index: u32) -> fdo::Result<()> {
        self.bridge
            .remove_custom_mode(output_name, mode_index)
            .await
            .map_err(kscreen_err_to_fdo)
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

        let summary = format!("saida {output_name}: modo {previous_mode_id} -> {mode_id}");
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
        self.rollback.confirm(token).map_err(rollback_err_to_fdo)
    }

    pub async fn revert_display_change(&self) -> fdo::Result<()> {
        let _guard = self.apply_lock.lock().await;
        self.rollback
            .revert_now()
            .await
            .map_err(rollback_err_to_fdo)
    }

    pub async fn set_icc_profile(
        &self,
        output_name: &str,
        target: ColorProfileTarget,
        icc_path: &str,
    ) -> fdo::Result<()> {
        self.bridge
            .set_icc_profile(output_name, target, icc_path)
            .await
            .map_err(kscreen_err_to_fdo)
    }

    pub fn set_vibrance(&self, output_name: &str, value: i32) -> fdo::Result<()> {
        self.color
            .set_vibrance(output_name, value)
            .map_err(color_err_to_fdo)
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
        self.state.set_vibrance(&output_name, value)
    }
}

fn kscreen_err_to_fdo(err: KScreenError) -> fdo::Error {
    match err {
        KScreenError::Core(_)
        | KScreenError::InvalidModeId(_)
        | KScreenError::InvalidIccPath(_)
        | KScreenError::InvalidIccExtension(_) => fdo::Error::InvalidArgs(err.to_string()),
        KScreenError::IccFileNotFound(_) => fdo::Error::FileNotFound(err.to_string()),
        KScreenError::SpawnFailed(_)
        | KScreenError::CommandFailed { .. }
        | KScreenError::JsonParse(_) => fdo::Error::Failed(err.to_string()),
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::tests::MockVibranceBackend;
    use crate::color::{StubNvkmsBackend, VibranceBackend};
    use crate::kscreen::tests::{sample_plasma6_json_with_ansi, MockKScreenRunner};
    use crate::kscreen::KScreenRunner;
    use nvpanel_core::dbus::{KDE_BUS_NAME, KDE_INTERFACE};
    use std::path::Path;
    use std::time::Duration;
    use zbus::object_server::Interface;

    #[tokio::test]
    async fn kde_state_apply_mode_arms_rollback_rejects_second_and_auto_reverts() {
        let runner = MockKScreenRunner::new(sample_plasma6_json_with_ansi());
        let bridge = Arc::new(KScreenBridge::new(
            Arc::clone(&runner) as Arc<dyn KScreenRunner>
        ));
        let rollback = Arc::new(DisplayRollbackManager::new(
            Arc::clone(&bridge),
            Duration::from_millis(50),
            tokio::runtime::Handle::current(),
        ));
        let color = ColorController::new(Arc::new(StubNvkmsBackend::new()));
        let state = KdeState::new(bridge, rollback, color).with_session_type("wayland");

        let pending = state.apply_mode("DP-1", "1").await.unwrap();
        assert!(pending.active);
        assert_eq!(pending.output_name, "DP-1");
        assert!(pending.summary.contains("2 -> 1"));

        // Segunda chamada simultanea enquanto ha pendencia deve falhar sem acionar kscreen-doctor
        let calls_before_second = runner.calls().len();
        assert!(state.apply_mode("DP-1", "99").await.is_err());
        assert_eq!(runner.calls().len(), calls_before_second);

        // Expirando o timeout, deve reverter para o modo anterior ("2")
        tokio::time::sleep(Duration::from_millis(140)).await;
        assert!(!state.get_pending_change().active);

        let calls = runner.calls();
        assert_eq!(
            calls,
            vec![
                vec![String::from("--json")],
                vec![String::from("output.DP-1.mode.1")],
                vec![String::from("output.DP-1.mode.2")],
            ]
        );
    }

    #[tokio::test]
    async fn kde_state_integrates_vibrance_backend_and_diagnostics() {
        let runner = MockKScreenRunner::new(sample_plasma6_json_with_ansi());
        let bridge = Arc::new(KScreenBridge::new(
            Arc::clone(&runner) as Arc<dyn KScreenRunner>
        ));
        let rollback = Arc::new(DisplayRollbackManager::new(
            Arc::clone(&bridge),
            Duration::from_secs(15),
            tokio::runtime::Handle::current(),
        ));
        let vibrance = MockVibranceBackend::available("580.196.11");
        let color = ColorController::new(Arc::clone(&vibrance) as Arc<dyn VibranceBackend>);
        let state = KdeState::new(bridge, rollback, color).with_session_type("wayland");

        state.set_vibrance("DP-1", 320).unwrap();
        assert!(state.set_vibrance("DP-1", 2000).is_err());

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
    fn kde_state_apply_mode_runs_from_non_tokio_thread_without_panic() {
        use crate::kscreen::tests::block_on_without_tokio;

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
            handle,
        ));
        let color = ColorController::new(Arc::new(StubNvkmsBackend::new()));
        let state = Arc::new(KdeState::new(bridge, rollback, color).with_session_type("wayland"));

        let state_thread = Arc::clone(&state);
        let runner_thread = Arc::clone(&runner);

        let join_result = std::thread::spawn(move || {
            let pending = block_on_without_tokio(state_thread.apply_mode("DP-1", "1"))
                .expect("apply_mode nao deve falhar fora do contexto Tokio");
            assert!(pending.active);
            assert_eq!(pending.output_name, "DP-1");

            std::thread::sleep(Duration::from_millis(150));

            assert!(!state_thread.get_pending_change().active);
            assert_eq!(
                runner_thread.calls(),
                vec![
                    vec![String::from("--json")],
                    vec![String::from("output.DP-1.mode.1")],
                    vec![String::from("output.DP-1.mode.2")],
                ]
            );
        })
        .join();

        assert!(
            join_result.is_ok(),
            "KdeState::apply_mode entrou em panico em thread sem contexto Tokio"
        );
    }
}
