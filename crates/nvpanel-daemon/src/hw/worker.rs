//! Thread dedicada de hardware com aplicacao de perfil protegida por rollback
//! atomico e controlador deterministico de curva de ventoinha.

use crate::hw::backend::{GpuBackend, GpuLimits, HwError};
use crate::hw::nvapi::{
    NvApiError, VfCurveReading, VF_POINT_OFFSET_MAX_KHZ, VF_POINT_OFFSET_MIN_KHZ,
    VF_WRITE_VALIDATED,
};
use nvpanel_core::{CoreMode, FanCurveConfig, FanMode, GpuProfile, GpuTelemetry, VfPoint};
use std::collections::BTreeMap;
use std::sync::mpsc::{self, RecvTimeoutError, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use tokio::sync::oneshot;
use tracing::{error, warn};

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
    let mut stock_vf_baseline: Option<Vec<VfPoint>> = None;
    let mut active_core_offset_mhz: Option<i32> = None;
    let mut next_tick = Instant::now() + tick_interval;

    loop {
        // Prioriza o tick termico ANTES de drenar o proximo comando da fila para impedir
        // starvation de `step_fan_curve` sob rajadas continuas de leitura D-Bus.
        let now = Instant::now();
        if now >= next_tick {
            next_tick = now + tick_interval;
            if let Some(ref mut curve) = active_fan_curve {
                step_fan_curve(backend, &active_profile_name, curve);
            }
        }

        let wait = next_tick.saturating_duration_since(Instant::now());

        match rx.recv_timeout(wait) {
            Ok(WorkerCommand::ReadTelemetry {
                active_profile,
                active_lease_count,
                reply,
            }) => {
                let res = backend
                    .read_telemetry(&active_profile, active_lease_count)
                    .map(|mut telemetry| {
                        if active_fan_curve.is_some() {
                            telemetry.fan_control_policy = FanMode::Curve;
                        }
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
                }
                let res = apply_profile_atomic(backend, &profile).map(|fan_curve| {
                    active_profile_name = profile.name.clone();
                    active_fan_curve = fan_curve;
                    active_core_offset_mhz = Some(profile.core.offset_mhz);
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
                    backend
                        .read_vf_curve()
                        .and_then(|reading| {
                            validate_vf_curve_application(
                                &reading.points,
                                &point_offsets_khz,
                                false,
                            )
                        })
                        .and_then(|()| {
                            backend
                                .apply_vf_point_offsets(&point_offsets_khz)
                                .map_err(map_nvapi_rollback_err)
                        })
                };
                let _ = reply.send(res);
            }
            Ok(WorkerCommand::ResetToStock { reply }) => {
                active_fan_curve = None;
                active_profile_name = String::from("stock");
                active_core_offset_mhz = Some(0);
                let res = backend.reset_to_stock();
                let _ = reply.send(res);
            }
            Ok(WorkerCommand::Shutdown { reply }) => {
                let res = safe_shutdown(backend);
                let _ = reply.send(res);
                break;
            }
            Err(RecvTimeoutError::Timeout) => {
                next_tick = Instant::now() + tick_interval;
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

pub(crate) fn validate_vf_point_offsets(
    point_offsets_khz: &BTreeMap<u8, i32>,
) -> Result<(), HwError> {
    for (&index, &offset_khz) in point_offsets_khz {
        if !(VF_POINT_OFFSET_MIN_KHZ..=VF_POINT_OFFSET_MAX_KHZ).contains(&offset_khz) {
            return Err(HwError::NvApi(NvApiError::OffsetOutOfRange {
                index,
                offset_khz,
                min_khz: VF_POINT_OFFSET_MIN_KHZ,
                max_khz: VF_POINT_OFFSET_MAX_KHZ,
            }));
        }
    }
    Ok(())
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
            if off >= 0 {
                p.base_freq_khz.saturating_add(off as u32)
            } else {
                p.base_freq_khz.saturating_sub(off.unsigned_abs())
            }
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
    // 1. Trava de escrita na curva V/F, faixa segura e monotonia antes de qualquer mutacao.
    let prior_vf_offsets = if profile.core.mode == CoreMode::NvApiVfCurve {
        if !VF_WRITE_VALIDATED {
            return Err(HwError::VfWriteNotValidated);
        }
        let current_vf = backend.read_vf_curve()?;
        validate_vf_curve_application(&current_vf.points, &profile.core.point_offsets_khz, false)?;
        let snapshot_offsets: BTreeMap<u8, i32> = current_vf
            .points
            .iter()
            .map(|p| (p.index, p.offset_khz))
            .collect();
        Some(snapshot_offsets)
    } else {
        None
    };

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

    // 5. Captura snapshot antes de qualquer mutacao.
    let snap = backend.snapshot()?;

    // 6. Aplicacao ordenada com rollback atomico em caso de erro em qualquer etapa.
    let mut vf_mutated = false;
    let apply_result: Result<Option<ActiveFanCurve>, HwError> = (|| {
        backend.set_power_limit_mw(target_power_mw)?;
        match profile.core.mode {
            CoreMode::NvmlOffset => {
                if VF_WRITE_VALIDATED {
                    backend.reset_vf_point_offsets()?;
                }
                backend.set_core_offset_mhz(profile.core.offset_mhz)?;
            }
            CoreMode::NvApiVfCurve => {
                backend.set_core_offset_mhz(profile.core.offset_mhz)?;
                backend
                    .apply_vf_point_offsets(&profile.core.point_offsets_khz)
                    .map_err(map_nvapi_rollback_err)?;
                vf_mutated = true;
            }
        }
        backend.set_mem_offset_mhz(profile.mem_offset_mhz)?;

        match profile.fan.mode {
            FanMode::Auto => {
                backend.set_fan_auto()?;
                Ok(None)
            }
            FanMode::Manual => {
                backend.set_fan_manual(profile.fan.speed_percent)?;
                Ok(None)
            }
            FanMode::Curve => {
                let telemetry = backend.read_telemetry(&profile.name, 0)?;
                let temp_c = telemetry.temp_c.min(u32::from(u8::MAX)) as u8;
                let initial_speed = profile.fan_curve.interpolate(temp_c, 0, 0)?;
                backend.set_fan_manual(initial_speed)?;
                Ok(Some(ActiveFanCurve {
                    config: profile.fan_curve.clone(),
                    last_applied_temp_c: temp_c,
                    last_speed_percent: initial_speed,
                    consecutive_temp_errors: 0,
                    failsafe_active: false,
                    failsafe_auto_fallback: false,
                }))
            }
        }
    })();

    if let Err(err) = apply_result {
        if let Err(rollback_err) = backend.restore_snapshot(&snap) {
            error!("falha no rollback atomico apos erro de aplicacao ({err}): {rollback_err}");
            return Err(HwError::RollbackFailed {
                apply_error: err.to_string(),
                rollback_error: rollback_err.to_string(),
            });
        }
        if vf_mutated {
            if let Some(ref offsets) = prior_vf_offsets {
                if let Err(vf_rb_err) = backend.apply_vf_point_offsets(offsets) {
                    error!(
                        "falha ao restaurar curva V/F no rollback atomico apos erro ({err}): {vf_rb_err}"
                    );
                    return Err(HwError::RollbackFailed {
                        apply_error: err.to_string(),
                        rollback_error: vf_rb_err.to_string(),
                    });
                }
            }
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
                    error!(
                        consecutive_errors = curve.consecutive_temp_errors,
                        "falhas consecutivas na leitura de temperatura no loop de fan curve ({err}); acionando fail-safe"
                    );
                    match backend.set_fan_manual(100) {
                        Ok(()) => {
                            curve.last_speed_percent = 100;
                            curve.failsafe_active = true;
                        }
                        Err(fan_err) => {
                            error!(
                                "falha ao forcar ventoinha em 100% no fail-safe ({fan_err}); tentando restaurar modo automatico do driver"
                            );
                            if let Err(auto_err) = backend.set_fan_auto() {
                                error!(
                                    "falha ao restaurar modo automatico da ventoinha no fail-safe: {auto_err}"
                                );
                            } else {
                                curve.failsafe_active = true;
                                curve.failsafe_auto_fallback = true;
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
    use nvpanel_core::{CoreTuning, FanCurvePoint, FanTarget, VfPoint};
    use std::collections::{BTreeMap, VecDeque};

    #[derive(Clone)]
    struct MockState {
        limits: GpuLimits,
        power_limit_mw: u32,
        core_offset_mhz: i32,
        mem_offset_mhz: i32,
        fan_manual: bool,
        fan_speed_percent: u8,
        temp_c: u32,
        temp_sequence: VecDeque<Result<u32, String>>,
        fail_mem_offset: bool,
        fail_fan_manual: bool,
        fail_vf_rollback: bool,
        fan_auto_calls: usize,
        applied_fan_speeds: Vec<u8>,
        applied_vf_offsets: BTreeMap<u8, i32>,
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
                    fan_count: 1,
                    locked_clocks_supported: false,
                },
                power_limit_mw: 120_000,
                core_offset_mhz: 10,
                mem_offset_mhz: 20,
                fan_manual: false,
                fan_speed_percent: 35,
                temp_c: 50,
                temp_sequence: VecDeque::new(),
                fail_mem_offset: false,
                fail_fan_manual: false,
                fail_vf_rollback: false,
                fan_auto_calls: 0,
                applied_fan_speeds: Vec::new(),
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
                temp_limit_c: 83,
                default_temp_limit_c: 83,
                vram_used_mb: 512,
                vram_total_mb: 6144,
                active_profile: active_profile.to_owned(),
                active_lease_count,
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
            st.applied_vf_offsets.clear();
            Ok(())
        }

        fn restore_snapshot(&mut self, snap: &HardwareSnapshot) -> Result<(), HwError> {
            let mut st = self.state.lock().unwrap();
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
            st.power_limit_mw = st.limits.power_default_mw;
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

        let mut vf_non_mono = GpuProfile::stock_default();
        vf_non_mono.core.mode = CoreMode::NvApiVfCurve;
        vf_non_mono.core.point_offsets_khz.insert(2, 0);
        vf_non_mono.core.point_offsets_khz.insert(3, -200_000);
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

        // Nenhuma escrita deve ter acontecido no mock
        assert_eq!(state.lock().unwrap().write_calls, 0);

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
}
