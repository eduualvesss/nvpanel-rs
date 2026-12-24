//! Sincronizacao assincrona com `org.nvpanel.Daemon` e `org.nvpanel.Kde`,
//! preservando `staged` sujo e invalidando `chart_caches` nos dominios corretos.

use crate::app::apply::{apply_domain_snapshot, fetch_combined_logs};
use crate::app::update::zero_vf_curve_offsets;
use crate::app::{current_unix_ms, NvPanelApp};
use crate::ipc::{self, DaemonSnapshot, KdeSnapshot};
use crate::staged::{AppSettingsSnapshot, ChangeDomain, TuningState};
use crate::state::{read_output_edid_limits, LogRecord, Message, ServiceStatus};
use iced::Task;
use nvpanel_core::{
    ColorRangeKind, ColorSpaceKind, FanMode, GpuTelemetry, PendingDisplayChange, VfPoint,
};
use tracing::warn;

impl NvPanelApp {
    pub(crate) fn advance_apply_generation(&mut self) {
        self.apply_generation = self.apply_generation.wrapping_add(1);
    }

    pub(crate) fn bump_vf_edit_revision(&mut self) {
        self.vf_edit_revision = self.vf_edit_revision.wrapping_add(1);
    }

    pub(crate) fn fetch_daemon_snapshot_task(&mut self) -> Task<Message> {
        let epoch = self.daemon_epoch;
        let generation = self.apply_generation;
        let forced_capture = self
            .clear_tuning_dirty_on_snapshot
            .then(|| self.staged.tuning.clone());
        self.clear_tuning_dirty_on_snapshot = false;
        if let Some(capture) = forced_capture {
            self.forced_snapshot_generation = Some(generation);
            self.forced_snapshot_vf_edit_revision = Some(self.vf_edit_revision);
            Task::perform(ipc::fetch_daemon_snapshot(), move |res| {
                Message::ForcedDaemonSnapshotLoaded(epoch, capture.clone(), res.map(Box::new))
            })
        } else {
            Task::perform(ipc::fetch_daemon_snapshot(), move |res| {
                Message::DaemonSnapshotLoaded(epoch, generation, res.map(Box::new))
            })
        }
    }

    pub(crate) fn fetch_kde_snapshot_task(&mut self) -> Task<Message> {
        let epoch = self.kde_epoch;
        Task::perform(ipc::fetch_kde_snapshot(), move |res| {
            Message::KdeSnapshotLoaded(epoch, res)
        })
    }

    pub(crate) fn fetch_vf_curve_task(&mut self) -> Task<Message> {
        if self.vf_curve_in_flight || self.apply_in_flight || self.pending_profile_apply.is_some() {
            return Task::none();
        }
        self.vf_curve_in_flight = true;
        self.vf_curve_request_id = self.vf_curve_request_id.wrapping_add(1);
        let request_id = self.vf_curve_request_id;
        let epoch = self.daemon_epoch;
        Task::perform(ipc::fetch_vf_curve(), move |res| {
            Message::VfCurveLoadedRequest(epoch, request_id, res)
        })
    }

    pub(crate) fn invalidate_vf_curve_request(&mut self) {
        self.vf_curve_in_flight = false;
        self.vf_curve_request_id = self.vf_curve_request_id.wrapping_add(1);
    }

    pub(crate) fn fetch_logs_task(&mut self) -> Task<Message> {
        if self.logs_in_flight {
            return Task::none();
        }
        self.logs_in_flight = true;
        let epoch = self.daemon_epoch;
        Task::perform(fetch_combined_logs(), move |res| {
            Message::LogsLoaded(epoch, res)
        })
    }

    pub(crate) fn fetch_profile_detail_task(
        &mut self,
        name: String,
        expected_inspector_rev: Option<u64>,
    ) -> Task<Message> {
        self.profile_detail_request_id = self.profile_detail_request_id.wrapping_add(1);
        let req_id = self.profile_detail_request_id;
        let epoch = self.daemon_epoch;
        Task::perform(ipc::fetch_profile(name), move |res| {
            Message::ProfileDetailLoaded(epoch, req_id, expected_inspector_rev, res.map(Box::new))
        })
    }

    pub(crate) fn fetch_quick_profile_task(&mut self, name: String) -> Task<Message> {
        let req_id = self.quick_profile_request_id;
        let epoch = self.daemon_epoch;
        Task::perform(ipc::fetch_profile(name), move |res| {
            Message::QuickProfileLoaded(epoch, req_id, res.map(Box::new))
        })
    }

    pub(crate) fn fetch_three_d_program_task(&mut self, name: String) -> Task<Message> {
        self.three_d_detail_request_id = self.three_d_detail_request_id.wrapping_add(1);
        let req_id = self.three_d_detail_request_id;
        let epoch = self.daemon_epoch;
        Task::perform(ipc::fetch_profile(name), move |res| {
            Message::ThreeDProgramLoaded(epoch, req_id, res.map(Box::new))
        })
    }

    pub(crate) fn handle_daemon_snapshot_loaded(
        &mut self,
        epoch: u64,
        generation: u64,
        res: Result<Box<DaemonSnapshot>, String>,
    ) -> Task<Message> {
        self.handle_daemon_snapshot_loaded_with_capture(epoch, generation, None, res)
    }

    pub(crate) fn handle_forced_daemon_snapshot_loaded(
        &mut self,
        epoch: u64,
        capture: TuningState,
        res: Result<Box<DaemonSnapshot>, String>,
    ) -> Task<Message> {
        let generation = self
            .forced_snapshot_generation
            .take()
            .unwrap_or(self.apply_generation);
        let captured_vf_rev = self
            .forced_snapshot_vf_edit_revision
            .take()
            .unwrap_or(self.vf_edit_revision);
        self.handle_daemon_snapshot_loaded_with_capture(
            epoch,
            generation,
            Some((capture, captured_vf_rev)),
            res,
        )
    }

    fn handle_daemon_snapshot_loaded_with_capture(
        &mut self,
        epoch: u64,
        generation: u64,
        force_capture: Option<(TuningState, u64)>,
        res: Result<Box<DaemonSnapshot>, String>,
    ) -> Task<Message> {
        if epoch != self.daemon_epoch || generation != self.apply_generation {
            return Task::none();
        }
        match res {
            Ok(snap) => {
                let staged_vf_state_before = (
                    self.staged.tuning.core_offset_mhz,
                    self.staged.tuning.vf_offsets_khz.clone(),
                );
                self.awaiting_post_apply_snapshot = false;
                let force_sync_tuning = force_capture.as_ref().is_some_and(|(capture, _)| {
                    capture.profile_name == self.staged.tuning.profile_name
                        && capture.core_offset_mhz == self.staged.tuning.core_offset_mhz
                        && capture.mem_offset_mhz == self.staged.tuning.mem_offset_mhz
                        && capture.power_limit_mw == self.staged.tuning.power_limit_mw
                        && capture.temp_limit_c == self.staged.tuning.temp_limit_c
                        && capture.persist_boot == self.staged.tuning.persist_boot
                });
                let force_sync_fan = force_capture.as_ref().is_some_and(|(capture, _)| {
                    capture.fan_mode == self.staged.tuning.fan_mode
                        && capture.manual_fan_speed == self.staged.tuning.manual_fan_speed
                        && capture.zero_rpm == self.staged.tuning.zero_rpm
                        && capture.fan_curve == self.staged.tuning.fan_curve
                        && capture.fan_update_interval_ms
                            == self.staged.tuning.fan_update_interval_ms
                });
                let force_sync_vf = force_capture.as_ref().is_some_and(|(capture, vf_rev)| {
                    *vf_rev == self.vf_edit_revision
                        && capture.vf_offsets_khz == self.staged.tuning.vf_offsets_khz
                });
                let tuning_changed_after_capture =
                    force_capture.as_ref().is_some_and(|(capture, _)| {
                        capture.profile_name != self.staged.tuning.profile_name
                            || capture.core_offset_mhz != self.staged.tuning.core_offset_mhz
                            || capture.mem_offset_mhz != self.staged.tuning.mem_offset_mhz
                            || capture.power_limit_mw != self.staged.tuning.power_limit_mw
                            || capture.temp_limit_c != self.staged.tuning.temp_limit_c
                            || capture.persist_boot != self.staged.tuning.persist_boot
                    });
                let tuning_dirty = tuning_changed_after_capture
                    || (!force_sync_tuning
                        && (self.applied.tuning.profile_name != self.staged.tuning.profile_name
                            || self.applied.tuning.core_offset_mhz
                                != self.staged.tuning.core_offset_mhz
                            || self.applied.tuning.mem_offset_mhz
                                != self.staged.tuning.mem_offset_mhz
                            || self.applied.tuning.power_limit_mw
                                != self.staged.tuning.power_limit_mw
                            || self.applied.tuning.temp_limit_c
                                != self.staged.tuning.temp_limit_c
                            || self.applied.tuning.persist_boot
                                != self.staged.tuning.persist_boot));
                let fan_changed_after_capture =
                    force_capture.as_ref().is_some_and(|(capture, _)| {
                        capture.fan_mode != self.staged.tuning.fan_mode
                            || capture.manual_fan_speed != self.staged.tuning.manual_fan_speed
                            || capture.zero_rpm != self.staged.tuning.zero_rpm
                            || capture.fan_curve != self.staged.tuning.fan_curve
                            || capture.fan_update_interval_ms
                                != self.staged.tuning.fan_update_interval_ms
                    });
                let fan_dirty = fan_changed_after_capture
                    || (!force_sync_fan
                        && (self.applied.tuning.fan_mode != self.staged.tuning.fan_mode
                            || self.applied.tuning.manual_fan_speed
                                != self.staged.tuning.manual_fan_speed
                            || self.applied.tuning.zero_rpm != self.staged.tuning.zero_rpm
                            || self.applied.tuning.fan_curve != self.staged.tuning.fan_curve
                            || self.applied.tuning.fan_update_interval_ms
                                != self.staged.tuning.fan_update_interval_ms));
                let vf_changed_after_capture =
                    force_capture.as_ref().is_some_and(|(capture, vf_rev)| {
                        *vf_rev != self.vf_edit_revision
                            || capture.vf_offsets_khz != self.staged.tuning.vf_offsets_khz
                    });
                let vf_dirty = vf_changed_after_capture
                    || (!force_sync_vf
                        && (self.vf_offsets_explicitly_cleared
                            || self.applied.tuning.vf_offsets_khz
                                != self.staged.tuning.vf_offsets_khz));

                self.daemon_status = ServiceStatus::Connected;
                self.history.push(&snap.telemetry);
                self.saved_profiles = snap.profiles;
                self.boot_profile = Some(snap.boot_profile.clone());
                self.active_leases = snap.leases;
                self.daemon_diagnostics = Some(snap.diagnostics);

                let boot_name =
                    (snap.boot_profile.name != "stock").then_some(snap.boot_profile.name.as_str());
                let mut new_tuning = TuningState::from_telemetry(&snap.telemetry, boot_name);
                if snap.telemetry.fan_control_policy == FanMode::Curve
                    && snap.telemetry.active_fan_curve.points.is_empty()
                    && self.applied.tuning.fan_mode == FanMode::Curve
                {
                    new_tuning.fan_curve = self.applied.tuning.fan_curve.clone();
                    new_tuning.fan_update_interval_ms = self.applied.tuning.fan_update_interval_ms;
                }
                let vf_curve_is_current = self.vf_curve_generation == self.apply_generation;
                if snap.telemetry.core_offset_mhz != 0 {
                    new_tuning.vf_offsets_khz.clear();
                } else if (force_sync_vf
                    || (self.telemetry.is_none() && self.applied.tuning.vf_offsets_khz.is_empty()))
                    && !self.vf_curve.is_empty()
                    && vf_curve_is_current
                {
                    new_tuning.vf_offsets_khz = self
                        .vf_curve
                        .iter()
                        .filter(|p| p.offset_khz != 0)
                        .map(|p| (p.index, p.offset_khz))
                        .collect();
                } else {
                    new_tuning.vf_offsets_khz = self.applied.tuning.vf_offsets_khz.clone();
                }

                let mut snap_view = self.applied.clone();
                snap_view.tuning = new_tuning;

                apply_domain_snapshot(&mut self.applied, &snap_view, ChangeDomain::Tuning);
                apply_domain_snapshot(&mut self.applied, &snap_view, ChangeDomain::Fan);
                if force_sync_vf
                    || snap.telemetry.core_offset_mhz != 0
                    || (self.telemetry.is_none() && !snap_view.tuning.vf_offsets_khz.is_empty())
                {
                    apply_domain_snapshot(&mut self.applied, &snap_view, ChangeDomain::VfCurve);
                    if !vf_dirty {
                        apply_domain_snapshot(&mut self.staged, &snap_view, ChangeDomain::VfCurve);
                        self.vf_offsets_explicitly_cleared = false;
                    }
                }
                if !tuning_dirty {
                    apply_domain_snapshot(&mut self.staged, &snap_view, ChangeDomain::Tuning);
                    self.sync_input_buffers_from_staged();
                }
                if !fan_dirty {
                    apply_domain_snapshot(&mut self.staged, &snap_view, ChangeDomain::Fan);
                }
                if !vf_dirty && self.telemetry.is_some() {
                    let _: &AppSettingsSnapshot = &self.applied;
                    apply_domain_snapshot(&mut self.staged, &self.applied, ChangeDomain::VfCurve);
                    self.vf_offsets_explicitly_cleared = false;
                }
                if staged_vf_state_before
                    != (
                        self.staged.tuning.core_offset_mhz,
                        self.staged.tuning.vf_offsets_khz.clone(),
                    )
                {
                    self.vf_active_cap = None;
                }
                self.telemetry = Some(snap.telemetry);
                self.chart_caches.invalidate_realtime();
                self.chart_caches.invalidate_fan();
                Task::none()
            }
            Err(err) => {
                self.daemon_status = ServiceStatus::Offline(err);
                Task::none()
            }
        }
    }

    pub(crate) fn handle_kde_snapshot_loaded(
        &mut self,
        epoch: u64,
        res: Result<KdeSnapshot, String>,
    ) -> Task<Message> {
        if epoch != self.kde_epoch {
            return Task::none();
        }
        match res {
            Ok(snap) => {
                let color_dirty = self.applied.color != self.staged.color;
                let disp_dirty = self.applied.display != self.staged.display;
                self.kde_status = ServiceStatus::Connected;
                self.kde_diagnostics = Some(snap.diagnostics);
                self.pending_change = snap.pending_change;
                self.outputs = snap.outputs;

                if self.selected_output.is_none()
                    || self
                        .selected_output
                        .as_deref()
                        .is_some_and(|n| !self.outputs.iter().any(|o| o.name == n))
                {
                    self.selected_output = self
                        .outputs
                        .iter()
                        .find(|o| o.connected && o.enabled)
                        .or_else(|| self.outputs.first())
                        .map(|o| o.name.clone());
                }
                if let Some(ref out_name) = self.selected_output {
                    self.selected_edid_limits = read_output_edid_limits(out_name);
                    if let Some(out) = self.outputs.iter().find(|o| o.name == *out_name) {
                        self.applied.display.selected_mode_id = out.current_mode_id.clone();
                        self.applied.color.vibrance = out.vibrance;
                        if out.color_space != ColorSpaceKind::Unknown {
                            self.applied.color.color_space = out.color_space;
                        }
                        if out.color_range != ColorRangeKind::Unknown {
                            self.applied.color.color_range = out.color_range;
                        }
                        if !disp_dirty {
                            self.staged.display = self.applied.display.clone();
                        }
                        if !color_dirty {
                            self.staged.color.vibrance = self.applied.color.vibrance;
                            self.staged.color.color_space = self.applied.color.color_space;
                            self.staged.color.color_range = self.applied.color.color_range;
                        }
                    }
                }
                self.chart_caches.invalidate_monitor();
                self.chart_caches.invalidate_color();
                Task::none()
            }
            Err(err) => {
                self.kde_status = ServiceStatus::Offline(err);
                Task::none()
            }
        }
    }

    pub(crate) fn handle_telemetry_loaded(
        &mut self,
        epoch: u64,
        res: Result<GpuTelemetry, String>,
    ) -> Task<Message> {
        if epoch != self.daemon_epoch {
            return Task::none();
        }
        self.telemetry_in_flight = false;
        match res {
            Ok(t) => {
                self.history.push(&t);
                self.telemetry = Some(t);
                self.chart_caches.invalidate_realtime();
                self.chart_caches.invalidate_fan();
                Task::none()
            }
            Err(err) => {
                self.daemon_status = ServiceStatus::Offline(err);
                Task::none()
            }
        }
    }

    pub(crate) fn handle_vf_curve_loaded(
        &mut self,
        epoch: u64,
        res: Result<Vec<VfPoint>, String>,
    ) -> Task<Message> {
        self.handle_vf_curve_loaded_request(epoch, self.vf_curve_request_id, res)
    }

    pub(crate) fn handle_vf_curve_loaded_request(
        &mut self,
        epoch: u64,
        request_id: u64,
        res: Result<Vec<VfPoint>, String>,
    ) -> Task<Message> {
        if epoch != self.daemon_epoch || request_id != self.vf_curve_request_id {
            return Task::none();
        }
        self.vf_curve_in_flight = false;
        match res {
            Ok(mut points) => {
                let staged_vf_state_before = (
                    self.staged.tuning.core_offset_mhz,
                    self.staged.tuning.vf_offsets_khz.clone(),
                );
                let vf_dirty = self.vf_offsets_explicitly_cleared
                    || self.applied.tuning.vf_offsets_khz != self.staged.tuning.vf_offsets_khz;
                let daemon_core_offset = if self.awaiting_post_apply_snapshot {
                    self.applied.tuning.core_offset_mhz
                } else {
                    self.telemetry
                        .as_ref()
                        .map_or(self.applied.tuning.core_offset_mhz, |t| t.core_offset_mhz)
                };
                if daemon_core_offset == 0 {
                    let hw_offsets: std::collections::BTreeMap<u8, i32> = points
                        .iter()
                        .filter(|p| p.offset_khz != 0)
                        .map(|p| (p.index, p.offset_khz))
                        .collect();
                    self.applied.tuning.vf_offsets_khz = hw_offsets.clone();
                    if !vf_dirty {
                        self.staged.tuning.vf_offsets_khz = hw_offsets;
                        self.vf_offsets_explicitly_cleared = false;
                    }
                } else if !vf_dirty {
                    self.applied.tuning.vf_offsets_khz.clear();
                    self.staged.tuning.vf_offsets_khz.clear();
                    self.vf_offsets_explicitly_cleared = false;
                }
                if staged_vf_state_before
                    != (
                        self.staged.tuning.core_offset_mhz,
                        self.staged.tuning.vf_offsets_khz.clone(),
                    )
                {
                    self.vf_active_cap = None;
                }

                if daemon_core_offset != 0 && self.staged.tuning.core_offset_mhz == 0 {
                    zero_vf_curve_offsets(&mut points);
                }

                self.vf_curve = points;
                self.vf_curve_generation = self.apply_generation;
                if let Some(anchor_idx) = self.vf_cap_anchor_index {
                    let still_matches = crate::app::parse_vf_cap_uv(&self.vf_cap_mv_input)
                        .ok()
                        .is_some_and(|uv| {
                            self.vf_curve
                                .iter()
                                .any(|p| p.index == anchor_idx && p.voltage_uv == uv)
                        });
                    if !still_matches {
                        self.vf_cap_anchor_index = None;
                    }
                }
                if self.selected_vf_point_idx.is_none() && !self.vf_curve.is_empty() {
                    self.selected_vf_point_idx = Some(self.vf_curve.len() / 2);
                }
                self.chart_caches.invalidate_vf();
            }
            Err(err) => {
                warn!(error = %err, "falha ao carregar curva V/F");
            }
        }
        Task::none()
    }

    pub(crate) fn handle_pending_change_loaded(
        &mut self,
        epoch: u64,
        res: Result<PendingDisplayChange, String>,
    ) -> Task<Message> {
        if epoch != self.kde_epoch {
            return Task::none();
        }
        self.pending_sync_in_flight = false;
        match res {
            Ok(p) => self.pending_change = p,
            Err(err) => self.kde_status = ServiceStatus::Offline(err),
        }
        Task::none()
    }

    pub(crate) fn handle_logs_loaded(
        &mut self,
        epoch: u64,
        res: Result<Vec<LogRecord>, String>,
    ) -> Task<Message> {
        if epoch != self.daemon_epoch {
            return Task::none();
        }
        self.logs_in_flight = false;
        match res {
            Ok(entries) => {
                self.logs = entries;
            }
            Err(err) => {
                warn!(error = %err, "falha ao carregar logs combinados");
                self.logs.push(LogRecord {
                    ts_ms: current_unix_ms(),
                    source: String::from("ui"),
                    category: String::from("Aviso"),
                    message: err,
                });
            }
        }
        Task::none()
    }

    pub(crate) fn handle_reconnect_all(&mut self) -> Task<Message> {
        self.open_menu = None;
        self.daemon_epoch = self.daemon_epoch.wrapping_add(1);
        self.kde_epoch = self.kde_epoch.wrapping_add(1);
        self.advance_apply_generation();
        self.daemon_status = ServiceStatus::Connecting;
        self.kde_status = ServiceStatus::Connecting;
        self.apply_in_flight = false;
        self.pending_apply_plan = None;
        self.pending_apply_progress = None;
        self.pending_profile_persistence = None;
        self.pending_profile_apply = None;
        self.forced_snapshot_generation = None;
        self.forced_snapshot_vf_edit_revision = None;
        self.awaiting_post_apply_snapshot = false;
        self.telemetry_in_flight = false;
        self.pending_sync_in_flight = false;
        self.invalidate_vf_curve_request();
        self.logs_in_flight = false;
        Task::batch([
            self.fetch_daemon_snapshot_task(),
            self.fetch_kde_snapshot_task(),
            self.fetch_vf_curve_task(),
            self.fetch_logs_task(),
        ])
    }

    pub(crate) fn handle_reconnect_daemon(&mut self) -> Task<Message> {
        self.daemon_epoch = self.daemon_epoch.wrapping_add(1);
        self.advance_apply_generation();
        self.daemon_status = ServiceStatus::Connecting;
        self.apply_in_flight = false;
        self.pending_apply_plan = None;
        self.pending_apply_progress = None;
        self.pending_profile_persistence = None;
        self.pending_profile_apply = None;
        self.forced_snapshot_generation = None;
        self.forced_snapshot_vf_edit_revision = None;
        self.awaiting_post_apply_snapshot = false;
        self.telemetry_in_flight = false;
        self.invalidate_vf_curve_request();
        Task::batch([
            self.fetch_daemon_snapshot_task(),
            self.fetch_vf_curve_task(),
        ])
    }

    pub(crate) fn handle_reconnect_kde(&mut self) -> Task<Message> {
        self.kde_epoch = self.kde_epoch.wrapping_add(1);
        self.kde_status = ServiceStatus::Connecting;
        self.pending_sync_in_flight = false;
        self.fetch_kde_snapshot_task()
    }
}
