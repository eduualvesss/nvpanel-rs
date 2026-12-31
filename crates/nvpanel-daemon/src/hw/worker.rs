//! Thread dedicada de hardware com aplicacao de perfil protegida por rollback
//! atomico e controlador deterministico de curva de ventoinha.

use crate::hw::backend::{GpuBackend, GpuLimits, HwError};
use crate::hw::nvapi::{NvApiError, VfCurveReading, VF_WRITE_VALIDATED};
use nvpanel_core::{
    CoreMode, FanCurveConfig, FanMode, GpuProfile, GpuTelemetry, VfCurveError, VfPoint,
};
use std::collections::BTreeMap;
use std::sync::mpsc::{self, RecvTimeoutError, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use tokio::sync::oneshot;
use tracing::{debug, error, info, warn};

/// Intervalo padrao do loop de controle da curva de ventoinha.
pub const DEFAULT_FAN_LOOP_INTERVAL: Duration = Duration::from_secs(1);

/// Capacidade maxima da fila limitada de comandos para a thread de hardware.
pub const WORKER_QUEUE_CAPACITY: usize = 64;

/// Numero consecutivo de erros na leitura de temperatura antes de acionar
/// fail-safe de ventoinha (100% ou devolucao ao automatico do driver).
pub const FAN_LOOP_TEMP_ERROR_THRESHOLD: u8 = 3;

enum WorkerCommand {
    ReadTelemetry {
        active_profile: String,
        active_lease_count: u32,
        reply: oneshot::Sender<Result<GpuTelemetry, HwError>>,
    },
    ReadLimits {
        reply: oneshot::Sender<Result<GpuLimits, HwError>>,
    },
    ReadVfCurve {
        reply: oneshot::Sender<Result<VfCurveReading, HwError>>,
    },
    ApplyProfile {
        profile: Box<GpuProfile>,
        reply: oneshot::Sender<Result<(), HwError>>,
    },
    ReapplyAfterResume {
        profile: Box<GpuProfile>,
        reply: oneshot::Sender<Result<(), HwError>>,
    },
    ApplyVfCurve {
        point_offsets_khz: BTreeMap<u8, i32>,
        reply: oneshot::Sender<Result<(), HwError>>,
    },
    ResetToStock {
        reply: oneshot::Sender<Result<(), HwError>>,
    },
    Shutdown {
        reply: oneshot::Sender<Result<(), HwError>>,
    },
}

struct ActiveFanCurve {
    config: FanCurveConfig,
    last_applied_temp_c: u8,
    last_speed_percent: u8,
    consecutive_temp_errors: u8,
    failsafe_active: bool,
    failsafe_auto_fallback: bool,
    double_fail_backoff_ticks: u32,
    double_fail_wait_ticks: u32,
}

fn normalize_fan_interval_ms(interval_ms: u32) -> u32 {
    if interval_ms == 0 {
        nvpanel_core::DEFAULT_FAN_UPDATE_INTERVAL_MS
    } else {
        interval_ms.clamp(250, 10_000)
    }
}

fn compute_fan_tick_interval(mode: FanMode, interval_ms: u32, tick_interval: Duration) -> Duration {
    match mode {
        FanMode::Curve => {
            let normalized_ms = normalize_fan_interval_ms(interval_ms);
            if tick_interval >= Duration::from_millis(250) {
                Duration::from_millis(u64::from(normalized_ms))
            } else {
                tick_interval
            }
        }
        FanMode::Manual | FanMode::Auto => tick_interval,
    }
}

struct WorkerFanState {
    base_tick_interval: Duration,
    last_configured_fan_curve: FanCurveConfig,
    last_fan_interval_ms: u32,
    last_manual_fan_speed: Option<u8>,
    active_tick_interval: Duration,
    next_tick: Instant,
}

impl WorkerFanState {
    fn new(base_tick_interval: Duration) -> Self {
        Self {
            base_tick_interval,
            last_configured_fan_curve: FanCurveConfig::default(),
            last_fan_interval_ms: nvpanel_core::DEFAULT_FAN_UPDATE_INTERVAL_MS,
            last_manual_fan_speed: None,
            active_tick_interval: base_tick_interval,
            next_tick: Instant::now() + base_tick_interval,
        }
    }

    fn apply_profile(&mut self, profile: &GpuProfile) {
        let interval_ms = normalize_fan_interval_ms(profile.fan_update_interval_ms);
        match profile.fan.mode {
            FanMode::Curve => {
                self.last_configured_fan_curve = profile.fan_curve.clone();
                self.last_fan_interval_ms = interval_ms;
                self.last_manual_fan_speed = None;
            }
            FanMode::Manual => {
                self.last_manual_fan_speed = Some(profile.fan.speed_percent.min(100));
            }
            FanMode::Auto => {
                self.last_manual_fan_speed = None;
            }
        }
        self.active_tick_interval =
            compute_fan_tick_interval(profile.fan.mode, interval_ms, self.base_tick_interval);
        self.next_tick = Instant::now() + self.active_tick_interval;
    }

    fn reset_to_stock(&mut self) {
        self.last_configured_fan_curve = FanCurveConfig::default();
        self.last_fan_interval_ms = nvpanel_core::DEFAULT_FAN_UPDATE_INTERVAL_MS;
        self.last_manual_fan_speed = None;
        self.active_tick_interval = self.base_tick_interval;
        self.next_tick = Instant::now() + self.active_tick_interval;
    }
}

/// Handle clonavel e `Send + Sync` para conversar com a thread dedicada de hardware
/// sem bloquear o runtime Tokio.
#[derive(Clone)]
pub struct HardwareWorkerHandle {
    tx: Arc<Mutex<mpsc::SyncSender<WorkerCommand>>>,
}

impl HardwareWorkerHandle {
    /// Inicia a thread dedicada de hardware usando o intervalo padrao de 1s.
    pub fn try_spawn<B: GpuBackend + 'static>(backend: B) -> std::io::Result<Self> {
        Self::try_spawn_with_interval(backend, DEFAULT_FAN_LOOP_INTERVAL)
    }

    /// Inicia a thread dedicada de hardware com intervalo de fan loop configuravel
    /// (util para testes rapidos com `MockGpuBackend`).
    pub fn try_spawn_with_interval<B: GpuBackend + 'static>(
        backend: B,
        tick_interval: Duration,
    ) -> std::io::Result<Self> {
        let (tx, rx) = mpsc::sync_channel(WORKER_QUEUE_CAPACITY);
        let tick = tick_interval.max(Duration::from_millis(1));

        thread::Builder::new()
            .name(String::from("nvpanel-hw-worker"))
            .spawn(move || run_worker_loop(backend, rx, tick))?;

        Ok(Self {
            tx: Arc::new(Mutex::new(tx)),
        })
    }

    /// Atalho de teste que falha explicitamente em caso de erro de spawn.
    #[cfg(test)]
    pub fn spawn<B: GpuBackend + 'static>(backend: B) -> Self {
        Self::try_spawn(backend).expect("falha ao iniciar thread dedicada nvpanel-hw-worker")
    }

    /// Atalho de teste com intervalo configuravel que falha explicitamente em erro de spawn.
    #[cfg(test)]
    pub fn spawn_with_interval<B: GpuBackend + 'static>(
        backend: B,
        tick_interval: Duration,
    ) -> Self {
        Self::try_spawn_with_interval(backend, tick_interval)
            .expect("falha ao iniciar thread dedicada nvpanel-hw-worker")
    }

    fn send_read_command(&self, cmd: WorkerCommand) -> Result<(), HwError> {
        let guard = self.tx.lock().map_err(|_| HwError::WorkerChannelClosed)?;
        guard.try_send(cmd).map_err(|err| match err {
            TrySendError::Full(_) => HwError::WorkerQueueFull {
                capacity: WORKER_QUEUE_CAPACITY,
            },
            TrySendError::Disconnected(_) => HwError::WorkerChannelClosed,
        })
    }

    fn send_control_command(&self, cmd: WorkerCommand) -> Result<(), HwError> {
        let guard = self.tx.lock().map_err(|_| HwError::WorkerChannelClosed)?;
        guard.send(cmd).map_err(|_| HwError::WorkerChannelClosed)
    }

    pub async fn read_telemetry(
        &self,
        active_profile: impl Into<String>,
        active_lease_count: u32,
    ) -> Result<GpuTelemetry, HwError> {
        let (reply, rx) = oneshot::channel();
        self.send_read_command(WorkerCommand::ReadTelemetry {
            active_profile: active_profile.into(),
            active_lease_count,
            reply,
        })?;
        rx.await.map_err(|_| HwError::WorkerChannelClosed)?
    }

    pub async fn read_limits(&self) -> Result<GpuLimits, HwError> {
        let (reply, rx) = oneshot::channel();
        self.send_read_command(WorkerCommand::ReadLimits { reply })?;
        rx.await.map_err(|_| HwError::WorkerChannelClosed)?
    }

    pub async fn read_vf_curve(&self) -> Result<VfCurveReading, HwError> {
        let (reply, rx) = oneshot::channel();
        self.send_read_command(WorkerCommand::ReadVfCurve { reply })?;
        rx.await.map_err(|_| HwError::WorkerChannelClosed)?
    }

    pub async fn apply_profile(&self, profile: GpuProfile) -> Result<(), HwError> {
        let (reply, rx) = oneshot::channel();
        self.send_control_command(WorkerCommand::ApplyProfile {
            profile: Box::new(profile),
            reply,
        })?;
        rx.await.map_err(|_| HwError::WorkerChannelClosed)?
    }

    pub async fn reapply_after_resume(&self, profile: GpuProfile) -> Result<(), HwError> {
        let (reply, rx) = oneshot::channel();
        self.send_control_command(WorkerCommand::ReapplyAfterResume {
            profile: Box::new(profile),
            reply,
        })?;
        rx.await.map_err(|_| HwError::WorkerChannelClosed)?
    }

    pub async fn apply_vf_curve(
        &self,
        point_offsets_khz: BTreeMap<u8, i32>,
    ) -> Result<(), HwError> {
        let (reply, rx) = oneshot::channel();
        self.send_control_command(WorkerCommand::ApplyVfCurve {
            point_offsets_khz,
            reply,
        })?;
        rx.await.map_err(|_| HwError::WorkerChannelClosed)?
    }

    pub async fn reset_to_stock(&self) -> Result<(), HwError> {
        let (reply, rx) = oneshot::channel();
        self.send_control_command(WorkerCommand::ResetToStock { reply })?;
        rx.await.map_err(|_| HwError::WorkerChannelClosed)?
    }

    pub async fn shutdown(&self) -> Result<(), HwError> {
        let (reply, rx) = oneshot::channel();
        self.send_control_command(WorkerCommand::Shutdown { reply })?;
        rx.await.map_err(|_| HwError::WorkerChannelClosed)?
    }
}

fn run_worker_loop<B: GpuBackend>(
    mut backend: B,
    rx: mpsc::Receiver<WorkerCommand>,
    tick_interval: Duration,
) {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        run_worker_loop_inner(&mut backend, rx, tick_interval);
    }));
    if let Err(payload) = result {
        let reason = if let Some(msg) = payload.downcast_ref::<&str>() {
            (*msg).to_owned()
        } else if let Some(msg) = payload.downcast_ref::<String>() {
            msg.clone()
        } else {
            String::from("panic desconhecido")
        };
        error!("panic imprevisto na thread nvpanel-hw-worker ({reason}); tentando safe_shutdown");
        if let Err(err) = safe_shutdown(&mut backend) {
            error!("falha em safe_shutdown apos panic no worker: {err}");
        }
    }
}

fn run_worker_loop_inner<B: GpuBackend>(
    backend: &mut B,
    rx: mpsc::Receiver<WorkerCommand>,
    tick_interval: Duration,
) {
    let mut active_profile_name = String::from("stock");
    let mut active_fan_curve: Option<ActiveFanCurve> = None;
    let mut fan_state = WorkerFanState::new(tick_interval);
    let mut stock_vf_baseline: Option<Vec<VfPoint>> = None;
    let mut active_core_offset_mhz: Option<i32> = None;

    loop {
        // Prioriza o tick termico ANTES de drenar o proximo comando da fila para impedir
        // starvation de `step_fan_curve` sob rajadas continuas de leitura D-Bus.
        let now = Instant::now();
        if now >= fan_state.next_tick {
            fan_state.next_tick = now + fan_state.active_tick_interval;
            if let Some(ref mut curve) = active_fan_curve {
                step_fan_curve(backend, &active_profile_name, curve);
            }
        }

        let wait = fan_state
            .next_tick
            .saturating_duration_since(Instant::now());

        match rx.recv_timeout(wait) {
            Ok(WorkerCommand::ReadTelemetry {
                active_profile,
                active_lease_count,
                reply,
            }) => {
                let res = backend
                    .read_telemetry(&active_profile, active_lease_count)
                    .map(|mut telemetry| {
                        if let Some(ref curve) = active_fan_curve {
                            telemetry.fan_control_policy = FanMode::Curve;
                            telemetry.active_fan_curve = curve.config.clone();
                        } else {
                            telemetry.active_fan_curve =
                                fan_state.last_configured_fan_curve.clone();
                        }
                        if let Some(target_speed) = fan_state.last_manual_fan_speed {
                            telemetry.fan_control_policy = FanMode::Manual;
                            telemetry.fan_target_speed_percent = target_speed;
                        }
                        telemetry.fan_update_interval_ms = fan_state.last_fan_interval_ms;
                        telemetry
                    });
                let _ = reply.send(res);
            }
            Ok(WorkerCommand::ReadLimits { reply }) => {
                let res = backend.read_limits();
                let _ = reply.send(res);
            }
            Ok(WorkerCommand::ReadVfCurve { reply }) => {
                let res = backend.read_vf_curve().map(|mut reading| {
                    let core_offset_mhz = match active_core_offset_mhz {
                        Some(off) => off,
                        None => match backend.snapshot() {
                            Ok(s) => s.core_offset_mhz,
                            Err(err) => {
                                warn!("falha ao obter snapshot para reconciliar baseline V/F: {err}");
                                0
                            }
                        },
                    };
                    reconcile_vf_baseline(&mut reading, &mut stock_vf_baseline, core_offset_mhz);
                    reading
                });
                let _ = reply.send(res);
            }
            Ok(WorkerCommand::ApplyProfile { profile, reply }) => {
                let res = apply_profile_atomic(backend, &profile).map(|fan_curve| {
                    active_profile_name = profile.name.clone();
                    active_fan_curve = fan_curve;
                    active_core_offset_mhz = Some(profile.core.offset_mhz);
                    fan_state.apply_profile(&profile);
                });
                let _ = reply.send(res);
            }
            Ok(WorkerCommand::ReapplyAfterResume { profile, reply }) => {
                // Zera o estado de histerese/velocidade anterior para forcar reescrita
                // no hardware mesmo se a velocidade calculada coincidir com a anterior.
                if let Some(ref mut curve) = active_fan_curve {
                    curve.last_applied_temp_c = 0;
                    curve.last_speed_percent = 0;
                    curve.consecutive_temp_errors = 0;
                    curve.failsafe_active = false;
                    curve.failsafe_auto_fallback = false;
                    curve.double_fail_backoff_ticks = 0;
                    curve.double_fail_wait_ticks = 0;
                }
                let res = apply_profile_atomic(backend, &profile).map(|fan_curve| {
                    active_profile_name = profile.name.clone();
                    active_fan_curve = fan_curve;
                    active_core_offset_mhz = Some(profile.core.offset_mhz);
                    fan_state.apply_profile(&profile);
                });
                let _ = reply.send(res);
            }
            Ok(WorkerCommand::ApplyVfCurve {
                point_offsets_khz,
                reply,
            }) => {
                let res = if !VF_WRITE_VALIDATED {
                    Err(HwError::VfWriteNotValidated)
                } else {
                    apply_vf_curve_atomic(backend, &point_offsets_khz).map(|()| {
                        active_core_offset_mhz = Some(0);
                    })
                };
                let _ = reply.send(res);
            }
            Ok(WorkerCommand::ResetToStock { reply }) => {
                active_fan_curve = None;
                active_profile_name = String::from("stock");
                active_core_offset_mhz = Some(0);
                fan_state.reset_to_stock();
                let res = backend.reset_to_stock();
                let _ = reply.send(res);
            }
            Ok(WorkerCommand::Shutdown { reply }) => {
                let res = safe_shutdown(backend);
                let _ = reply.send(res);
                break;
            }
            Err(RecvTimeoutError::Timeout) => {
                fan_state.next_tick = Instant::now() + fan_state.active_tick_interval;
                if let Some(ref mut curve) = active_fan_curve {
                    step_fan_curve(backend, &active_profile_name, curve);
                }
            }
            Err(RecvTimeoutError::Disconnected) => {
                if let Err(err) = safe_shutdown(backend) {
                    error!("falha em safe_shutdown ao desconectar canal do worker: {err}");
                }
                break;
            }
        }
    }
}

fn apply_vf_curve_atomic<B: GpuBackend>(
    backend: &mut B,
    point_offsets_khz: &BTreeMap<u8, i32>,
) -> Result<(), HwError> {
    validate_vf_point_offsets(point_offsets_khz)?;
    let snap = backend.snapshot()?;
    let cleared_nvml = snap.core_offset_mhz != 0;
    if cleared_nvml {
        backend.set_core_offset_mhz(0)?;
    }

    let res = (|| -> Result<(), HwError> {
        let reading = backend.read_vf_curve()?;
        let normalized_offsets =
            normalize_vf_rounding_jitter(&reading.points, point_offsets_khz, false)?;
        if normalized_offsets.is_empty() {
            backend
                .reset_vf_point_offsets()
                .map_err(map_nvapi_rollback_err)?;
        } else {
            backend
                .apply_vf_point_offsets(&normalized_offsets)
                .map_err(map_nvapi_rollback_err)?;
        }
        Ok(())
    })();

    if let Err(err) = res {
        if cleared_nvml {
            let mut rollback_snap = snap.clone();
            rollback_snap.temp_limit_c = 0;
            if let Err(rb_err) = backend.restore_snapshot(&rollback_snap) {
                error!("falha no rollback de core_offset_mhz apos erro V/F ({err}): {rb_err}");
                return Err(HwError::RollbackFailed {
                    apply_error: err.to_string(),
                    rollback_error: rb_err.to_string(),
                });
            }
        }
        return Err(err);
    }

    Ok(())
}

fn safe_shutdown<B: GpuBackend>(backend: &mut B) -> Result<(), HwError> {
    if let Err(err) = backend.reset_to_stock() {
        error!("falha em reset_to_stock durante shutdown; tentando restaurar fan auto: {err}");
        if let Err(fan_err) = backend.set_fan_auto() {
            error!("falha ao restaurar fan auto durante shutdown: {fan_err}");
        }
        return Err(err);
    }
    Ok(())
}

fn map_nvapi_rollback_err(err: HwError) -> HwError {
    match err {
        HwError::NvApi(NvApiError::RollbackFailed {
            apply_status,
            rollback_status,
        }) => HwError::RollbackFailed {
            apply_error: apply_status,
            rollback_error: rollback_status,
        },
        other => other,
    }
}

fn map_vf_curve_err(err: VfCurveError) -> HwError {
    match err {
        VfCurveError::PointOffsetOutOfRange {
            index,
            offset_khz,
            min_khz,
            max_khz,
        } => HwError::NvApi(NvApiError::OffsetOutOfRange {
            index,
            offset_khz: offset_khz.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
            min_khz,
            max_khz,
        }),
        VfCurveError::NonMonotonicCurve {
            index,
            prev_index,
            prev_freq_khz,
            freq_khz,
        } => HwError::NonMonotonicVfCurve {
            index,
            prev_index,
            prev_freq_khz,
            freq_khz,
        },
        other => HwError::Nvml(other.to_string()),
    }
}

pub(crate) fn validate_vf_point_offsets(
    point_offsets_khz: &BTreeMap<u8, i32>,
) -> Result<(), HwError> {
    nvpanel_core::validate_vf_point_offsets(point_offsets_khz).map_err(map_vf_curve_err)
}

/// Normaliza jitter espurio de arredondamento (ate `VF_ROUNDING_SNAP_MAX_KHZ`)
/// exclusivamente em pontos explicitamente presentes em `point_offsets_khz`,
/// elevando o offset para igualar `prev_freq_khz` se permanecer dentro da faixa
/// segura. Quedas reais acima do limiar ou em pontos omitidos sao rejeitadas.
pub(crate) fn normalize_vf_rounding_jitter(
    current_points: &[VfPoint],
    point_offsets_khz: &BTreeMap<u8, i32>,
    clear_unmentioned: bool,
) -> Result<BTreeMap<u8, i32>, HwError> {
    let normalized = nvpanel_core::normalize_vf_rounding_jitter(
        current_points,
        point_offsets_khz,
        clear_unmentioned,
    )
    .map_err(map_vf_curve_err)?;

    for (&index, &adjusted_offset_khz) in &normalized {
        if point_offsets_khz.get(&index).copied() != Some(adjusted_offset_khz) {
            let raw_offset_khz = point_offsets_khz.get(&index).copied().unwrap_or(0);
            debug!(
                index,
                raw_offset_khz,
                adjusted_offset_khz,
                delta_khz = i64::from(adjusted_offset_khz) - i64::from(raw_offset_khz),
                "ajustando jitter de arredondamento V/F sub-1 MHz para manter monotonia"
            );
        }
    }

    Ok(normalized)
}

/// Estabiliza um plato V/F achatado na cauda da curva contra drift termico do
/// GPU Boost 3.0 Pascal (reaplicando perfis salvos ou `boot.toml` em temperatura
/// diferente). Apenas reduz pontos acima de `min_eff` da cauda (nunca eleva),
/// preservando o prefixo constante anterior ao ponto ancora.
fn stabilize_vf_flatline_for_temp_drift(
    current_points: &[VfPoint],
    point_offsets_khz: &BTreeMap<u8, i32>,
    clock_step_khz: i32,
) -> Option<BTreeMap<u8, i32>> {
    let stabilized = nvpanel_core::stabilize_vf_flatline_for_temp_drift_with_step(
        current_points,
        point_offsets_khz,
        clock_step_khz,
    )?;

    info!(
        start = stabilized.start_index,
        end = stabilized.end_index,
        cap_khz = stabilized.cap_khz,
        adjusted_count = stabilized.adjusted_count,
        max_trim_khz = stabilized.max_trim_khz,
        clock_step_khz,
        "plato V/F estabilizado contra drift termico"
    );

    Some(stabilized.offsets)
}

/// Normaliza jitter de arredondamento sub-1 MHz e, em caso de curva nao
/// monotonica causada por drift termico em plato V/F achatado, tenta estabilizar
/// a cauda antes de rejeitar com `NonMonotonicVfCurve`, usando `clock_step_khz`
/// apropriado para a arquitetura da GPU.
pub(crate) fn normalize_and_stabilize_vf_offsets(
    current_points: &[VfPoint],
    point_offsets_khz: &BTreeMap<u8, i32>,
    clock_step_khz: i32,
) -> Result<BTreeMap<u8, i32>, HwError> {
    match normalize_vf_rounding_jitter(current_points, point_offsets_khz, true) {
        Ok(offsets) => Ok(offsets),
        Err(err @ HwError::NonMonotonicVfCurve { .. }) => {
            if let Some(stabilized) = stabilize_vf_flatline_for_temp_drift(
                current_points,
                point_offsets_khz,
                clock_step_khz,
            ) {
                normalize_vf_rounding_jitter(current_points, &stabilized, true)
            } else {
                Err(err)
            }
        }
        Err(err) => Err(err),
    }
}

/// Valida os limites de offset por ponto e a monotonia nao-decrescente da curva
/// V/F resultante. Curvas achatadas (`eff == prev_eff`) sao explicitamente permitidas.
pub fn validate_vf_curve_application(
    current_points: &[VfPoint],
    point_offsets_khz: &BTreeMap<u8, i32>,
    clear_unmentioned: bool,
) -> Result<(), HwError> {
    validate_vf_point_offsets(point_offsets_khz)?;
    if current_points.len() < 2 {
        return Ok(());
    }

    let mut sorted: Vec<&VfPoint> = current_points.iter().collect();
    sorted.sort_by_key(|p| p.index);

    let mut prev: Option<(u8, u32)> = None;
    for p in sorted {
        let eff = if let Some(&off) = point_offsets_khz.get(&p.index) {
            nvpanel_core::effective_vf_freq_khz(p.base_freq_khz, off)
        } else if clear_unmentioned {
            p.base_freq_khz
        } else {
            p.effective_freq_khz
        };

        if let Some((prev_index, prev_freq_khz)) = prev {
            if eff < prev_freq_khz {
                return Err(HwError::NonMonotonicVfCurve {
                    index: p.index,
                    prev_index,
                    prev_freq_khz,
                    freq_khz: eff,
                });
            }
        }
        prev = Some((p.index, eff));
    }
    Ok(())
}

fn reconcile_vf_baseline(
    reading: &mut VfCurveReading,
    baseline: &mut Option<Vec<VfPoint>>,
    core_offset_mhz: i32,
) {
    let all_zero_offsets = reading.points.iter().all(|p| p.offset_khz == 0);
    if core_offset_mhz == 0 && all_zero_offsets && !reading.points.is_empty() {
        *baseline = Some(reading.points.clone());
        return;
    }

    if core_offset_mhz != 0 && all_zero_offsets {
        let offset_khz = core_offset_mhz.saturating_mul(1000);
        for pt in &mut reading.points {
            if let Some(base_pt) = baseline
                .as_ref()
                .and_then(|pts| pts.iter().find(|b| b.index == pt.index))
            {
                pt.base_freq_khz = base_pt.base_freq_khz;
                let delta = i64::from(pt.effective_freq_khz) - i64::from(base_pt.base_freq_khz);
                pt.offset_khz = delta.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
            } else {
                pt.base_freq_khz = if offset_khz >= 0 {
                    pt.effective_freq_khz.saturating_sub(offset_khz as u32)
                } else {
                    pt.effective_freq_khz
                        .saturating_add(offset_khz.unsigned_abs())
                };
                pt.offset_khz = offset_khz;
            }
        }
    }
}

fn apply_profile_atomic<B: GpuBackend>(
    backend: &mut B,
    profile: &GpuProfile,
) -> Result<Option<ActiveFanCurve>, HwError> {
    // 1. Trava de escrita e invariantes puramente de limites antes de tocar no hardware.
    if profile.core.mode == CoreMode::NvApiVfCurve {
        if !VF_WRITE_VALIDATED {
            return Err(HwError::VfWriteNotValidated);
        }
        validate_vf_point_offsets(&profile.core.point_offsets_khz)?;
    }

    // 2. Consulta limites reais da VBIOS e valida locked clocks.
    let limits = backend.read_limits()?;
    if profile.core.mode == CoreMode::NvmlOffset
        && profile.core.locked_max_clock_mhz > 0
        && !limits.locked_clocks_supported
    {
        return Err(HwError::LockedClocksUnsupported);
    }

    // 3. Validacao previa de ventoinha.
    match profile.fan.mode {
        FanMode::Curve => profile.fan_curve.validate()?,
        FanMode::Manual => {
            if profile.fan.speed_percent > 100 {
                return Err(HwError::InvalidFanSpeed(profile.fan.speed_percent));
            }
        }
        FanMode::Auto => {}
    }

    // 4. Validacao previa de power limit dentro da faixa da VBIOS.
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

    // 4b. Validacao previa de limite de temperatura dentro da faixa da VBIOS.
    let target_temp_opt = if limits.temp_max_c == 0 || limits.temp_min_c == 0 {
        if profile.temp_limit_c > 0 {
            return Err(HwError::TempLimitUnsupported);
        }
        None
    } else {
        let target_temp_c = if profile.temp_limit_c == 0 {
            limits.temp_default_c
        } else {
            profile.temp_limit_c
        };
        if target_temp_c == 0 && profile.temp_limit_c == 0 {
            None
        } else {
            if target_temp_c < limits.temp_min_c || target_temp_c > limits.temp_max_c {
                return Err(HwError::TempLimitOutOfRange {
                    requested_c: target_temp_c,
                    min_c: limits.temp_min_c,
                    max_c: limits.temp_max_c,
                });
            }
            Some(target_temp_c)
        }
    };

    // 5. Captura snapshot antes de qualquer mutacao.
    let snap = backend.snapshot()?;
    let prior_locked_max_clock_mhz = backend.locked_max_clock_mhz();
    if profile.temp_limit_c > 0 && snap.temp_limit_c == 0 {
        return Err(HwError::TempLimitUnsupported);
    }
    let target_temp_opt = target_temp_opt.filter(|_| snap.temp_limit_c > 0);

    // 5b. Para NvApiVfCurve, garante o core_offset_mhz alvo (ex.: 0) ANTES de ler a curva V/F
    // e validar monotonia com `clear_unmentioned = true`, revertendo via snapshot em erro.
    struct PreparedVfApply {
        prior_offsets: BTreeMap<u8, i32>,
        normalized_offsets: BTreeMap<u8, i32>,
    }
    let (prior_vf_offsets, normalized_vf_offsets) = if profile.core.mode == CoreMode::NvApiVfCurve {
        let nvml_adjusted = snap.core_offset_mhz != profile.core.offset_mhz;
        let prep_res: Result<PreparedVfApply, HwError> = (|| {
            if nvml_adjusted {
                backend.set_core_offset_mhz(profile.core.offset_mhz)?;
            }
            let current_vf = backend.read_vf_curve()?;
            let clock_step_khz = nvpanel_core::infer_vf_clock_step_khz(
                &current_vf.points,
                Some(current_vf.clock_domain_divisor),
            );
            let normalized_offsets = normalize_and_stabilize_vf_offsets(
                &current_vf.points,
                &profile.core.point_offsets_khz,
                clock_step_khz,
            )?;
            let prior_offsets = current_vf
                .points
                .iter()
                .map(|p| (p.index, p.offset_khz))
                .collect();
            Ok(PreparedVfApply {
                prior_offsets,
                normalized_offsets,
            })
        })();

        match prep_res {
            Ok(prep) => (Some(prep.prior_offsets), prep.normalized_offsets),
            Err(err) => {
                if nvml_adjusted {
                    let mut rollback_snap = snap.clone();
                    rollback_snap.temp_limit_c = 0;
                    if let Err(rb_err) = backend.restore_snapshot(&rollback_snap) {
                        error!(
                            "falha no rollback atomico apos erro de preparacao V/F ({err}): {rb_err}"
                        );
                        return Err(HwError::RollbackFailed {
                            apply_error: err.to_string(),
                            rollback_error: rb_err.to_string(),
                        });
                    }
                }
                return Err(err);
            }
        }
    } else if VF_WRITE_VALIDATED && snap.core_offset_mhz == 0 {
        // Captura a curva V/F previa tambem em transicoes NvApiVfCurve -> NvmlOffset
        // (onde `snap.core_offset_mhz == 0`) antes de qualquer mutacao no hardware.
        // Quando NvAPI nao esta disponivel, prossegue normalmente no caminho NVML.
        match backend.read_vf_curve() {
            Ok(current_vf) => {
                let prior_offsets = current_vf
                    .points
                    .iter()
                    .map(|p| (p.index, p.offset_khz))
                    .collect();
                (Some(prior_offsets), BTreeMap::new())
            }
            Err(HwError::NvApiUnavailable) => (None, BTreeMap::new()),
            Err(err) => {
                warn!("falha ao ler curva V/F previa antes de aplicar perfil NvmlOffset: {err}");
                (None, BTreeMap::new())
            }
        }
    } else {
        (None, BTreeMap::new())
    };

    // 6. Aplicacao ordenada com rollback atomico em caso de erro em qualquer etapa.
    let mut vf_mutated = false;
    let mut temp_mutated = false;
    let mut locked_clocks_mutated = false;
    let apply_result: Result<Option<ActiveFanCurve>, HwError> = (|| {
        backend.set_power_limit_mw(target_power_mw)?;
        if let Some(temp_c) = target_temp_opt {
            match backend.set_temp_limit_c(temp_c) {
                Err(HwError::TempLimitUnsupported) if profile.temp_limit_c == 0 => {}
                Ok(()) => temp_mutated = true,
                Err(err) => return Err(err),
            }
        }
        if profile.core.mode == CoreMode::NvmlOffset {
            if VF_WRITE_VALIDATED {
                vf_mutated = true;
                backend.reset_vf_point_offsets()?;
            }
            backend.set_core_offset_mhz(profile.core.offset_mhz)?;
        }
        if limits.locked_clocks_supported {
            if profile.core.mode == CoreMode::NvmlOffset && profile.core.locked_max_clock_mhz > 0 {
                backend.set_locked_max_clock_mhz(profile.core.locked_max_clock_mhz)?;
                locked_clocks_mutated = true;
            } else if prior_locked_max_clock_mhz > 0 {
                backend.reset_locked_clocks()?;
                locked_clocks_mutated = true;
            }
        }
        if prior_vf_offsets.is_some() {
            vf_mutated = true;
        }
        backend.set_mem_offset_mhz(profile.mem_offset_mhz)?;

        let fan_curve_opt = match profile.fan.mode {
            FanMode::Auto => {
                backend.set_fan_auto()?;
                None
            }
            FanMode::Manual => {
                backend.set_fan_manual(profile.fan.speed_percent)?;
                None
            }
            FanMode::Curve => {
                let telemetry = backend.read_telemetry(&profile.name, 0)?;
                let temp_c = telemetry.temp_c.min(u32::from(u8::MAX)) as u8;
                let initial_speed = profile.fan_curve.interpolate(temp_c, 0, 0)?;
                backend.set_fan_manual(initial_speed)?;
                Some(ActiveFanCurve {
                    config: profile.fan_curve.clone(),
                    last_applied_temp_c: temp_c,
                    last_speed_percent: initial_speed,
                    consecutive_temp_errors: 0,
                    failsafe_active: false,
                    failsafe_auto_fallback: false,
                    double_fail_backoff_ticks: 0,
                    double_fail_wait_ticks: 0,
                })
            }
        };

        if profile.core.mode == CoreMode::NvApiVfCurve {
            // Aplica a curva V/F NvAPI como ultima escrita no hardware: no driver 580xx Pascal,
            // chamadas NVML posteriores (como `nvmlDeviceSetMemClkVfOffset`) podem redefinir
            // `CLK_VF_POINTS_CONTROL` para +0.0 MHz.
            let needs_vf_reset = prior_vf_offsets.as_ref().is_some_and(|prior| {
                prior
                    .iter()
                    .any(|(idx, &off)| off != 0 && !normalized_vf_offsets.contains_key(idx))
            });
            let reset = needs_vf_reset || normalized_vf_offsets.is_empty();
            debug!(
                points = normalized_vf_offsets.len(),
                reset, "aplicando curva V/F NvAPI apos setters NVML"
            );
            if reset {
                vf_mutated = true;
                backend.reset_vf_point_offsets()?;
            }
            if !normalized_vf_offsets.is_empty() {
                vf_mutated = true;
                backend
                    .apply_vf_point_offsets(&normalized_vf_offsets)
                    .map_err(map_nvapi_rollback_err)?;
            }
        }

        Ok(fan_curve_opt)
    })();

    if let Err(err) = apply_result {
        let mut rollback_errors: Vec<String> = Vec::new();
        let has_nonzero_prior_vf = prior_vf_offsets
            .as_ref()
            .is_some_and(|offsets| offsets.values().any(|&v| v != 0));

        // Sem curva V/F nao-zero previa: limpa eventuais offsets V/F ANTES de
        // `restore_snapshot` para que `core_offset_mhz` NVML restaurado no snapshot
        // nao seja sobrescrito por um reset V/F posterior.
        if vf_mutated && !has_nonzero_prior_vf && VF_WRITE_VALIDATED {
            if let Err(vf_rb_err) = backend.reset_vf_point_offsets() {
                error!(
                    "falha ao limpar curva V/F no rollback atomico apos erro ({err}): {vf_rb_err}"
                );
                rollback_errors.push(format!("reset V/F: {vf_rb_err}"));
            }
        }

        let mut rollback_snap = snap.clone();
        if !temp_mutated {
            rollback_snap.temp_limit_c = 0;
        }
        if let Err(rollback_err) = backend.restore_snapshot(&rollback_snap) {
            error!("falha no rollback atomico apos erro de aplicacao ({err}): {rollback_err}");
            rollback_errors.push(format!("restore_snapshot: {rollback_err}"));
        }

        if locked_clocks_mutated {
            let lock_rb = if prior_locked_max_clock_mhz > 0 {
                backend.set_locked_max_clock_mhz(prior_locked_max_clock_mhz)
            } else {
                backend.reset_locked_clocks()
            };
            if let Err(lock_rb_err) = lock_rb {
                error!(
                    "failed to restore locked clocks during atomic rollback after ({err}): {lock_rb_err}"
                );
                rollback_errors.push(format!("locked_clocks: {lock_rb_err}"));
            }
        }

        // Com curva V/F nao-zero previa: reaplica APOS `restore_snapshot` porque
        // `restore_snapshot` chama `set_mem_offset_mhz`, que no driver 580xx Pascal
        // zera `CLK_VF_POINTS_CONTROL`.
        if has_nonzero_prior_vf {
            if let Some(ref offsets) = prior_vf_offsets {
                match backend.reset_vf_point_offsets() {
                    Ok(()) => {
                        if let Err(vf_rb_err) = backend.apply_vf_point_offsets(offsets) {
                            error!(
                                "falha ao restaurar curva V/F no rollback atomico apos erro ({err}): {vf_rb_err}"
                            );
                            rollback_errors.push(format!("apply V/F: {vf_rb_err}"));
                        }
                    }
                    Err(vf_rb_err) => {
                        error!(
                            "falha ao limpar curva V/F antes da restauracao no rollback atomico apos erro ({err}): {vf_rb_err}"
                        );
                        rollback_errors.push(format!("reset V/F: {vf_rb_err}"));
                    }
                }
            }
        }

        if !rollback_errors.is_empty() {
            return Err(HwError::RollbackFailed {
                apply_error: err.to_string(),
                rollback_error: rollback_errors.join("; "),
            });
        }
        return Err(err);
    }

    apply_result
}

fn step_fan_curve<B: GpuBackend>(
    backend: &mut B,
    active_profile_name: &str,
    curve: &mut ActiveFanCurve,
) {
    let telemetry = match backend.read_telemetry(active_profile_name, 0) {
        Ok(t) => t,
        Err(err) => {
            curve.consecutive_temp_errors = curve.consecutive_temp_errors.saturating_add(1);
            if curve.consecutive_temp_errors >= FAN_LOOP_TEMP_ERROR_THRESHOLD {
                if !curve.failsafe_active && !curve.failsafe_auto_fallback {
                    if curve.double_fail_wait_ticks > 0 {
                        curve.double_fail_wait_ticks -= 1;
                        return;
                    }
                    error!(
                        consecutive_errors = curve.consecutive_temp_errors,
                        "falhas consecutivas na leitura de temperatura no loop de fan curve ({err}); acionando fail-safe"
                    );
                    match backend.set_fan_manual(100) {
                        Ok(()) => {
                            curve.last_speed_percent = 100;
                            curve.failsafe_active = true;
                            curve.double_fail_backoff_ticks = 0;
                            curve.double_fail_wait_ticks = 0;
                        }
                        Err(fan_err) => {
                            error!(
                                "falha ao forcar ventoinha em 100% no fail-safe ({fan_err}); tentando restaurar modo automatico do driver"
                            );
                            if let Err(auto_err) = backend.set_fan_auto() {
                                error!(
                                    "falha ao restaurar modo automatico da ventoinha no fail-safe: {auto_err}"
                                );
                                curve.double_fail_backoff_ticks =
                                    if curve.double_fail_backoff_ticks == 0 {
                                        2
                                    } else {
                                        curve.double_fail_backoff_ticks.saturating_mul(2).min(32)
                                    };
                                curve.double_fail_wait_ticks =
                                    curve.double_fail_backoff_ticks.saturating_sub(1);
                            } else {
                                curve.failsafe_active = true;
                                curve.failsafe_auto_fallback = true;
                                curve.double_fail_backoff_ticks = 0;
                                curve.double_fail_wait_ticks = 0;
                            }
                        }
                    }
                }
            } else {
                warn!(
                    consecutive_errors = curve.consecutive_temp_errors,
                    "falha ao ler temperatura no loop de fan curve: {err}"
                );
            }
            return;
        }
    };

    let recovering_from_failsafe = curve.failsafe_active || curve.failsafe_auto_fallback;
    curve.consecutive_temp_errors = 0;
    curve.failsafe_active = false;
    curve.failsafe_auto_fallback = false;
    curve.double_fail_backoff_ticks = 0;
    curve.double_fail_wait_ticks = 0;

    let temp_c = telemetry.temp_c.min(u32::from(u8::MAX)) as u8;
    let (prev_temp, prev_speed) = if recovering_from_failsafe {
        (0, 0)
    } else {
        (curve.last_applied_temp_c, curve.last_speed_percent)
    };
    let target_speed = match curve.config.interpolate(temp_c, prev_temp, prev_speed) {
        Ok(speed) => speed,
        Err(err) => {
            error!("curva de ventoinha invalida durante loop: {err}");
            return;
        }
    };

    if recovering_from_failsafe || target_speed != curve.last_speed_percent {
        match backend.set_fan_manual(target_speed) {
            Ok(()) => {
                curve.last_speed_percent = target_speed;
                curve.last_applied_temp_c = temp_c;
            }
            Err(err) => {
                error!("falha ao aplicar velocidade {target_speed}% no loop de fan curve: {err}");
            }
        }
    } else if temp_c > curve.last_applied_temp_c {
        // Mantem o pico de temperatura atualizado na subida para que a banda de
        // histerese na descida seja medida a partir do pico real.
        curve.last_applied_temp_c = temp_c;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hw::backend::{FanSnapshot, HardwareSnapshot};
    use crate::hw::nvapi::{VF_POINT_OFFSET_MAX_KHZ, VF_POINT_OFFSET_MIN_KHZ};
    use nvpanel_core::{CoreTuning, FanCurvePoint, FanTarget, VfPoint};
    use std::collections::{BTreeMap, VecDeque};

    #[derive(Clone)]
    struct MockState {
        limits: GpuLimits,
        power_limit_mw: u32,
        temp_limit_c: u32,
        temp_snapshot_unavailable: bool,
        temp_limit_unsupported: bool,
        core_offset_mhz: i32,
        mem_offset_mhz: i32,
        fan_manual: bool,
        fan_speed_percent: u8,
        temp_c: u32,
        temp_sequence: VecDeque<Result<u32, String>>,
        fail_mem_offset: bool,
        mem_offset_wipes_vf: bool,
        fail_fan_manual: bool,
        fail_fan_auto: bool,
        fail_vf_rollback: bool,
        vf_reset_calls: usize,
        vf_apply_calls: usize,
        fail_vf_reset_on_call: Option<usize>,
        fail_vf_apply_on_call: Option<usize>,
        fan_auto_calls: usize,
        applied_fan_speeds: Vec<u8>,
        applied_vf_offsets: BTreeMap<u8, i32>,
        custom_vf_base_points: Option<Vec<(u8, u32, u32)>>,
        call_order: Vec<&'static str>,
        last_restored_temp_limit_c: Option<u32>,
        write_calls: usize,
        reset_called: bool,
    }

    struct MockGpuBackend {
        state: Arc<Mutex<MockState>>,
    }

    impl MockGpuBackend {
        fn new() -> (Self, Arc<Mutex<MockState>>) {
            let state = Arc::new(Mutex::new(MockState {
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
                temp_snapshot_unavailable: false,
                temp_limit_unsupported: false,
                core_offset_mhz: 10,
                mem_offset_mhz: 20,
                fan_manual: false,
                fan_speed_percent: 35,
                temp_c: 50,
                temp_sequence: VecDeque::new(),
                fail_mem_offset: false,
                mem_offset_wipes_vf: false,
                fail_fan_manual: false,
                fail_fan_auto: false,
                fail_vf_rollback: false,
                vf_reset_calls: 0,
                vf_apply_calls: 0,
                fail_vf_reset_on_call: None,
                fail_vf_apply_on_call: None,
                fan_auto_calls: 0,
                applied_fan_speeds: Vec::new(),
                applied_vf_offsets: BTreeMap::new(),
                custom_vf_base_points: None,
                call_order: Vec::new(),
                last_restored_temp_limit_c: None,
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
            if let Some(next_event) = st.temp_sequence.pop_front() {
                match next_event {
                    Ok(next_temp) => st.temp_c = next_temp,
                    Err(msg) => return Err(HwError::Nvml(msg)),
                }
            }
            Ok(GpuTelemetry {
                gpu_index: 0,
                name: String::from("Mock GTX 1060"),
                pci_bus_id: String::from("0000:03:00.0"),
                driver_version: String::from("580.196.11"),
                pstate: 0,
                temp_c: st.temp_c,
                power_draw_mw: 65_000,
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
            let base_points = st.custom_vf_base_points.clone().unwrap_or_else(|| {
                vec![
                    (0u8, 700_000u32, 1_200_000u32),
                    (1u8, 750_000u32, 1_300_000u32),
                    (2u8, 800_000u32, 1_400_000u32),
                    (3u8, 850_000u32, 1_500_000u32),
                ]
            });
            let nvml_offset_khz = st.core_offset_mhz.saturating_mul(1000);
            let points = base_points
                .iter()
                .map(|&(index, voltage_uv, base_freq_khz)| {
                    let offset_khz = st
                        .applied_vf_offsets
                        .get(&index)
                        .copied()
                        .unwrap_or(0)
                        .saturating_add(nvml_offset_khz);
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
                temp_limit_c: if st.temp_snapshot_unavailable {
                    0
                } else {
                    st.temp_limit_c
                },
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
            st.call_order.push("set_power_limit_mw");
            st.power_limit_mw = mw;
            Ok(())
        }

        fn set_temp_limit_c(&mut self, temp_c: u32) -> Result<(), HwError> {
            let mut st = self.state.lock().unwrap();
            st.write_calls += 1;
            st.call_order.push("set_temp_limit_c");
            if st.temp_limit_unsupported {
                return Err(HwError::TempLimitUnsupported);
            }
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
            st.call_order.push("set_mem_offset_mhz");
            if st.fail_mem_offset {
                return Err(HwError::Nvml(String::from("simulated mem offset failure")));
            }
            st.mem_offset_mhz = mhz;
            if st.mem_offset_wipes_vf {
                st.applied_vf_offsets.clear();
            }
            Ok(())
        }

        fn set_fan_manual(&mut self, speed_percent: u8) -> Result<(), HwError> {
            let mut st = self.state.lock().unwrap();
            st.write_calls += 1;
            st.call_order.push("set_fan_manual");
            if st.fail_fan_manual {
                return Err(HwError::Nvml(String::from("simulated fan manual failure")));
            }
            st.fan_manual = true;
            st.fan_speed_percent = speed_percent;
            st.applied_fan_speeds.push(speed_percent);
            Ok(())
        }

        fn set_fan_auto(&mut self) -> Result<(), HwError> {
            let mut st = self.state.lock().unwrap();
            st.write_calls += 1;
            st.fan_auto_calls += 1;
            if st.fail_fan_auto {
                return Err(HwError::Nvml(String::from("simulated fan auto failure")));
            }
            st.fan_manual = false;
            Ok(())
        }

        fn apply_vf_point_offsets(
            &mut self,
            point_offsets_khz: &BTreeMap<u8, i32>,
        ) -> Result<(), HwError> {
            let mut st = self.state.lock().unwrap();
            st.write_calls += 1;
            st.vf_apply_calls += 1;
            st.call_order.push("apply_vf_point_offsets");
            if st.fail_vf_apply_on_call == Some(st.vf_apply_calls) {
                return Err(HwError::Nvml(String::from("simulated vf apply failure")));
            }
            if st.fail_vf_rollback {
                return Err(HwError::NvApi(NvApiError::RollbackFailed {
                    apply_status: String::from("simulated vf write error"),
                    rollback_status: String::from("simulated vf rollback error"),
                }));
            }
            for (&idx, &off) in point_offsets_khz {
                st.applied_vf_offsets.insert(idx, off);
            }
            Ok(())
        }

        fn reset_vf_point_offsets(&mut self) -> Result<(), HwError> {
            let mut st = self.state.lock().unwrap();
            st.vf_reset_calls += 1;
            st.call_order.push("reset_vf_point_offsets");
            if st.fail_vf_reset_on_call == Some(st.vf_reset_calls) {
                return Err(HwError::Nvml(String::from("simulated vf reset failure")));
            }
            st.applied_vf_offsets.clear();
            Ok(())
        }

        fn restore_snapshot(&mut self, snap: &HardwareSnapshot) -> Result<(), HwError> {
            let mut st = self.state.lock().unwrap();
            st.call_order.push("restore_snapshot");
            st.last_restored_temp_limit_c = Some(snap.temp_limit_c);
            st.power_limit_mw = snap.power_limit_mw;
            if snap.temp_limit_c > 0 {
                st.temp_limit_c = snap.temp_limit_c;
            }
            st.core_offset_mhz = snap.core_offset_mhz;
            st.mem_offset_mhz = snap.mem_offset_mhz;
            if st.mem_offset_wipes_vf {
                st.applied_vf_offsets.clear();
            }
            if let Some(fan) = snap.fans.first() {
                st.fan_manual = fan.manual;
                st.fan_speed_percent = fan.speed_percent;
            }
            Ok(())
        }

        fn reset_to_stock(&mut self) -> Result<(), HwError> {
            let mut st = self.state.lock().unwrap();
            st.reset_called = true;
            st.power_limit_mw = st.limits.power_default_mw;
            st.temp_limit_c = st.limits.temp_default_c;
            st.core_offset_mhz = 0;
            st.mem_offset_mhz = 0;
            st.fan_manual = false;
            Ok(())
        }
    }

    fn assert_send_sync<T: Send + Sync>() {}

    #[test]
    fn worker_handle_is_send_and_sync() {
        assert_send_sync::<HardwareWorkerHandle>();
    }

    #[tokio::test]
    async fn apply_profile_rolls_back_atomically_on_mem_offset_failure() {
        let (mock, state) = MockGpuBackend::new();
        {
            let mut st = state.lock().unwrap();
            st.fail_mem_offset = true;
        }
        let initial_snap = {
            let st = state.lock().unwrap();
            (
                st.power_limit_mw,
                st.core_offset_mhz,
                st.mem_offset_mhz,
                st.fan_manual,
                st.fan_speed_percent,
            )
        };

        let worker = HardwareWorkerHandle::spawn_with_interval(mock, Duration::from_secs(60));
        let profile = GpuProfile {
            name: String::from("oc-fail"),
            power_limit_mw: 135_000,
            mem_offset_mhz: 200,
            core: CoreTuning {
                mode: CoreMode::NvmlOffset,
                offset_mhz: 90,
                locked_max_clock_mhz: 0,
                point_offsets_khz: BTreeMap::new(),
            },
            fan: FanTarget {
                mode: FanMode::Manual,
                speed_percent: 80,
            },
            fan_curve: FanCurveConfig::default(),
            ..Default::default()
        };

        let err = worker.apply_profile(profile).await.unwrap_err();
        assert!(matches!(err, HwError::Nvml(_)));

        let after_snap = {
            let st = state.lock().unwrap();
            (
                st.power_limit_mw,
                st.core_offset_mhz,
                st.mem_offset_mhz,
                st.fan_manual,
                st.fan_speed_percent,
            )
        };
        assert_eq!(after_snap, initial_snap);

        worker.shutdown().await.unwrap();
        assert!(state.lock().unwrap().reset_called);
    }

    #[tokio::test]
    async fn apply_profile_enforces_safety_guards_without_mutating_hardware() {
        let (mock, state) = MockGpuBackend::new();
        let worker = HardwareWorkerHandle::spawn_with_interval(mock, Duration::from_secs(60));

        // 1. Rejeita offsets V/F fora da faixa segura e curva nao monotonica sem mutacao
        let mut vf_out_of_range = GpuProfile::stock_default();
        vf_out_of_range.core.mode = CoreMode::NvApiVfCurve;
        vf_out_of_range
            .core
            .point_offsets_khz
            .insert(2, VF_POINT_OFFSET_MAX_KHZ + 1);
        let err = worker.apply_profile(vf_out_of_range).await.unwrap_err();
        assert!(matches!(
            err,
            HwError::NvApi(NvApiError::OffsetOutOfRange { .. })
        ));

        let mut vf_too_low = GpuProfile::stock_default();
        vf_too_low.core.mode = CoreMode::NvApiVfCurve;
        vf_too_low
            .core
            .point_offsets_khz
            .insert(2, VF_POINT_OFFSET_MIN_KHZ - 1);
        let err = worker.apply_profile(vf_too_low).await.unwrap_err();
        assert!(matches!(
            err,
            HwError::NvApi(NvApiError::OffsetOutOfRange { .. })
        ));

        // 2. Rejeita locked_max_clock_mhz > 0 quando locked_clocks_supported == false
        let mut locked_profile = GpuProfile::stock_default();
        locked_profile.core.locked_max_clock_mhz = 1800;
        let err = worker.apply_profile(locked_profile).await.unwrap_err();
        assert!(matches!(err, HwError::LockedClocksUnsupported));

        // 3. Rejeita power limit fora de power_min_mw..=power_max_mw
        let mut low_pwr = GpuProfile::stock_default();
        low_pwr.power_limit_mw = 50_000;
        let err = worker.apply_profile(low_pwr).await.unwrap_err();
        assert!(matches!(
            err,
            HwError::PowerLimitOutOfRange {
                requested_mw: 50_000,
                min_mw: 60_000,
                max_mw: 140_000,
            }
        ));

        let mut high_pwr = GpuProfile::stock_default();
        high_pwr.power_limit_mw = 150_000;
        let err = worker.apply_profile(high_pwr).await.unwrap_err();
        assert!(matches!(
            err,
            HwError::PowerLimitOutOfRange {
                requested_mw: 150_000,
                min_mw: 60_000,
                max_mw: 140_000,
            }
        ));

        // Nenhuma escrita deve ter acontecido nas validacoes puramente de limites
        assert_eq!(state.lock().unwrap().write_calls, 0);

        // 4. Curva nao monotonica: com core_offset_mhz ativo (10 != 0), reverte snapshot atomicamente;
        // com core_offset_mhz == 0, nao realiza nenhuma escrita adicional no mock.
        let mut vf_non_mono = GpuProfile::stock_default();
        vf_non_mono.core.mode = CoreMode::NvApiVfCurve;
        vf_non_mono.core.point_offsets_khz.insert(2, 0);
        vf_non_mono.core.point_offsets_khz.insert(3, -200_000);
        let err = worker.apply_profile(vf_non_mono.clone()).await.unwrap_err();
        assert!(matches!(
            err,
            HwError::NonMonotonicVfCurve {
                index: 3,
                prev_index: 2,
                prev_freq_khz: 1_400_000,
                freq_khz: 1_300_000,
            }
        ));
        {
            let mut st = state.lock().unwrap();
            assert_eq!(st.core_offset_mhz, 10);
            assert!(st.applied_vf_offsets.is_empty());
            st.core_offset_mhz = 0;
        }
        let writes_before_zero_offset = state.lock().unwrap().write_calls;
        let err = worker.apply_profile(vf_non_mono).await.unwrap_err();
        assert!(matches!(
            err,
            HwError::NonMonotonicVfCurve {
                index: 3,
                prev_index: 2,
                prev_freq_khz: 1_400_000,
                freq_khz: 1_300_000,
            }
        ));
        assert_eq!(state.lock().unwrap().write_calls, writes_before_zero_offset);

        worker.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn fan_loop_applies_hysteresis_and_critical_override() {
        let (mock, state) = MockGpuBackend::new();
        {
            let mut st = state.lock().unwrap();
            // Sequencia:
            // 1) Aplicacao inicial: 50 C -> 40%
            // 2) Subida:            70 C -> 70%
            // 3) Leve queda (< 4C): 68 C -> mantem 70% (sem nova escrita)
            // 4) Queda (>= 4C):     65 C -> 60%
            // 5) Critica (>= 85C):  86 C -> 100%
            st.temp_sequence = VecDeque::from([Ok(50), Ok(70), Ok(68), Ok(65), Ok(86)]);
        }

        let worker = HardwareWorkerHandle::spawn_with_interval(mock, Duration::from_millis(20));
        let profile = GpuProfile {
            name: String::from("fan-curve-test"),
            power_limit_mw: 0,
            mem_offset_mhz: 0,
            core: CoreTuning::default(),
            fan: FanTarget {
                mode: FanMode::Curve,
                speed_percent: 0,
            },
            fan_curve: FanCurveConfig {
                points: vec![
                    FanCurvePoint {
                        temp_c: 40,
                        speed_percent: 30,
                    },
                    FanCurvePoint {
                        temp_c: 60,
                        speed_percent: 50,
                    },
                    FanCurvePoint {
                        temp_c: 80,
                        speed_percent: 90,
                    },
                ],
                hysteresis_c: 4,
                critical_temp_c: 85,
            },
            ..Default::default()
        };

        worker.apply_profile(profile).await.unwrap();

        // Aguarda consumir toda a sequencia de temperaturas no loop de 20ms.
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let done = {
                let st = state.lock().unwrap();
                st.temp_sequence.is_empty() && st.applied_fan_speeds.last() == Some(&100)
            };
            if done || Instant::now() >= deadline {
                break;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }

        let applied = state.lock().unwrap().applied_fan_speeds.clone();
        assert_eq!(applied, vec![40, 70, 60, 100]);

        worker.shutdown().await.unwrap();
    }

    fn test_curve_profile(hysteresis_c: u8) -> GpuProfile {
        GpuProfile {
            name: String::from("fan-curve-test"),
            power_limit_mw: 0,
            mem_offset_mhz: 0,
            core: CoreTuning::default(),
            fan: FanTarget {
                mode: FanMode::Curve,
                speed_percent: 0,
            },
            fan_curve: FanCurveConfig {
                points: vec![
                    FanCurvePoint {
                        temp_c: 40,
                        speed_percent: 30,
                    },
                    FanCurvePoint {
                        temp_c: 60,
                        speed_percent: 50,
                    },
                    FanCurvePoint {
                        temp_c: 80,
                        speed_percent: 90,
                    },
                ],
                hysteresis_c,
                critical_temp_c: 85,
            },
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn fan_loop_triggers_failsafe_100_on_consecutive_temp_errors_and_recovers() {
        let (mock, state) = MockGpuBackend::new();
        {
            let mut st = state.lock().unwrap();
            st.temp_sequence = VecDeque::from([
                Ok(50), // aplicacao inicial -> 40%
                Err(String::from("sensor timeout 1")),
                Err(String::from("sensor timeout 2")),
                Err(String::from("sensor timeout 3")), // atinge limiar -> 100%
                Ok(50),                                // recupera leitura -> volta para 40%
            ]);
        }

        let worker = HardwareWorkerHandle::spawn_with_interval(mock, Duration::from_millis(15));
        worker.apply_profile(test_curve_profile(4)).await.unwrap();

        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let done = {
                let st = state.lock().unwrap();
                st.temp_sequence.is_empty() && st.applied_fan_speeds == vec![40, 100, 40]
            };
            if done || Instant::now() >= deadline {
                break;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }

        let applied = state.lock().unwrap().applied_fan_speeds.clone();
        assert_eq!(applied, vec![40, 100, 40]);

        worker.shutdown().await.unwrap();
    }

    #[test]
    fn fan_loop_failsafe_falls_back_to_fan_auto_when_manual_100_fails() {
        let (mut mock, state) = MockGpuBackend::new();
        let mut curve = ActiveFanCurve {
            config: test_curve_profile(4).fan_curve,
            last_applied_temp_c: 50,
            last_speed_percent: 40,
            consecutive_temp_errors: 0,
            failsafe_active: false,
            failsafe_auto_fallback: false,
            double_fail_backoff_ticks: 0,
            double_fail_wait_ticks: 0,
        };
        {
            let mut st = state.lock().unwrap();
            st.fan_manual = true;
            st.fail_fan_manual = true;
            st.temp_sequence = VecDeque::from([
                Err(String::from("err 1")),
                Err(String::from("err 2")),
                Err(String::from("err 3")),
                Err(String::from("err 4")),
                Err(String::from("err 5")),
                Err(String::from("err 6")),
            ]);
        }

        for _ in 0..6 {
            step_fan_curve(&mut mock, "fan-curve-test", &mut curve);
        }

        {
            let st = state.lock().unwrap();
            assert!(curve.failsafe_active);
            assert!(curve.failsafe_auto_fallback);
            // Mesmo com 6 erros consecutivos, nao dispara tempestade a cada 1s
            assert_eq!(st.fan_auto_calls, 1);
            assert!(!st.fan_manual);
        }

        // Ao recuperar temperatura valida, limpa ambos os flags e reaplica a curva
        {
            let mut st = state.lock().unwrap();
            st.fail_fan_manual = false;
            st.temp_sequence.push_back(Ok(60));
        }
        step_fan_curve(&mut mock, "fan-curve-test", &mut curve);
        assert!(!curve.failsafe_active);
        assert!(!curve.failsafe_auto_fallback);
        assert_eq!(state.lock().unwrap().applied_fan_speeds.last(), Some(&50));
    }

    #[tokio::test]
    async fn fan_loop_executes_without_starvation_under_continuous_telemetry_flood() {
        let (mock, state) = MockGpuBackend::new();
        {
            let mut st = state.lock().unwrap();
            st.temp_c = 50;
        }

        let worker = HardwareWorkerHandle::spawn_with_interval(mock, Duration::from_millis(15));
        worker.apply_profile(test_curve_profile(4)).await.unwrap();
        assert_eq!(state.lock().unwrap().applied_fan_speeds, vec![40]);

        // Eleva temperatura para faixa critica (>= 85 C) e satura a fila com rajadas
        // continuas de pedidos de leitura de telemetria.
        state.lock().unwrap().temp_c = 88;
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop_flag = Arc::clone(&stop);
        let flood_worker = worker.clone();
        let flood_task = tokio::spawn(async move {
            while !stop_flag.load(std::sync::atomic::Ordering::Relaxed) {
                let _ = flood_worker.read_telemetry("fan-curve-test", 0).await;
            }
        });

        let deadline = Instant::now() + Duration::from_secs(2);
        let mut reached_100 = false;
        while Instant::now() < deadline {
            if state.lock().unwrap().applied_fan_speeds.last() == Some(&100) {
                reached_100 = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let _ = flood_task.await;
        assert!(
            reached_100,
            "step_fan_curve deve executar no prazo e atingir 100% mesmo sob rajada de telemetria"
        );

        worker.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn fan_loop_avoids_flapping_when_temperature_oscillates_within_hysteresis_band() {
        let (mock, state) = MockGpuBackend::new();
        {
            let mut st = state.lock().unwrap();
            // Aplica 50 C (40%), sobe para 70 C (70%), e oscila dentro da banda de 4 C
            // (69, 67, 68, 67, 70, 68, 67, 69): nenhuma nova escrita deve ocorrer.
            st.temp_sequence = VecDeque::from([
                Ok(50),
                Ok(70),
                Ok(69),
                Ok(67),
                Ok(68),
                Ok(67),
                Ok(70),
                Ok(68),
                Ok(67),
                Ok(69),
            ]);
        }

        let worker = HardwareWorkerHandle::spawn_with_interval(mock, Duration::from_millis(15));
        worker.apply_profile(test_curve_profile(4)).await.unwrap();

        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let done = state.lock().unwrap().temp_sequence.is_empty();
            if done || Instant::now() >= deadline {
                break;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
        // Aguarda mais 1 tick para garantir que nenhum ajuste espurio ocorra com 69 C estavel.
        tokio::time::sleep(Duration::from_millis(35)).await;

        let applied = state.lock().unwrap().applied_fan_speeds.clone();
        assert_eq!(applied, vec![40, 70]);

        worker.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn apply_vf_curve_accepts_monotonic_flattened_and_rejects_invalid() {
        let (mock, state) = MockGpuBackend::new();
        let worker = HardwareWorkerHandle::spawn_with_interval(mock, Duration::from_secs(60));

        // Curva achatada monotonica valida: 1200 <= 1300 <= 1400 <= 1400 kHz
        let mut flattened = BTreeMap::new();
        flattened.insert(0, 0);
        flattened.insert(1, 0);
        flattened.insert(2, 0);
        flattened.insert(3, -100_000);

        let res = worker.apply_vf_curve(flattened.clone()).await;
        assert!(
            res.is_ok(),
            "esperado Ok(()) para curva achatada monotonica valida, obtido: {res:?}"
        );
        assert_eq!(state.lock().unwrap().applied_vf_offsets, flattened);

        // Offset fora dos limites seguros deve ser rejeitado
        let mut out_of_range = BTreeMap::new();
        out_of_range.insert(2, VF_POINT_OFFSET_MAX_KHZ + 1);
        let err = worker.apply_vf_curve(out_of_range).await.unwrap_err();
        assert!(
            matches!(err, HwError::NvApi(NvApiError::OffsetOutOfRange { .. })),
            "esperado OffsetOutOfRange, obtido: {err:?}"
        );

        let mut too_low = BTreeMap::new();
        too_low.insert(2, VF_POINT_OFFSET_MIN_KHZ - 1);
        let err = worker.apply_vf_curve(too_low).await.unwrap_err();
        assert!(
            matches!(err, HwError::NvApi(NvApiError::OffsetOutOfRange { .. })),
            "esperado OffsetOutOfRange, obtido: {err:?}"
        );

        // Curva nao monotonica deve ser rejeitada (1400 -> 1300 kHz)
        let mut non_mono = BTreeMap::new();
        non_mono.insert(2, 0);
        non_mono.insert(3, -200_000);
        let err = worker.apply_vf_curve(non_mono).await.unwrap_err();
        assert!(
            matches!(
                err,
                HwError::NonMonotonicVfCurve {
                    index: 3,
                    prev_index: 2,
                    prev_freq_khz: 1_400_000,
                    freq_khz: 1_300_000,
                }
            ),
            "esperado NonMonotonicVfCurve, obtido: {err:?}"
        );
        // Curva achatada valida permanece intacta
        assert_eq!(state.lock().unwrap().applied_vf_offsets, flattened);

        worker.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn apply_profile_vf_curve_rolls_back_vf_offsets_on_mem_failure() {
        let (mock, state) = MockGpuBackend::new();
        let worker = HardwareWorkerHandle::spawn_with_interval(mock, Duration::from_secs(60));

        let mut prior = BTreeMap::new();
        prior.insert(0, 0);
        prior.insert(1, 0);
        prior.insert(2, 0);
        prior.insert(3, -50_000);
        worker.apply_vf_curve(prior.clone()).await.unwrap();
        assert_eq!(state.lock().unwrap().applied_vf_offsets, prior);

        state.lock().unwrap().fail_mem_offset = true;

        let mut candidate = GpuProfile::stock_default();
        candidate.name = String::from("vf-rollback-test");
        candidate.core.mode = CoreMode::NvApiVfCurve;
        candidate.core.point_offsets_khz.insert(0, 0);
        candidate.core.point_offsets_khz.insert(1, 0);
        candidate.core.point_offsets_khz.insert(2, 0);
        candidate.core.point_offsets_khz.insert(3, -100_000);
        candidate.mem_offset_mhz = 250;

        let err = worker.apply_profile(candidate).await.unwrap_err();
        assert!(matches!(err, HwError::Nvml(_)));
        assert_eq!(
            state.lock().unwrap().applied_vf_offsets,
            prior,
            "rollback deve restaurar offsets V/F anteriores"
        );

        worker.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn apply_vf_curve_propagates_rollback_failed() {
        let (mock, state) = MockGpuBackend::new();
        state.lock().unwrap().fail_vf_rollback = true;
        let worker = HardwareWorkerHandle::spawn_with_interval(mock, Duration::from_secs(60));

        let mut valid = BTreeMap::new();
        valid.insert(0, 0);
        valid.insert(1, 0);
        valid.insert(2, 0);
        valid.insert(3, -100_000);

        let err = worker.apply_vf_curve(valid).await.unwrap_err();
        assert!(
            matches!(err, HwError::RollbackFailed { .. }),
            "esperado HwError::RollbackFailed, obtido: {err:?}"
        );

        worker.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn apply_vf_curve_resets_nvml_core_offset_atomically_and_rolls_back_on_error() {
        let (mock, state) = MockGpuBackend::new();
        {
            state.lock().unwrap().core_offset_mhz = 210;
        }
        let worker = HardwareWorkerHandle::spawn_with_interval(mock, Duration::from_secs(60));

        // Falha na escrita V/F deve preservar core_offset_mhz = +210 via rollback
        {
            state.lock().unwrap().fail_vf_rollback = false;
        }
        let mut non_mono = BTreeMap::new();
        non_mono.insert(2, 0);
        non_mono.insert(3, -200_000);
        let err = worker.apply_vf_curve(non_mono).await.unwrap_err();
        assert!(matches!(err, HwError::NonMonotonicVfCurve { .. }));
        {
            let st = state.lock().unwrap();
            assert_eq!(st.core_offset_mhz, 210);
            assert_eq!(st.last_restored_temp_limit_c, Some(0));
            assert!(!st.call_order.contains(&"set_temp_limit_c"));
        }

        // Aplicacao V/F valida deve zerar core_offset_mhz para nao conflitar no GP106
        let mut valid = BTreeMap::new();
        valid.insert(2, 0);
        valid.insert(3, -100_000);
        worker.apply_vf_curve(valid.clone()).await.unwrap();
        assert_eq!(state.lock().unwrap().core_offset_mhz, 0);
        assert_eq!(state.lock().unwrap().applied_vf_offsets, valid);

        worker.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn consecutive_fan_curve_and_manual_applies_preserve_telemetry_and_run_autonomously() {
        let (mock, state) = MockGpuBackend::new();
        let worker = HardwareWorkerHandle::spawn_with_interval(mock, Duration::from_millis(20));

        // 1a aplicacao: Curva 1 (intervalo 500ms)
        let mut p1 = test_curve_profile(3);
        p1.fan_curve.points[0].speed_percent = 42;
        p1.fan_update_interval_ms = 500;
        worker.apply_profile(p1.clone()).await.unwrap();

        let t1 = worker.read_telemetry("p1", 0).await.unwrap();
        assert_eq!(t1.fan_control_policy, FanMode::Curve);
        assert_eq!(t1.active_fan_curve, p1.fan_curve);
        assert_eq!(t1.fan_update_interval_ms, 500);

        // 2a aplicacao consecutiva: Curva 2 (intervalo 2000ms)
        let mut p2 = test_curve_profile(4);
        p2.fan_curve.points[0].speed_percent = 55;
        p2.fan_update_interval_ms = 2000;
        worker.apply_profile(p2.clone()).await.unwrap();

        let t2 = worker.read_telemetry("p2", 0).await.unwrap();
        assert_eq!(t2.fan_control_policy, FanMode::Curve);
        assert_eq!(t2.active_fan_curve, p2.fan_curve);
        assert_eq!(t2.fan_update_interval_ms, 2000);

        // 3a aplicacao: Manual 72% mesmo com tacometro ainda em 35%
        let mut p3 = GpuProfile::stock_default();
        p3.fan.mode = FanMode::Manual;
        p3.fan.speed_percent = 72;
        worker.apply_profile(p3).await.unwrap();

        let t3 = worker.read_telemetry("p3", 0).await.unwrap();
        assert_eq!(t3.fan_control_policy, FanMode::Manual);
        assert_eq!(t3.fan_target_speed_percent, 72);
        assert_eq!(t3.active_fan_curve, p2.fan_curve);

        // 4a aplicacao: volta para Curva 3
        let mut p4 = test_curve_profile(2);
        p4.fan_curve.points[1].speed_percent = 68;
        p4.fan_update_interval_ms = 1000;
        worker.apply_profile(p4.clone()).await.unwrap();
        let t4 = worker.read_telemetry("p4", 0).await.unwrap();
        assert_eq!(t4.fan_control_policy, FanMode::Curve);
        assert_eq!(t4.active_fan_curve, p4.fan_curve);
        assert!(!state.lock().unwrap().applied_fan_speeds.is_empty());

        worker.shutdown().await.unwrap();
    }

    #[test]
    fn fan_loop_double_failsafe_failure_uses_backoff_and_recovers() {
        let (mut mock, state) = MockGpuBackend::new();
        let mut curve = ActiveFanCurve {
            config: test_curve_profile(4).fan_curve,
            last_applied_temp_c: 50,
            last_speed_percent: 40,
            consecutive_temp_errors: 0,
            failsafe_active: false,
            failsafe_auto_fallback: false,
            double_fail_backoff_ticks: 0,
            double_fail_wait_ticks: 0,
        };
        {
            let mut st = state.lock().unwrap();
            st.fan_manual = true;
            st.fail_fan_manual = true;
            st.fail_fan_auto = true;
            for i in 1..=10 {
                st.temp_sequence.push_back(Err(format!("err {i}")));
            }
        }

        for _ in 0..10 {
            step_fan_curve(&mut mock, "fan-curve-test", &mut curve);
        }

        // Em 10 erros (limiar=3, depois ticks 4..10 = 7 ticks com backoff 1,2,4), nao espama
        // todo tick nem desiste permanentemente: tenta mais de 1 vez e menos de 7 vezes.
        let auto_calls = state.lock().unwrap().fan_auto_calls;
        assert!(
            (2..=4).contains(&auto_calls),
            "esperado backoff exponencial (2..=4 tentativas), obtido {auto_calls}"
        );

        // Recuperacao quando sensor e fan voltam ao normal
        {
            let mut st = state.lock().unwrap();
            st.fail_fan_manual = false;
            st.fail_fan_auto = false;
            st.temp_sequence.push_back(Ok(60));
        }
        step_fan_curve(&mut mock, "fan-curve-test", &mut curve);
        assert_eq!(curve.double_fail_backoff_ticks, 0);
        assert_eq!(state.lock().unwrap().applied_fan_speeds.last(), Some(&50));
    }

    #[tokio::test]
    async fn apply_profile_sets_temp_limit_and_rolls_back_on_error() {
        let (mock, state) = MockGpuBackend::new();
        let worker = HardwareWorkerHandle::spawn_with_interval(mock, Duration::from_millis(50));

        // 1. Rejeita Temp Limit acima do limite da VBIOS (94 > 92) sem mutar hardware
        let mut over_max = GpuProfile::stock_default();
        over_max.name = String::from("hot");
        over_max.temp_limit_c = 94;
        let err = worker.apply_profile(over_max).await.unwrap_err();
        assert!(
            matches!(err, HwError::TempLimitOutOfRange { .. }),
            "got {err}"
        );
        assert_eq!(state.lock().unwrap().temp_limit_c, 83);

        // 2. Aplica Temp Limit valido (+2 C = 85 C)
        let mut p_ok = GpuProfile::stock_default();
        p_ok.name = String::from("temp85");
        p_ok.temp_limit_c = 85;
        p_ok.core.offset_mhz = 50;
        p_ok.mem_offset_mhz = 50;
        worker.apply_profile(p_ok).await.unwrap();
        let tel = worker.read_telemetry("temp85", 0).await.unwrap();
        assert_eq!(tel.temp_limit_c, 85);
        assert_eq!(tel.temp_min_limit_c, 60);
        assert_eq!(tel.temp_max_limit_c, 92);

        // 3. Falha em mem_offset reverte temp_limit_c atomicamente para 85 C
        state.lock().unwrap().fail_mem_offset = true;
        let mut p_fail = GpuProfile::stock_default();
        p_fail.name = String::from("fail_rb");
        p_fail.temp_limit_c = 81;
        p_fail.mem_offset_mhz = 100;
        assert!(worker.apply_profile(p_fail).await.is_err());
        assert_eq!(state.lock().unwrap().temp_limit_c, 85);
        state.lock().unwrap().fail_mem_offset = false;

        // 4. Reset to stock restaura temp_limit_c para 83 C
        worker.reset_to_stock().await.unwrap();
        assert_eq!(state.lock().unwrap().temp_limit_c, 83);

        worker.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn apply_profile_skips_temp_write_when_snapshot_is_unavailable() {
        let (mock, state) = MockGpuBackend::new();
        {
            let mut st = state.lock().unwrap();
            st.limits.temp_default_c = 85;
            st.temp_snapshot_unavailable = true;
            st.fail_mem_offset = true;
        }
        let worker = HardwareWorkerHandle::spawn_with_interval(mock, Duration::from_secs(60));
        let mut profile = GpuProfile::stock_default();
        profile.mem_offset_mhz = 100;

        assert!(worker.apply_profile(profile).await.is_err());
        {
            let st = state.lock().unwrap();
            assert_eq!(st.temp_limit_c, 83);
            assert!(!st.call_order.contains(&"set_temp_limit_c"));
        }
        worker.shutdown().await.unwrap();

        let (mock, state) = MockGpuBackend::new();
        state.lock().unwrap().temp_snapshot_unavailable = true;
        let worker = HardwareWorkerHandle::spawn_with_interval(mock, Duration::from_secs(60));
        let mut explicit_temp = GpuProfile::stock_default();
        explicit_temp.temp_limit_c = 84;

        assert!(matches!(
            worker.apply_profile(explicit_temp).await,
            Err(HwError::TempLimitUnsupported)
        ));
        assert_eq!(state.lock().unwrap().write_calls, 0);

        worker.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn apply_profile_ignores_unsupported_default_temp_write() {
        let (mock, state) = MockGpuBackend::new();
        state.lock().unwrap().temp_limit_unsupported = true;
        let worker = HardwareWorkerHandle::spawn_with_interval(mock, Duration::from_secs(60));
        let mut profile = GpuProfile::stock_default();
        profile.core.offset_mhz = 25;

        worker.apply_profile(profile).await.unwrap();
        {
            let st = state.lock().unwrap();
            assert_eq!(st.temp_limit_c, 83);
            assert_eq!(st.core_offset_mhz, 25);
        }
        worker.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn apply_profile_switching_from_nvml_offset_to_vf_flatten_succeeds_and_rolls_back_cleanly(
    ) {
        let (mock, state) = MockGpuBackend::new();
        {
            let mut st = state.lock().unwrap();
            st.core_offset_mhz = 50;
            st.mem_offset_mhz = 100;
            st.fail_mem_offset = true;
        }
        let worker = HardwareWorkerHandle::spawn_with_interval(mock, Duration::from_secs(60));

        // Perfil NvApiVfCurve que achata pontos >= 2 para 1_340_000 kHz sem mencionar indices 0..=1.
        // Com NVML +50 MHz ativo antes de zerar, ponto 1 tem efetivo 1_350_000 > 1_340_000.
        let mut vf_flatten = GpuProfile::stock_default();
        vf_flatten.name = String::from("vf-flatten-50");
        vf_flatten.core.mode = CoreMode::NvApiVfCurve;
        vf_flatten.core.offset_mhz = 0;
        vf_flatten.core.point_offsets_khz.insert(2, -60_000);
        vf_flatten.core.point_offsets_khz.insert(3, -160_000);
        vf_flatten.mem_offset_mhz = 200;

        // 1. Falha em mem_offset reverte +50 MHz NVML e limpa applied_vf_offsets sem poluir NvAPI
        let err = worker.apply_profile(vf_flatten.clone()).await.unwrap_err();
        assert!(matches!(err, HwError::Nvml(_)), "erro inesperado: {err:?}");
        {
            let st = state.lock().unwrap();
            assert_eq!(st.core_offset_mhz, 50);
            assert_eq!(st.mem_offset_mhz, 100);
            assert!(
                st.applied_vf_offsets.is_empty(),
                "rollback deve limpar offsets V/F antes de restaurar NVML +50: {:?}",
                st.applied_vf_offsets
            );
        }

        // 2. Com mem_offset habilitado, transicao +50 MHz -> NvApiVfCurve (sem pontos 0..=1) tem sucesso
        state.lock().unwrap().fail_mem_offset = false;
        worker.apply_profile(vf_flatten).await.unwrap();
        {
            let st = state.lock().unwrap();
            assert_eq!(st.core_offset_mhz, 0);
            assert_eq!(st.mem_offset_mhz, 200);
            assert_eq!(
                st.applied_vf_offsets,
                BTreeMap::from([(2u8, -60_000i32), (3u8, -160_000i32)])
            );
        }
        let curve = worker.read_vf_curve().await.unwrap();
        assert_eq!(curve.points[0].offset_khz, 0);
        assert_eq!(curve.points[1].offset_khz, 0);
        assert_eq!(curve.points[2].offset_khz, -60_000);
        assert_eq!(curve.points[3].offset_khz, -160_000);

        // 3. Troca entre dois perfis NvApiVfCurve deve limpar pontos antigos fora do novo mapa
        let mut vf_prev = GpuProfile::stock_default();
        vf_prev.name = String::from("vf-prev");
        vf_prev.core.mode = CoreMode::NvApiVfCurve;
        vf_prev.core.offset_mhz = 0;
        vf_prev.core.point_offsets_khz.insert(0, 25_000);
        vf_prev.core.point_offsets_khz.insert(1, 200_000);
        vf_prev.core.point_offsets_khz.insert(2, 100_000);
        vf_prev.core.point_offsets_khz.insert(3, 0);
        worker.apply_profile(vf_prev).await.unwrap();

        let mut vf_next = GpuProfile::stock_default();
        vf_next.name = String::from("vf-next");
        vf_next.core.mode = CoreMode::NvApiVfCurve;
        vf_next.core.offset_mhz = 0;
        vf_next.core.point_offsets_khz.insert(2, 0);
        vf_next.core.point_offsets_khz.insert(3, -100_000);
        worker.apply_profile(vf_next).await.unwrap();
        {
            let st = state.lock().unwrap();
            assert_eq!(
                st.applied_vf_offsets,
                BTreeMap::from([(2u8, 0i32), (3u8, -100_000i32)])
            );
        }

        worker.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn vf_curve_snaps_pascal_sub_1mhz_rounding_jitter_and_still_rejects_real_dips() {
        let (mock, state) = MockGpuBackend::new();
        {
            let mut st = state.lock().unwrap();
            st.core_offset_mhz = 50;
            st.custom_vf_base_points = Some(vec![
                (45u8, 831_250u32, 1_683_500u32),
                (55u8, 893_750u32, 1_822_500u32),
                (56u8, 900_000u32, 1_835_000u32),
            ]);
        }
        let worker = HardwareWorkerHandle::spawn_with_interval(mock, Duration::from_secs(60));

        // 1. Caso real Pascal (GTX 1060 6GB): +50 MHz -> 0 MHz muda delta 55->56 de 13.0 para 12.5 MHz.
        //    idx=45: 1_683_500 + 0 = 1_683_500
        //    idx=55: 1_822_500 - 126_500 = 1_696_000
        //    idx=56: 1_835_000 - 139_500 = 1_695_500 (deficit 500 kHz -> snap para -139_000 -> 1_696_000)
        let mut profile_500 = GpuProfile::stock_default();
        profile_500.name = String::from("pascal-jitter-500");
        profile_500.core.mode = CoreMode::NvApiVfCurve;
        profile_500.core.offset_mhz = 0;
        profile_500.core.point_offsets_khz.insert(45, 0);
        profile_500.core.point_offsets_khz.insert(55, -126_500);
        profile_500.core.point_offsets_khz.insert(56, -139_500);

        worker.apply_profile(profile_500).await.unwrap();
        {
            let st = state.lock().unwrap();
            assert_eq!(st.core_offset_mhz, 0);
            assert_eq!(st.applied_vf_offsets.get(&45), Some(&0));
            assert_eq!(st.applied_vf_offsets.get(&55), Some(&-126_500));
            assert_eq!(st.applied_vf_offsets.get(&56), Some(&-139_000));
        }

        // 2. Mesmo caso via apply_vf_curve (clear_unmentioned = false) com deficit exato == 1_000 kHz
        //    idx=56: 1_835_000 - 140_000 = 1_695_000 (deficit 1_000 -> snap para -139_000 -> 1_696_000)
        let mut curve_1000 = BTreeMap::new();
        curve_1000.insert(45, 0);
        curve_1000.insert(55, -126_500);
        curve_1000.insert(56, -140_000);
        worker.apply_vf_curve(curve_1000).await.unwrap();
        assert_eq!(
            state.lock().unwrap().applied_vf_offsets.get(&56),
            Some(&-139_000)
        );

        // 3. Deficit == 1_500 kHz (> 1_000 kHz) deve ser estritamente rejeitado
        let mut curve_1500 = BTreeMap::new();
        curve_1500.insert(45, 0);
        curve_1500.insert(55, -126_500);
        curve_1500.insert(56, -140_500);
        let err = worker.apply_vf_curve(curve_1500).await.unwrap_err();
        assert!(
            matches!(
                err,
                HwError::NonMonotonicVfCurve {
                    index: 56,
                    prev_index: 55,
                    prev_freq_khz: 1_696_000,
                    freq_khz: 1_694_500,
                }
            ),
            "esperado NonMonotonicVfCurve para queda de 1_500 kHz, obtido: {err:?}"
        );

        // 4. Queda real de 12_500 kHz (1 bin Pascal inteiro) deve ser estritamente rejeitada
        let mut profile_12500 = GpuProfile::stock_default();
        profile_12500.name = String::from("real-dip-12500");
        profile_12500.core.mode = CoreMode::NvApiVfCurve;
        profile_12500.core.offset_mhz = 0;
        profile_12500.core.point_offsets_khz.insert(45, 0);
        profile_12500.core.point_offsets_khz.insert(55, -126_500);
        profile_12500.core.point_offsets_khz.insert(56, -151_500);
        let err = worker.apply_profile(profile_12500).await.unwrap_err();
        assert!(
            matches!(
                err,
                HwError::NonMonotonicVfCurve {
                    index: 56,
                    prev_index: 55,
                    prev_freq_khz: 1_696_000,
                    freq_khz: 1_683_500,
                }
            ),
            "esperado NonMonotonicVfCurve para queda de 12_500 kHz, obtido: {err:?}"
        );

        // 5. Ponto omitido causando queda <= 1_000 kHz deve ser rejeitado (sem mutar ponto nao citado)
        {
            let mut st = state.lock().unwrap();
            st.applied_vf_offsets.clear();
            st.custom_vf_base_points = Some(vec![
                (45u8, 831_250u32, 1_683_500u32),
                (55u8, 893_750u32, 1_696_000u32),
                (56u8, 900_000u32, 1_695_500u32),
            ]);
        }
        let mut omitted_curve = BTreeMap::new();
        omitted_curve.insert(45, 0);
        omitted_curve.insert(55, 0);
        let err = worker
            .apply_vf_curve(omitted_curve.clone())
            .await
            .unwrap_err();
        assert!(
            matches!(
                err,
                HwError::NonMonotonicVfCurve {
                    index: 56,
                    prev_index: 55,
                    prev_freq_khz: 1_696_000,
                    freq_khz: 1_695_500,
                }
            ),
            "esperado NonMonotonicVfCurve para ponto omitido em apply_vf_curve, obtido: {err:?}"
        );

        let mut omitted_profile = GpuProfile::stock_default();
        omitted_profile.name = String::from("omitted-dip-500");
        omitted_profile.core.mode = CoreMode::NvApiVfCurve;
        omitted_profile.core.offset_mhz = 0;
        omitted_profile.core.point_offsets_khz = omitted_curve;
        let err = worker.apply_profile(omitted_profile).await.unwrap_err();
        assert!(
            matches!(
                err,
                HwError::NonMonotonicVfCurve {
                    index: 56,
                    prev_index: 55,
                    prev_freq_khz: 1_696_000,
                    freq_khz: 1_695_500,
                }
            ),
            "esperado NonMonotonicVfCurve para ponto omitido em apply_profile, obtido: {err:?}"
        );

        worker.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn apply_profile_writes_nvapi_vf_curve_after_nvml_setters_and_skips_redundant_reset() {
        let (mock, state) = MockGpuBackend::new();
        {
            let mut st = state.lock().unwrap();
            st.core_offset_mhz = 0;
            st.mem_offset_wipes_vf = true;
            st.applied_vf_offsets.clear();
        }
        let worker = HardwareWorkerHandle::spawn_with_interval(mock, Duration::from_secs(60));

        // 1. Com mem_offset_wipes_vf = true e applied_vf_offsets inicialmente vazio,
        //    NvApiVfCurve deve rodar APOS set_mem_offset_mhz e set_fan_manual, e sem reset redundante.
        let mut profile = test_curve_profile(4);
        profile.name = String::from("vf-pascal-580xx");
        profile.power_limit_mw = 130_000;
        profile.temp_limit_c = 84;
        profile.mem_offset_mhz = 50;
        profile.core.mode = CoreMode::NvApiVfCurve;
        profile.core.offset_mhz = 0;
        profile.core.point_offsets_khz = BTreeMap::from([(2u8, -60_000i32), (3u8, -160_000i32)]);

        worker.apply_profile(profile).await.unwrap();
        {
            let st = state.lock().unwrap();
            assert_eq!(
                st.applied_vf_offsets,
                BTreeMap::from([(2u8, -60_000i32), (3u8, -160_000i32)]),
                "offsets V/F nao podem ser apagados por set_mem_offset_mhz no driver 580xx"
            );
            assert!(
                !st.call_order.contains(&"reset_vf_point_offsets"),
                "nao deve chamar reset_vf_point_offsets quando nao ha pontos antigos fora do mapa: {:?}",
                st.call_order
            );
            let mem_pos = st
                .call_order
                .iter()
                .position(|&c| c == "set_mem_offset_mhz")
                .expect("set_mem_offset_mhz deve ser chamado");
            let fan_pos = st
                .call_order
                .iter()
                .position(|&c| c == "set_fan_manual")
                .expect("set_fan_manual deve ser chamado");
            let apply_pos = st
                .call_order
                .iter()
                .position(|&c| c == "apply_vf_point_offsets")
                .expect("apply_vf_point_offsets deve ser chamado");
            assert!(
                apply_pos > mem_pos && apply_pos > fan_pos,
                "apply_vf_point_offsets ({apply_pos}) deve ocorrer apos set_mem_offset_mhz ({mem_pos}) e set_fan_manual ({fan_pos}): {:?}",
                st.call_order
            );
        }

        // 2. Com ponto antigo 0 => 25_000 fora do novo mapa, deve chamar reset_vf_point_offsets
        //    antes de apply_vf_point_offsets e limpar o ponto 0.
        {
            let mut st = state.lock().unwrap();
            st.mem_offset_wipes_vf = false;
            st.applied_vf_offsets = BTreeMap::from([(0u8, 25_000i32)]);
            st.call_order.clear();
        }
        let mut next_profile = test_curve_profile(4);
        next_profile.name = String::from("vf-pascal-replace");
        next_profile.power_limit_mw = 130_000;
        next_profile.temp_limit_c = 84;
        next_profile.mem_offset_mhz = 50;
        next_profile.core.mode = CoreMode::NvApiVfCurve;
        next_profile.core.offset_mhz = 0;
        next_profile.core.point_offsets_khz = BTreeMap::from([(2u8, 0i32), (3u8, -100_000i32)]);

        worker.apply_profile(next_profile).await.unwrap();
        {
            let st = state.lock().unwrap();
            assert!(!st.applied_vf_offsets.contains_key(&0));
            assert_eq!(
                st.applied_vf_offsets,
                BTreeMap::from([(2u8, 0i32), (3u8, -100_000i32)])
            );
            let mem_pos = st
                .call_order
                .iter()
                .position(|&c| c == "set_mem_offset_mhz")
                .expect("set_mem_offset_mhz deve ser chamado");
            let fan_pos = st
                .call_order
                .iter()
                .position(|&c| c == "set_fan_manual")
                .expect("set_fan_manual deve ser chamado");
            let reset_pos = st
                .call_order
                .iter()
                .position(|&c| c == "reset_vf_point_offsets")
                .expect("reset_vf_point_offsets deve ser chamado para limpar ponto antigo 0");
            let apply_pos = st
                .call_order
                .iter()
                .position(|&c| c == "apply_vf_point_offsets")
                .expect("apply_vf_point_offsets deve ser chamado");
            assert!(
                reset_pos > mem_pos && reset_pos > fan_pos && apply_pos > reset_pos,
                "ordem esperada: NVML ({mem_pos}, {fan_pos}) -> reset ({reset_pos}) -> apply ({apply_pos}): {:?}",
                st.call_order
            );
        }

        worker.shutdown().await.unwrap();
    }

    type QaVfCurveFixture = (Vec<(u8, u32, u32)>, BTreeMap<u8, i32>);

    fn qa_perfil_b_42c_fixture() -> QaVfCurveFixture {
        let mut base_points: Vec<(u8, u32, u32)> = Vec::with_capacity(80);
        let mut offsets: BTreeMap<u8, i32> = BTreeMap::new();

        for i in 0u8..=43u8 {
            let voltage_uv = 600_000u32 + u32::from(i) * 6_250u32;
            let base_khz = 1_120_500u32 + u32::from(i) * 12_500u32;
            base_points.push((i, voltage_uv, base_khz));
            offsets.insert(i, 12_500);
        }

        // Pontos reais 44..=79 da GTX 1060 6GB a 42 C com qa_perfil_b.toml (drift termico).
        let tail: &[(u8, u32, i32)] = &[
            (44, 1_670_500, 12_500),   // eff 1_683_000
            (45, 1_695_500, 12_500),   // eff 1_708_000 (ancora do plato)
            (46, 1_708_500, -500),     // eff 1_708_000
            (47, 1_721_000, -13_000),  // eff 1_708_000
            (48, 1_746_500, -25_500),  // eff 1_721_000 (+1 bin)
            (49, 1_759_000, -38_500),  // eff 1_720_500 (+1 bin)
            (50, 1_771_500, -63_500),  // eff 1_708_000 (queda de 12.5 MHz)
            (51, 1_784_000, -76_000),  // eff 1_708_000
            (52, 1_796_500, -88_500),  // eff 1_708_000
            (53, 1_809_000, -101_000), // eff 1_708_000
            (54, 1_822_000, -114_000), // eff 1_708_000
            (55, 1_835_000, -114_500), // eff 1_720_500 (+1 bin)
            (56, 1_847_500, -127_000), // eff 1_720_500 (+1 bin)
            (57, 1_860_000, -139_500), // eff 1_720_500 (+1 bin)
            (58, 1_860_000, -152_000), // eff 1_708_000
            (59, 1_872_500, -164_500), // eff 1_708_000
            (60, 1_885_000, -164_500), // eff 1_720_500 (+1 bin)
            (61, 1_885_000, -177_000), // eff 1_708_000
            (62, 1_910_500, -190_000), // eff 1_720_500 (+1 bin)
            (63, 1_910_500, -190_000), // eff 1_720_500 (+1 bin)
            (64, 1_911_000, -190_000), // eff 1_721_000 (+1 bin)
        ];
        for &(idx, base_khz, off_khz) in tail {
            let voltage_uv = 600_000u32 + u32::from(idx) * 6_250u32;
            base_points.push((idx, voltage_uv, base_khz));
            offsets.insert(idx, off_khz);
        }
        for idx in 65u8..=79u8 {
            let voltage_uv = 600_000u32 + u32::from(idx) * 6_250u32;
            base_points.push((idx, voltage_uv, 1_911_000));
            offsets.insert(idx, -203_000);
        }

        (base_points, offsets)
    }

    #[tokio::test]
    async fn apply_profile_stabilizes_pascal_thermal_drift_in_flatline_only() {
        let (base_points, offsets) = qa_perfil_b_42c_fixture();
        let (mock, state) = MockGpuBackend::new();
        {
            let mut st = state.lock().unwrap();
            st.core_offset_mhz = 0;
            st.custom_vf_base_points = Some(base_points.clone());
        }
        let worker = HardwareWorkerHandle::spawn_with_interval(mock, Duration::from_secs(60));

        // 1. Cenario real qa_perfil_b a 42 C: estabiliza o plato 45..=79 em 1_708_000 kHz
        //    (nunca eleva pontos acima do plato e mantem 0..=44 intactos em +12_500).
        let mut cold_profile = GpuProfile::stock_default();
        cold_profile.name = String::from("qa_perfil_b");
        cold_profile.core.mode = CoreMode::NvApiVfCurve;
        cold_profile.core.offset_mhz = 0;
        cold_profile.core.point_offsets_khz = offsets.clone();

        worker.apply_profile(cold_profile).await.unwrap();
        {
            let st = state.lock().unwrap();
            for i in 0u8..=44u8 {
                assert_eq!(
                    st.applied_vf_offsets.get(&i),
                    Some(&12_500),
                    "prefixo constante idx={i} deve permanecer em +12_500"
                );
            }
            assert_eq!(st.applied_vf_offsets.get(&45), Some(&12_500));
            assert_eq!(st.applied_vf_offsets.get(&48), Some(&-38_500));
            assert_eq!(st.applied_vf_offsets.get(&49), Some(&-51_000));
            assert_eq!(st.applied_vf_offsets.get(&50), Some(&-63_500));
            assert_eq!(st.applied_vf_offsets.get(&55), Some(&-127_000));
            assert_eq!(st.applied_vf_offsets.get(&56), Some(&-139_500));
            assert_eq!(st.applied_vf_offsets.get(&65), Some(&-203_000));
            for &(idx, _, base_khz) in &base_points[45..] {
                let off = st.applied_vf_offsets.get(&idx).copied().unwrap();
                let eff = i64::from(base_khz) + i64::from(off);
                assert_eq!(
                    eff, 1_708_000,
                    "ponto idx={idx} do plato deve ficar exatamente em 1_708_000 kHz"
                );
            }
        }

        // 2. Cenario GPU quente: parte do plato cai 2 bins (1_683_000 kHz);
        //    estabiliza todo o plato 45..=79 no menor eff (1_683_000 kHz, nunca acima).
        let mut hot_base = base_points.clone();
        for entry in &mut hot_base {
            if matches!(entry.0, 50..=52) {
                entry.2 -= 25_000;
            }
        }
        {
            let mut st = state.lock().unwrap();
            st.applied_vf_offsets.clear();
            st.custom_vf_base_points = Some(hot_base.clone());
        }
        let mut hot_profile = GpuProfile::stock_default();
        hot_profile.name = String::from("qa_perfil_b_hot");
        hot_profile.core.mode = CoreMode::NvApiVfCurve;
        hot_profile.core.offset_mhz = 0;
        hot_profile.core.point_offsets_khz = offsets.clone();

        worker.apply_profile(hot_profile).await.unwrap();
        {
            let st = state.lock().unwrap();
            assert_eq!(st.applied_vf_offsets.get(&44), Some(&12_500));
            for &(idx, _, base_khz) in &hot_base[45..] {
                let off = st.applied_vf_offsets.get(&idx).copied().unwrap();
                let eff = i64::from(base_khz) + i64::from(off);
                assert_eq!(
                    eff, 1_683_000,
                    "GPU quente: ponto idx={idx} deve ficar em min_eff=1_683_000 kHz"
                );
            }
        }

        // 3. apply_vf_curve (edicao ao vivo na UI) NAO pode estabilizar drift de 12.5 MHz.
        {
            let mut st = state.lock().unwrap();
            st.applied_vf_offsets.clear();
            st.custom_vf_base_points = Some(base_points.clone());
        }
        let err = worker.apply_vf_curve(offsets.clone()).await.unwrap_err();
        assert!(
            matches!(
                err,
                HwError::NonMonotonicVfCurve {
                    index: 50,
                    prev_index: 49,
                    ..
                }
            ),
            "apply_vf_curve deve rejeitar dip de 12.5 MHz mesmo em plato, obtido: {err:?}"
        );

        // 4. Queda real > 50_000 kHz no meio do plato deve ser rejeitada em apply_profile.
        let mut deep_dip_offsets = offsets.clone();
        deep_dip_offsets.insert(50, -163_500);
        let mut deep_dip_profile = GpuProfile::stock_default();
        deep_dip_profile.name = String::from("deep-dip");
        deep_dip_profile.core.mode = CoreMode::NvApiVfCurve;
        deep_dip_profile.core.offset_mhz = 0;
        deep_dip_profile.core.point_offsets_khz = deep_dip_offsets;
        let err = worker.apply_profile(deep_dip_profile).await.unwrap_err();
        assert!(
            matches!(err, HwError::NonMonotonicVfCurve { .. }),
            "queda > 50 MHz no plato deve ser rejeitada, obtido: {err:?}"
        );

        // 5a. Curva quebrada abaixo do plato: idx=44 elevado acima do plato (mesmo offset +12_500).
        let mut raised_44_base = base_points.clone();
        raised_44_base[44].2 = 1_721_000;
        {
            state.lock().unwrap().custom_vf_base_points = Some(raised_44_base);
        }
        let mut raised_44_profile = GpuProfile::stock_default();
        raised_44_profile.name = String::from("raised-44");
        raised_44_profile.core.mode = CoreMode::NvApiVfCurve;
        raised_44_profile.core.offset_mhz = 0;
        raised_44_profile.core.point_offsets_khz = offsets.clone();
        let err = worker.apply_profile(raised_44_profile).await.unwrap_err();
        assert!(
            matches!(
                err,
                HwError::NonMonotonicVfCurve {
                    index: 45,
                    prev_index: 44,
                    ..
                }
            ),
            "idx=44 elevado acima do plato deve ser rejeitado, obtido: {err:?}"
        );

        // 5b. Curva quebrada abaixo do plato: idx=2..3 nao-monotonicos.
        {
            state.lock().unwrap().custom_vf_base_points = Some(base_points.clone());
        }
        let mut broken_low_offsets = offsets.clone();
        broken_low_offsets.insert(3, -50_000);
        let mut broken_low_profile = GpuProfile::stock_default();
        broken_low_profile.name = String::from("broken-low");
        broken_low_profile.core.mode = CoreMode::NvApiVfCurve;
        broken_low_profile.core.offset_mhz = 0;
        broken_low_profile.core.point_offsets_khz = broken_low_offsets;
        let err = worker.apply_profile(broken_low_profile).await.unwrap_err();
        assert!(
            matches!(
                err,
                HwError::NonMonotonicVfCurve {
                    index: 3,
                    prev_index: 2,
                    ..
                }
            ),
            "nao-monotonicidade em idx=2..3 deve ser rejeitada, obtido: {err:?}"
        );

        // 6a. Plato curto (< 5 pontos) deve ser rejeitado.
        let short_base = vec![
            (47u8, 881_250u32, 1_721_000u32),
            (48u8, 887_500u32, 1_746_500u32),
            (49u8, 893_750u32, 1_759_000u32),
            (50u8, 900_000u32, 1_771_500u32),
        ];
        let short_offsets = BTreeMap::from([
            (47u8, -13_000i32),
            (48u8, -25_500i32),
            (49u8, -38_500i32),
            (50u8, -63_500i32),
        ]);
        {
            state.lock().unwrap().custom_vf_base_points = Some(short_base);
        }
        let mut short_profile = GpuProfile::stock_default();
        short_profile.name = String::from("short-plateau");
        short_profile.core.mode = CoreMode::NvApiVfCurve;
        short_profile.core.offset_mhz = 0;
        short_profile.core.point_offsets_khz = short_offsets;
        let err = worker.apply_profile(short_profile).await.unwrap_err();
        assert!(
            matches!(err, HwError::NonMonotonicVfCurve { .. }),
            "plato curto (< 5 pontos) deve ser rejeitado, obtido: {err:?}"
        );

        // 6b. Ponto intermediario omitido no mapa deve interromper a cauda e rejeitar o dip anterior.
        {
            state.lock().unwrap().custom_vf_base_points = Some(base_points);
        }
        let mut gap_offsets = offsets;
        gap_offsets.remove(&52);
        let mut gap_profile = GpuProfile::stock_default();
        gap_profile.name = String::from("gap-in-plateau");
        gap_profile.core.mode = CoreMode::NvApiVfCurve;
        gap_profile.core.offset_mhz = 0;
        gap_profile.core.point_offsets_khz = gap_offsets;
        let err = worker.apply_profile(gap_profile).await.unwrap_err();
        assert!(
            matches!(
                err,
                HwError::NonMonotonicVfCurve {
                    index: 50,
                    prev_index: 49,
                    ..
                }
            ),
            "ponto intermediario omitido deve impedir estabilizacao do dip anterior, obtido: {err:?}"
        );

        worker.shutdown().await.unwrap();
    }

    #[test]
    fn compute_fan_tick_interval_handles_short_long_clamped_and_non_curve_modes() {
        let short = Duration::from_millis(20);
        let boundary = Duration::from_millis(250);
        let normal = Duration::from_secs(1);

        // Intervalo curto (< 250ms) e sempre preservado em testes rapidos
        assert_eq!(
            compute_fan_tick_interval(FanMode::Curve, 2000, short),
            short
        );
        assert_eq!(
            compute_fan_tick_interval(FanMode::Manual, 500, short),
            short
        );
        assert_eq!(compute_fan_tick_interval(FanMode::Auto, 500, short), short);

        // Em tick_interval >= 250ms, Curve usa interval_ms normalizado/clampado
        assert_eq!(
            compute_fan_tick_interval(FanMode::Curve, 500, normal),
            Duration::from_millis(500)
        );
        assert_eq!(
            compute_fan_tick_interval(FanMode::Curve, 750, boundary),
            Duration::from_millis(750)
        );
        assert_eq!(
            compute_fan_tick_interval(FanMode::Curve, 0, normal),
            Duration::from_millis(u64::from(nvpanel_core::DEFAULT_FAN_UPDATE_INTERVAL_MS))
        );
        assert_eq!(
            compute_fan_tick_interval(FanMode::Curve, 100, normal),
            Duration::from_millis(250)
        );
        assert_eq!(
            compute_fan_tick_interval(FanMode::Curve, 50_000, normal),
            Duration::from_millis(10_000)
        );

        // Manual e Auto retornam sempre ao tick_interval base
        assert_eq!(
            compute_fan_tick_interval(FanMode::Manual, 2500, normal),
            normal
        );
        assert_eq!(
            compute_fan_tick_interval(FanMode::Auto, 2500, normal),
            normal
        );

        // WorkerFanState unifica atualizacao de active_tick_interval e next_tick
        let mut fan_state = WorkerFanState::new(normal);
        let mut curve_prof = test_curve_profile(4);
        curve_prof.fan_update_interval_ms = 500;
        fan_state.apply_profile(&curve_prof);
        assert_eq!(fan_state.active_tick_interval, Duration::from_millis(500));
        assert_eq!(fan_state.last_fan_interval_ms, 500);

        let mut auto_prof = GpuProfile::stock_default();
        auto_prof.fan.mode = FanMode::Auto;
        fan_state.apply_profile(&auto_prof);
        assert_eq!(fan_state.active_tick_interval, normal);

        let mut manual_prof = GpuProfile::stock_default();
        manual_prof.fan.mode = FanMode::Manual;
        manual_prof.fan.speed_percent = 65;
        fan_state.apply_profile(&manual_prof);
        assert_eq!(fan_state.active_tick_interval, normal);
        assert_eq!(fan_state.last_manual_fan_speed, Some(65));
    }

    #[tokio::test]
    async fn reapply_after_resume_unifies_fan_tick_interval_and_next_tick_scheduling() {
        // (a) Intervalo curto (< 250ms) preservado apos reapply_after_resume
        {
            let (mock, state) = MockGpuBackend::new();
            state.lock().unwrap().temp_sequence = VecDeque::from([Ok(50), Ok(70)]);
            let worker = HardwareWorkerHandle::spawn_with_interval(mock, Duration::from_millis(15));

            let mut curve = test_curve_profile(4);
            curve.fan_update_interval_ms = 5000;
            worker.reapply_after_resume(curve).await.unwrap();

            let deadline = Instant::now() + Duration::from_millis(400);
            while Instant::now() < deadline {
                if state.lock().unwrap().applied_fan_speeds == vec![40, 70] {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert_eq!(
                state.lock().unwrap().applied_fan_speeds,
                vec![40, 70],
                "intervalo curto de 15ms deve ser preservado apos reapply_after_resume"
            );
            worker.shutdown().await.unwrap();
        }

        // (b) Atualizacao de active_tick_interval e next_tick em Curve quando tick_interval >= 250ms
        // e (c) retorno a tick_interval ao reaplicar Auto/Manual apos reapply_after_resume
        {
            let (mock, state) = MockGpuBackend::new();
            state.lock().unwrap().temp_sequence = VecDeque::from([Ok(50), Ok(70)]);
            let worker = HardwareWorkerHandle::spawn_with_interval(mock, Duration::from_secs(5));

            let mut curve = test_curve_profile(4);
            curve.fan_update_interval_ms = 250;
            worker.reapply_after_resume(curve).await.unwrap();

            // Se active_tick_interval/next_tick nao tivessem sido atualizados de 5s para 250ms,
            // o segundo tick (70 C -> 70%) jamais dispararia em menos de 1.5s.
            let deadline = Instant::now() + Duration::from_millis(1500);
            while Instant::now() < deadline {
                if state.lock().unwrap().applied_fan_speeds == vec![40, 70] {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            assert_eq!(
                state.lock().unwrap().applied_fan_speeds,
                vec![40, 70],
                "reapply_after_resume deve atualizar active_tick_interval/next_tick para 250ms"
            );
            let tel_curve = worker.read_telemetry("curve", 0).await.unwrap();
            assert_eq!(tel_curve.fan_control_policy, FanMode::Curve);
            assert_eq!(tel_curve.fan_update_interval_ms, 250);

            // Reaplicar Manual e depois Auto apos resume deve encerrar ticks da curva e restaurar policy
            let mut manual = GpuProfile::stock_default();
            manual.fan.mode = FanMode::Manual;
            manual.fan.speed_percent = 55;
            worker.reapply_after_resume(manual).await.unwrap();
            let tel_manual = worker.read_telemetry("manual", 0).await.unwrap();
            assert_eq!(tel_manual.fan_control_policy, FanMode::Manual);
            assert_eq!(tel_manual.fan_target_speed_percent, 55);

            let mut auto = GpuProfile::stock_default();
            auto.fan.mode = FanMode::Auto;
            worker.reapply_after_resume(auto).await.unwrap();
            let tel_auto = worker.read_telemetry("auto", 0).await.unwrap();
            assert_eq!(tel_auto.fan_control_policy, FanMode::Auto);

            worker.shutdown().await.unwrap();
        }
    }

    #[tokio::test]
    async fn apply_profile_rollback_restores_vf_after_mem_wipe_when_fan_setter_fails() {
        let (mock, state) = MockGpuBackend::new();
        {
            let mut st = state.lock().unwrap();
            st.core_offset_mhz = 0;
            st.mem_offset_mhz = 20;
            st.power_limit_mw = 120_000;
            st.mem_offset_wipes_vf = true;
            st.applied_vf_offsets =
                BTreeMap::from([(0u8, 0i32), (1u8, 0i32), (2u8, 0i32), (3u8, -50_000i32)]);
            st.fail_fan_manual = true;
        }
        let worker = HardwareWorkerHandle::spawn_with_interval(mock, Duration::from_secs(60));

        let mut candidate = GpuProfile::stock_default();
        candidate.name = String::from("vf-fan-fail");
        candidate.power_limit_mw = 135_000;
        candidate.mem_offset_mhz = 200;
        candidate.core.mode = CoreMode::NvApiVfCurve;
        candidate.core.offset_mhz = 0;
        candidate.core.point_offsets_khz =
            BTreeMap::from([(0u8, 0i32), (1u8, 0i32), (2u8, 0i32), (3u8, -100_000i32)]);
        candidate.fan.mode = FanMode::Manual;
        candidate.fan.speed_percent = 75;

        let err = worker.apply_profile(candidate).await.unwrap_err();
        assert!(matches!(err, HwError::Nvml(_)), "erro inesperado: {err:?}");

        {
            let st = state.lock().unwrap();
            assert_eq!(st.power_limit_mw, 120_000);
            assert_eq!(st.mem_offset_mhz, 20);
            assert!(!st.fan_manual);
            assert_eq!(
                st.applied_vf_offsets,
                BTreeMap::from([(0u8, 0i32), (1u8, 0i32), (2u8, 0i32), (3u8, -50_000i32)]),
                "rollback deve restaurar applied_vf_offsets mesmo com mem_offset_wipes_vf = true"
            );
            let restore_pos = st
                .call_order
                .iter()
                .position(|&c| c == "restore_snapshot")
                .expect("restore_snapshot deve ser chamado");
            let apply_pos = st
                .call_order
                .iter()
                .rposition(|&c| c == "apply_vf_point_offsets")
                .expect("apply_vf_point_offsets deve ser chamado no rollback");
            assert!(
                apply_pos > restore_pos,
                "apply_vf_point_offsets ({apply_pos}) deve ocorrer apos restore_snapshot ({restore_pos}): {:?}",
                st.call_order
            );
        }

        worker.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn apply_profile_rollback_still_restores_snapshot_when_vf_reset_fails() {
        let (mock, state) = MockGpuBackend::new();
        {
            let mut st = state.lock().unwrap();
            st.power_limit_mw = 120_000;
            st.core_offset_mhz = 50;
            st.mem_offset_mhz = 20;
            st.fan_manual = false;
            st.applied_vf_offsets.clear();
            st.fail_fan_manual = true;
            st.fail_vf_reset_on_call = Some(1);
        }
        let worker = HardwareWorkerHandle::spawn_with_interval(mock, Duration::from_secs(60));

        let mut candidate = GpuProfile::stock_default();
        candidate.name = String::from("vf-reset-rb-fail");
        candidate.power_limit_mw = 135_000;
        candidate.mem_offset_mhz = 200;
        candidate.core.mode = CoreMode::NvApiVfCurve;
        candidate.core.offset_mhz = 0;
        candidate.core.point_offsets_khz = BTreeMap::from([(2u8, 0i32), (3u8, -100_000i32)]);
        candidate.fan.mode = FanMode::Manual;
        candidate.fan.speed_percent = 80;

        let err = worker.apply_profile(candidate).await.unwrap_err();
        match err {
            HwError::RollbackFailed {
                apply_error,
                rollback_error,
            } => {
                assert!(apply_error.contains("simulated fan manual failure"));
                assert!(rollback_error.contains("simulated vf reset failure"));
            }
            other => panic!("esperado HwError::RollbackFailed, obtido: {other:?}"),
        }

        {
            let st = state.lock().unwrap();
            assert_eq!(st.power_limit_mw, 120_000);
            assert_eq!(st.core_offset_mhz, 50);
            assert_eq!(st.mem_offset_mhz, 20);
            assert!(!st.fan_manual);
            assert!(st.call_order.contains(&"restore_snapshot"));
        }

        worker.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn apply_profile_rollback_still_restores_snapshot_when_vf_reapply_fails() {
        let (mock, state) = MockGpuBackend::new();
        {
            let mut st = state.lock().unwrap();
            st.power_limit_mw = 120_000;
            st.core_offset_mhz = 0;
            st.mem_offset_mhz = 20;
            st.fan_manual = false;
            st.applied_vf_offsets =
                BTreeMap::from([(0u8, 0i32), (1u8, 0i32), (2u8, 0i32), (3u8, -50_000i32)]);
            st.fail_fan_manual = true;
            st.fail_vf_apply_on_call = Some(1);
        }
        let worker = HardwareWorkerHandle::spawn_with_interval(mock, Duration::from_secs(60));

        let mut candidate = GpuProfile::stock_default();
        candidate.name = String::from("vf-apply-rb-fail");
        candidate.power_limit_mw = 135_000;
        candidate.mem_offset_mhz = 200;
        candidate.core.mode = CoreMode::NvApiVfCurve;
        candidate.core.offset_mhz = 0;
        candidate.core.point_offsets_khz =
            BTreeMap::from([(0u8, 0i32), (1u8, 0i32), (2u8, 0i32), (3u8, -100_000i32)]);
        candidate.fan.mode = FanMode::Manual;
        candidate.fan.speed_percent = 80;

        let err = worker.apply_profile(candidate).await.unwrap_err();
        match err {
            HwError::RollbackFailed {
                apply_error,
                rollback_error,
            } => {
                assert!(apply_error.contains("simulated fan manual failure"));
                assert!(rollback_error.contains("simulated vf apply failure"));
            }
            other => panic!("esperado HwError::RollbackFailed, obtido: {other:?}"),
        }

        {
            let st = state.lock().unwrap();
            assert_eq!(st.power_limit_mw, 120_000);
            assert_eq!(st.core_offset_mhz, 0);
            assert_eq!(st.mem_offset_mhz, 20);
            assert!(!st.fan_manual);
            assert!(st.call_order.contains(&"restore_snapshot"));
        }

        worker.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn apply_profile_rollback_restores_prior_vf_on_nvapi_to_nvml_late_failure() {
        let (mock, state) = MockGpuBackend::new();
        {
            let mut st = state.lock().unwrap();
            st.power_limit_mw = 120_000;
            st.core_offset_mhz = 0;
            st.mem_offset_mhz = 20;
            st.fan_manual = false;
            st.mem_offset_wipes_vf = true;
            st.applied_vf_offsets =
                BTreeMap::from([(0u8, 0i32), (1u8, 0i32), (2u8, 0i32), (3u8, -100_000i32)]);
            st.fail_fan_manual = true;
        }
        let worker = HardwareWorkerHandle::spawn_with_interval(mock, Duration::from_secs(60));

        let mut nvml_profile = GpuProfile::stock_default();
        nvml_profile.name = String::from("nvml-late-fail");
        nvml_profile.power_limit_mw = 135_000;
        nvml_profile.mem_offset_mhz = 200;
        nvml_profile.core.mode = CoreMode::NvmlOffset;
        nvml_profile.core.offset_mhz = 60;
        nvml_profile.fan.mode = FanMode::Manual;
        nvml_profile.fan.speed_percent = 80;

        let err = worker.apply_profile(nvml_profile).await.unwrap_err();
        assert!(matches!(err, HwError::Nvml(_)), "erro inesperado: {err:?}");

        {
            let st = state.lock().unwrap();
            assert_eq!(st.power_limit_mw, 120_000);
            assert_eq!(st.core_offset_mhz, 0);
            assert_eq!(st.mem_offset_mhz, 20);
            assert!(!st.fan_manual);
            assert_eq!(
                st.applied_vf_offsets,
                BTreeMap::from([(0u8, 0i32), (1u8, 0i32), (2u8, 0i32), (3u8, -100_000i32)]),
                "rollback de NvApiVfCurve -> NvmlOffset deve restaurar curva V/F anterior"
            );
            let restore_pos = st
                .call_order
                .iter()
                .position(|&c| c == "restore_snapshot")
                .expect("restore_snapshot deve ser chamado");
            let apply_pos = st
                .call_order
                .iter()
                .rposition(|&c| c == "apply_vf_point_offsets")
                .expect("apply_vf_point_offsets deve ser chamado no rollback");
            assert!(apply_pos > restore_pos);
        }

        worker.shutdown().await.unwrap();
    }

    fn sample_pascal_oc_uv_base_points() -> Vec<(u8, u32, u32)> {
        vec![
            (0u8, 800_000u32, 1_550_000u32),
            (1, 825_000, 1_600_000),
            (2, 850_000, 1_650_000),
            (3, 875_000, 1_700_000),
            (4, 900_000, 1_750_000),
            (5, 925_000, 1_800_000),
            (6, 950_000, 1_850_000),
            (7, 975_000, 1_900_000),
            (8, 1_000_000, 1_950_000),
            (9, 1_025_000, 2_000_000),
            (10, 1_050_000, 2_050_000),
        ]
    }

    #[tokio::test]
    async fn apply_profile_and_vf_curve_accept_generic_oc_uv_flatten_and_write_after_mem() {
        let base_points = sample_pascal_oc_uv_base_points();
        let (mock, state) = MockGpuBackend::new();
        {
            let mut st = state.lock().unwrap();
            st.custom_vf_base_points = Some(base_points.clone());
            st.mem_offset_wipes_vf = true;
            st.core_offset_mhz = 150;
        }
        let worker = HardwareWorkerHandle::spawn_with_interval(mock, Duration::from_secs(60));

        // 1. Offset global +150 MHz achatado em (875 mV, 1850 MHz) via ApplyProfile
        let reading_pos = worker.read_vf_curve().await.unwrap();
        let cap_a = nvpanel_core::mhz_to_pascal_khz(1850.0).unwrap();
        let flat_pos = nvpanel_core::flatten_from(
            &reading_pos.points,
            &BTreeMap::new(),
            CoreMode::NvmlOffset,
            150,
            875,
            Some(cap_a),
        )
        .unwrap();
        assert_eq!(flat_pos.anchor_index, 3);
        assert_eq!(flat_pos.cap_freq_khz, 1_850_000);
        assert_eq!(flat_pos.incorporated_global_offset_khz, 150_000);

        let mut profile_pos = GpuProfile::stock_default();
        profile_pos.name = String::from("oc-uv-pos-150");
        profile_pos.mem_offset_mhz = 250;
        profile_pos.core.mode = CoreMode::NvApiVfCurve;
        profile_pos.core.offset_mhz = 0;
        profile_pos.core.point_offsets_khz = flat_pos.point_offsets_khz.clone();

        worker.apply_profile(profile_pos).await.unwrap();
        {
            let st = state.lock().unwrap();
            assert_eq!(st.core_offset_mhz, 0);
            assert_eq!(st.mem_offset_mhz, 250);
            for &(idx, _, _) in &base_points[..3] {
                assert_eq!(
                    st.applied_vf_offsets.get(&idx),
                    Some(&150_000),
                    "prefixo idx={idx} deve preservar +150 MHz sem cair para stock"
                );
            }
            for &(idx, _, base_khz) in &base_points[3..] {
                let off = st.applied_vf_offsets.get(&idx).copied().unwrap();
                assert_eq!(
                    nvpanel_core::effective_vf_freq_khz(base_khz, off),
                    1_850_000,
                    "plato idx={idx} deve ficar nivelado em 1850 MHz"
                );
            }
            let mem_pos = st
                .call_order
                .iter()
                .rposition(|&c| c == "set_mem_offset_mhz")
                .expect("set_mem_offset_mhz deve ser chamado");
            let vf_pos = st
                .call_order
                .iter()
                .rposition(|&c| c == "apply_vf_point_offsets")
                .expect("apply_vf_point_offsets deve ser chamado");
            assert!(
                vf_pos > mem_pos,
                "reaplicacao V/F ({vf_pos}) deve ocorrer apos set_mem_offset_mhz ({mem_pos}): {:?}",
                st.call_order
            );
        }

        // 2. Offset global -100 MHz achatado em (950 mV, 1987.5 MHz) via ApplyProfile
        let mut nvml_neg = GpuProfile::stock_default();
        nvml_neg.name = String::from("nvml-neg-100");
        nvml_neg.core.mode = CoreMode::NvmlOffset;
        nvml_neg.core.offset_mhz = -100;
        worker.apply_profile(nvml_neg).await.unwrap();
        state.lock().unwrap().call_order.clear();

        let reading_neg = worker.read_vf_curve().await.unwrap();
        let cap_b = nvpanel_core::mhz_to_pascal_khz(1987.5).unwrap();
        let flat_neg = nvpanel_core::flatten_from(
            &reading_neg.points,
            &BTreeMap::new(),
            CoreMode::NvmlOffset,
            -100,
            950,
            Some(cap_b),
        )
        .unwrap();
        assert_eq!(flat_neg.anchor_index, 6);
        assert_eq!(flat_neg.cap_freq_khz, 1_987_500);
        assert_eq!(flat_neg.incorporated_global_offset_khz, -100_000);

        let mut profile_neg = GpuProfile::stock_default();
        profile_neg.name = String::from("oc-uv-neg-100");
        profile_neg.mem_offset_mhz = 150;
        profile_neg.core.mode = CoreMode::NvApiVfCurve;
        profile_neg.core.offset_mhz = 0;
        profile_neg.core.point_offsets_khz = flat_neg.point_offsets_khz.clone();

        worker.apply_profile(profile_neg).await.unwrap();
        {
            let st = state.lock().unwrap();
            assert_eq!(st.core_offset_mhz, 0);
            assert_eq!(st.mem_offset_mhz, 150);
            for &(idx, _, _) in &base_points[..6] {
                assert_eq!(
                    st.applied_vf_offsets.get(&idx),
                    Some(&-100_000),
                    "prefixo idx={idx} deve preservar -100 MHz sem cair para stock"
                );
            }
            for &(idx, _, base_khz) in &base_points[6..] {
                let off = st.applied_vf_offsets.get(&idx).copied().unwrap();
                assert_eq!(
                    nvpanel_core::effective_vf_freq_khz(base_khz, off),
                    1_987_500,
                    "plato idx={idx} deve ficar nivelado em 1987.5 MHz"
                );
            }
            let mem_pos = st
                .call_order
                .iter()
                .rposition(|&c| c == "set_mem_offset_mhz")
                .expect("set_mem_offset_mhz deve ser chamado");
            let vf_pos = st
                .call_order
                .iter()
                .rposition(|&c| c == "apply_vf_point_offsets")
                .expect("apply_vf_point_offsets deve ser chamado");
            assert!(vf_pos > mem_pos);
        }

        // 3. Offset global 0 MHz achatado em (875 mV, 1850 MHz) via ApplyVfCurve
        worker.reset_to_stock().await.unwrap();
        state.lock().unwrap().applied_vf_offsets.clear();
        let reading_zero = worker.read_vf_curve().await.unwrap();
        let flat_zero = nvpanel_core::flatten_from(
            &reading_zero.points,
            &BTreeMap::new(),
            CoreMode::NvmlOffset,
            0,
            875,
            Some(cap_a),
        )
        .unwrap();
        assert_eq!(flat_zero.incorporated_global_offset_khz, 0);
        worker
            .apply_vf_curve(flat_zero.point_offsets_khz.clone())
            .await
            .unwrap();
        let readback_zero = worker.read_vf_curve().await.unwrap();
        for p in &readback_zero.points[..3] {
            assert_eq!(p.offset_khz, 0);
            assert_eq!(p.effective_freq_khz, p.base_freq_khz);
        }
        for p in &readback_zero.points[3..] {
            assert_eq!(p.effective_freq_khz, 1_850_000);
        }

        // 4. Transicao ao vivo NvmlOffset (+150 MHz) -> ApplyVfCurve em (950 mV, 1987.5 MHz)
        let mut nvml_pos = GpuProfile::stock_default();
        nvml_pos.name = String::from("nvml-pos-150");
        nvml_pos.core.mode = CoreMode::NvmlOffset;
        nvml_pos.core.offset_mhz = 150;
        worker.apply_profile(nvml_pos).await.unwrap();

        let reading_live = worker.read_vf_curve().await.unwrap();
        let flat_live = nvpanel_core::flatten_from(
            &reading_live.points,
            &BTreeMap::new(),
            CoreMode::NvmlOffset,
            150,
            950,
            Some(cap_b),
        )
        .unwrap();
        worker
            .apply_vf_curve(flat_live.point_offsets_khz.clone())
            .await
            .unwrap();
        assert_eq!(state.lock().unwrap().core_offset_mhz, 0);
        let readback_live = worker.read_vf_curve().await.unwrap();
        for p in &readback_live.points[..6] {
            assert_eq!(p.offset_khz, 150_000);
        }
        for p in &readback_live.points[6..] {
            assert_eq!(p.effective_freq_khz, 1_987_500);
        }

        worker.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn vf_offset_bounds_from_core_are_strictly_enforced() {
        let bounds = BTreeMap::from([
            (0u8, VF_POINT_OFFSET_MIN_KHZ),
            (1u8, VF_POINT_OFFSET_MAX_KHZ),
        ]);
        assert!(validate_vf_point_offsets(&bounds).is_ok());

        let (mock, state) = MockGpuBackend::new();
        let worker = HardwareWorkerHandle::spawn_with_interval(mock, Duration::from_secs(60));

        for bad_offset in [VF_POINT_OFFSET_MIN_KHZ - 1, VF_POINT_OFFSET_MAX_KHZ + 1] {
            let err = worker
                .apply_vf_curve(BTreeMap::from([(2u8, bad_offset)]))
                .await
                .unwrap_err();
            assert!(
                matches!(
                    err,
                    HwError::NvApi(NvApiError::OffsetOutOfRange {
                        index: 2,
                        offset_khz,
                        min_khz: VF_POINT_OFFSET_MIN_KHZ,
                        max_khz: VF_POINT_OFFSET_MAX_KHZ,
                    }) if offset_khz == bad_offset
                ),
                "esperado OffsetOutOfRange para {bad_offset}, obtido: {err:?}"
            );

            let mut prof = GpuProfile::stock_default();
            prof.core.mode = CoreMode::NvApiVfCurve;
            prof.core.point_offsets_khz.insert(2, bad_offset);
            let prof_err = worker.apply_profile(prof).await.unwrap_err();
            assert!(
                matches!(
                    prof_err,
                    HwError::NvApi(NvApiError::OffsetOutOfRange {
                        index: 2,
                        offset_khz,
                        min_khz: VF_POINT_OFFSET_MIN_KHZ,
                        max_khz: VF_POINT_OFFSET_MAX_KHZ,
                    }) if offset_khz == bad_offset
                ),
                "esperado OffsetOutOfRange em apply_profile para {bad_offset}, obtido: {prof_err:?}"
            );
        }

        {
            let st = state.lock().unwrap();
            assert_eq!(st.write_calls, 0);
            assert_eq!(st.core_offset_mhz, 10);
            assert!(st.applied_vf_offsets.is_empty());
        }

        worker.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn transition_nvml_150mhz_to_oc_uv_flatten_rolls_back_completely_on_failure() {
        let base_points = sample_pascal_oc_uv_base_points();
        let (mock, state) = MockGpuBackend::new();
        {
            let mut st = state.lock().unwrap();
            st.custom_vf_base_points = Some(base_points);
            st.power_limit_mw = 125_000;
            st.temp_limit_c = 83;
            st.core_offset_mhz = 150;
            st.mem_offset_mhz = 100;
            st.fail_vf_apply_on_call = Some(1);
        }
        let worker = HardwareWorkerHandle::spawn_with_interval(mock, Duration::from_secs(60));

        let reading = worker.read_vf_curve().await.unwrap();
        let flat = nvpanel_core::flatten_from(
            &reading.points,
            &BTreeMap::new(),
            CoreMode::NvmlOffset,
            150,
            875,
            Some(1_850_000),
        )
        .unwrap();

        // 1. Falha em apply_vf_curve: restaura +150 MHz e mantem rollback_snap.temp_limit_c == 0 (D5)
        let err = worker
            .apply_vf_curve(flat.point_offsets_khz.clone())
            .await
            .unwrap_err();
        assert!(matches!(err, HwError::Nvml(_)), "erro inesperado: {err:?}");
        {
            let st = state.lock().unwrap();
            assert_eq!(st.core_offset_mhz, 150);
            assert_eq!(st.mem_offset_mhz, 100);
            assert_eq!(st.power_limit_mw, 125_000);
            assert_eq!(st.temp_limit_c, 83);
            assert!(st.applied_vf_offsets.is_empty());
            assert_eq!(st.last_restored_temp_limit_c, Some(0));
            assert!(!st.call_order.contains(&"set_temp_limit_c"));
        }

        // 2. Falha em apply_profile (mem_offset falha com temp nao suportado/mutado):
        //    restaura +150 MHz, limpa offsets V/F e preserva rollback_snap.temp_limit_c == 0
        {
            let mut st = state.lock().unwrap();
            st.fail_vf_apply_on_call = None;
            st.fail_mem_offset = true;
            st.temp_limit_unsupported = true;
            st.call_order.clear();
            st.last_restored_temp_limit_c = None;
        }
        let mut candidate = GpuProfile::stock_default();
        candidate.name = String::from("oc-uv-rb-150");
        candidate.power_limit_mw = 135_000;
        candidate.temp_limit_c = 0;
        candidate.mem_offset_mhz = 300;
        candidate.core.mode = CoreMode::NvApiVfCurve;
        candidate.core.offset_mhz = 0;
        candidate.core.point_offsets_khz = flat.point_offsets_khz;

        let err = worker.apply_profile(candidate).await.unwrap_err();
        assert!(matches!(err, HwError::Nvml(_)), "erro inesperado: {err:?}");
        {
            let st = state.lock().unwrap();
            assert_eq!(st.core_offset_mhz, 150);
            assert_eq!(st.mem_offset_mhz, 100);
            assert_eq!(st.power_limit_mw, 125_000);
            assert_eq!(st.temp_limit_c, 83);
            assert!(st.applied_vf_offsets.is_empty());
            assert_eq!(st.last_restored_temp_limit_c, Some(0));
            let reset_pos = st
                .call_order
                .iter()
                .position(|&c| c == "reset_vf_point_offsets")
                .expect("reset_vf_point_offsets deve rodar antes de restore_snapshot");
            let restore_pos = st
                .call_order
                .iter()
                .position(|&c| c == "restore_snapshot")
                .expect("restore_snapshot deve ser chamado");
            assert!(reset_pos < restore_pos);
        }

        worker.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn apply_profile_stabilizes_thermal_drift_on_oc_uv_plateau_preserving_150mhz_prefix() {
        let base_points: Vec<(u8, u32, u32)> = vec![
            (0, 750_000, 1_587_500),
            (1, 775_000, 1_612_500),
            (2, 800_000, 1_637_500),
            (3, 825_000, 1_662_500),
            (4, 850_000, 1_687_500),
            (5, 875_000, 1_700_000),
            (6, 900_000, 1_725_000),
            (7, 925_000, 1_750_000),
            (8, 950_000, 1_775_000),
            (9, 975_000, 1_800_000),
            (10, 1_000_000, 1_825_000),
            (11, 1_025_000, 1_850_000),
            (12, 1_050_000, 1_875_000),
            (13, 1_075_000, 1_900_000),
            (14, 1_100_000, 1_925_000),
            (15, 1_125_000, 1_950_000),
        ];

        let stock_points: Vec<VfPoint> = base_points
            .iter()
            .map(|&(index, voltage_uv, base_freq_khz)| VfPoint {
                index,
                voltage_uv,
                base_freq_khz,
                effective_freq_khz: base_freq_khz,
                offset_khz: 0,
            })
            .collect();

        // Gera curva OC+UV canonica: prefixo 0..=4 em +150 MHz, plato 5..=15 em 1850 MHz
        let flat = nvpanel_core::flatten_from(
            &stock_points,
            &BTreeMap::new(),
            CoreMode::NvmlOffset,
            150,
            875,
            Some(1_850_000),
        )
        .unwrap();
        assert_eq!(flat.anchor_index, 5);
        for idx in 0u8..=4u8 {
            assert_eq!(flat.point_offsets_khz.get(&idx), Some(&150_000));
        }

        // Simula drift termico Pascal ao reaplicar perfil salvo: pontos 7..=8 sobem +1 bin
        // (+12.5 MHz), criando queda de 12.5 MHz entre 8 e 9 dentro do plato.
        let mut drifted_base = base_points;
        drifted_base[7].2 += 12_500;
        drifted_base[8].2 += 12_500;

        let (mock, state) = MockGpuBackend::new();
        {
            let mut st = state.lock().unwrap();
            st.core_offset_mhz = 0;
            st.custom_vf_base_points = Some(drifted_base.clone());
        }
        let worker = HardwareWorkerHandle::spawn_with_interval(mock, Duration::from_secs(60));

        let mut profile = GpuProfile::stock_default();
        profile.name = String::from("oc-uv-150-drift");
        profile.core.mode = CoreMode::NvApiVfCurve;
        profile.core.offset_mhz = 0;
        profile.core.point_offsets_khz = flat.point_offsets_khz;

        worker.apply_profile(profile).await.unwrap();
        {
            let st = state.lock().unwrap();
            for idx in 0u8..=4u8 {
                assert_eq!(
                    st.applied_vf_offsets.get(&idx),
                    Some(&150_000),
                    "prefixo +150 MHz (idx={idx}) nao pode ser engolido pelo plato estabilizado"
                );
            }
            assert_eq!(st.applied_vf_offsets.get(&7), Some(&87_500));
            assert_eq!(st.applied_vf_offsets.get(&8), Some(&62_500));
            for &(idx, _, base_khz) in &drifted_base[5..] {
                let off = st.applied_vf_offsets.get(&idx).copied().unwrap();
                assert_eq!(
                    nvpanel_core::effective_vf_freq_khz(base_khz, off),
                    1_850_000,
                    "plato OC+UV (idx={idx}) deve estabilizar exatamente em 1850 MHz"
                );
            }
        }

        worker.shutdown().await.unwrap();
    }
}
