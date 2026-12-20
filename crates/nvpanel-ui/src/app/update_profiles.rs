//! Handlers de eventos para Configuracoes 3D (Tela 8), Perfis/Leases (Tela 9) e Logs (Tela 10).

use crate::app::{current_unix_secs, NvPanelApp};
use crate::ipc;
use crate::staged::TuningState;
use crate::state::{Message, NewProfileModal, Screen, ThreeDScope, ToastLevel};
use crate::views::daemon_logs::build_diagnostics_report;
use iced::{clipboard, Task};
use nvpanel_core::{validate_profile_name, validate_vibrance};

impl NvPanelApp {
    pub(crate) fn update_three_d_profiles_and_logs(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::SelectThreeDScope(scope) => {
                self.three_d_scope = scope;
                Task::none()
            }
            Message::SelectThreeDProgram(prog) => {
                if prog != "(nenhum perfil salvo)" {
                    self.selected_three_d_program = Some(prog.clone());
                    return self.fetch_profile_detail_task(prog);
                }
                Task::none()
            }
            Message::SelectThreeDRow(key) => {
                self.selected_three_d_key = key;
                Task::none()
            }
            Message::SetThreeDOption(key, value) => {
                self.selected_three_d_key = key.clone();
                if value.is_empty() {
                    self.staged.three_d.env_3d.remove(&key);
                } else {
                    self.staged.three_d.env_3d.insert(key, value);
                }
                Task::none()
            }
            Message::SaveProgramThreeD => self.start_batch_apply(),
            Message::SelectProfile(name) => {
                self.selected_profile_name = Some(name.clone());
                self.pending_delete_profile = None;
                self.fetch_profile_detail_task(name)
            }
            Message::ProfileDetailLoaded(epoch, req_id, res) => {
                if epoch != self.daemon_epoch || req_id != self.profile_detail_request_id {
                    return Task::none();
                }
                match res {
                    Ok(prof) => {
                        let p = *prof;
                        if p.gamescope.width > 0 {
                            self.inspector_gs_width = p.gamescope.width.to_string();
                        }
                        if p.gamescope.height > 0 {
                            self.inspector_gs_height = p.gamescope.height.to_string();
                        }
                        if p.gamescope.refresh_hz > 0 {
                            self.inspector_gs_hz = p.gamescope.refresh_hz.to_string();
                        }
                        if matches!(
                            self.active_screen,
                            Screen::ClocksPower | Screen::Overview | Screen::FanControl
                        ) {
                            let def_pw = self
                                .telemetry
                                .as_ref()
                                .map(|t| t.power_default_mw)
                                .unwrap_or(120_000);
                            let is_boot =
                                self.boot_profile.as_ref().is_some_and(|b| b.name == p.name);
                            self.staged.tuning = TuningState::from_profile(&p, def_pw, is_boot);
                            self.staged.three_d.env_3d = p.env_3d.clone();
                            self.sync_input_buffers_from_staged();
                            self.chart_caches.invalidate_vf();
                            self.chart_caches.invalidate_fan();
                        } else if self.active_screen == Screen::Manage3d
                            && self.three_d_scope == ThreeDScope::Program
                        {
                            self.applied.three_d.env_3d = p.env_3d.clone();
                            self.staged.three_d.env_3d = p.env_3d.clone();
                        }
                        self.selected_profile_detail = Some(p);
                        Task::none()
                    }
                    Err(err) => {
                        self.show_toast(ToastLevel::Error, err);
                        Task::none()
                    }
                }
            }
            Message::OpenNewProfileModal => {
                self.open_menu = None;
                self.new_profile_modal = NewProfileModal {
                    open: true,
                    preset: String::from("stock"),
                    ..NewProfileModal::default()
                };
                Task::none()
            }
            Message::CloseNewProfileModal => {
                self.new_profile_modal.open = false;
                Task::none()
            }
            Message::ModalProfileNameChanged(v) => {
                self.new_profile_modal.name = v;
                self.new_profile_modal.error = None;
                Task::none()
            }
            Message::ModalProfileExecChanged(v) => {
                self.new_profile_modal.executable = v;
                Task::none()
            }
            Message::ModalProfilePresetChanged(v) => {
                self.new_profile_modal.preset = v;
                Task::none()
            }
            Message::ModalProfileVibranceChanged(v) => {
                self.new_profile_modal.vibrance_override = v;
                Task::none()
            }
            Message::ModalProfileAutoSwitchToggled(v) => {
                self.new_profile_modal.auto_switch = v;
                Task::none()
            }
            Message::ModalProfileGamescopeToggled(v) => {
                self.new_profile_modal.gamescope_enabled = v;
                Task::none()
            }
            Message::ConfirmCreateProfile => self.handle_confirm_create_profile(),
            Message::InspectorAutoSwitchToggled(v) => {
                if let Some(ref mut p) = self.selected_profile_detail {
                    p.auto_switch = v;
                }
                Task::none()
            }
            Message::InspectorExecChanged(v) => {
                if let Some(ref mut p) = self.selected_profile_detail {
                    p.process_name = v;
                }
                Task::none()
            }
            Message::InspectorPresetChanged(v) => {
                if let Some(ref mut p) = self.selected_profile_detail {
                    if v == "stock" {
                        p.core.offset_mhz = 0;
                        p.mem_offset_mhz = 0;
                    }
                }
                Task::none()
            }
            Message::InspectorFanModeChanged(mode) => {
                if let Some(ref mut p) = self.selected_profile_detail {
                    p.fan.mode = mode;
                }
                Task::none()
            }
            Message::InspectorHasVibranceToggled(v) => {
                if let Some(ref mut p) = self.selected_profile_detail {
                    p.has_vibrance_override = v;
                }
                Task::none()
            }
            Message::InspectorVibranceChanged(v) => {
                if let Some(ref mut p) = self.selected_profile_detail {
                    p.vibrance_override = v.clamp(-1024, 1023);
                }
                Task::none()
            }
            Message::InspectorGamescopeToggled(v) => {
                if let Some(ref mut p) = self.selected_profile_detail {
                    p.gamescope.enabled = v;
                    if v && p.gamescope.output_width == 0 {
                        p.gamescope.width = 1280;
                        p.gamescope.height = 1024;
                        p.gamescope.output_width = 1920;
                        p.gamescope.output_height = 1080;
                        p.gamescope.refresh_hz = 180;
                        p.gamescope.stretch = true;
                    }
                }
                Task::none()
            }
            Message::InspectorGamescopeWidthChanged(v) => {
                self.inspector_gs_width = v.clone();
                if let (Some(ref mut p), Ok(w)) = (&mut self.selected_profile_detail, v.parse()) {
                    p.gamescope.width = w;
                }
                Task::none()
            }
            Message::InspectorGamescopeHeightChanged(v) => {
                self.inspector_gs_height = v.clone();
                if let (Some(ref mut p), Ok(h)) = (&mut self.selected_profile_detail, v.parse()) {
                    p.gamescope.height = h;
                }
                Task::none()
            }
            Message::InspectorGamescopeHzChanged(v) => {
                self.inspector_gs_hz = v.clone();
                if let (Some(ref mut p), Ok(hz)) = (&mut self.selected_profile_detail, v.parse()) {
                    p.gamescope.refresh_hz = hz;
                }
                Task::none()
            }
            Message::InspectorGamescopeStretchToggled(v) => {
                if let Some(ref mut p) = self.selected_profile_detail {
                    p.gamescope.stretch = v;
                }
                Task::none()
            }
            Message::SaveSelectedProfileChanges => {
                let Some(prof) = self.selected_profile_detail.clone() else {
                    return Task::none();
                };
                let epoch = self.daemon_epoch;
                let msg = format!("Perfil '{}' salvo.", prof.name);
                Task::perform(ipc::save_profile(prof), move |res| {
                    Message::ProfileMutationFinished(epoch, msg.clone(), res)
                })
            }
            Message::ApplySelectedProfileNow => {
                let Some(prof) = self.selected_profile_detail.clone() else {
                    return Task::none();
                };
                let epoch = self.daemon_epoch;
                let msg = format!("Perfil '{}' aplicado.", prof.name);
                Task::perform(ipc::apply_saved_profile(prof.name), move |res| {
                    Message::ProfileMutationFinished(epoch, msg.clone(), res)
                })
            }
            Message::SetSelectedProfileAsBoot => {
                let Some(prof) = self.selected_profile_detail.clone() else {
                    return Task::none();
                };
                let epoch = self.daemon_epoch;
                let msg = format!("Perfil '{}' definido para o boot.", prof.name);
                Task::perform(ipc::set_boot_profile(prof), move |res| {
                    Message::ProfileMutationFinished(epoch, msg.clone(), res)
                })
            }
            Message::RequestDeleteProfile(name) => {
                self.pending_delete_profile = Some(name);
                Task::none()
            }
            Message::CancelDeleteProfile => {
                self.pending_delete_profile = None;
                Task::none()
            }
            Message::ConfirmDeleteProfile(name) => {
                self.pending_delete_profile = None;
                if self.selected_profile_name.as_deref() == Some(name.as_str()) {
                    self.selected_profile_name = None;
                    self.selected_profile_detail = None;
                }
                let epoch = self.daemon_epoch;
                let msg = format!("Perfil '{name}' removido.");
                Task::perform(ipc::delete_profile(name), move |res| {
                    Message::ProfileMutationFinished(epoch, msg.clone(), res)
                })
            }
            Message::ReleaseLease(id) => {
                let epoch = self.daemon_epoch;
                Task::perform(ipc::release_lease(id), move |res| {
                    Message::LeaseReleased(epoch, res)
                })
            }
            Message::CopyLaunchCommand(cmd) => clipboard::write(cmd)
                .map(|()| Message::ClipboardCopied(String::from("Comando Steam copiado."))),
            Message::ProfileMutationFinished(epoch, ok_msg, res) => {
                if epoch != self.daemon_epoch {
                    return Task::none();
                }
                match res {
                    Ok(()) => self.show_toast(ToastLevel::Success, ok_msg),
                    Err(err) => self.show_toast(ToastLevel::Error, err),
                }
                self.fetch_daemon_snapshot_task()
            }
            Message::LeaseReleased(epoch, res) => {
                if epoch != self.daemon_epoch {
                    return Task::none();
                }
                match res {
                    Ok(()) => self.show_toast(ToastLevel::Success, "Lease liberado."),
                    Err(err) => self.show_toast(ToastLevel::Error, err),
                }
                self.fetch_daemon_snapshot_task()
            }
            Message::SelectLogFilter(f) => {
                self.log_filter = f;
                Task::none()
            }
            Message::ClearLogs => {
                self.logs.clear();
                self.show_toast(ToastLevel::Info, "Visualizacao local de logs limpa.");
                Task::none()
            }
            Message::RefreshLogs => self.fetch_logs_task(),
            Message::ExportDiagnostics => {
                self.open_menu = None;
                let report = build_diagnostics_report(self);
                let ts = current_unix_secs();
                let path = std::env::temp_dir().join(format!("nvpanel-diagnostics-{ts}.txt"));
                match std::fs::write(&path, &report) {
                    Ok(()) => {
                        self.show_toast(
                            ToastLevel::Success,
                            format!("Diagnostico exportado em {}", path.display()),
                        );
                        Task::none()
                    }
                    Err(err) => {
                        self.show_toast(ToastLevel::Error, format!("Falha ao exportar: {err}"));
                        Task::none()
                    }
                }
            }
            Message::CopyDiagnosticsReport => clipboard::write(build_diagnostics_report(self))
                .map(|()| Message::ClipboardCopied(String::from("Relatorio copiado."))),
            Message::CopyRecoveryGuide => {
                clipboard::write(nvpanel_core::bootloader_recovery_guide()).map(|()| {
                    Message::ClipboardCopied(String::from("Guia de recuperacao copiado."))
                })
            }
            Message::ClipboardCopied(msg) => {
                self.show_toast(ToastLevel::Success, msg);
                Task::none()
            }
            _ => Task::none(),
        }
    }

    fn handle_confirm_create_profile(&mut self) -> Task<Message> {
        let name = self.new_profile_modal.name.trim().to_owned();
        if let Err(err) = validate_profile_name(&name) {
            self.new_profile_modal.error = Some(err.to_string());
            return Task::none();
        }
        let mut profile = match self.staged.tuning.build_profile(
            &name,
            self.daemon_diagnostics
                .as_ref()
                .is_some_and(|d| d.vf_write_validated),
        ) {
            Ok(p) => p,
            Err(err) => {
                self.new_profile_modal.error = Some(err);
                return Task::none();
            }
        };
        profile.process_name = self.new_profile_modal.executable.trim().to_owned();
        profile.auto_switch = self.new_profile_modal.auto_switch;
        let vib_raw = self.new_profile_modal.vibrance_override.trim();
        if !vib_raw.is_empty() {
            match vib_raw
                .parse::<i32>()
                .ok()
                .and_then(|v| validate_vibrance(v).ok().map(|()| v))
            {
                Some(v) => {
                    profile.has_vibrance_override = true;
                    profile.vibrance_override = v;
                }
                None => {
                    self.new_profile_modal.error = Some(String::from(
                        "Vibrance invalido: use um inteiro entre -1024 e 1023.",
                    ));
                    return Task::none();
                }
            }
        }
        if self.new_profile_modal.gamescope_enabled {
            profile.gamescope = nvpanel_core::GamescopeConfig {
                enabled: true,
                width: 1280,
                height: 1024,
                output_width: 1920,
                output_height: 1080,
                refresh_hz: 180,
                stretch: true,
            };
        }
        self.new_profile_modal.open = false;
        self.selected_profile_name = Some(name.clone());
        let epoch = self.daemon_epoch;
        let msg_ok = format!("Perfil '{name}' criado.");
        Task::perform(ipc::save_profile(profile), move |res| {
            Message::ProfileMutationFinished(epoch, msg_ok.clone(), res)
        })
    }
}
