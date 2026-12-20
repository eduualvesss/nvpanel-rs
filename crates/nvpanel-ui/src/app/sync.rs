//! Sincronizacao assincrona com `org.nvpanel.Daemon` e `org.nvpanel.Kde`,
//! preservando `staged` sujo e invalidando `chart_caches` nos dominios corretos.

use crate::app::apply::fetch_combined_logs;
use crate::app::{current_unix_ms, NvPanelApp};
use crate::ipc::{self, DaemonSnapshot, KdeSnapshot};
use crate::staged::{compute_diff, TuningState};
use crate::state::{read_output_edid_limits, LogRecord, Message, ServiceStatus};
use iced::Task;
use nvpanel_core::{ColorRangeKind, ColorSpaceKind, GpuTelemetry, PendingDisplayChange, VfPoint};
use tracing::warn;

impl NvPanelApp {
    pub(crate) fn fetch_daemon_snapshot_task(&mut self) -> Task<Message> {
        let epoch = self.daemon_epoch;
        Task::perform(ipc::fetch_daemon_snapshot(), move |res| {
            Message::DaemonSnapshotLoaded(epoch, res.map(Box::new))
        })
    }

    pub(crate) fn fetch_kde_snapshot_task(&mut self) -> Task<Message> {
        let epoch = self.kde_epoch;
        Task::perform(ipc::fetch_kde_snapshot(), move |res| {
            Message::KdeSnapshotLoaded(epoch, res)
        })
    }

    pub(crate) fn fetch_vf_curve_task(&mut self) -> Task<Message> {
        if self.vf_curve_in_flight {
            return Task::none();
        }
        self.vf_curve_in_flight = true;
        let epoch = self.daemon_epoch;
        Task::perform(ipc::fetch_vf_curve(), move |res| {
            Message::VfCurveLoaded(epoch, res)
        })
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

    pub(crate) fn fetch_profile_detail_task(&mut self, name: String) -> Task<Message> {
        self.profile_detail_request_id = self.profile_detail_request_id.wrapping_add(1);
        let req_id = self.profile_detail_request_id;
        let epoch = self.daemon_epoch;
        Task::perform(ipc::fetch_profile(name), move |res| {
            Message::ProfileDetailLoaded(epoch, req_id, res.map(Box::new))
        })
    }

    pub(crate) fn handle_daemon_snapshot_loaded(
        &mut self,
        epoch: u64,
        res: Result<Box<DaemonSnapshot>, String>,
    ) -> Task<Message> {
        if epoch != self.daemon_epoch {
            return Task::none();
        }
        match res {
            Ok(snap) => {
                let was_dirty = !compute_diff(&self.applied, &self.staged).is_empty();
                self.daemon_status = ServiceStatus::Connected;
                self.history.push(&snap.telemetry);
                self.saved_profiles = snap.profiles;
                self.boot_profile = Some(snap.boot_profile.clone());
                self.active_leases = snap.leases;
                self.daemon_diagnostics = Some(snap.diagnostics);

                let boot_name =
                    (snap.boot_profile.name != "stock").then_some(snap.boot_profile.name.as_str());
                let new_tuning = TuningState::from_telemetry(&snap.telemetry, boot_name);
                self.applied.tuning = new_tuning.clone();
                if !was_dirty {
                    self.staged.tuning = new_tuning;
                    self.sync_input_buffers_from_staged();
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
        if epoch != self.daemon_epoch {
            return Task::none();
        }
        self.vf_curve_in_flight = false;
        match res {
            Ok(points) => {
                self.vf_curve = points;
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
        self.daemon_status = ServiceStatus::Connecting;
        self.kde_status = ServiceStatus::Connecting;
        self.apply_in_flight = false;
        self.telemetry_in_flight = false;
        self.pending_sync_in_flight = false;
        self.vf_curve_in_flight = false;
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
        self.daemon_status = ServiceStatus::Connecting;
        self.apply_in_flight = false;
        self.telemetry_in_flight = false;
        self.vf_curve_in_flight = false;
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
