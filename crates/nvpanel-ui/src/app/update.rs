//! Despachante de eventos (`NvPanelApp::update`) modularizado por dominio.

use crate::app::apply::apply_domain_snapshot;
use crate::app::{current_unix_secs, NvPanelApp};
use crate::ipc;
use crate::staged::{AppSettingsSnapshot, ChangeDomain, TuningState};
use crate::state::{parse_watts_to_mw, Message, Screen, ServiceStatus, ThreeDScope, ToastLevel};
use crate::widgets::effective_vf_khz;
use iced::{window, Task};
use nvpanel_core::{
    FanMode, GpuProfile, VfPoint, CORE_OFFSET_MAX_MHZ, CORE_OFFSET_MIN_MHZ, MEM_OFFSET_MAX_MHZ,
    MEM_OFFSET_MIN_MHZ,
};

pub(crate) fn zero_vf_curve_offsets(points: &mut [VfPoint]) {
    for pt in points {
        pt.effective_freq_khz = pt.base_freq_khz;
        pt.offset_khz = 0;
    }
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
                    Screen::VfCurve => self.fetch_vf_curve_task(),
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
                self.finish_discard("Alteracoes pendentes descartadas.")
            }
            Message::DiscardFailedDomains => {
                self.pending_profile_persistence = None;
                let to_revert: Vec<ChangeDomain> = self.failed_domains.iter().copied().collect();
                for dom in to_revert {
                    apply_domain_snapshot(&mut self.staged, &self.applied, dom);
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
                self.staged.tuning.core_offset_mhz = c;
                if c != 0 {
                    self.staged.tuning.vf_offsets_khz.clear();
                }
                self.core_offset_input = c.to_string();
                Task::none()
            }
            Message::CoreOffsetInputChanged(s) => {
                self.core_offset_input = s.clone();
                if let Ok(v) = s.trim().parse::<i32>() {
                    let c = v.clamp(CORE_OFFSET_MIN_MHZ, CORE_OFFSET_MAX_MHZ);
                    self.staged.tuning.core_offset_mhz = c;
                    if c != 0 {
                        self.staged.tuning.vf_offsets_khz.clear();
                    }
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
                self.chart_caches.invalidate_vf();
                Task::none()
            }
            Message::VfPointDragged(pt_idx, offset_khz) => {
                self.clear_global_core_offset_for_vf();
                self.staged
                    .tuning
                    .vf_offsets_khz
                    .insert(pt_idx, offset_khz.clamp(-500_000, 300_000));
                self.chart_caches.invalidate_vf();
                Task::none()
            }
            Message::VfPointStepDeltaKhz(delta_khz) => {
                self.clear_global_core_offset_for_vf();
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
                    let next = (cur + delta_khz).clamp(-500_000, 300_000);
                    self.staged.tuning.vf_offsets_khz.insert(p.index, next);
                    self.chart_caches.invalidate_vf();
                }
                Task::none()
            }
            Message::VfShiftAllKhz(delta_khz) => {
                self.clear_global_core_offset_for_vf();
                for p in &self.vf_curve {
                    let cur = self
                        .staged
                        .tuning
                        .vf_offsets_khz
                        .get(&p.index)
                        .copied()
                        .unwrap_or(p.offset_khz);
                    let next = (cur + delta_khz).clamp(-500_000, 300_000);
                    self.staged.tuning.vf_offsets_khz.insert(p.index, next);
                }
                self.chart_caches.invalidate_vf();
                Task::none()
            }
            Message::VfFlattenFrom900Mv => {
                self.clear_global_core_offset_for_vf();
                if let Some(anchor) = self.vf_curve.iter().find(|p| p.voltage_uv >= 900_000) {
                    let max_below_khz = self
                        .vf_curve
                        .iter()
                        .filter(|p| p.voltage_uv < 900_000)
                        .map(|p| effective_vf_khz(p, &self.staged.tuning.vf_offsets_khz))
                        .max()
                        .unwrap_or(0);
                    let anchor_eff = effective_vf_khz(anchor, &self.staged.tuning.vf_offsets_khz);
                    let cap_khz = anchor_eff.max(max_below_khz);

                    for p in &self.vf_curve {
                        if p.voltage_uv >= 900_000 {
                            let delta = (i64::from(cap_khz) - i64::from(p.base_freq_khz))
                                .clamp(-500_000, 300_000)
                                as i32;
                            self.staged.tuning.vf_offsets_khz.insert(p.index, delta);
                        }
                    }

                    // Garante monotonicidade global nao-decrescente em todos os pontos visiveis
                    let mut floor_khz = 0u32;
                    for p in &self.vf_curve {
                        let eff = effective_vf_khz(p, &self.staged.tuning.vf_offsets_khz);
                        if eff < floor_khz {
                            let delta = (i64::from(floor_khz) - i64::from(p.base_freq_khz))
                                .clamp(-500_000, 300_000)
                                as i32;
                            self.staged.tuning.vf_offsets_khz.insert(p.index, delta);
                        } else {
                            floor_khz = eff;
                        }
                    }
                    self.chart_caches.invalidate_vf();
                }
                Task::none()
            }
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
