//! Despachante de eventos (`NvPanelApp::update`) modularizado por dominio.

use crate::app::apply::apply_domain_snapshot;
use crate::app::{current_unix_secs, NvPanelApp, VfActiveCapSummary};
use crate::ipc;
use crate::staged::{AppSettingsSnapshot, ChangeDomain, TuningState};
use crate::state::{parse_watts_to_mw, Message, Screen, ServiceStatus, ThreeDScope, ToastLevel};
use crate::widgets::effective_vf_khz;
use iced::{window, Task};
use nvpanel_core::{
    effective_vf_freq_khz, flatten_from_anchor_with_step, flatten_from_uv_with_step,
    flatten_from_with_step, incorporate_global_core_offset_with_step, mhz_to_vf_khz,
    quantize_vf_khz, CoreMode, FanMode, GpuProfile, VfFlattenResult, VfPoint, CORE_OFFSET_MAX_MHZ,
    CORE_OFFSET_MIN_MHZ, MEM_OFFSET_MAX_MHZ, MEM_OFFSET_MIN_MHZ, VF_POINT_OFFSET_MAX_KHZ,
    VF_POINT_OFFSET_MIN_KHZ,
};

pub(crate) fn zero_vf_curve_offsets(points: &mut [VfPoint]) {
    for pt in points {
        pt.effective_freq_khz = pt.base_freq_khz;
        pt.offset_khz = 0;
    }
}

pub(crate) fn format_vf_voltage_mv(voltage_uv: u32) -> String {
    nvpanel_core::format_vf_voltage_mv(voltage_uv)
}

pub(crate) fn parse_vf_cap_uv(input: &str) -> Result<u32, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(String::from(
            "Informe a tensao de corte V_cap em mV (ex.: 875).",
        ));
    }
    if let Ok(mv) = trimmed.parse::<u32>() {
        if mv == 0 {
            return Err(format!(
                "Tensao V_cap invalida '{trimmed}': informe um numero positivo em mV (ex.: 875)."
            ));
        }
        return mv.checked_mul(1_000).ok_or_else(|| {
            format!("Tensao V_cap invalida '{trimmed}': valor fora da faixa suportada.")
        });
    }
    let normalized = trimmed.replace(',', ".");
    match normalized.parse::<f64>() {
        Ok(v) if v.is_finite() && v > 0.0 && v <= f64::from(u32::MAX / 1_000) => {
            let uv = (v * 1_000.0).round();
            if uv >= 1.0 && uv <= f64::from(u32::MAX) {
                Ok(uv as u32)
            } else {
                Err(format!(
                    "Tensao V_cap invalida '{trimmed}': informe um numero em mV (ex.: 875)."
                ))
            }
        }
        _ => Err(format!(
            "Tensao V_cap invalida '{trimmed}': informe um numero em mV (ex.: 875)."
        )),
    }
}

fn parse_vf_cap_mhz(input: &str, clock_step_khz: i32) -> Result<Option<u32>, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let normalized = trimmed.replace(',', ".");
    let freq_mhz = normalized.parse::<f64>().map_err(|_| {
        format!(
            "Frequencia F_cap invalida '{trimmed}': informe um valor em MHz (ex.: 1850 ou 1987.5)."
        )
    })?;
    mhz_to_vf_khz(freq_mhz, clock_step_khz)
        .map(Some)
        .map_err(|err| err.to_string())
}

impl NvPanelApp {
    pub fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            // --- Navegacao & Chrome ---
            Message::SelectScreen(screen) => {
                self.open_menu = None;
                self.active_screen = screen;
                self.expanded_categories.insert(screen.category());
                match screen {
                    Screen::Realtime => {
                        self.chart_caches.invalidate_realtime();
                        Task::none()
                    }
                    Screen::VfCurve => {
                        self.chart_caches.invalidate_vf();
                        self.fetch_vf_curve_task()
                    }
                    Screen::FanControl => {
                        self.chart_caches.invalidate_fan();
                        Task::none()
                    }
                    Screen::DesktopColor => {
                        self.chart_caches.invalidate_color();
                        Task::none()
                    }
                    Screen::Resolution => {
                        self.chart_caches.invalidate_monitor();
                        Task::none()
                    }
                    Screen::DaemonLogs => self.fetch_logs_task(),
                    _ => Task::none(),
                }
            }
            Message::ToggleCategory(cat) => {
                if !self.expanded_categories.remove(&cat) {
                    self.expanded_categories.insert(cat);
                }
                Task::none()
            }
            Message::ToggleTopMenu(kind) => {
                self.open_menu = if self.open_menu == Some(kind) {
                    None
                } else {
                    Some(kind)
                };
                Task::none()
            }
            Message::CloseOverlays => {
                self.open_menu = None;
                Task::none()
            }
            Message::QuickProfileSelected(name) | Message::SelectQuickPreset(name) => {
                self.handle_quick_profile(name)
            }
            Message::ToggleFullscreenPlaceholder => Task::none(),
            Message::QuitApp => window::get_latest().and_then(window::close),

            // --- Rodape persistente ---
            Message::DiscardStagedChanges => {
                self.pending_profile_persistence = None;
                self.staged = self.applied.clone();
                self.vf_active_cap = None;
                self.vf_cap_anchor_index = None;
                self.vf_offsets_explicitly_cleared = false;
                self.bump_vf_edit_revision();
                self.finish_discard("Alteracoes pendentes descartadas.")
            }
            Message::DiscardFailedDomains => {
                self.pending_profile_persistence = None;
                let to_revert: Vec<ChangeDomain> = self.failed_domains.iter().copied().collect();
                for dom in &to_revert {
                    apply_domain_snapshot(&mut self.staged, &self.applied, *dom);
                }
                if to_revert.contains(&ChangeDomain::VfCurve) {
                    self.vf_active_cap = None;
                    self.vf_cap_anchor_index = None;
                    self.vf_offsets_explicitly_cleared = false;
                    self.bump_vf_edit_revision();
                } else if to_revert.contains(&ChangeDomain::Tuning) {
                    self.bump_vf_edit_revision();
                }
                self.finish_discard("Alteracoes com erro descartadas; estado sincronizado.")
            }
            Message::DismissApplyError => {
                self.last_apply_error = None;
                Task::none()
            }
            Message::RestoreDefaultsStaged => {
                let def_pw = self
                    .telemetry
                    .as_ref()
                    .map(|t| t.power_default_mw)
                    .unwrap_or(120_000);
                let mut defaults = AppSettingsSnapshot::stock_defaults(def_pw);
                if let (Some((min_c, max_c)), Some(def_temp)) = (
                    self.temp_limit_range_c(),
                    self.telemetry.as_ref().map(|t| t.default_temp_limit_c),
                ) {
                    if (min_c..=max_c).contains(&def_temp) {
                        defaults.tuning.temp_limit_c = def_temp;
                    }
                }
                defaults.display.selected_mode_id = self.applied.display.selected_mode_id.clone();
                defaults.color.target = self.staged.color.target;
                if self.three_d_scope == ThreeDScope::Global {
                    defaults.three_d.env_3d = self.applied.three_d.env_3d.clone();
                }
                self.pending_profile_persistence = None;
                self.staged = defaults;
                self.failed_domains.clear();
                self.last_apply_error = None;
                self.vf_curve_error = None;
                self.vf_active_cap = None;
                self.vf_cap_anchor_index = None;
                self.vf_offsets_explicitly_cleared = true;
                self.bump_vf_edit_revision();
                self.sync_input_buffers_from_staged();
                self.chart_caches.invalidate_vf();
                self.chart_caches.invalidate_fan();
                self.chart_caches.invalidate_color();
                self.chart_caches.invalidate_monitor();
                self.show_toast(
                    ToastLevel::Warning,
                    "Padroes de fabrica preparados em staging. Clique em Aplicar.",
                );
                Task::none()
            }
            Message::ApplyStagedChanges => self.start_batch_apply(),
            Message::DismissToast => {
                self.toast = None;
                Task::none()
            }

            // --- Polling / Snapshots ---
            Message::Tick => self.handle_tick(),
            Message::DaemonSnapshotLoaded(epoch, generation, res) => {
                self.handle_daemon_snapshot_loaded(epoch, generation, res)
            }
            Message::ForcedDaemonSnapshotLoaded(epoch, capture, res) => {
                self.handle_forced_daemon_snapshot_loaded(epoch, capture, res)
            }
            Message::KdeSnapshotLoaded(epoch, res) => self.handle_kde_snapshot_loaded(epoch, res),
            Message::TelemetryLoaded(epoch, res) => self.handle_telemetry_loaded(epoch, res),
            Message::VfCurveLoaded(epoch, res) => self.handle_vf_curve_loaded(epoch, res),
            Message::VfCurveLoadedRequest(epoch, request_id, res) => {
                self.handle_vf_curve_loaded_request(epoch, request_id, res)
            }
            Message::PendingChangeLoaded(epoch, res) => {
                self.handle_pending_change_loaded(epoch, res)
            }
            Message::LogsLoaded(epoch, res) => self.handle_logs_loaded(epoch, res),
            Message::ReconnectAll => self.handle_reconnect_all(),
            Message::ReconnectDaemon => self.handle_reconnect_daemon(),
            Message::ReconnectKde => self.handle_reconnect_kde(),
            Message::ToggleTelemetryPause => {
                self.telemetry_paused = !self.telemetry_paused;
                Task::none()
            }
            Message::ClearTelemetryHistory => {
                self.history.clear();
                self.chart_caches.invalidate_realtime();
                Task::none()
            }
            Message::SelectPollingInterval(iv) => {
                self.polling_interval = iv;
                self.chart_caches.invalidate_realtime();
                Task::none()
            }
            Message::BatchApplyFinished(epoch, res) => self.handle_batch_apply_finished(epoch, res),

            // --- Tela 3, 4 e 5: Clocks, V/F e Ventoinhas ---
            Message::CoreOffsetChanged(v) => {
                let c = v.clamp(CORE_OFFSET_MIN_MHZ, CORE_OFFSET_MAX_MHZ);
                let prev = self.staged.tuning.core_offset_mhz;
                self.staged.tuning.core_offset_mhz = c;
                if c != 0 {
                    self.staged.tuning.vf_offsets_khz.clear();
                    self.vf_active_cap = None;
                    self.vf_cap_anchor_index = None;
                    self.vf_offsets_explicitly_cleared = true;
                    self.bump_vf_edit_revision();
                } else if prev != 0 {
                    self.bump_vf_edit_revision();
                }
                self.vf_curve_error = None;
                self.core_offset_input = c.to_string();
                Task::none()
            }
            Message::CoreOffsetInputChanged(s) => {
                self.core_offset_input = s.clone();
                if let Ok(v) = s.trim().parse::<i32>() {
                    let c = v.clamp(CORE_OFFSET_MIN_MHZ, CORE_OFFSET_MAX_MHZ);
                    let prev = self.staged.tuning.core_offset_mhz;
                    self.staged.tuning.core_offset_mhz = c;
                    if c != 0 {
                        self.staged.tuning.vf_offsets_khz.clear();
                        self.vf_active_cap = None;
                        self.vf_cap_anchor_index = None;
                        self.vf_offsets_explicitly_cleared = true;
                        self.bump_vf_edit_revision();
                    } else if prev != 0 {
                        self.bump_vf_edit_revision();
                    }
                    self.vf_curve_error = None;
                }
                Task::none()
            }
            Message::MemOffsetChanged(v) => {
                let c = v.clamp(MEM_OFFSET_MIN_MHZ, MEM_OFFSET_MAX_MHZ);
                self.staged.tuning.mem_offset_mhz = c;
                self.mem_offset_input = c.to_string();
                Task::none()
            }
            Message::MemOffsetInputChanged(s) => {
                self.mem_offset_input = s.clone();
                if let Ok(v) = s.trim().parse::<i32>() {
                    self.staged.tuning.mem_offset_mhz =
                        v.clamp(MEM_OFFSET_MIN_MHZ, MEM_OFFSET_MAX_MHZ);
                }
                Task::none()
            }
            Message::PowerLimitPercentChanged(pct) => {
                let def = self
                    .telemetry
                    .as_ref()
                    .map(|t| t.power_default_mw)
                    .unwrap_or(120_000);
                let mw = ((f64::from(def) * f64::from(pct) / 100.0).round() as u32)
                    .clamp(self.power_min_mw(), self.power_max_mw());
                self.staged.tuning.power_limit_mw = mw;
                self.power_limit_input = format!("{:.1}", f64::from(mw) / 1000.0);
                Task::none()
            }
            Message::PowerLimitWattsChanged(w) => {
                let mw = ((f64::from(w) * 1000.0).round() as u32)
                    .clamp(self.power_min_mw(), self.power_max_mw());
                self.staged.tuning.power_limit_mw = mw;
                self.power_limit_input = format!("{:.1}", f64::from(mw) / 1000.0);
                Task::none()
            }
            Message::PowerLimitInputChanged(s) => {
                self.power_limit_input = s.clone();
                if let Ok(mw) = parse_watts_to_mw(&s) {
                    self.staged.tuning.power_limit_mw =
                        mw.clamp(self.power_min_mw(), self.power_max_mw());
                }
                Task::none()
            }
            Message::TempLimitChanged(c) => {
                let target = if let Some((min_c, max_c)) = self.temp_limit_range_c() {
                    c.clamp(min_c, max_c)
                } else {
                    c
                };
                self.staged.tuning.temp_limit_c = target;
                self.temp_limit_input = target.to_string();
                Task::none()
            }
            Message::TempLimitInputChanged(s) => {
                self.temp_limit_input = s.clone();
                if let Ok(v) = s.trim().parse::<u32>() {
                    if let Some((min_c, max_c)) = self.temp_limit_range_c() {
                        self.staged.tuning.temp_limit_c = v.clamp(min_c, max_c);
                    }
                }
                Task::none()
            }
            Message::TogglePersistBoot(flag) => {
                self.staged.tuning.persist_boot = flag;
                Task::none()
            }
            Message::VfPointSelected(idx) => {
                self.selected_vf_point_idx = Some(idx);
                if self.vf_cap_mv_input.trim().is_empty() {
                    if let Some(p) = self.vf_curve.get(idx) {
                        self.vf_cap_mv_input = format_vf_voltage_mv(p.voltage_uv);
                        self.vf_cap_anchor_index = Some(p.index);
                    }
                } else if self.vf_cap_anchor_index != self.vf_curve.get(idx).map(|p| p.index) {
                    self.vf_cap_anchor_index = None;
                }
                self.chart_caches.invalidate_vf();
                Task::none()
            }
            Message::VfPointDragged(pt_idx, offset_khz) => {
                if let Err(err) = self.prepare_vf_edit_from_global_offset() {
                    self.vf_curve_error = Some(err.clone());
                    self.show_toast(ToastLevel::Error, err);
                    return Task::none();
                }
                self.seed_zero_offsets_if_explicitly_cleared();
                self.staged.tuning.vf_offsets_khz.insert(
                    pt_idx,
                    offset_khz.clamp(VF_POINT_OFFSET_MIN_KHZ, VF_POINT_OFFSET_MAX_KHZ),
                );
                self.bump_vf_edit_revision();
                self.vf_curve_error = None;
                self.vf_active_cap = None;
                self.chart_caches.invalidate_vf();
                Task::none()
            }
            Message::VfPointStepDeltaKhz(delta_khz) => {
                if let Err(err) = self.prepare_vf_edit_from_global_offset() {
                    self.vf_curve_error = Some(err.clone());
                    self.show_toast(ToastLevel::Error, err);
                    return Task::none();
                }
                self.seed_zero_offsets_if_explicitly_cleared();
                if let Some(p) = self
                    .selected_vf_point_idx
                    .and_then(|i| self.vf_curve.get(i))
                {
                    let cur = self
                        .staged
                        .tuning
                        .vf_offsets_khz
                        .get(&p.index)
                        .copied()
                        .unwrap_or(p.offset_khz);
                    let next =
                        (cur + delta_khz).clamp(VF_POINT_OFFSET_MIN_KHZ, VF_POINT_OFFSET_MAX_KHZ);
                    self.staged.tuning.vf_offsets_khz.insert(p.index, next);
                    self.bump_vf_edit_revision();
                    self.vf_curve_error = None;
                    self.vf_active_cap = None;
                    self.chart_caches.invalidate_vf();
                }
                Task::none()
            }
            Message::VfShiftAllKhz(delta_khz) => {
                if let Err(err) = self.prepare_vf_edit_from_global_offset() {
                    self.vf_curve_error = Some(err.clone());
                    self.show_toast(ToastLevel::Error, err);
                    return Task::none();
                }
                self.seed_zero_offsets_if_explicitly_cleared();
                for p in &self.vf_curve {
                    let cur = self
                        .staged
                        .tuning
                        .vf_offsets_khz
                        .get(&p.index)
                        .copied()
                        .unwrap_or(p.offset_khz);
                    let next =
                        (cur + delta_khz).clamp(VF_POINT_OFFSET_MIN_KHZ, VF_POINT_OFFSET_MAX_KHZ);
                    self.staged.tuning.vf_offsets_khz.insert(p.index, next);
                }
                self.bump_vf_edit_revision();
                self.vf_curve_error = None;
                self.vf_active_cap = None;
                self.chart_caches.invalidate_vf();
                Task::none()
            }
            Message::VfCapMvInputChanged(s) => {
                self.vf_cap_mv_input = s;
                self.vf_cap_anchor_index = None;
                self.vf_curve_error = None;
                Task::none()
            }
            Message::VfCapMhzInputChanged(s) => {
                self.vf_cap_mhz_input = s;
                self.vf_curve_error = None;
                Task::none()
            }
            Message::VfFillCapFromSelected => {
                if let Some(p) = self
                    .selected_vf_point_idx
                    .and_then(|i| self.vf_curve.get(i))
                {
                    let eff_khz = if self.current_staged_core_mode() == CoreMode::NvmlOffset
                        && self.staged.tuning.core_offset_mhz != 0
                    {
                        let step = self.vf_clock_step_khz();
                        let q = quantize_vf_khz(
                            i64::from(self.staged.tuning.core_offset_mhz).saturating_mul(1_000),
                            step,
                        )
                        .clamp(
                            i64::from(VF_POINT_OFFSET_MIN_KHZ),
                            i64::from(VF_POINT_OFFSET_MAX_KHZ),
                        ) as i32;
                        effective_vf_freq_khz(p.base_freq_khz, q)
                    } else if self.vf_offsets_explicitly_cleared {
                        let off = self
                            .staged
                            .tuning
                            .vf_offsets_khz
                            .get(&p.index)
                            .copied()
                            .unwrap_or(0);
                        effective_vf_freq_khz(p.base_freq_khz, off)
                    } else {
                        effective_vf_khz(p, &self.staged.tuning.vf_offsets_khz)
                    };
                    self.vf_cap_mv_input = format_vf_voltage_mv(p.voltage_uv);
                    self.vf_cap_mhz_input = format!("{:.1}", f64::from(eff_khz) / 1000.0);
                    self.vf_cap_anchor_index = Some(p.index);
                    self.vf_curve_error = None;
                }
                Task::none()
            }
            Message::VfFlattenFrom {
                v_cap_mv,
                f_cap_khz,
            } => self.apply_vf_flatten(v_cap_mv, f_cap_khz),
            Message::VfFlattenConfigured => {
                let v_cap_uv = match parse_vf_cap_uv(&self.vf_cap_mv_input) {
                    Ok(v) => v,
                    Err(err) => {
                        self.vf_curve_error = Some(err.clone());
                        self.show_toast(ToastLevel::Error, err);
                        return Task::none();
                    }
                };
                let step = self.vf_clock_step_khz();
                let f_cap_khz = match parse_vf_cap_mhz(&self.vf_cap_mhz_input, step) {
                    Ok(f) => f,
                    Err(err) => {
                        self.vf_curve_error = Some(err.clone());
                        self.show_toast(ToastLevel::Error, err);
                        return Task::none();
                    }
                };
                if let Some(anchor_idx) = self.vf_cap_anchor_index.filter(|&idx| {
                    self.vf_curve
                        .iter()
                        .any(|p| p.index == idx && p.voltage_uv == v_cap_uv)
                }) {
                    self.apply_vf_flatten_anchor(anchor_idx, f_cap_khz)
                } else {
                    self.apply_vf_flatten_uv(v_cap_uv, f_cap_khz)
                }
            }
            Message::VfFlattenFrom900Mv => self.apply_vf_flatten(900, None),
            Message::VfResetCurve => {
                self.clear_global_core_offset_for_vf();
                self.staged.tuning.vf_offsets_khz.clear();
                for p in &self.vf_curve {
                    if p.offset_khz != 0
                        || self.applied.tuning.vf_offsets_khz.contains_key(&p.index)
                    {
                        self.staged.tuning.vf_offsets_khz.insert(p.index, 0);
                    }
                }
                self.vf_curve_error = None;
                self.vf_active_cap = None;
                self.vf_cap_anchor_index = None;
                self.vf_offsets_explicitly_cleared = true;
                self.bump_vf_edit_revision();
                self.chart_caches.invalidate_vf();
                Task::none()
            }
            Message::FanModeSelected(mode) => {
                self.staged.tuning.fan_mode = mode;
                if mode != FanMode::Manual {
                    self.staged.tuning.zero_rpm = false;
                }
                self.chart_caches.invalidate_fan();
                Task::none()
            }
            Message::ManualFanSpeedChanged(pct) => {
                self.staged.tuning.manual_fan_speed = pct.min(100);
                if pct > 0 {
                    self.staged.tuning.zero_rpm = false;
                }
                Task::none()
            }
            Message::ToggleZeroRpm(flag) => {
                self.staged.tuning.zero_rpm = flag;
                if flag && self.staged.tuning.fan_mode == FanMode::Manual {
                    self.staged.tuning.manual_fan_speed = 0;
                }
                Task::none()
            }
            Message::FanCurveNodeDragged(idx, temp_c, speed_pct) => {
                if let Some(pt) = self.staged.tuning.fan_curve.points.get_mut(idx) {
                    pt.temp_c = temp_c;
                    pt.speed_percent = speed_pct.min(100);
                    self.chart_caches.invalidate_fan();
                }
                Task::none()
            }
            Message::FanHysteresisChanged(h) => {
                self.staged.tuning.fan_curve.hysteresis_c = h.clamp(2, 8);
                Task::none()
            }
            Message::FanUpdateIntervalSelected(ms) => {
                self.staged.tuning.fan_update_interval_ms = ms;
                Task::none()
            }
            Message::FanCriticalTempChanged(c) => {
                let min_crit = self
                    .staged
                    .tuning
                    .fan_curve
                    .points
                    .last()
                    .map(|p| p.temp_c.saturating_add(1))
                    .unwrap_or(83)
                    .max(83);
                let max_crit = min_crit.max(95);
                self.staged.tuning.fan_curve.critical_temp_c = c.clamp(min_crit, max_crit);
                self.chart_caches.invalidate_fan();
                Task::none()
            }

            // --- Telas 6, 7, 8, 9 e 10 ---
            other => self.update_display_and_color(other),
        }
    }

    pub(crate) fn current_staged_core_mode(&self) -> CoreMode {
        if self.staged.tuning.core_offset_mhz != 0 || self.vf_offsets_explicitly_cleared {
            return CoreMode::NvmlOffset;
        }
        if !self.staged.tuning.vf_offsets_khz.is_empty() {
            if self.staged.tuning.vf_offsets_khz.values().any(|&v| v != 0) {
                return CoreMode::NvApiVfCurve;
            }
            let has_unmentioned_hw_offset = self.applied.tuning.core_offset_mhz == 0
                && self.vf_curve.iter().any(|p| {
                    p.offset_khz != 0 && !self.staged.tuning.vf_offsets_khz.contains_key(&p.index)
                });
            return if has_unmentioned_hw_offset {
                CoreMode::NvApiVfCurve
            } else {
                CoreMode::NvmlOffset
            };
        }
        if self.applied.tuning.core_offset_mhz == 0
            && self.applied.tuning.vf_offsets_khz.is_empty()
            && self.vf_curve.iter().any(|p| p.offset_khz != 0)
        {
            CoreMode::NvApiVfCurve
        } else {
            CoreMode::NvmlOffset
        }
    }

    fn seed_zero_offsets_if_explicitly_cleared(&mut self) {
        if !self.vf_offsets_explicitly_cleared {
            return;
        }
        for p in &self.vf_curve {
            if p.offset_khz != 0 || self.applied.tuning.vf_offsets_khz.contains_key(&p.index) {
                self.staged
                    .tuning
                    .vf_offsets_khz
                    .entry(p.index)
                    .or_insert(0);
            }
        }
        self.vf_offsets_explicitly_cleared = false;
    }

    fn prepare_vf_edit_from_global_offset(&mut self) -> Result<(), String> {
        if self.staged.tuning.core_offset_mhz == 0 {
            return Ok(());
        }
        if self.vf_curve.is_empty() {
            self.clear_global_core_offset_for_vf();
            self.vf_offsets_explicitly_cleared = false;
            return Ok(());
        }
        let mode = self.current_staged_core_mode();
        let step = self.vf_clock_step_khz();
        let (offsets, _) = incorporate_global_core_offset_with_step(
            &self.vf_curve,
            &self.staged.tuning.vf_offsets_khz,
            mode,
            self.staged.tuning.core_offset_mhz,
            step,
        )
        .map_err(|err| err.to_string())?;
        self.staged.tuning.vf_offsets_khz = offsets;
        self.staged.tuning.core_offset_mhz = 0;
        self.core_offset_input = String::from("0");
        self.vf_offsets_explicitly_cleared = false;
        if self.applied.tuning.core_offset_mhz != 0 {
            zero_vf_curve_offsets(&mut self.vf_curve);
        }
        Ok(())
    }

    fn apply_vf_flatten(&mut self, v_cap_mv: u32, f_cap_khz: Option<u32>) -> Task<Message> {
        let mode = self.current_staged_core_mode();
        let step = self.vf_clock_step_khz();
        let res = flatten_from_with_step(
            &self.vf_curve,
            &self.staged.tuning.vf_offsets_khz,
            mode,
            self.staged.tuning.core_offset_mhz,
            v_cap_mv,
            f_cap_khz,
            step,
        );
        self.finish_vf_flatten(res)
    }

    fn apply_vf_flatten_uv(&mut self, v_cap_uv: u32, f_cap_khz: Option<u32>) -> Task<Message> {
        let mode = self.current_staged_core_mode();
        let step = self.vf_clock_step_khz();
        let res = flatten_from_uv_with_step(
            &self.vf_curve,
            &self.staged.tuning.vf_offsets_khz,
            mode,
            self.staged.tuning.core_offset_mhz,
            v_cap_uv,
            f_cap_khz,
            step,
        );
        self.finish_vf_flatten(res)
    }

    fn apply_vf_flatten_anchor(
        &mut self,
        anchor_index: u8,
        f_cap_khz: Option<u32>,
    ) -> Task<Message> {
        let mode = self.current_staged_core_mode();
        let step = self.vf_clock_step_khz();
        let res = flatten_from_anchor_with_step(
            &self.vf_curve,
            &self.staged.tuning.vf_offsets_khz,
            mode,
            self.staged.tuning.core_offset_mhz,
            anchor_index,
            f_cap_khz,
            step,
        );
        self.finish_vf_flatten(res)
    }

    fn finish_vf_flatten(
        &mut self,
        res: Result<VfFlattenResult, nvpanel_core::VfCurveError>,
    ) -> Task<Message> {
        match res {
            Ok(res) => {
                self.staged.tuning.vf_offsets_khz = res.point_offsets_khz;
                self.staged.tuning.core_offset_mhz = 0;
                self.core_offset_input = String::from("0");
                self.vf_offsets_explicitly_cleared = false;
                self.bump_vf_edit_revision();
                if self.applied.tuning.core_offset_mhz != 0 {
                    zero_vf_curve_offsets(&mut self.vf_curve);
                }
                self.vf_curve_error = None;
                self.vf_active_cap = Some(VfActiveCapSummary {
                    anchor_index: res.anchor_index,
                    anchor_voltage_uv: res.anchor_voltage_uv,
                    cap_freq_khz: res.cap_freq_khz,
                    incorporated_global_offset_khz: res.incorporated_global_offset_khz,
                    flattened_point_count: res.flattened_point_count,
                });
                self.chart_caches.invalidate_vf();
                Task::none()
            }
            Err(err) => {
                let msg = err.to_string();
                self.vf_curve_error = Some(msg.clone());
                self.show_toast(ToastLevel::Error, msg);
                Task::none()
            }
        }
    }

    fn clear_global_core_offset_for_vf(&mut self) {
        if self.staged.tuning.core_offset_mhz != 0 {
            self.staged.tuning.core_offset_mhz = 0;
            self.core_offset_input = String::from("0");
            if self.applied.tuning.core_offset_mhz != 0
                && self.staged.tuning.vf_offsets_khz.is_empty()
            {
                zero_vf_curve_offsets(&mut self.vf_curve);
            }
        }
    }

    fn finish_discard(&mut self, toast_msg: &str) -> Task<Message> {
        self.failed_domains.clear();
        self.last_apply_error = None;
        self.vf_curve_error = None;
        self.sync_input_buffers_from_staged();
        self.chart_caches.invalidate_vf();
        self.chart_caches.invalidate_fan();
        self.chart_caches.invalidate_color();
        self.chart_caches.invalidate_monitor();
        self.show_toast(ToastLevel::Info, toast_msg);
        if self.should_refetch_vf_after_discard() {
            self.fetch_vf_curve_task()
        } else {
            Task::none()
        }
    }

    fn should_refetch_vf_after_discard(&self) -> bool {
        self.applied.tuning.core_offset_mhz != 0
            || self
                .telemetry
                .as_ref()
                .is_some_and(|t| t.core_offset_mhz != 0)
            || (!self.vf_curve.is_empty()
                && self.applied.tuning.vf_offsets_khz.values().any(|&v| v != 0)
                && self.vf_curve.iter().all(|p| p.offset_khz == 0))
    }

    fn handle_quick_profile(&mut self, name: String) -> Task<Message> {
        self.open_menu = None;
        self.quick_profile_request_id = self.quick_profile_request_id.wrapping_add(1);
        if name == "stock" {
            let def_pw = self
                .telemetry
                .as_ref()
                .map(|t| t.power_default_mw)
                .unwrap_or(120_000);
            let def_temp = self
                .telemetry
                .as_ref()
                .map(|t| t.default_temp_limit_c)
                .unwrap_or(83);
            self.pending_profile_persistence = None;
            self.vf_curve_error = None;
            self.vf_active_cap = None;
            self.vf_cap_anchor_index = None;
            self.vf_offsets_explicitly_cleared = true;
            self.bump_vf_edit_revision();
            self.staged.tuning =
                TuningState::from_profile(&GpuProfile::stock_default(), def_pw, def_temp, false);
            self.sync_input_buffers_from_staged();
            self.chart_caches.invalidate_vf();
            self.chart_caches.invalidate_fan();
            self.show_toast(
                ToastLevel::Info,
                "Preset 'stock' carregado em staging. Clique em Aplicar.",
            );
            Task::none()
        } else {
            self.fetch_quick_profile_task(name)
        }
    }

    fn handle_tick(&mut self) -> Task<Message> {
        self.now_unix_secs = current_unix_secs();
        if let Some(ref mut toast) = self.toast {
            if toast.remaining_ticks <= 1 {
                self.toast = None;
            } else {
                toast.remaining_ticks -= 1;
            }
        }

        let mut tasks = Vec::new();
        if self.should_poll_telemetry() && !self.telemetry_in_flight {
            self.telemetry_in_flight = true;
            let epoch = self.daemon_epoch;
            tasks.push(Task::perform(ipc::fetch_daemon_telemetry(), move |res| {
                Message::TelemetryLoaded(epoch, res)
            }));
        }
        if self.pending_change.active
            && !self.pending_sync_in_flight
            && matches!(self.kde_status, ServiceStatus::Connected)
        {
            self.pending_sync_in_flight = true;
            let epoch = self.kde_epoch;
            tasks.push(Task::perform(ipc::fetch_pending_change(), move |res| {
                Message::PendingChangeLoaded(epoch, res)
            }));
        }
        if self.active_screen == Screen::DaemonLogs && !self.logs_in_flight {
            tasks.push(self.fetch_logs_task());
        }
        Task::batch(tasks)
    }
}
