//! Servico System D-Bus `org.nvpanel.Daemon`, autorizacao Polkit e monitoramento
//! de desconexoes de clientes via `NameOwnerChanged`.

use crate::edid_override::{EdidOverrideConfig, EdidOverrideError, EdidOverrideManager};
use crate::hw::backend::HwError;
use crate::hw::nvapi::{NvApiError, VF_WRITE_VALIDATED};
use crate::hw::nvml::read_sysfs_bool;
use crate::hw::worker::{
    normalize_and_stabilize_vf_offsets, validate_vf_point_offsets, HardwareWorkerHandle,
};
use crate::leases::{LeaseError, LeaseManager};
use crate::polkit::{
    PolkitAuthorizer, PolkitError, ACTION_ACQUIRE_LEASE, ACTION_APPLY_PROFILE,
    ACTION_MANAGE_DISPLAY, ACTION_MANAGE_PROFILES,
};
use crate::profiles::{ProfileStore, ProfileStoreError};
use crate::watchdog::{ApplyLockCoordinator, WatchdogConfig, WatchdogError};
pub use crate::watchers::{
    spawn_login1_resume_watcher, spawn_login1_resume_watcher_with_address,
    spawn_name_owner_watcher, spawn_name_owner_watcher_with_shutdown,
};
use nvpanel_core::{
    CoreError, CoreMode, CustomModeRequest, DisplayScalingCapabilities, GpuProfile, GpuTelemetry,
    LeaseInfo, LogRingBuffer, SystemDiagnostics, VfPoint,
};
use std::collections::BTreeMap;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tracing::{error, info, warn};
use zbus::fdo::{self, DBusProxy};
use zbus::message::Header;
use zbus::names::BusName;
use zbus::Connection;

const SYSFS_DRM_MODESET_PATH: &str = "/sys/module/nvidia_drm/parameters/modeset";
const SYSFS_DRM_FBDEV_PATH: &str = "/sys/module/nvidia_drm/parameters/fbdev";
const NVKMS_DEVICE_PATH: &str = "/dev/nvidia-modeset";
pub const DEFAULT_READ_CACHE_TTL: Duration = Duration::from_millis(250);
pub const AUTO_SWITCH_LEASE_OWNER: &str = "org.nvpanel.AutoSwitch";

#[derive(Default)]
struct ReadCache {
    telemetry: Option<(Instant, GpuTelemetry)>,
    diagnostics: Option<(Instant, SystemDiagnostics)>,
    vf_curve: Option<(Instant, Vec<VfPoint>)>,
}

/// Configuracao de inicializacao do `DaemonState`.
pub struct DaemonStateConfig {
    pub worker: HardwareWorkerHandle,
    pub base_profile: GpuProfile,
    pub profiles: ProfileStore,
    pub watchdog: WatchdogConfig,
    pub polkit: Arc<dyn PolkitAuthorizer>,
    pub runtime: tokio::runtime::Handle,
    pub safe_mode_active: bool,
    pub safe_mode_reason: String,
    pub vf_clock_divisor: u32,
}

/// Estado compartilhado do daemon acessivel pelo servico D-Bus e pelos watchers
/// `NameOwnerChanged` e `PrepareForSleep`.
pub struct DaemonState {
    worker: HardwareWorkerHandle,
    leases: Mutex<LeaseManager>,
    apply_lock: tokio::sync::Mutex<()>,
    profiles: ProfileStore,
    lock_coordinator: ApplyLockCoordinator,
    read_cache: Mutex<ReadCache>,
    read_cache_ttl: Duration,
    polkit: Arc<dyn PolkitAuthorizer>,
    runtime: tokio::runtime::Handle,
    safe_mode: Mutex<(bool, String)>,
    vf_clock_divisor: AtomicU32,
    logs: Arc<LogRingBuffer>,
    edid_override: Arc<EdidOverrideManager>,
}

impl DaemonState {
    pub fn new(config: DaemonStateConfig) -> Self {
        let lock_coordinator = ApplyLockCoordinator::new(
            config.runtime.clone(),
            config.watchdog.lock_path.clone(),
            config.watchdog.stabilization_window,
        );
        Self {
            worker: config.worker,
            leases: Mutex::new(LeaseManager::new(config.base_profile)),
            apply_lock: tokio::sync::Mutex::new(()),
            profiles: config.profiles,
            lock_coordinator,
            read_cache: Mutex::new(ReadCache::default()),
            read_cache_ttl: DEFAULT_READ_CACHE_TTL,
            polkit: config.polkit,
            runtime: config.runtime,
            safe_mode: Mutex::new((config.safe_mode_active, config.safe_mode_reason)),
            vf_clock_divisor: AtomicU32::new(config.vf_clock_divisor),
            logs: Arc::new(LogRingBuffer::default()),
            edid_override: Arc::new(EdidOverrideManager::new(EdidOverrideConfig::default())),
        }
    }

    pub fn with_edid_override(mut self, edid_override: Arc<EdidOverrideManager>) -> Self {
        self.edid_override = edid_override;
        self
    }

    pub fn enter_safe_mode(&self, reason: String) {
        {
            let mut guard = match self.safe_mode.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            guard.0 = true;
            guard.1 = reason.clone();
        }
        self.invalidate_read_cache();
        self.log_event("Aviso", format!("MODO SEGURO ATIVADO: {reason}"));
    }

    fn safe_mode_snapshot(&self) -> (bool, String) {
        match self.safe_mode.lock() {
            Ok(g) => g.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        }
    }

    pub fn is_safe_mode_active(&self) -> bool {
        self.safe_mode_snapshot().0
    }

    /// Lista pares `(profile_name, process_name)` de perfis salvos no `ProfileStore`
    /// com `auto_switch == true` e `process_name` nao vazio. Deve ser chamado fora de
    /// threads async bloqueantes (via `spawn_blocking`).
    pub fn list_auto_switch_rules(&self) -> Vec<(String, String)> {
        let names = match self.profiles.list() {
            Ok(n) => n,
            Err(err) => {
                warn!("falha ao listar perfis para auto_switch: {err}");
                return Vec::new();
            }
        };
        let mut rules = Vec::new();
        for name in names {
            match self.profiles.load(&name) {
                Ok(profile) => {
                    let proc_name = profile.process_name.trim();
                    if profile.auto_switch && !proc_name.is_empty() {
                        rules.push((profile.name, proc_name.to_owned()));
                    }
                }
                Err(err) => {
                    warn!(
                        profile = %name,
                        "ignorando perfil invalido ao carregar regras auto_switch: {err}"
                    );
                }
            }
        }
        rules
    }

    fn handle_hw_error(&self, context: &str, err: HwError) -> fdo::Error {
        match &err {
            HwError::RollbackFailed {
                apply_error,
                rollback_error,
            } => {
                self.enter_safe_mode(format!(
                    "{context}: falha ao aplicar ({apply_error}) e falha no rollback ({rollback_error})"
                ));
            }
            HwError::NvApi(crate::hw::nvapi::NvApiError::RollbackFailed {
                apply_status,
                rollback_status,
            }) => {
                self.enter_safe_mode(format!(
                    "{context}: falha ao aplicar curva V/F ({apply_status}) e falha no rollback ({rollback_status})"
                ));
            }
            _ => {}
        }
        hw_err_to_fdo(err)
    }

    pub fn get_recent_logs(&self) -> Vec<(u64, String, String)> {
        self.logs.snapshot()
    }

    fn log_event(&self, category: &str, message: impl Into<String>) {
        let msg = message.into();
        match category {
            "Aviso" => warn!(category, "{msg}"),
            _ => info!(category, "{msg}"),
        }
        self.logs.push(category, msg);
    }

    pub fn runtime_handle(&self) -> tokio::runtime::Handle {
        self.runtime.clone()
    }

    /// Agenda liberacao coordenada do `applying.lock` criado durante o boot.
    pub fn schedule_boot_lock_release(&self) {
        self.lock_coordinator.schedule_release();
    }

    fn invalidate_read_cache(&self) {
        if let Ok(mut cache) = self.read_cache.lock() {
            cache.telemetry = None;
            cache.diagnostics = None;
            cache.vf_curve = None;
        }
    }

    pub async fn get_telemetry(&self) -> fdo::Result<GpuTelemetry> {
        let (active_profile, active_lease_count) = {
            // Ordem fixa de locks (`leases` -> `read_cache`) para evitar deadlock e
            // evitar clonar `active_profile` em cache hits dentro do TTL.
            let mgr = self.leases.lock().map_err(lock_poisoned_err)?;
            let active_profile = mgr.effective_profile().name.as_str();
            let active_lease_count = u32::try_from(mgr.len()).unwrap_or(u32::MAX);

            if let Ok(cache) = self.read_cache.lock() {
                if let Some((ts, ref cached)) = cache.telemetry {
                    if ts.elapsed() < self.read_cache_ttl
                        && cached.active_profile == active_profile
                        && cached.active_lease_count == active_lease_count
                    {
                        return Ok(cached.clone());
                    }
                }
            }

            (active_profile.to_owned(), active_lease_count)
        };

        let telemetry = self
            .worker
            .read_telemetry(active_profile, active_lease_count)
            .await
            .map_err(hw_err_to_fdo)?;

        if let Ok(mut cache) = self.read_cache.lock() {
            cache.telemetry = Some((Instant::now(), telemetry.clone()));
        }

        Ok(telemetry)
    }

    pub async fn get_diagnostics(&self) -> fdo::Result<SystemDiagnostics> {
        if let Ok(cache) = self.read_cache.lock() {
            if let Some((ts, ref cached)) = cache.diagnostics {
                if ts.elapsed() < self.read_cache_ttl {
                    return Ok(cached.clone());
                }
            }
        }

        let (nvml_available, locked_clocks_supported) = match self.worker.read_limits().await {
            Ok(limits) => (true, limits.locked_clocks_supported),
            Err(_) => (false, false),
        };

        let (nvapi_available, vf_clock_divisor) = match self.worker.read_vf_curve().await {
            Ok(reading) => {
                self.vf_clock_divisor
                    .store(reading.clock_domain_divisor, Ordering::Relaxed);
                (true, reading.clock_domain_divisor)
            }
            Err(_) => (false, self.vf_clock_divisor.load(Ordering::Relaxed)),
        };

        let (safe_mode_active, safe_mode_reason) = self.safe_mode_snapshot();
        let diag = SystemDiagnostics {
            nvml_available,
            nvapi_available,
            vf_write_validated: VF_WRITE_VALIDATED,
            locked_clocks_supported,
            vf_clock_divisor,
            nvkms_device_accessible: is_nvkms_device_accessible(Path::new(NVKMS_DEVICE_PATH)),
            drm_modeset: read_sysfs_bool(Path::new(SYSFS_DRM_MODESET_PATH)),
            drm_fbdev: read_sysfs_bool(Path::new(SYSFS_DRM_FBDEV_PATH)),
            safe_mode_active,
            safe_mode_reason,
            daemon_version: env!("CARGO_PKG_VERSION").to_owned(),
        };

        if let Ok(mut cache) = self.read_cache.lock() {
            cache.diagnostics = Some((Instant::now(), diag.clone()));
        }

        Ok(diag)
    }

    pub async fn get_vf_curve(&self) -> fdo::Result<Vec<VfPoint>> {
        if let Ok(cache) = self.read_cache.lock() {
            if let Some((ts, ref cached)) = cache.vf_curve {
                if ts.elapsed() < self.read_cache_ttl {
                    return Ok(cached.clone());
                }
            }
        }

        let reading = self.worker.read_vf_curve().await.map_err(hw_err_to_fdo)?;
        self.vf_clock_divisor
            .store(reading.clock_domain_divisor, Ordering::Relaxed);

        if let Ok(mut cache) = self.read_cache.lock() {
            cache.vf_curve = Some((Instant::now(), reading.points.clone()));
        }

        Ok(reading.points)
    }

    pub fn list_profiles(&self) -> fdo::Result<Vec<String>> {
        self.profiles.list().map_err(profile_err_to_fdo)
    }

    pub fn get_profile(&self, name: &str) -> fdo::Result<GpuProfile> {
        self.profiles.load(name).map_err(profile_err_to_fdo)
    }

    pub fn get_boot_profile(&self) -> fdo::Result<GpuProfile> {
        self.profiles
            .load_boot_profile()
            .map_err(profile_err_to_fdo)
            .map(|opt| opt.unwrap_or_else(GpuProfile::stock_default))
    }

    pub fn list_leases(&self) -> fdo::Result<Vec<LeaseInfo>> {
        let mgr = self.leases.lock().map_err(lock_poisoned_err)?;
        Ok(mgr.list())
    }

    pub async fn apply_profile_as(&self, sender: &str, profile: GpuProfile) -> fdo::Result<()> {
        self.authorize(sender, ACTION_APPLY_PROFILE).await?;
        self.apply_profile_authorized(profile).await
    }

    pub async fn apply_saved_profile_as(&self, sender: &str, name: &str) -> fdo::Result<()> {
        self.authorize(sender, ACTION_APPLY_PROFILE).await?;
        let profile = self.profiles.load(name).map_err(profile_err_to_fdo)?;
        self.apply_profile_authorized(profile).await
    }

    async fn apply_profile_authorized(&self, profile: GpuProfile) -> fdo::Result<()> {
        validate_profile_before_apply(&profile)?;

        let _guard = self.apply_lock.lock().await;

        // Adquire e atualiza estado em memoria ANTES de criar `applying.lock` para impedir
        // vazamento do lock em disco caso `self.leases` esteja envenenado ou haja lease ativo.
        let (previous_base, should_apply_now) = {
            let mut mgr = self.leases.lock().map_err(lock_poisoned_err)?;
            let prev = mgr.base_profile().clone();
            let apply_now = mgr.set_base_profile(profile.clone());
            (prev, apply_now)
        };

        if !should_apply_now {
            self.invalidate_read_cache();
            self.log_event(
                "IPC",
                format!(
                    "ApplyProfile '{}' atualizado como base (lease ativo mantem hardware)",
                    profile.name
                ),
            );
            return Ok(());
        }

        if let Err(err) = self.lock_coordinator.acquire() {
            match self.leases.lock() {
                Ok(mut mgr) => {
                    if !mgr.set_base_profile(previous_base) {
                        warn!("set_base_profile ao reverter base (lock fail) encontrou leases ativos inesperados");
                    }
                }
                Err(lock_err) => {
                    error!("mutex de leases envenenado ao reverter base apos falha de lock: {lock_err}");
                }
            }
            self.log_event("Aviso", format!("falha ao adquirir applying.lock: {err}"));
            return Err(watchdog_err_to_fdo(err));
        }

        let profile_name = profile.name.clone();
        let core_off = profile.core.offset_mhz;
        let mem_off = profile.mem_offset_mhz;
        let pwr_mw = profile.power_limit_mw;
        match self.worker.apply_profile(profile).await {
            Ok(()) => {
                self.invalidate_read_cache();
                self.lock_coordinator.schedule_release();
                self.log_event(
                    "NVML",
                    format!(
                        "ApplyProfile '{profile_name}' aplicado (core={core_off:+} MHz, mem={mem_off:+} MHz, power={pwr_mw} mW)"
                    ),
                );
                Ok(())
            }
            Err(err) => {
                match self.leases.lock() {
                    Ok(mut mgr) => {
                        if !mgr.set_base_profile(previous_base) {
                            warn!("set_base_profile ao reverter base apos erro de aplicacao encontrou leases ativos inesperados");
                        }
                    }
                    Err(lock_err) => {
                        error!("mutex de leases envenenado ao reverter base apos erro de aplicacao: {lock_err}");
                    }
                }
                if let Err(lock_err) = self.lock_coordinator.release_now() {
                    warn!("falha ao remover applying.lock apos erro de aplicacao: {lock_err}");
                }
                self.invalidate_read_cache();
                self.log_event(
                    "Aviso",
                    format!("ApplyProfile '{profile_name}' falhou: {err}"),
                );
                Err(self.handle_hw_error(&format!("ApplyProfile '{profile_name}'"), err))
            }
        }
    }

    pub async fn apply_vf_curve_as(
        &self,
        sender: &str,
        point_offsets_khz: BTreeMap<u8, i32>,
    ) -> fdo::Result<()> {
        self.authorize(sender, ACTION_APPLY_PROFILE).await?;
        validate_vf_curve_write_input(&point_offsets_khz, VF_WRITE_VALIDATED)
            .map_err(hw_err_to_fdo)?;
        let _guard = self.apply_lock.lock().await;

        let (previous_base, pending_deferred_base) = {
            let mut mgr = self.leases.lock().map_err(lock_poisoned_err)?;
            let prev = mgr.base_profile().clone();
            let next_base = next_base_for_vf_curve(&prev, &point_offsets_khz);
            validate_profile_before_apply(&next_base)?;
            if next_base.core.mode == CoreMode::NvApiVfCurve {
                validate_vf_point_offsets(&next_base.core.point_offsets_khz)
                    .map_err(hw_err_to_fdo)?;
            }
            if !mgr.is_empty() {
                (prev, Some(next_base))
            } else {
                let _ = mgr.set_base_profile(next_base);
                (prev, None)
            }
        };

        if let Some(next_base) = pending_deferred_base {
            if next_base.core.mode == CoreMode::NvApiVfCurve {
                let current_vf = self.worker.read_vf_curve().await.map_err(hw_err_to_fdo)?;
                let clock_step_khz = nvpanel_core::infer_vf_clock_step_khz(
                    &current_vf.points,
                    Some(current_vf.clock_domain_divisor),
                );
                normalize_and_stabilize_vf_offsets(
                    &current_vf.points,
                    &next_base.core.point_offsets_khz,
                    clock_step_khz,
                )
                .map_err(hw_err_to_fdo)?;
            }
            let apply_now = {
                let mut mgr = self.leases.lock().map_err(lock_poisoned_err)?;
                mgr.set_base_profile(next_base)
            };
            if !apply_now {
                self.invalidate_read_cache();
                self.log_event(
                    "IPC",
                    "ApplyVfCurve atualizado como base (lease ativo mantem hardware)",
                );
                return Ok(());
            }
        }

        if let Err(err) = self.lock_coordinator.acquire() {
            match self.leases.lock() {
                Ok(mut mgr) => {
                    let _ = mgr.set_base_profile(previous_base);
                }
                Err(lock_err) => {
                    error!("mutex de leases envenenado ao reverter base apos falha de lock em ApplyVfCurve: {lock_err}");
                }
            }
            self.log_event("Aviso", format!("ApplyVfCurve lock falhou: {err}"));
            return Err(watchdog_err_to_fdo(err));
        }

        let count = point_offsets_khz.len();
        match self.worker.apply_vf_curve(point_offsets_khz).await {
            Ok(()) => {
                self.invalidate_read_cache();
                self.lock_coordinator.schedule_release();
                self.log_event("NVML", format!("ApplyVfCurve aplicado ({count} pontos)"));
                Ok(())
            }
            Err(err) => {
                match self.leases.lock() {
                    Ok(mut mgr) => {
                        let _ = mgr.set_base_profile(previous_base);
                    }
                    Err(lock_err) => {
                        error!("mutex de leases envenenado ao reverter base apos erro em ApplyVfCurve: {lock_err}");
                    }
                }
                if let Err(lock_err) = self.lock_coordinator.release_now() {
                    warn!("falha ao remover applying.lock apos erro em ApplyVfCurve: {lock_err}");
                }
                self.invalidate_read_cache();
                self.log_event("Aviso", format!("ApplyVfCurve falhou: {err}"));
                Err(self.handle_hw_error("ApplyVfCurve", err))
            }
        }
    }

    pub async fn reset_to_stock_as(&self, sender: &str) -> fdo::Result<()> {
        self.authorize(sender, ACTION_APPLY_PROFILE).await?;

        let _guard = self.apply_lock.lock().await;
        // Falha rapido se o mutex de leases ja estiver envenenado antes de mutar o hardware.
        drop(self.leases.lock().map_err(lock_poisoned_err)?);

        if let Err(err) = self.worker.reset_to_stock().await {
            self.invalidate_read_cache();
            self.log_event("Aviso", format!("ResetToStock falhou: {err}"));
            return Err(self.handle_hw_error("ResetToStock", err));
        }

        {
            let mut mgr = self.leases.lock().map_err(lock_poisoned_err)?;
            mgr.clear_and_set_base(GpuProfile::stock_default());
        }
        if let Err(lock_err) = self.lock_coordinator.release_now() {
            warn!("falha ao liberar applying.lock durante reset_to_stock: {lock_err}");
        }
        self.invalidate_read_cache();
        self.log_event("NVML", "ResetToStock executado com sucesso");
        Ok(())
    }

    pub async fn save_profile_as(&self, sender: &str, profile: GpuProfile) -> fdo::Result<()> {
        self.authorize(sender, ACTION_MANAGE_PROFILES).await?;
        profile.validate().map_err(core_err_to_fdo)?;
        let name = profile.name.clone();
        self.profiles.save(&profile).map_err(profile_err_to_fdo)?;
        self.invalidate_read_cache();
        self.log_event("IPC", format!("SaveProfile '{name}' salvo"));
        Ok(())
    }

    pub async fn delete_profile_as(&self, sender: &str, name: &str) -> fdo::Result<()> {
        self.authorize(sender, ACTION_MANAGE_PROFILES).await?;
        self.profiles.delete(name).map_err(profile_err_to_fdo)?;
        self.invalidate_read_cache();
        self.log_event("IPC", format!("DeleteProfile '{name}' removido"));
        Ok(())
    }

    pub async fn set_boot_profile_as(&self, sender: &str, profile: GpuProfile) -> fdo::Result<()> {
        self.authorize(sender, ACTION_MANAGE_PROFILES).await?;
        profile.validate().map_err(core_err_to_fdo)?;
        let limits = self.worker.read_limits().await.map_err(hw_err_to_fdo)?;
        validate_profile_against_limits(&profile, &limits).map_err(hw_err_to_fdo)?;
        let name = profile.name.clone();
        self.profiles
            .save_boot_profile(&profile)
            .map_err(profile_err_to_fdo)?;
        self.invalidate_read_cache();
        self.log_event("IPC", format!("SetBootProfile '{name}' definido"));
        Ok(())
    }

    pub async fn acquire_lease_as(
        &self,
        sender: &str,
        profile_name: &str,
        pid: u32,
    ) -> fdo::Result<LeaseInfo> {
        self.authorize(sender, ACTION_ACQUIRE_LEASE).await?;
        self.acquire_lease_verified(sender, profile_name, pid, false)
            .await
    }

    /// Adquire um lease interno para o watcher `auto_switch` usando exclusivamente
    /// perfis salvos no `ProfileStore` do daemon. Rejeita em modo seguro, revalida
    /// `auto_switch == true`, limites da VBIOS e aplica com rollback atomico.
    pub async fn acquire_auto_switch_lease(
        &self,
        profile_name: &str,
        pid: u32,
    ) -> fdo::Result<LeaseInfo> {
        if self.is_safe_mode_active() {
            return Err(fdo::Error::Failed(String::from(
                "auto_switch bloqueado enquanto modo seguro esta ativo",
            )));
        }
        self.acquire_lease_verified(AUTO_SWITCH_LEASE_OWNER, profile_name, pid, true)
            .await
    }

    async fn acquire_lease_verified(
        &self,
        owner: &str,
        profile_name: &str,
        pid: u32,
        require_auto_switch: bool,
    ) -> fdo::Result<LeaseInfo> {
        let profile = self
            .profiles
            .load(profile_name)
            .map_err(profile_err_to_fdo)?;
        if require_auto_switch && (!profile.auto_switch || profile.process_name.trim().is_empty()) {
            return Err(fdo::Error::InvalidArgs(format!(
                "perfil '{}' nao possui auto_switch ativo com process_name valido",
                profile.name
            )));
        }
        validate_profile_before_apply(&profile)?;

        let _guard = self.apply_lock.lock().await;
        if require_auto_switch && self.is_safe_mode_active() {
            return Err(fdo::Error::Failed(String::from(
                "auto_switch bloqueado enquanto modo seguro esta ativo",
            )));
        }

        // Re-valida o perfil carregado contra os limites atuais da VBIOS no momento
        // da aquisicao do lease, antes de empilhar ou mutar hardware.
        let limits = self.worker.read_limits().await.map_err(hw_err_to_fdo)?;
        validate_profile_against_limits(&profile, &limits).map_err(hw_err_to_fdo)?;

        let now_secs = match SystemTime::now().duration_since(UNIX_EPOCH) {
            Ok(d) => d.as_secs(),
            Err(err) => {
                warn!("relogio do sistema anterior a UNIX_EPOCH em AcquireLease: {err}");
                0
            }
        };

        let (lease_info, effective_profile) = {
            let mut mgr = self.leases.lock().map_err(lock_poisoned_err)?;
            let (info, effective) = mgr
                .acquire(owner, profile, pid, now_secs)
                .map_err(lease_err_to_fdo)?;
            (info, effective.clone())
        };

        if let Err(err) = self.lock_coordinator.acquire() {
            match self.leases.lock() {
                Ok(mut mgr) => {
                    if let Err(rel_err) = mgr.force_release_by_id(&lease_info.lease_id) {
                        warn!(
                            lease_id = %lease_info.lease_id,
                            "falha ao reverter lease em memoria apos erro de lock: {rel_err}"
                        );
                    }
                }
                Err(lock_err) => {
                    error!("mutex de leases envenenado ao reverter lease apos erro de lock: {lock_err}");
                }
            }
            return Err(watchdog_err_to_fdo(err));
        }

        if let Err(err) = self.worker.apply_profile(effective_profile).await {
            match self.leases.lock() {
                Ok(mut mgr) => {
                    if let Err(rel_err) = mgr.force_release_by_id(&lease_info.lease_id) {
                        warn!(
                            lease_id = %lease_info.lease_id,
                            "falha ao reverter lease em memoria apos erro de aplicacao: {rel_err}"
                        );
                    }
                }
                Err(lock_err) => {
                    error!("mutex de leases envenenado ao reverter lease apos erro de aplicacao: {lock_err}");
                }
            }
            if let Err(lock_err) = self.lock_coordinator.release_now() {
                warn!("falha ao liberar applying.lock apos erro em AcquireLease: {lock_err}");
            }
            self.invalidate_read_cache();
            self.log_event(
                "Aviso",
                format!(
                    "AcquireLease id={} profile='{}' falhou: {err}",
                    lease_info.lease_id, lease_info.profile_name
                ),
            );
            return Err(
                self.handle_hw_error(&format!("AcquireLease '{}'", lease_info.profile_name), err)
            );
        }

        self.invalidate_read_cache();
        self.lock_coordinator.schedule_release();
        self.log_event(
            "IPC",
            format!(
                "AcquireLease id={} profile='{}' pid={pid} owner={owner}",
                lease_info.lease_id, lease_info.profile_name
            ),
        );
        Ok(lease_info)
    }

    pub async fn release_lease_as(&self, sender: &str, lease_id: &str) -> fdo::Result<()> {
        self.authorize(sender, ACTION_ACQUIRE_LEASE).await?;
        let _ = self.release_lease_verified(sender, lease_id, false).await?;
        Ok(())
    }

    /// Libera um lease interno adquirido pelo watcher `auto_switch` com rollback atomico.
    /// Retorna `Ok(true)` se o lease existia e foi liberado, ou `Ok(false)` se ja havia sido removido.
    pub async fn release_auto_switch_lease(&self, lease_id: &str) -> fdo::Result<bool> {
        self.release_lease_verified(AUTO_SWITCH_LEASE_OWNER, lease_id, true)
            .await
    }

    /// Libera todos os leases internos de `auto_switch` (ex.: no encerramento do daemon)
    /// e restaura o perfil subjacente se o topo da pilha mudou.
    pub async fn release_all_auto_switch_leases(&self) {
        self.handle_name_owner_changed(AUTO_SWITCH_LEASE_OWNER, "")
            .await;
    }

    async fn release_lease_verified(
        &self,
        owner: &str,
        lease_id: &str,
        ignore_not_found: bool,
    ) -> fdo::Result<bool> {
        let _guard = self.apply_lock.lock().await;
        let (removed, next_profile) = {
            let mut mgr = self.leases.lock().map_err(lock_poisoned_err)?;
            match mgr.take_by_id(lease_id, owner) {
                Ok(pair) => pair,
                Err(LeaseError::NotFound(_)) if ignore_not_found => return Ok(false),
                Err(err) => return Err(lease_err_to_fdo(err)),
            }
        };

        if let Some(profile) = next_profile {
            if let Err(err) = self.worker.apply_profile(profile).await {
                match self.leases.lock() {
                    Ok(mut mgr) => mgr.restore_removed(removed),
                    Err(lock_err) => {
                        error!("mutex de leases envenenado ao restaurar lease em ReleaseLease: {lock_err}");
                    }
                }
                self.invalidate_read_cache();
                self.log_event(
                    "Aviso",
                    format!("ReleaseLease id={lease_id} falhou ao restaurar perfil: {err}"),
                );
                return Err(self.handle_hw_error(&format!("ReleaseLease id={lease_id}"), err));
            }
        }

        self.invalidate_read_cache();
        self.log_event("IPC", format!("ReleaseLease id={lease_id} liberado"));
        Ok(true)
    }

    /// Reaplica o perfil efetivo atual apos retorno da suspensao (`PrepareForSleep(false)`),
    /// forcando reescrita do estado de curva de ventoinha e invalidando o cache de leitura.
    pub async fn handle_system_resume(&self) -> fdo::Result<()> {
        let _guard = self.apply_lock.lock().await;
        let effective = {
            let mgr = self.leases.lock().map_err(lock_poisoned_err)?;
            mgr.effective_profile().clone()
        };
        let eff_name = effective.name.clone();

        self.worker
            .reapply_after_resume(effective)
            .await
            .map_err(|err| {
                self.log_event(
                    "Aviso",
                    format!("Resume falhou ao reaplicar '{eff_name}': {err}"),
                );
                self.handle_hw_error(&format!("Resume '{eff_name}'"), err)
            })?;
        self.invalidate_read_cache();
        self.log_event(
            "NVML",
            format!("Resume reaplicou perfil '{eff_name}' apos suspensao"),
        );
        Ok(())
    }

    /// Trata eventos `NameOwnerChanged` do barramento D-Bus. Quando `new_owner`
    /// e vazio, libera todos os leases pertencentes a `name` e reaplica o perfil
    /// restaurado caso o topo efetivo tenha mudado.
    pub async fn handle_name_owner_changed(&self, name: &str, new_owner: &str) {
        if !new_owner.is_empty() {
            return;
        }

        let _guard = self.apply_lock.lock().await;
        let (before_len, after_len, restored_profile) = match self.leases.lock() {
            Ok(mut mgr) => {
                let before = mgr.len();
                let restored = mgr.release_all_for_owner(name).cloned();
                (before, mgr.len(), restored)
            }
            Err(err) => {
                error!("mutex de leases envenenado em handle_name_owner_changed: {err}");
                return;
            }
        };

        if after_len != before_len {
            self.invalidate_read_cache();
        }

        if let Some(profile) = restored_profile {
            self.log_event(
                "IPC",
                format!(
                    "cliente D-Bus '{}' desconectado; restaurando perfil '{}'",
                    name, profile.name
                ),
            );
            if let Err(err) = self.worker.apply_profile(profile.clone()).await {
                self.log_event(
                    "Aviso",
                    format!(
                        "falha ao restaurar perfil '{}' apos desconexao de '{}': {err}",
                        profile.name, name
                    ),
                );
                let _fdo_err =
                    self.handle_hw_error(&format!("NameOwnerChanged '{}'", profile.name), err);
            }
            self.invalidate_read_cache();
        }
    }

    async fn authorize(&self, sender: &str, action_id: &str) -> fdo::Result<()> {
        self.polkit
            .authorize(sender, action_id)
            .await
            .map_err(|err| {
                self.log_event(
                    "Aviso",
                    format!("Polkit negado para sender='{sender}' action='{action_id}': {err}"),
                );
                polkit_err_to_fdo(err)
            })
    }

    pub async fn list_edid_custom_modes(
        &self,
        output_name: &str,
    ) -> fdo::Result<Vec<CustomModeRequest>> {
        let mgr = Arc::clone(&self.edid_override);
        let out = output_name.to_owned();
        self.runtime
            .spawn_blocking(move || mgr.list_modes(&out))
            .await
            .map_err(|err| fdo::Error::Failed(format!("falha interna EDID list: {err}")))?
            .map_err(edid_override_err_to_fdo)
    }

    pub async fn get_display_scaling_capabilities(
        &self,
        output_name: &str,
    ) -> fdo::Result<DisplayScalingCapabilities> {
        let mgr = Arc::clone(&self.edid_override);
        let out = output_name.to_owned();
        self.runtime
            .spawn_blocking(move || mgr.get_scaling_capabilities(&out))
            .await
            .map_err(|err| fdo::Error::Failed(format!("falha interna scaling caps: {err}")))?
            .map_err(edid_override_err_to_fdo)
    }

    pub async fn add_edid_custom_mode_as(
        &self,
        sender: &str,
        req: CustomModeRequest,
    ) -> fdo::Result<()> {
        self.authorize(sender, ACTION_MANAGE_DISPLAY).await?;
        let mgr = Arc::clone(&self.edid_override);
        let req_clone = req.clone();
        self.runtime
            .spawn_blocking(move || mgr.add_custom_mode(&req_clone))
            .await
            .map_err(|err| fdo::Error::Failed(format!("falha interna EDID add: {err}")))?
            .map_err(edid_override_err_to_fdo)?;
        self.log_event(
            "IPC",
            format!(
                "AddEdidCustomMode {}: {}x{}@{}mHz ({})",
                req.output_name,
                req.width,
                req.height,
                req.refresh_mhz,
                req.timing.as_config_str()
            ),
        );
        Ok(())
    }

    pub async fn remove_edid_custom_mode_as(
        &self,
        sender: &str,
        output_name: &str,
        mode_index: u32,
    ) -> fdo::Result<()> {
        self.authorize(sender, ACTION_MANAGE_DISPLAY).await?;
        let mgr = Arc::clone(&self.edid_override);
        let out = output_name.to_owned();
        self.runtime
            .spawn_blocking(move || mgr.remove_custom_mode(&out, mode_index))
            .await
            .map_err(|err| fdo::Error::Failed(format!("falha interna EDID remove: {err}")))?
            .map_err(edid_override_err_to_fdo)?;
        self.log_event(
            "IPC",
            format!("RemoveEdidCustomMode {output_name} #{mode_index}"),
        );
        Ok(())
    }

    pub async fn reset_edid_override_as(&self, sender: &str, output_name: &str) -> fdo::Result<()> {
        self.authorize(sender, ACTION_MANAGE_DISPLAY).await?;
        let mgr = Arc::clone(&self.edid_override);
        let out = output_name.to_owned();
        self.runtime
            .spawn_blocking(move || mgr.reset_output(&out))
            .await
            .map_err(|err| fdo::Error::Failed(format!("falha interna EDID reset: {err}")))?
            .map_err(edid_override_err_to_fdo)?;
        self.log_event("IPC", format!("ResetEdidOverride {output_name}"));
        Ok(())
    }
}

fn edid_override_err_to_fdo(err: EdidOverrideError) -> fdo::Error {
    match err {
        EdidOverrideError::Core(_)
        | EdidOverrideError::OutOfEdidRange(_)
        | EdidOverrideError::InvalidModeIndex { .. }
        | EdidOverrideError::TooManyModes { .. } => fdo::Error::InvalidArgs(err.to_string()),
        EdidOverrideError::ConnectorNotFound { .. }
        | EdidOverrideError::DebugfsUnavailable { .. }
        | EdidOverrideError::Io { .. } => fdo::Error::Failed(err.to_string()),
    }
}

/// Interface D-Bus exposta em `/org/nvpanel/Daemon`.
pub struct DaemonService {
    state: Arc<DaemonState>,
}

impl DaemonService {
    pub fn new(state: Arc<DaemonState>) -> Self {
        Self { state }
    }
}

#[zbus::interface(name = "org.nvpanel.Daemon")]
impl DaemonService {
    // --- Metodos somente leitura (sem Polkit) ---

    async fn get_telemetry(&self) -> fdo::Result<GpuTelemetry> {
        self.state.get_telemetry().await
    }

    async fn get_diagnostics(&self) -> fdo::Result<SystemDiagnostics> {
        self.state.get_diagnostics().await
    }

    async fn get_vf_curve(&self) -> fdo::Result<Vec<VfPoint>> {
        self.state.get_vf_curve().await
    }

    async fn list_profiles(&self) -> fdo::Result<Vec<String>> {
        self.state.list_profiles()
    }

    async fn get_profile(&self, name: String) -> fdo::Result<GpuProfile> {
        self.state.get_profile(&name)
    }

    async fn get_boot_profile(&self) -> fdo::Result<GpuProfile> {
        self.state.get_boot_profile()
    }

    async fn list_leases(&self) -> fdo::Result<Vec<LeaseInfo>> {
        self.state.list_leases()
    }

    async fn get_recent_logs(&self) -> fdo::Result<Vec<(u64, String, String)>> {
        Ok(self.state.get_recent_logs())
    }

    async fn list_edid_custom_modes(
        &self,
        output_name: String,
    ) -> fdo::Result<Vec<CustomModeRequest>> {
        self.state.list_edid_custom_modes(&output_name).await
    }

    async fn get_display_scaling_capabilities(
        &self,
        output_name: String,
    ) -> fdo::Result<DisplayScalingCapabilities> {
        self.state
            .get_display_scaling_capabilities(&output_name)
            .await
    }

    // --- Metodos mutaveis (com verificacao Polkit obrigatoria) ---

    async fn apply_profile(
        &self,
        #[zbus(header)] header: Header<'_>,
        profile: GpuProfile,
    ) -> fdo::Result<()> {
        let sender = extract_sender(&header)?;
        self.state.apply_profile_as(&sender, profile).await
    }

    async fn apply_vf_curve(
        &self,
        #[zbus(header)] header: Header<'_>,
        point_offsets_khz: BTreeMap<u8, i32>,
    ) -> fdo::Result<()> {
        let sender = extract_sender(&header)?;
        self.state
            .apply_vf_curve_as(&sender, point_offsets_khz)
            .await
    }

    async fn apply_saved_profile(
        &self,
        #[zbus(header)] header: Header<'_>,
        name: String,
    ) -> fdo::Result<()> {
        let sender = extract_sender(&header)?;
        self.state.apply_saved_profile_as(&sender, &name).await
    }

    async fn reset_to_stock(&self, #[zbus(header)] header: Header<'_>) -> fdo::Result<()> {
        let sender = extract_sender(&header)?;
        self.state.reset_to_stock_as(&sender).await
    }

    async fn save_profile(
        &self,
        #[zbus(header)] header: Header<'_>,
        profile: GpuProfile,
    ) -> fdo::Result<()> {
        let sender = extract_sender(&header)?;
        self.state.save_profile_as(&sender, profile).await
    }

    async fn delete_profile(
        &self,
        #[zbus(header)] header: Header<'_>,
        name: String,
    ) -> fdo::Result<()> {
        let sender = extract_sender(&header)?;
        self.state.delete_profile_as(&sender, &name).await
    }

    async fn set_boot_profile(
        &self,
        #[zbus(header)] header: Header<'_>,
        profile: GpuProfile,
    ) -> fdo::Result<()> {
        let sender = extract_sender(&header)?;
        self.state.set_boot_profile_as(&sender, profile).await
    }

    async fn acquire_lease(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] conn: &Connection,
        profile_name: String,
        _client_pid: u32,
    ) -> fdo::Result<LeaseInfo> {
        let sender = extract_sender(&header)?;
        let real_pid = resolve_sender_pid(conn, &sender).await?;
        self.state
            .acquire_lease_as(&sender, &profile_name, real_pid)
            .await
    }

    async fn release_lease(
        &self,
        #[zbus(header)] header: Header<'_>,
        lease_id: String,
    ) -> fdo::Result<()> {
        let sender = extract_sender(&header)?;
        self.state.release_lease_as(&sender, &lease_id).await
    }

    async fn add_edid_custom_mode(
        &self,
        #[zbus(header)] header: Header<'_>,
        req: CustomModeRequest,
    ) -> fdo::Result<()> {
        let sender = extract_sender(&header)?;
        self.state.add_edid_custom_mode_as(&sender, req).await
    }

    async fn remove_edid_custom_mode(
        &self,
        #[zbus(header)] header: Header<'_>,
        output_name: String,
        mode_index: u32,
    ) -> fdo::Result<()> {
        let sender = extract_sender(&header)?;
        self.state
            .remove_edid_custom_mode_as(&sender, &output_name, mode_index)
            .await
    }

    async fn reset_edid_override(
        &self,
        #[zbus(header)] header: Header<'_>,
        output_name: String,
    ) -> fdo::Result<()> {
        let sender = extract_sender(&header)?;
        self.state
            .reset_edid_override_as(&sender, &output_name)
            .await
    }
}

async fn resolve_sender_pid(conn: &Connection, sender: &str) -> fdo::Result<u32> {
    let bus_name = BusName::try_from(sender).map_err(|err| {
        fdo::Error::AccessDenied(format!("remetente D-Bus invalido '{sender}': {err}"))
    })?;
    let dbus = DBusProxy::new(conn).await.map_err(|err| {
        fdo::Error::Failed(format!("falha ao consultar org.freedesktop.DBus: {err}"))
    })?;
    dbus.get_connection_unix_process_id(bus_name)
        .await
        .map_err(|err| {
            fdo::Error::AccessDenied(format!(
                "falha ao resolver PID real do remetente '{sender}': {err}"
            ))
        })
}

fn extract_sender(header: &Header<'_>) -> fdo::Result<String> {
    header
        .sender()
        .map(|s| s.as_str().to_owned())
        .ok_or_else(|| fdo::Error::AccessDenied(String::from("chamada D-Bus sem remetente valido")))
}

fn validate_profile_before_apply(profile: &GpuProfile) -> fdo::Result<()> {
    profile.validate().map_err(core_err_to_fdo)
}

fn validate_vf_curve_write_input(
    point_offsets_khz: &BTreeMap<u8, i32>,
    vf_write_validated: bool,
) -> Result<(), HwError> {
    if !vf_write_validated {
        return Err(HwError::VfWriteNotValidated);
    }
    validate_vf_point_offsets(point_offsets_khz)
}

fn next_base_for_vf_curve(prev: &GpuProfile, point_offsets_khz: &BTreeMap<u8, i32>) -> GpuProfile {
    let mut next_base = prev.clone();
    if point_offsets_khz.is_empty() {
        next_base.core.mode = CoreMode::NvmlOffset;
        next_base.core.offset_mhz = 0;
        next_base.core.point_offsets_khz.clear();
    } else {
        if prev.core.mode == CoreMode::NvmlOffset {
            next_base.core.point_offsets_khz.clear();
        }
        next_base.core.point_offsets_khz.extend(
            point_offsets_khz
                .iter()
                .map(|(&idx, &offset)| (idx, offset)),
        );
        next_base.core.mode = if next_base
            .core
            .point_offsets_khz
            .values()
            .all(|&offset| offset == 0)
        {
            CoreMode::NvmlOffset
        } else {
            CoreMode::NvApiVfCurve
        };
        next_base.core.offset_mhz = 0;
    }
    next_base
}

fn validate_profile_against_limits(
    profile: &GpuProfile,
    limits: &crate::hw::backend::GpuLimits,
) -> Result<(), HwError> {
    if profile.core.mode == CoreMode::NvApiVfCurve {
        if !VF_WRITE_VALIDATED {
            return Err(HwError::VfWriteNotValidated);
        }
        validate_vf_point_offsets(&profile.core.point_offsets_khz)?;
    }
    if profile.core.mode == CoreMode::NvmlOffset
        && profile.core.locked_max_clock_mhz > 0
        && !limits.locked_clocks_supported
    {
        return Err(HwError::LockedClocksUnsupported);
    }

    let target_power_mw = if profile.power_limit_mw == 0 {
        limits.power_default_mw
    } else {
        profile.power_limit_mw
    };
    if target_power_mw < limits.power_min_mw || target_power_mw > limits.power_max_mw {
        return Err(HwError::PowerLimitOutOfRange {
            requested_mw: target_power_mw,
            min_mw: limits.power_min_mw,
            max_mw: limits.power_max_mw,
        });
    }
    if limits.temp_max_c == 0 || limits.temp_min_c == 0 {
        if profile.temp_limit_c > 0 {
            return Err(HwError::TempLimitUnsupported);
        }
    } else {
        let target_temp_c = if profile.temp_limit_c == 0 {
            limits.temp_default_c
        } else {
            profile.temp_limit_c
        };
        if (target_temp_c != 0 || profile.temp_limit_c != 0)
            && (target_temp_c < limits.temp_min_c || target_temp_c > limits.temp_max_c)
        {
            return Err(HwError::TempLimitOutOfRange {
                requested_c: target_temp_c,
                min_c: limits.temp_min_c,
                max_c: limits.temp_max_c,
            });
        }
    }
    Ok(())
}

pub fn is_mode_world_rw_char(is_char_device: bool, mode: u32) -> bool {
    is_char_device && (mode & 0o006) == 0o006
}

fn is_nvkms_device_accessible(path: &Path) -> bool {
    std::fs::metadata(path)
        .map(|meta| is_mode_world_rw_char(meta.file_type().is_char_device(), meta.mode()))
        .unwrap_or(false)
}

fn lock_poisoned_err<T>(err: std::sync::PoisonError<T>) -> fdo::Error {
    fdo::Error::Failed(format!("estado interno inconsistente (mutex): {err}"))
}

fn polkit_err_to_fdo(err: PolkitError) -> fdo::Error {
    fdo::Error::AccessDenied(err.to_string())
}

fn core_err_to_fdo(err: CoreError) -> fdo::Error {
    fdo::Error::InvalidArgs(err.to_string())
}

fn watchdog_err_to_fdo(err: WatchdogError) -> fdo::Error {
    fdo::Error::Failed(err.to_string())
}

fn lease_err_to_fdo(err: LeaseError) -> fdo::Error {
    match err {
        LeaseError::NotFound(_) => fdo::Error::FileNotFound(err.to_string()),
        LeaseError::Unauthorized { .. } => fdo::Error::AccessDenied(err.to_string()),
        LeaseError::OwnerLimitExceeded { .. } | LeaseError::TotalLimitExceeded { .. } => {
            fdo::Error::LimitsExceeded(err.to_string())
        }
    }
}

fn profile_err_to_fdo(err: ProfileStoreError) -> fdo::Error {
    match err {
        ProfileStoreError::NotFound(_) => fdo::Error::FileNotFound(err.to_string()),
        ProfileStoreError::InvalidName(_)
        | ProfileStoreError::NameMismatch { .. }
        | ProfileStoreError::Core(_) => fdo::Error::InvalidArgs(err.to_string()),
        ProfileStoreError::Io { .. } => fdo::Error::Failed(err.to_string()),
    }
}

fn hw_err_to_fdo(err: HwError) -> fdo::Error {
    match err {
        HwError::PowerLimitOutOfRange { .. }
        | HwError::TempLimitOutOfRange { .. }
        | HwError::InvalidFanSpeed(_)
        | HwError::InvalidProfile(_)
        | HwError::NonMonotonicVfCurve { .. }
        | HwError::NvApi(NvApiError::OffsetOutOfRange { .. }) => {
            fdo::Error::InvalidArgs(err.to_string())
        }
        HwError::VfWriteNotValidated
        | HwError::LockedClocksUnsupported
        | HwError::TempLimitUnsupported
        | HwError::NvApiUnavailable => fdo::Error::NotSupported(err.to_string()),
        HwError::WorkerQueueFull { .. } => fdo::Error::LimitsExceeded(err.to_string()),
        HwError::Nvml(_)
        | HwError::NvApi(_)
        | HwError::WorkerChannelClosed
        | HwError::RollbackFailed { .. } => fdo::Error::Failed(err.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hw::backend::{FanSnapshot, GpuBackend, GpuLimits, HardwareSnapshot};
    use crate::hw::nvapi::VfCurveReading;
    use crate::polkit::PolkitFuture;
    use nvpanel_core::dbus::DAEMON_BUS_NAME;
    use nvpanel_core::dbus::DAEMON_INTERFACE;
    use nvpanel_core::{CoreMode, CoreTuning, FanCurveConfig, FanMode, FanTarget};
    use std::collections::{BTreeMap, HashSet};
    use std::path::PathBuf;
    use std::sync::atomic::AtomicU64;
    use std::time::Duration;
    use zbus::object_server::Interface;

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    #[derive(Clone)]
    struct MockHwState {
        limits: GpuLimits,
        power_limit_mw: u32,
        temp_limit_c: u32,
        core_offset_mhz: i32,
        mem_offset_mhz: i32,
        fan_manual: bool,
        fan_speed_percent: u8,
        fail_mem_offset: bool,
        fail_restore_snapshot: bool,
        fail_vf_rollback: bool,
        fail_reset_to_stock: bool,
        telemetry_reads: usize,
        fan_manual_calls: usize,
        applied_vf_offsets: BTreeMap<u8, i32>,
        write_calls: usize,
        reset_called: bool,
    }

    struct MockGpuBackend {
        state: Arc<Mutex<MockHwState>>,
    }

    impl MockGpuBackend {
        fn new() -> (Self, Arc<Mutex<MockHwState>>) {
            let state = Arc::new(Mutex::new(MockHwState {
                limits: GpuLimits {
                    power_min_mw: 60_000,
                    power_max_mw: 140_000,
                    power_default_mw: 120_000,
                    temp_min_c: 60,
                    temp_max_c: 92,
                    temp_default_c: 83,
                    fan_count: 1,
                    fan_min_speed_percent: 0,
                    fan_max_speed_percent: 100,
                    locked_clocks_supported: false,
                },
                power_limit_mw: 120_000,
                temp_limit_c: 83,
                core_offset_mhz: 0,
                mem_offset_mhz: 0,
                fan_manual: false,
                fan_speed_percent: 35,
                fail_mem_offset: false,
                fail_restore_snapshot: false,
                fail_vf_rollback: false,
                fail_reset_to_stock: false,
                telemetry_reads: 0,
                fan_manual_calls: 0,
                applied_vf_offsets: BTreeMap::new(),
                write_calls: 0,
                reset_called: false,
            }));
            (
                Self {
                    state: Arc::clone(&state),
                },
                state,
            )
        }
    }

    impl GpuBackend for MockGpuBackend {
        fn read_telemetry(
            &mut self,
            active_profile: &str,
            active_lease_count: u32,
        ) -> Result<GpuTelemetry, HwError> {
            let mut st = self.state.lock().unwrap();
            st.telemetry_reads += 1;
            Ok(GpuTelemetry {
                gpu_index: 0,
                name: String::from("Mock GTX 1060"),
                pci_bus_id: String::from("0000:03:00.0"),
                driver_version: String::from("580.196.11"),
                pstate: 0,
                temp_c: 52,
                power_draw_mw: 70_000,
                power_limit_mw: st.power_limit_mw,
                power_min_mw: st.limits.power_min_mw,
                power_max_mw: st.limits.power_max_mw,
                power_default_mw: st.limits.power_default_mw,
                core_clock_mhz: 1700,
                mem_clock_mhz: 4006,
                core_offset_mhz: st.core_offset_mhz,
                mem_offset_mhz: st.mem_offset_mhz,
                fan_speeds_percent: vec![st.fan_speed_percent],
                fan_control_policy: if st.fan_manual {
                    FanMode::Manual
                } else {
                    FanMode::Auto
                },
                fan_rpm: Vec::new(),
                temp_limit_c: st.temp_limit_c,
                default_temp_limit_c: st.limits.temp_default_c,
                temp_min_limit_c: st.limits.temp_min_c,
                temp_max_limit_c: st.limits.temp_max_c,
                vram_used_mb: 512,
                vram_total_mb: 6144,
                active_profile: active_profile.to_owned(),
                active_lease_count,
                ..Default::default()
            })
        }

        fn read_limits(&mut self) -> Result<GpuLimits, HwError> {
            Ok(self.state.lock().unwrap().limits)
        }

        fn read_vf_curve(&mut self) -> Result<VfCurveReading, HwError> {
            let st = self.state.lock().unwrap();
            let base_points = [
                (0u8, 700_000u32, 1_200_000u32),
                (1u8, 750_000u32, 1_300_000u32),
                (2u8, 800_000u32, 1_400_000u32),
                (3u8, 850_000u32, 1_500_000u32),
            ];
            let points = base_points
                .iter()
                .map(|&(index, voltage_uv, base_freq_khz)| {
                    let offset_khz = st.applied_vf_offsets.get(&index).copied().unwrap_or(0);
                    let effective_freq_khz = i64::from(base_freq_khz)
                        .saturating_add(i64::from(offset_khz))
                        .max(0) as u32;
                    VfPoint {
                        index,
                        voltage_uv,
                        base_freq_khz,
                        effective_freq_khz,
                        offset_khz,
                    }
                })
                .collect();
            Ok(VfCurveReading {
                points,
                clock_domain_divisor: 2,
            })
        }

        fn snapshot(&mut self) -> Result<HardwareSnapshot, HwError> {
            let st = self.state.lock().unwrap();
            Ok(HardwareSnapshot {
                power_limit_mw: st.power_limit_mw,
                temp_limit_c: st.temp_limit_c,
                core_offset_mhz: st.core_offset_mhz,
                mem_offset_mhz: st.mem_offset_mhz,
                fans: vec![FanSnapshot {
                    fan_index: 0,
                    manual: st.fan_manual,
                    speed_percent: st.fan_speed_percent,
                }],
            })
        }

        fn set_power_limit_mw(&mut self, mw: u32) -> Result<(), HwError> {
            let mut st = self.state.lock().unwrap();
            st.write_calls += 1;
            st.power_limit_mw = mw;
            Ok(())
        }

        fn set_temp_limit_c(&mut self, temp_c: u32) -> Result<(), HwError> {
            let mut st = self.state.lock().unwrap();
            st.write_calls += 1;
            st.temp_limit_c = temp_c;
            Ok(())
        }

        fn set_core_offset_mhz(&mut self, mhz: i32) -> Result<(), HwError> {
            let mut st = self.state.lock().unwrap();
            st.write_calls += 1;
            st.core_offset_mhz = mhz;
            Ok(())
        }

        fn set_mem_offset_mhz(&mut self, mhz: i32) -> Result<(), HwError> {
            let mut st = self.state.lock().unwrap();
            st.write_calls += 1;
            if st.fail_mem_offset {
                return Err(HwError::Nvml(String::from("simulated mem offset failure")));
            }
            st.mem_offset_mhz = mhz;
            Ok(())
        }

        fn set_fan_manual(&mut self, speed_percent: u8) -> Result<(), HwError> {
            let mut st = self.state.lock().unwrap();
            st.write_calls += 1;
            st.fan_manual_calls += 1;
            st.fan_manual = true;
            st.fan_speed_percent = speed_percent;
            Ok(())
        }

        fn set_fan_auto(&mut self) -> Result<(), HwError> {
            let mut st = self.state.lock().unwrap();
            st.write_calls += 1;
            st.fan_manual = false;
            Ok(())
        }

        fn apply_vf_point_offsets(
            &mut self,
            point_offsets_khz: &BTreeMap<u8, i32>,
        ) -> Result<(), HwError> {
            let mut st = self.state.lock().unwrap();
            st.write_calls += 1;
            if st.fail_vf_rollback {
                return Err(HwError::NvApi(NvApiError::RollbackFailed {
                    apply_status: String::from("simulated vf write failure"),
                    rollback_status: String::from("simulated vf rollback failure"),
                }));
            }
            for (&idx, &off) in point_offsets_khz {
                st.applied_vf_offsets.insert(idx, off);
            }
            Ok(())
        }

        fn reset_vf_point_offsets(&mut self) -> Result<(), HwError> {
            let mut st = self.state.lock().unwrap();
            st.applied_vf_offsets.clear();
            Ok(())
        }

        fn restore_snapshot(&mut self, snap: &HardwareSnapshot) -> Result<(), HwError> {
            let mut st = self.state.lock().unwrap();
            if st.fail_restore_snapshot {
                return Err(HwError::Nvml(String::from(
                    "simulated restore_snapshot failure",
                )));
            }
            st.power_limit_mw = snap.power_limit_mw;
            st.core_offset_mhz = snap.core_offset_mhz;
            st.mem_offset_mhz = snap.mem_offset_mhz;
            if let Some(fan) = snap.fans.first() {
                st.fan_manual = fan.manual;
                st.fan_speed_percent = fan.speed_percent;
            }
            Ok(())
        }

        fn reset_to_stock(&mut self) -> Result<(), HwError> {
            let mut st = self.state.lock().unwrap();
            st.reset_called = true;
            if st.fail_reset_to_stock {
                return Err(HwError::Nvml(String::from(
                    "simulated reset_to_stock failure",
                )));
            }
            st.power_limit_mw = st.limits.power_default_mw;
            st.core_offset_mhz = 0;
            st.mem_offset_mhz = 0;
            st.fan_manual = false;
            Ok(())
        }
    }

    struct MockPolkitAuthorizer {
        allow_all: bool,
        denied_actions: HashSet<String>,
        calls: Mutex<Vec<(String, String)>>,
    }

    impl MockPolkitAuthorizer {
        fn allow_all() -> Arc<Self> {
            Arc::new(Self {
                allow_all: true,
                denied_actions: HashSet::new(),
                calls: Mutex::new(Vec::new()),
            })
        }

        fn deny_all() -> Arc<Self> {
            Arc::new(Self {
                allow_all: false,
                denied_actions: HashSet::new(),
                calls: Mutex::new(Vec::new()),
            })
        }
    }

    impl PolkitAuthorizer for MockPolkitAuthorizer {
        fn authorize<'a>(
            &'a self,
            sender_bus_name: &'a str,
            action_id: &'a str,
        ) -> PolkitFuture<'a> {
            let sender = sender_bus_name.to_owned();
            let action = action_id.to_owned();
            Box::pin(async move {
                self.calls
                    .lock()
                    .unwrap()
                    .push((sender.clone(), action.clone()));

                if self.allow_all && !self.denied_actions.contains(&action) {
                    Ok(())
                } else {
                    Err(PolkitError::Denied {
                        action_id: action,
                        sender,
                    })
                }
            })
        }
    }

    struct TestFixture {
        state: DaemonState,
        worker: HardwareWorkerHandle,
        hw_state: Arc<Mutex<MockHwState>>,
        root_dir: PathBuf,
    }

    impl Drop for TestFixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root_dir);
        }
    }

    fn setup_fixture(label: &str, polkit: Arc<dyn PolkitAuthorizer>) -> TestFixture {
        setup_fixture_with_runtime(label, polkit, tokio::runtime::Handle::current())
    }

    fn setup_fixture_with_runtime(
        label: &str,
        polkit: Arc<dyn PolkitAuthorizer>,
        runtime: tokio::runtime::Handle,
    ) -> TestFixture {
        let seq = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root_dir = std::env::temp_dir().join(format!(
            "nvpanel_dbus_{label}_{}_{seq}_{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root_dir).unwrap();

        let (mock, hw_state) = MockGpuBackend::new();
        let worker = HardwareWorkerHandle::spawn_with_interval(mock, Duration::from_secs(60));
        let profiles = ProfileStore::new(root_dir.join("profiles"), root_dir.join("boot.toml"));
        let watchdog = WatchdogConfig {
            cmdline_path: root_dir.join("cmdline"),
            lock_path: root_dir.join("applying.lock"),
            boot_profile_path: root_dir.join("boot.toml"),
            stabilization_window: Duration::from_millis(50),
        };

        let state = DaemonState::new(DaemonStateConfig {
            worker: worker.clone(),
            base_profile: GpuProfile::stock_default(),
            profiles,
            watchdog,
            polkit,
            runtime,
            safe_mode_active: false,
            safe_mode_reason: String::new(),
            vf_clock_divisor: 2,
        });

        TestFixture {
            state,
            worker,
            hw_state,
            root_dir,
        }
    }

    fn make_profile(name: &str, power_mw: u32, core_mhz: i32, mem_mhz: i32) -> GpuProfile {
        GpuProfile {
            name: name.to_owned(),
            power_limit_mw: power_mw,
            mem_offset_mhz: mem_mhz,
            core: CoreTuning {
                mode: CoreMode::NvmlOffset,
                offset_mhz: core_mhz,
                locked_max_clock_mhz: 0,
                point_offsets_khz: BTreeMap::new(),
            },
            fan: FanTarget {
                mode: FanMode::Auto,
                speed_percent: 0,
            },
            fan_curve: FanCurveConfig::default(),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn polkit_denial_blocks_all_mutating_methods_without_side_effects() {
        let polkit = MockPolkitAuthorizer::deny_all();
        let fixture = setup_fixture("polkit_deny", polkit.clone());

        // Pre-popula um perfil em disco diretamente para garantir que delete/acquire nao o alterem.
        let existing = make_profile("saved-gaming", 130_000, 50, 100);
        fixture.state.profiles.save(&existing).unwrap();

        let candidate = make_profile("new-oc", 135_000, 75, 150);

        assert!(matches!(
            fixture
                .state
                .apply_profile_as(":1.42", candidate.clone())
                .await,
            Err(fdo::Error::AccessDenied(_))
        ));
        assert!(matches!(
            fixture
                .state
                .apply_saved_profile_as(":1.42", "saved-gaming")
                .await,
            Err(fdo::Error::AccessDenied(_))
        ));
        assert!(matches!(
            fixture
                .state
                .save_profile_as(":1.42", candidate.clone())
                .await,
            Err(fdo::Error::AccessDenied(_))
        ));
        assert!(matches!(
            fixture
                .state
                .delete_profile_as(":1.42", "saved-gaming")
                .await,
            Err(fdo::Error::AccessDenied(_))
        ));
        assert!(matches!(
            fixture
                .state
                .set_boot_profile_as(":1.42", candidate.clone())
                .await,
            Err(fdo::Error::AccessDenied(_))
        ));
        assert!(matches!(
            fixture.state.reset_to_stock_as(":1.42").await,
            Err(fdo::Error::AccessDenied(_))
        ));
        assert!(matches!(
            fixture
                .state
                .acquire_lease_as(":1.42", "saved-gaming", 1234)
                .await,
            Err(fdo::Error::AccessDenied(_))
        ));
        assert!(matches!(
            fixture
                .state
                .apply_vf_curve_as(":1.42", BTreeMap::new())
                .await,
            Err(fdo::Error::AccessDenied(_))
        ));

        // Hardware nao sofreu mutacoes
        {
            let st = fixture.hw_state.lock().unwrap();
            assert_eq!(st.write_calls, 0);
            assert!(!st.reset_called);
        }

        // Disco nao sofreu mutacoes
        assert_eq!(
            fixture.state.list_profiles().unwrap(),
            vec![String::from("saved-gaming")]
        );
        assert_eq!(
            fixture.state.get_boot_profile().unwrap(),
            GpuProfile::stock_default()
        );
        assert!(fixture.state.list_leases().unwrap().is_empty());
        assert!(!fixture.root_dir.join("applying.lock").exists());

        fixture.worker.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn acquire_lease_applies_saved_profile_and_rolls_back_stack_on_hw_failure() {
        let polkit = MockPolkitAuthorizer::allow_all();
        let fixture = setup_fixture("lease_hw_fail", polkit);

        let gaming = make_profile("gaming", 135_000, 60, 150);
        fixture
            .state
            .save_profile_as(":1.10", gaming.clone())
            .await
            .unwrap();

        // Caso de sucesso
        let lease = fixture
            .state
            .acquire_lease_as(":1.20", "gaming", 5001)
            .await
            .unwrap();
        assert_eq!(lease.profile_name, "gaming");
        assert_eq!(lease.pid, 5001);
        assert_eq!(fixture.state.list_leases().unwrap().len(), 1);
        {
            let st = fixture.hw_state.lock().unwrap();
            assert_eq!(st.power_limit_mw, 135_000);
            assert_eq!(st.core_offset_mhz, 60);
            assert_eq!(st.mem_offset_mhz, 150);
        }

        // Caso de falha no hardware: nao pode deixar lease orfao na pilha
        let failing = make_profile("broken-oc", 140_000, 90, 500);
        fixture
            .state
            .save_profile_as(":1.10", failing)
            .await
            .unwrap();
        fixture.hw_state.lock().unwrap().fail_mem_offset = true;

        let err = fixture
            .state
            .acquire_lease_as(":1.30", "broken-oc", 5002)
            .await
            .unwrap_err();
        assert!(matches!(err, fdo::Error::Failed(_)));

        let leases = fixture.state.list_leases().unwrap();
        assert_eq!(leases.len(), 1);
        assert_eq!(leases[0].lease_id, lease.lease_id);

        // Hardware permaneceu no estado do primeiro lease devido ao rollback atomico do worker
        {
            let st = fixture.hw_state.lock().unwrap();
            assert_eq!(st.power_limit_mw, 135_000);
            assert_eq!(st.core_offset_mhz, 60);
            assert_eq!(st.mem_offset_mhz, 150);
        }

        fixture.worker.shutdown().await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn apply_profile_updates_base_without_overriding_active_lease_until_release() {
        let polkit = MockPolkitAuthorizer::allow_all();
        let fixture = setup_fixture("base_under_lease", polkit);

        let game_profile = make_profile("game-boost", 138_000, 80, 200);
        fixture
            .state
            .save_profile_as(":1.10", game_profile.clone())
            .await
            .unwrap();

        let lease = fixture
            .state
            .acquire_lease_as(":1.20", "game-boost", 6001)
            .await
            .unwrap();

        // Aplica novo perfil base enquanto o lease esta ativo
        let quiet_base = make_profile("quiet-desktop", 95_000, -10, 0);
        fixture
            .state
            .apply_profile_as(":1.10", quiet_base.clone())
            .await
            .unwrap();

        // Lease continua governando o hardware e seu applying.lock nao foi apagado
        // prematuramente pela atualizacao de base_profile sob lease ativo.
        {
            let st = fixture.hw_state.lock().unwrap();
            assert_eq!(st.power_limit_mw, 138_000);
            assert_eq!(st.core_offset_mhz, 80);
            assert_eq!(st.mem_offset_mhz, 200);
        }
        std::thread::sleep(Duration::from_millis(90));
        assert!(!fixture.root_dir.join("applying.lock").exists());

        // Ao liberar o lease, o novo base_profile entra em vigor imediatamente
        fixture
            .state
            .release_lease_as(":1.20", &lease.lease_id)
            .await
            .unwrap();

        assert!(fixture.state.list_leases().unwrap().is_empty());
        {
            let st = fixture.hw_state.lock().unwrap();
            assert_eq!(st.power_limit_mw, 95_000);
            assert_eq!(st.core_offset_mhz, -10);
            assert_eq!(st.mem_offset_mhz, 0);
        }

        fixture.worker.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn handle_name_owner_changed_cleans_disconnected_client_leases_and_restores_previous() {
        let polkit = MockPolkitAuthorizer::allow_all();
        let fixture = setup_fixture("name_owner_changed", polkit);

        let base = make_profile("desktop", 100_000, 0, 0);
        let game_a = make_profile("game-a", 125_000, 40, 100);
        let game_b = make_profile("game-b", 138_000, 75, 200);

        fixture
            .state
            .apply_profile_as(":1.10", base.clone())
            .await
            .unwrap();
        fixture
            .state
            .save_profile_as(":1.10", game_a.clone())
            .await
            .unwrap();
        fixture
            .state
            .save_profile_as(":1.10", game_b.clone())
            .await
            .unwrap();

        let _lease_a = fixture
            .state
            .acquire_lease_as(":1.50", "game-a", 7001)
            .await
            .unwrap();
        let _lease_b = fixture
            .state
            .acquire_lease_as(":1.60", "game-b", 7002)
            .await
            .unwrap();

        // Evento com new_owner nao vazio nao libera leases
        fixture
            .state
            .handle_name_owner_changed(":1.60", ":1.60")
            .await;
        assert_eq!(fixture.state.list_leases().unwrap().len(), 2);

        // Desconexao de :1.60 (SIGKILL) restaura game-a no hardware
        fixture.state.handle_name_owner_changed(":1.60", "").await;
        assert_eq!(fixture.state.list_leases().unwrap().len(), 1);
        {
            let st = fixture.hw_state.lock().unwrap();
            assert_eq!(st.power_limit_mw, 125_000);
            assert_eq!(st.core_offset_mhz, 40);
            assert_eq!(st.mem_offset_mhz, 100);
        }

        // Desconexao de :1.50 restaura base_profile (desktop) no hardware
        fixture.state.handle_name_owner_changed(":1.50", "").await;
        assert!(fixture.state.list_leases().unwrap().is_empty());
        {
            let st = fixture.hw_state.lock().unwrap();
            assert_eq!(st.power_limit_mw, 100_000);
            assert_eq!(st.core_offset_mhz, 0);
            assert_eq!(st.mem_offset_mhz, 0);
        }

        fixture.worker.shutdown().await.unwrap();
    }

    #[test]
    fn system_integration_files_match_core_and_polkit_constants() {
        // Interface gerada pelo #[zbus::interface] deve bater exatamente com nvpanel_core
        assert_eq!(DaemonService::name().as_str(), DAEMON_INTERFACE);

        let workspace_root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();

        let dbus_conf =
            std::fs::read_to_string(workspace_root.join("system/dbus/org.nvpanel.Daemon.conf"))
                .expect("falha ao ler system/dbus/org.nvpanel.Daemon.conf");
        assert!(dbus_conf.contains(DAEMON_BUS_NAME));
        assert!(dbus_conf.contains(DAEMON_INTERFACE));
        assert!(
            !dbus_conf.contains("<allow send_destination=\"org.nvpanel.Daemon\"/>"),
            "regra D-Bus generica sem send_interface nao deve existir"
        );

        let systemd_unit =
            std::fs::read_to_string(workspace_root.join("system/systemd/nvpanel-daemon.service"))
                .expect("falha ao ler system/systemd/nvpanel-daemon.service");
        assert!(systemd_unit.contains(&format!("BusName={DAEMON_BUS_NAME}")));
        assert!(systemd_unit.contains("ExecStopPost=/usr/bin/nvpanel-daemon --reset"));

        let polkit_policy =
            std::fs::read_to_string(workspace_root.join("system/polkit/org.nvpanel.daemon.policy"))
                .expect("falha ao ler system/polkit/org.nvpanel.daemon.policy");
        assert!(polkit_policy.contains(ACTION_APPLY_PROFILE));
        assert!(polkit_policy.contains(ACTION_MANAGE_PROFILES));
        assert!(polkit_policy.contains(ACTION_ACQUIRE_LEASE));
        assert!(polkit_policy.contains(ACTION_MANAGE_DISPLAY));
    }

    /// Executor minimo baseado apenas em `std::thread::park`, garantindo ausencia
    /// total de contexto Tokio para simular a thread `zruntime` do `zbus`.
    fn block_on_without_tokio<F: std::future::Future>(fut: F) -> F::Output {
        use std::task::{Context, Poll, Wake, Waker};

        assert!(
            tokio::runtime::Handle::try_current().is_err(),
            "teste de regressao deve executar fora de qualquer runtime Tokio"
        );

        struct ThreadWaker(std::thread::Thread);
        impl Wake for ThreadWaker {
            fn wake(self: Arc<Self>) {
                self.0.unpark();
            }
            fn wake_by_ref(self: &Arc<Self>) {
                self.0.unpark();
            }
        }

        let waker = Waker::from(Arc::new(ThreadWaker(std::thread::current())));
        let mut cx = Context::from_waker(&waker);
        let mut fut = std::pin::pin!(fut);

        loop {
            match fut.as_mut().poll(&mut cx) {
                Poll::Ready(val) => return val,
                Poll::Pending => std::thread::park(),
            }
        }
    }

    #[test]
    fn apply_profile_runs_from_non_tokio_thread_and_releases_lock_without_panic() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("falha ao criar runtime Tokio de teste");
        let handle = rt.handle().clone();

        let polkit = MockPolkitAuthorizer::allow_all();
        let fixture = setup_fixture_with_runtime("zruntime_apply", polkit, handle);
        let lock_path = fixture.root_dir.join("applying.lock");

        let join_result = std::thread::spawn(move || {
            let direct = make_profile("zruntime-direct", 130_000, 50, 150);
            block_on_without_tokio(fixture.state.apply_profile_as(":1.42", direct))
                .expect("apply_profile_as deve funcionar sem contexto Tokio na thread chamadora");

            {
                let st = fixture.hw_state.lock().unwrap();
                assert_eq!(st.power_limit_mw, 130_000);
                assert_eq!(st.core_offset_mhz, 50);
                assert_eq!(st.mem_offset_mhz, 150);
            }

            std::thread::sleep(Duration::from_millis(160));
            assert!(
                !lock_path.exists(),
                "applying.lock deve ser removido automaticamente apos estabilizacao"
            );

            // Tambem valida apply_saved_profile_as fora do contexto Tokio
            let saved = make_profile("zruntime-saved", 110_000, 25, 75);
            block_on_without_tokio(fixture.state.save_profile_as(":1.42", saved)).unwrap();
            block_on_without_tokio(
                fixture
                    .state
                    .apply_saved_profile_as(":1.42", "zruntime-saved"),
            )
            .expect("apply_saved_profile_as deve funcionar sem contexto Tokio na thread chamadora");

            {
                let st = fixture.hw_state.lock().unwrap();
                assert_eq!(st.power_limit_mw, 110_000);
                assert_eq!(st.core_offset_mhz, 25);
                assert_eq!(st.mem_offset_mhz, 75);
            }

            std::thread::sleep(Duration::from_millis(160));
            assert!(
                !lock_path.exists(),
                "applying.lock deve ser removido apos apply_saved_profile_as"
            );

            block_on_without_tokio(fixture.worker.shutdown()).unwrap();
        })
        .join();

        assert!(
            join_result.is_ok(),
            "thread sem contexto Tokio entrou em panico ao aplicar perfil no DaemonState"
        );
    }

    #[tokio::test]
    async fn acquire_lease_hardening_rejects_traversal_missing_vbios_violation_and_dos_limits() {
        let polkit = MockPolkitAuthorizer::allow_all();
        let fixture = setup_fixture("lease_hardening", polkit);

        // 1. Path traversal e nomes invalidos devem ser rejeitados sem tocar no hardware
        for bad_name in ["../etc/passwd", "/etc/passwd", "bad\0name", "..", ""] {
            let err = fixture
                .state
                .acquire_lease_as(":1.10", bad_name, 1000)
                .await
                .unwrap_err();
            assert!(
                matches!(err, fdo::Error::InvalidArgs(_)),
                "esperava InvalidArgs para '{bad_name:?}', obtido: {err:?}"
            );
        }

        // 2. Perfil inexistente deve retornar FileNotFound
        let missing_err = fixture
            .state
            .acquire_lease_as(":1.10", "nonexistent-profile", 1001)
            .await
            .unwrap_err();
        assert!(matches!(missing_err, fdo::Error::FileNotFound(_)));

        // 3. Perfil salvo em disco que viola VBIOS atual (200W > max 140W) deve ser rejeitado
        let over_vbios = make_profile("over-vbios", 200_000, 50, 100);
        fixture
            .state
            .save_profile_as(":1.10", over_vbios)
            .await
            .unwrap();
        let vbios_err = fixture
            .state
            .acquire_lease_as(":1.10", "over-vbios", 1002)
            .await
            .unwrap_err();
        assert!(matches!(vbios_err, fdo::Error::InvalidArgs(_)));
        assert!(fixture.state.list_leases().unwrap().is_empty());
        assert_eq!(fixture.hw_state.lock().unwrap().write_calls, 0);

        // 4. Limite por owner (16) e limite global (64) contra DoS em loop
        let valid = make_profile("safe-game", 130_000, 40, 80);
        fixture.state.save_profile_as(":1.10", valid).await.unwrap();

        for i in 0..crate::leases::DEFAULT_MAX_LEASES_PER_OWNER {
            fixture
                .state
                .acquire_lease_as(":1.flood", "safe-game", 2000 + i as u32)
                .await
                .unwrap();
        }
        let owner_limit_err = fixture
            .state
            .acquire_lease_as(":1.flood", "safe-game", 2999)
            .await
            .unwrap_err();
        assert!(matches!(owner_limit_err, fdo::Error::LimitsExceeded(_)));

        let remaining =
            crate::leases::DEFAULT_MAX_TOTAL_LEASES - crate::leases::DEFAULT_MAX_LEASES_PER_OWNER;
        for i in 0..remaining {
            let owner = format!(
                ":1.client{}",
                1 + (i / crate::leases::DEFAULT_MAX_LEASES_PER_OWNER)
            );
            fixture
                .state
                .acquire_lease_as(&owner, "safe-game", 3000 + i as u32)
                .await
                .unwrap();
        }
        assert_eq!(
            fixture.state.list_leases().unwrap().len(),
            crate::leases::DEFAULT_MAX_TOTAL_LEASES
        );

        let total_limit_err = fixture
            .state
            .acquire_lease_as(":1.extra", "safe-game", 4000)
            .await
            .unwrap_err();
        assert!(matches!(total_limit_err, fdo::Error::LimitsExceeded(_)));

        // 5. Desconexao abrupta limpa todos os leases do owner :1.flood
        fixture
            .state
            .handle_name_owner_changed(":1.flood", "")
            .await;
        assert_eq!(
            fixture.state.list_leases().unwrap().len(),
            crate::leases::DEFAULT_MAX_TOTAL_LEASES - crate::leases::DEFAULT_MAX_LEASES_PER_OWNER
        );

        fixture.worker.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn read_cache_serves_within_ttl_and_invalidates_immediately_on_mutation() {
        let polkit = MockPolkitAuthorizer::allow_all();
        let fixture = setup_fixture("read_cache", polkit);

        let t1 = fixture.state.get_telemetry().await.unwrap();
        let t2 = fixture.state.get_telemetry().await.unwrap();
        assert_eq!(t1, t2);
        assert_eq!(fixture.hw_state.lock().unwrap().telemetry_reads, 1);

        // Mutacao invalida cache imediatamente, refletindo novo perfil/power limit
        let tuned = make_profile("tuned", 132_000, 45, 90);
        fixture
            .state
            .apply_profile_as(":1.10", tuned)
            .await
            .unwrap();

        let t3 = fixture.state.get_telemetry().await.unwrap();
        assert_eq!(t3.active_profile, "tuned");
        assert_eq!(t3.power_limit_mw, 132_000);
        assert_eq!(fixture.hw_state.lock().unwrap().telemetry_reads, 2);

        // Diagnostico e curva V/F tambem usam cache TTL e invalidam em mutacao
        let d1 = fixture.state.get_diagnostics().await.unwrap();
        let d2 = fixture.state.get_diagnostics().await.unwrap();
        assert_eq!(d1, d2);
        let v1 = fixture.state.get_vf_curve().await.unwrap();
        let v2 = fixture.state.get_vf_curve().await.unwrap();
        assert_eq!(v1, v2);

        fixture.state.reset_to_stock_as(":1.10").await.unwrap();
        let d3 = fixture.state.get_diagnostics().await.unwrap();
        assert_eq!(d3.vf_clock_divisor, 2);
        let t4 = fixture.state.get_telemetry().await.unwrap();
        assert_eq!(t4.active_profile, "stock");
        assert_eq!(fixture.hw_state.lock().unwrap().telemetry_reads, 3);

        fixture.worker.shutdown().await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn second_apply_cancels_previous_lock_timer_until_second_window_expires() {
        let polkit = MockPolkitAuthorizer::allow_all();
        let mut fixture = setup_fixture("lock_gen", polkit);
        fixture.state.lock_coordinator = ApplyLockCoordinator::new(
            tokio::runtime::Handle::current(),
            fixture.root_dir.join("applying.lock"),
            Duration::from_millis(120),
        );
        let lock_path = fixture.root_dir.join("applying.lock");

        let p1 = make_profile("first", 110_000, 10, 20);
        fixture.state.apply_profile_as(":1.10", p1).await.unwrap();
        assert!(lock_path.exists());

        // Apos 70ms (antes do vencimento de 120ms do primeiro timer), aplica segundo perfil
        std::thread::sleep(Duration::from_millis(70));
        let p2 = make_profile("second", 125_000, 20, 40);
        fixture.state.apply_profile_as(":1.10", p2).await.unwrap();
        assert!(lock_path.exists());

        // Apos +70ms (140ms desde o primeiro, apenas 70ms desde o segundo), o lock
        // DEVE continuar presente porque o primeiro timer foi cancelado.
        std::thread::sleep(Duration::from_millis(70));
        assert!(
            lock_path.exists(),
            "timer antigo nao pode remover applying.lock da segunda aplicacao"
        );

        // Apos mais 100ms (170ms desde o segundo > 120ms), o segundo timer libera o lock.
        std::thread::sleep(Duration::from_millis(100));
        assert!(
            !lock_path.exists(),
            "segundo timer deve liberar applying.lock ao fim da sua janela"
        );

        fixture.worker.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn release_lease_restores_stack_atomically_when_hardware_restore_fails() {
        let polkit = MockPolkitAuthorizer::allow_all();
        let fixture = setup_fixture("release_rollback", polkit);

        let game = make_profile("game-top", 136_000, 60, 120);
        fixture.state.save_profile_as(":1.10", game).await.unwrap();

        let lease = fixture
            .state
            .acquire_lease_as(":1.20", "game-top", 4444)
            .await
            .unwrap();
        assert_eq!(fixture.state.list_leases().unwrap().len(), 1);

        // Simula falha de NVML durante a restauracao do base_profile ao liberar o lease
        fixture.hw_state.lock().unwrap().fail_mem_offset = true;
        let err = fixture
            .state
            .release_lease_as(":1.20", &lease.lease_id)
            .await
            .unwrap_err();
        assert!(matches!(err, fdo::Error::Failed(_)));

        // O lease deve ter sido restaurado exatamente na pilha para nao dessincronizar
        let leases = fixture.state.list_leases().unwrap();
        assert_eq!(leases.len(), 1);
        assert_eq!(leases[0].lease_id, lease.lease_id);

        fixture.worker.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn set_boot_profile_validates_against_vbios_limits_and_vf_write_lock() {
        let polkit = MockPolkitAuthorizer::allow_all();
        let fixture = setup_fixture("boot_validate", polkit);

        let mut over_vbios = make_profile("boot-hot", 200_000, 40, 80);
        assert!(matches!(
            fixture
                .state
                .set_boot_profile_as(":1.10", over_vbios.clone())
                .await,
            Err(fdo::Error::InvalidArgs(_))
        ));

        over_vbios.power_limit_mw = 120_000;
        over_vbios.core.mode = CoreMode::NvApiVfCurve;
        over_vbios
            .core
            .point_offsets_khz
            .insert(2, crate::hw::nvapi::VF_POINT_OFFSET_MAX_KHZ + 1);
        assert!(matches!(
            fixture
                .state
                .set_boot_profile_as(":1.10", over_vbios.clone())
                .await,
            Err(fdo::Error::InvalidArgs(_))
        ));

        over_vbios.core.point_offsets_khz.insert(2, 0);
        over_vbios.core.point_offsets_khz.insert(3, -50_000);
        fixture
            .state
            .set_boot_profile_as(":1.10", over_vbios.clone())
            .await
            .unwrap();
        assert_eq!(fixture.state.get_boot_profile().unwrap(), over_vbios);

        let valid = make_profile("boot-ok", 130_000, 40, 80);
        fixture
            .state
            .set_boot_profile_as(":1.10", valid.clone())
            .await
            .unwrap();
        assert_eq!(fixture.state.get_boot_profile().unwrap(), valid);

        fixture.worker.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn handle_system_resume_reapplies_effective_profile_and_rewrites_fan_curve() {
        let polkit = MockPolkitAuthorizer::allow_all();
        let fixture = setup_fixture("resume_reapply", polkit);

        let mut curve_profile = make_profile("curve-resume", 134_000, 50, 120);
        curve_profile.fan = FanTarget {
            mode: FanMode::Curve,
            speed_percent: 0,
        };
        fixture
            .state
            .apply_profile_as(":1.10", curve_profile)
            .await
            .unwrap();

        let fan_calls_before = fixture.hw_state.lock().unwrap().fan_manual_calls;
        // Simula reset pelo driver apos suspensao
        {
            let mut st = fixture.hw_state.lock().unwrap();
            st.power_limit_mw = 120_000;
            st.core_offset_mhz = 0;
            st.mem_offset_mhz = 0;
            st.fan_manual = false;
        }

        fixture.state.handle_system_resume().await.unwrap();

        {
            let st = fixture.hw_state.lock().unwrap();
            assert_eq!(st.power_limit_mw, 134_000);
            assert_eq!(st.core_offset_mhz, 50);
            assert_eq!(st.mem_offset_mhz, 120);
            assert!(st.fan_manual);
            assert!(st.fan_manual_calls > fan_calls_before);
        }

        fixture.worker.shutdown().await.unwrap();
    }

    #[test]
    fn is_mode_world_rw_char_checks_char_device_and_world_rw_bits() {
        assert!(is_mode_world_rw_char(true, 0o020_666));
        assert!(is_mode_world_rw_char(true, 0o020_667));
        assert!(!is_mode_world_rw_char(true, 0o020_600));
        assert!(!is_mode_world_rw_char(true, 0o020_664));
        assert!(!is_mode_world_rw_char(false, 0o100_666));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn schedule_boot_lock_release_removes_lock_and_handles_missing_or_superseded_lock() {
        let polkit = MockPolkitAuthorizer::allow_all();
        let fixture = setup_fixture("boot_lock_release", polkit);
        let lock_path = fixture.root_dir.join("applying.lock");

        // 1. Caminho feliz: lock criado no boot e removido apos janela de estabilizacao
        // mesmo quando `schedule_boot_lock_release` e chamado fora de uma thread Tokio.
        crate::watchdog::acquire_apply_lock(&lock_path).unwrap();
        assert!(lock_path.exists());
        let state_ref = &fixture.state;
        std::thread::scope(|s| {
            s.spawn(|| {
                state_ref.schedule_boot_lock_release();
            })
            .join()
            .unwrap();
        });

        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while lock_path.exists() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            !lock_path.exists(),
            "applying.lock deve ser removido por schedule_boot_lock_release"
        );

        // 2. Borda idempotente: arquivo ausente nao provoca erro nem panico.
        fixture.state.schedule_boot_lock_release();
        std::thread::sleep(Duration::from_millis(90));
        assert!(!lock_path.exists());

        // 3. Borda de geracao substituida: nova aplicacao cancela timer de boot e re-arma.
        crate::watchdog::acquire_apply_lock(&lock_path).unwrap();
        fixture.state.schedule_boot_lock_release();
        let profile = make_profile("boot-override", 132_000, 30, 60);
        fixture
            .state
            .apply_profile_as(":1.77", profile)
            .await
            .unwrap();
        assert_eq!(fixture.hw_state.lock().unwrap().power_limit_mw, 132_000);

        let deadline2 = std::time::Instant::now() + Duration::from_secs(2);
        while lock_path.exists() && std::time::Instant::now() < deadline2 {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            !lock_path.exists(),
            "applying.lock deve ser removido apos estabilizacao da nova aplicacao"
        );

        fixture.worker.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn rollback_failure_activates_safe_mode_in_diagnostics() {
        let polkit = MockPolkitAuthorizer::allow_all();
        let fixture = setup_fixture("rollback_safe_mode", polkit);
        {
            let mut st = fixture.hw_state.lock().unwrap();
            st.fail_mem_offset = true;
            st.fail_restore_snapshot = true;
        }

        let initial_diag = fixture.state.get_diagnostics().await.unwrap();
        assert!(!initial_diag.safe_mode_active);

        let profile = make_profile("broken-rollback", 132_000, 40, 120);
        let err = fixture
            .state
            .apply_profile_as(":1.88", profile)
            .await
            .expect_err("falha de rollback deve retornar erro D-Bus Failed");
        assert!(
            matches!(err, fdo::Error::Failed(_)),
            "esperado fdo::Error::Failed, obtido: {err:?}"
        );
        let err_text = err.to_string();
        assert!(err_text.contains("simulated mem offset failure"));
        assert!(err_text.contains("simulated restore_snapshot failure"));

        let diag = fixture.state.get_diagnostics().await.unwrap();
        assert!(diag.safe_mode_active);
        assert!(diag.safe_mode_reason.contains("broken-rollback"));
        assert!(diag
            .safe_mode_reason
            .contains("simulated mem offset failure"));
        assert!(diag
            .safe_mode_reason
            .contains("simulated restore_snapshot failure"));

        let logs = fixture.state.get_recent_logs();
        assert!(
            logs.iter()
                .any(|(_, cat, msg)| cat == "Aviso" && msg.contains("MODO SEGURO ATIVADO")),
            "esperado registro de modo seguro em GetRecentLogs: {logs:?}"
        );

        fixture.worker.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn apply_vf_curve_as_allows_valid_and_enforces_polkit_and_limits() {
        use crate::hw::nvapi::VF_POINT_OFFSET_MAX_KHZ;

        // 1. Polkit negado bloqueia antes de mutar o hardware
        let denied_fixture = setup_fixture("vf_polkit_deny", MockPolkitAuthorizer::deny_all());
        let mut flattened_map = BTreeMap::new();
        flattened_map.insert(0, 0);
        flattened_map.insert(1, 0);
        flattened_map.insert(2, 0);
        flattened_map.insert(3, -100_000);

        let deny_err = denied_fixture
            .state
            .apply_vf_curve_as(":1.10", flattened_map.clone())
            .await;
        assert!(
            matches!(deny_err, Err(fdo::Error::AccessDenied(_))),
            "esperado AccessDenied, obtido: {deny_err:?}"
        );
        assert_eq!(denied_fixture.hw_state.lock().unwrap().write_calls, 0);
        denied_fixture.worker.shutdown().await.unwrap();

        // 2. Polkit permitido com curva achatada monotonica valida deve retornar Ok(())
        let fixture = setup_fixture("vf_allow_valid", MockPolkitAuthorizer::allow_all());
        let ok_res = fixture
            .state
            .apply_vf_curve_as(":1.10", flattened_map.clone())
            .await;
        assert!(
            ok_res.is_ok(),
            "esperado Ok(()) para curva achatada monotonica valida, obtido: {ok_res:?}"
        );
        assert_eq!(
            fixture.hw_state.lock().unwrap().applied_vf_offsets,
            flattened_map
        );

        // 3. Limite fora da faixa segura deve ser rejeitado com InvalidArgs
        let mut invalid_map = BTreeMap::new();
        invalid_map.insert(2, VF_POINT_OFFSET_MAX_KHZ + 1);
        let invalid_err = fixture.state.apply_vf_curve_as(":1.10", invalid_map).await;
        assert!(
            matches!(invalid_err, Err(fdo::Error::InvalidArgs(_))),
            "esperado InvalidArgs para offset acima de VF_POINT_OFFSET_MAX_KHZ, obtido: {invalid_err:?}"
        );

        // 4. Curva nao monotonica deve ser rejeitada com InvalidArgs sem alterar o estado
        let mut non_mono_map = BTreeMap::new();
        non_mono_map.insert(2, 0);
        non_mono_map.insert(3, -200_000);
        let non_mono_err = fixture.state.apply_vf_curve_as(":1.10", non_mono_map).await;
        assert!(
            matches!(non_mono_err, Err(fdo::Error::InvalidArgs(_))),
            "esperado InvalidArgs para curva nao monotonica, obtido: {non_mono_err:?}"
        );
        assert_eq!(
            fixture.hw_state.lock().unwrap().applied_vf_offsets,
            flattened_map
        );

        // 5. Falha de rollback na escrita V/F deve ativar safe_mode_active == true
        fixture.hw_state.lock().unwrap().fail_vf_rollback = true;
        let rb_err = fixture
            .state
            .apply_vf_curve_as(":1.10", flattened_map)
            .await;
        assert!(
            matches!(rb_err, Err(fdo::Error::Failed(_))),
            "esperado Failed em RollbackFailed, obtido: {rb_err:?}"
        );
        let diag = fixture.state.get_diagnostics().await.unwrap();
        assert!(
            diag.safe_mode_active,
            "RollbackFailed em ApplyVfCurve deve ativar safe_mode_active"
        );

        fixture.worker.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn apply_vf_curve_updates_base_profile_survives_resume_and_respects_active_leases() {
        let polkit = MockPolkitAuthorizer::allow_all();
        let fixture = setup_fixture("vf_base_resume", polkit);

        let mut vf_map = BTreeMap::new();
        vf_map.insert(0, 0);
        vf_map.insert(1, 0);
        vf_map.insert(2, 0);
        vf_map.insert(3, -100_000);

        fixture
            .state
            .apply_vf_curve_as(":1.10", vf_map.clone())
            .await
            .unwrap();

        // Resume pos-suspensao nao pode apagar a curva V/F aplicada
        fixture.state.handle_system_resume().await.unwrap();
        assert_eq!(fixture.hw_state.lock().unwrap().applied_vf_offsets, vf_map);

        // Com lease ativo, ApplyVfCurve atualiza apenas base_profile sem sobrescrever hardware do lease
        let game = make_profile("game-nvml", 130_000, 90, 200);
        fixture.state.save_profile_as(":1.10", game).await.unwrap();
        let lease = fixture
            .state
            .acquire_lease_as(":1.20", "game-nvml", 5555)
            .await
            .unwrap();
        assert!(fixture
            .hw_state
            .lock()
            .unwrap()
            .applied_vf_offsets
            .is_empty());

        let mut vf_map2 = BTreeMap::new();
        vf_map2.insert(0, 0);
        vf_map2.insert(1, 0);
        vf_map2.insert(2, 0);
        vf_map2.insert(3, -50_000);
        fixture
            .state
            .apply_vf_curve_as(":1.10", vf_map2.clone())
            .await
            .unwrap();
        // Hardware continua com perfil do lease ativo
        assert_eq!(fixture.hw_state.lock().unwrap().core_offset_mhz, 90);
        assert!(fixture
            .hw_state
            .lock()
            .unwrap()
            .applied_vf_offsets
            .is_empty());

        // Ao liberar o lease, a nova base V/F e aplicada no hardware
        fixture
            .state
            .release_lease_as(":1.20", &lease.lease_id)
            .await
            .unwrap();
        assert_eq!(fixture.hw_state.lock().unwrap().applied_vf_offsets, vf_map2);
        assert_eq!(fixture.hw_state.lock().unwrap().core_offset_mhz, 0);

        fixture.worker.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn boot_profile_persists_clocks_temp_limit_fan_and_vf_across_store_reload() {
        let polkit = MockPolkitAuthorizer::allow_all();
        let fixture = setup_fixture("persist_reload", polkit);

        let mut prof = GpuProfile::stock_default();
        prof.name = String::from("gaming-full");
        prof.power_limit_mw = 135_000;
        prof.mem_offset_mhz = 200;
        prof.temp_limit_c = 85;
        prof.core.mode = CoreMode::NvApiVfCurve;
        prof.core.point_offsets_khz.insert(3, -100_000);
        prof.fan.mode = FanMode::Curve;
        prof.fan_curve.points[0].speed_percent = 33;
        prof.fan_update_interval_ms = 500;

        // Out-of-range temp_limit_c deve ser rejeitado em SetBootProfile antes de gravar
        let mut bad = prof.clone();
        bad.temp_limit_c = 94;
        assert!(matches!(
            fixture.state.set_boot_profile_as(":1.10", bad).await,
            Err(fdo::Error::InvalidArgs(_))
        ));

        fixture
            .state
            .save_profile_as(":1.10", prof.clone())
            .await
            .unwrap();
        fixture
            .state
            .set_boot_profile_as(":1.10", prof.clone())
            .await
            .unwrap();

        // Simula recarregamento no boot do daemon a partir do ProfileStore em disco
        let reloaded_store = ProfileStore::new(
            fixture.root_dir.join("profiles"),
            fixture.root_dir.join("boot.toml"),
        );
        let loaded = reloaded_store.load("gaming-full").unwrap();
        let boot_loaded = reloaded_store.load_boot_profile().unwrap().unwrap();
        assert_eq!(loaded, prof);
        assert_eq!(boot_loaded, prof);

        fixture.worker.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn apply_vf_curve_as_rejects_invalid_offset_under_active_lease_preserving_base_profile() {
        let polkit = MockPolkitAuthorizer::allow_all();
        let fixture = setup_fixture("vf_invalid_under_lease", polkit);

        let base = make_profile("base-keep", 115_000, 35, 70);
        fixture
            .state
            .apply_profile_as(":1.10", base.clone())
            .await
            .unwrap();

        let game = make_profile("game-lease", 135_000, 80, 180);
        fixture.state.save_profile_as(":1.10", game).await.unwrap();
        let lease = fixture
            .state
            .acquire_lease_as(":1.20", "game-lease", 6100)
            .await
            .unwrap();

        let mut invalid_offsets = BTreeMap::new();
        invalid_offsets.insert(2, 5_000_000);
        let err = fixture
            .state
            .apply_vf_curve_as(":1.10", invalid_offsets)
            .await
            .unwrap_err();
        assert!(
            matches!(err, fdo::Error::InvalidArgs(_)),
            "esperado InvalidArgs para offset fora da faixa sob lease ativo, obtido: {err:?}"
        );

        // base_profile permanece intacto
        {
            let mgr = fixture.state.leases.lock().unwrap();
            assert_eq!(mgr.base_profile(), &base);
        }

        // Ao liberar o lease, o base_profile original e restaurado no hardware
        fixture
            .state
            .release_lease_as(":1.20", &lease.lease_id)
            .await
            .unwrap();
        {
            let st = fixture.hw_state.lock().unwrap();
            assert_eq!(st.power_limit_mw, 115_000);
            assert_eq!(st.core_offset_mhz, 35);
            assert_eq!(st.mem_offset_mhz, 70);
            assert!(st.applied_vf_offsets.is_empty());
        }

        fixture.worker.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn apply_vf_curve_rejects_invalid_resulting_deferred_base_before_commit() {
        let polkit = MockPolkitAuthorizer::allow_all();
        let fixture = setup_fixture("vf_invalid_deferred_base", polkit);
        let base = make_profile("base-keep", 115_000, 35, 70);
        fixture
            .state
            .apply_profile_as(":1.10", base.clone())
            .await
            .unwrap();
        let game = make_profile("game-lease", 135_000, 80, 180);
        fixture.state.save_profile_as(":1.10", game).await.unwrap();
        fixture
            .state
            .acquire_lease_as(":1.20", "game-lease", 6101)
            .await
            .unwrap();

        let mut invalid_base = base.clone();
        invalid_base.temp_limit_c = 120;
        fixture
            .state
            .leases
            .lock()
            .unwrap()
            .set_base_profile(invalid_base.clone());
        let before = {
            let hw = fixture.hw_state.lock().unwrap();
            (
                hw.power_limit_mw,
                hw.core_offset_mhz,
                hw.mem_offset_mhz,
                hw.write_calls,
            )
        };

        let err = fixture
            .state
            .apply_vf_curve_as(":1.10", BTreeMap::from([(1, -25_000)]))
            .await
            .unwrap_err();
        assert!(matches!(err, fdo::Error::InvalidArgs(_)));
        assert_eq!(
            fixture.state.leases.lock().unwrap().base_profile(),
            &invalid_base
        );
        {
            let hw = fixture.hw_state.lock().unwrap();
            assert_eq!(
                (
                    hw.power_limit_mw,
                    hw.core_offset_mhz,
                    hw.mem_offset_mhz,
                    hw.write_calls
                ),
                before
            );
        }

        fixture.worker.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn apply_vf_curve_zero_reset_clears_previous_nvml_core_offset_in_base_profile() {
        let base_nvml = make_profile("nvml-50", 125_000, 50, 100);
        let all_zero = BTreeMap::from([(0u8, 0i32), (1u8, 0i32), (2u8, 0i32), (3u8, 0i32)]);

        let next_from_zeros = next_base_for_vf_curve(&base_nvml, &all_zero);
        assert_eq!(next_from_zeros.core.mode, CoreMode::NvmlOffset);
        assert_eq!(next_from_zeros.core.offset_mhz, 0);
        assert_eq!(next_from_zeros.core.point_offsets_khz, all_zero);

        let next_from_empty = next_base_for_vf_curve(&base_nvml, &BTreeMap::new());
        assert_eq!(next_from_empty.core.mode, CoreMode::NvmlOffset);
        assert_eq!(next_from_empty.core.offset_mhz, 0);
        assert!(next_from_empty.core.point_offsets_khz.is_empty());

        let prior_curve = GpuProfile {
            core: CoreTuning {
                mode: CoreMode::NvApiVfCurve,
                point_offsets_khz: BTreeMap::from([(4, -25_000), (5, -12_500)]),
                ..base_nvml.core.clone()
            },
            ..base_nvml.clone()
        };
        let partial_zero = next_base_for_vf_curve(&prior_curve, &BTreeMap::from([(4, 0)]));
        assert_eq!(partial_zero.core.mode, CoreMode::NvApiVfCurve);
        assert_eq!(partial_zero.core.point_offsets_khz.get(&4), Some(&0));
        assert_eq!(partial_zero.core.point_offsets_khz.get(&5), Some(&-12_500));

        // Caminho completo via apply_vf_curve_as e resume pos-suspensao
        let polkit = MockPolkitAuthorizer::allow_all();
        let fixture = setup_fixture("vf_zero_reset_nvml", polkit);
        fixture
            .state
            .apply_profile_as(":1.10", base_nvml)
            .await
            .unwrap();
        assert_eq!(fixture.hw_state.lock().unwrap().core_offset_mhz, 50);

        fixture
            .state
            .apply_vf_curve_as(":1.10", all_zero.clone())
            .await
            .unwrap();
        {
            let mgr = fixture.state.leases.lock().unwrap();
            assert_eq!(mgr.base_profile().core.mode, CoreMode::NvmlOffset);
            assert_eq!(mgr.base_profile().core.offset_mhz, 0);
            assert_eq!(mgr.base_profile().core.point_offsets_khz, all_zero);
        }
        assert_eq!(fixture.hw_state.lock().unwrap().core_offset_mhz, 0);

        fixture.state.handle_system_resume().await.unwrap();
        assert_eq!(fixture.hw_state.lock().unwrap().core_offset_mhz, 0);

        fixture.worker.shutdown().await.unwrap();
    }

    #[test]
    fn validate_vf_curve_write_input_enforces_flag_and_offset_bounds() {
        let valid = BTreeMap::from([(0u8, 0i32), (3u8, -50_000i32)]);
        let err_flag = validate_vf_curve_write_input(&valid, false).unwrap_err();
        assert!(matches!(err_flag, HwError::VfWriteNotValidated));
        assert!(matches!(
            hw_err_to_fdo(err_flag),
            fdo::Error::NotSupported(_)
        ));

        assert!(validate_vf_curve_write_input(&valid, true).is_ok());

        let out_of_range = BTreeMap::from([(2u8, 5_000_000i32)]);
        let err_range = validate_vf_curve_write_input(&out_of_range, true).unwrap_err();
        assert!(matches!(
            err_range,
            HwError::NvApi(NvApiError::OffsetOutOfRange { .. })
        ));
        assert!(matches!(
            hw_err_to_fdo(err_range),
            fdo::Error::InvalidArgs(_)
        ));
    }

    #[tokio::test]
    async fn validate_profile_against_limits_skips_unavailable_default_temp_limit() {
        let limits = GpuLimits {
            power_min_mw: 60_000,
            power_max_mw: 140_000,
            power_default_mw: 120_000,
            temp_min_c: 60,
            temp_max_c: 92,
            temp_default_c: 0,
            fan_count: 1,
            fan_min_speed_percent: 0,
            fan_max_speed_percent: 100,
            locked_clocks_supported: false,
        };

        let mut stock_temp = make_profile("temp-default-zero", 120_000, 0, 0);
        stock_temp.temp_limit_c = 0;
        assert!(validate_profile_against_limits(&stock_temp, &limits).is_ok());

        let mut explicit_out_of_range = stock_temp.clone();
        explicit_out_of_range.temp_limit_c = 50;
        assert!(matches!(
            validate_profile_against_limits(&explicit_out_of_range, &limits),
            Err(HwError::TempLimitOutOfRange {
                requested_c: 50,
                min_c: 60,
                max_c: 92,
            })
        ));

        let polkit = MockPolkitAuthorizer::allow_all();
        let fixture = setup_fixture("temp_default_zero", polkit);
        fixture.hw_state.lock().unwrap().limits.temp_default_c = 0;

        fixture
            .state
            .save_profile_as(":1.10", stock_temp.clone())
            .await
            .unwrap();
        fixture
            .state
            .set_boot_profile_as(":1.10", stock_temp.clone())
            .await
            .unwrap();
        let lease = fixture
            .state
            .acquire_lease_as(":1.20", "temp-default-zero", 6200)
            .await
            .unwrap();
        assert_eq!(lease.profile_name, "temp-default-zero");

        fixture.worker.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn apply_vf_curve_as_rejects_non_monotonic_under_active_lease_preserving_base_profile() {
        let polkit = MockPolkitAuthorizer::allow_all();
        let fixture = setup_fixture("vf_non_mono_under_lease", polkit);

        let base = make_profile("base-mono", 115_000, 25, 60);
        fixture
            .state
            .apply_profile_as(":1.10", base.clone())
            .await
            .unwrap();

        let game = make_profile("game-lease", 135_000, 80, 180);
        fixture.state.save_profile_as(":1.10", game).await.unwrap();
        let lease = fixture
            .state
            .acquire_lease_as(":1.20", "game-lease", 6150)
            .await
            .unwrap();

        let non_mono = BTreeMap::from([(2u8, 0i32), (3u8, -200_000i32)]);
        let err = fixture
            .state
            .apply_vf_curve_as(":1.10", non_mono)
            .await
            .unwrap_err();
        assert!(
            matches!(err, fdo::Error::InvalidArgs(_)),
            "esperado InvalidArgs para curva nao monotonica sob lease ativo, obtido: {err:?}"
        );

        // base_profile permanece intacto apos rejeicao
        {
            let mgr = fixture.state.leases.lock().unwrap();
            assert_eq!(mgr.base_profile(), &base);
        }

        // Ao liberar o lease, o base_profile original e restaurado no hardware
        fixture
            .state
            .release_lease_as(":1.20", &lease.lease_id)
            .await
            .unwrap();
        {
            let st = fixture.hw_state.lock().unwrap();
            assert_eq!(st.power_limit_mw, 115_000);
            assert_eq!(st.core_offset_mhz, 25);
            assert_eq!(st.mem_offset_mhz, 60);
            assert!(st.applied_vf_offsets.is_empty());
        }

        fixture.worker.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn apply_vf_curve_as_transitions_nvml_150mhz_to_generic_oc_uv_and_preserves_partial_merge(
    ) {
        // 1. Verifica next_base_for_vf_curve ao sair de NvmlOffset (+150 MHz com pontos stale)
        let mut prev_nvml = make_profile("nvml-150", 130_000, 150, 200);
        prev_nvml.core.point_offsets_khz.insert(9, -99_000);
        let stock_points = vec![
            VfPoint {
                index: 0,
                voltage_uv: 700_000,
                base_freq_khz: 1_200_000,
                effective_freq_khz: 1_200_000,
                offset_khz: 0,
            },
            VfPoint {
                index: 1,
                voltage_uv: 750_000,
                base_freq_khz: 1_300_000,
                effective_freq_khz: 1_300_000,
                offset_khz: 0,
            },
            VfPoint {
                index: 2,
                voltage_uv: 800_000,
                base_freq_khz: 1_400_000,
                effective_freq_khz: 1_400_000,
                offset_khz: 0,
            },
            VfPoint {
                index: 3,
                voltage_uv: 850_000,
                base_freq_khz: 1_500_000,
                effective_freq_khz: 1_500_000,
                offset_khz: 0,
            },
        ];
        let flat = nvpanel_core::flatten_from(
            &stock_points,
            &BTreeMap::new(),
            CoreMode::NvmlOffset,
            150,
            800,
            Some(1_550_000),
        )
        .unwrap();

        let next_from_nvml = next_base_for_vf_curve(&prev_nvml, &flat.point_offsets_khz);
        assert_eq!(next_from_nvml.core.mode, CoreMode::NvApiVfCurve);
        assert_eq!(next_from_nvml.core.offset_mhz, 0);
        assert_eq!(
            next_from_nvml.core.point_offsets_khz,
            flat.point_offsets_khz
        );
        assert!(!next_from_nvml.core.point_offsets_khz.contains_key(&9));

        // 2. Fluxo completo via DaemonState: NvmlOffset (+150 MHz) -> ApplyVfCurve OC+UV -> resume -> merge parcial
        let polkit = MockPolkitAuthorizer::allow_all();
        let fixture = setup_fixture("vf_oc_uv_dbus", polkit);

        // Captura baseline stock antes de subir para +150 MHz
        let _ = fixture.state.get_vf_curve().await.unwrap();
        let base_150 = make_profile("nvml-150", 130_000, 150, 200);
        fixture
            .state
            .apply_profile_as(":1.10", base_150)
            .await
            .unwrap();
        assert_eq!(fixture.hw_state.lock().unwrap().core_offset_mhz, 150);

        fixture
            .state
            .apply_vf_curve_as(":1.10", flat.point_offsets_khz.clone())
            .await
            .unwrap();
        {
            let mgr = fixture.state.leases.lock().unwrap();
            assert_eq!(mgr.base_profile().core.mode, CoreMode::NvApiVfCurve);
            assert_eq!(mgr.base_profile().core.offset_mhz, 0);
            assert_eq!(
                mgr.base_profile().core.point_offsets_khz,
                flat.point_offsets_khz
            );
        }
        {
            let st = fixture.hw_state.lock().unwrap();
            assert_eq!(st.core_offset_mhz, 0);
            assert_eq!(st.applied_vf_offsets, flat.point_offsets_khz);
        }

        // Resume pos-suspensao reaplica integralmente prefixo +150 MHz e plato 1550 MHz
        fixture.hw_state.lock().unwrap().applied_vf_offsets.clear();
        fixture.state.handle_system_resume().await.unwrap();
        {
            let st = fixture.hw_state.lock().unwrap();
            assert_eq!(st.core_offset_mhz, 0);
            assert_eq!(st.applied_vf_offsets, flat.point_offsets_khz);
        }

        // Merge parcial sobre NvApiVfCurve preserva pontos omitidos (0, 2, 3) intactos
        fixture
            .state
            .apply_vf_curve_as(":1.10", BTreeMap::from([(1u8, 125_000i32)]))
            .await
            .unwrap();
        {
            let mgr = fixture.state.leases.lock().unwrap();
            assert_eq!(mgr.base_profile().core.mode, CoreMode::NvApiVfCurve);
            assert_eq!(
                mgr.base_profile().core.point_offsets_khz.get(&0),
                Some(&150_000)
            );
            assert_eq!(
                mgr.base_profile().core.point_offsets_khz.get(&1),
                Some(&125_000)
            );
            assert_eq!(
                mgr.base_profile().core.point_offsets_khz.get(&2),
                Some(&150_000)
            );
            assert_eq!(
                mgr.base_profile().core.point_offsets_khz.get(&3),
                Some(&50_000)
            );
        }

        fixture.worker.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn reset_to_stock_failure_preserves_leases_base_profile_and_lock() {
        let polkit = MockPolkitAuthorizer::allow_all();
        let fixture = setup_fixture("reset_to_stock_fail", polkit);

        let base = make_profile("base-oc", 130_000, 100, 150);
        fixture.state.apply_profile_as(":1.10", base).await.unwrap();

        let game = make_profile("game-oc", 138_000, 150, 200);
        fixture.state.save_profile_as(":1.10", game).await.unwrap();
        let lease = fixture
            .state
            .acquire_lease_as(":1.20", "game-oc", 4321)
            .await
            .unwrap();

        let lock_path = fixture.root_dir.join("applying.lock");
        assert!(lock_path.exists());

        // Simula falha de hardware em reset_to_stock: leases, perfil base e lock
        // devem ser preservados sem split-brain com o hardware real.
        fixture.hw_state.lock().unwrap().fail_reset_to_stock = true;
        let err = fixture
            .state
            .reset_to_stock_as(":1.10")
            .await
            .expect_err("reset_to_stock deve propagar erro do backend");
        assert!(err.to_string().contains("simulated reset_to_stock failure"));

        let leases_after_fail = fixture.state.list_leases().unwrap();
        assert_eq!(leases_after_fail.len(), 1);
        assert_eq!(leases_after_fail[0].lease_id, lease.lease_id);
        assert_eq!(
            fixture.state.leases.lock().unwrap().base_profile().name,
            "base-oc"
        );
        let tel_after_fail = fixture.state.get_telemetry().await.unwrap();
        assert_eq!(tel_after_fail.active_profile, "game-oc");
        assert_eq!(tel_after_fail.active_lease_count, 1);
        assert_eq!(tel_after_fail.power_limit_mw, 138_000);
        assert!(
            lock_path.exists(),
            "applying.lock nao pode ser removido quando reset_to_stock falha"
        );

        // Quando o reset de hardware tem sucesso, leases sao limpos, base volta a stock e lock e removido.
        fixture.hw_state.lock().unwrap().fail_reset_to_stock = false;
        fixture.state.reset_to_stock_as(":1.10").await.unwrap();

        assert!(fixture.state.list_leases().unwrap().is_empty());
        assert_eq!(
            fixture.state.leases.lock().unwrap().base_profile().name,
            "stock"
        );
        let tel_after_ok = fixture.state.get_telemetry().await.unwrap();
        assert_eq!(tel_after_ok.active_profile, "stock");
        assert_eq!(tel_after_ok.active_lease_count, 0);
        assert_eq!(tel_after_ok.power_limit_mw, 120_000);
        assert!(!lock_path.exists());

        fixture.worker.shutdown().await.unwrap();
    }
}
