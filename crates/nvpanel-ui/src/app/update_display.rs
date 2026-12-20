//! Handlers de eventos para Display (Tela 6) e Cor da Area de Trabalho (Tela 7).

use crate::app::NvPanelApp;
use crate::ipc;
use crate::state::{read_output_edid_limits, ColorChannelSelection, Message, ToastLevel};
use iced::{clipboard, Task};
use nvpanel_core::{ColorCalibration, ColorRangeKind, ColorSpaceKind, PendingDisplayChange};

impl NvPanelApp {
    pub(crate) fn update_display_and_color(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::SelectOutput(name) => {
                self.selected_output = Some(name.clone());
                self.selected_edid_limits = read_output_edid_limits(&name);
                if let Some(out) = self.outputs.iter().find(|o| o.name == name) {
                    self.applied.display.selected_mode_id = out.current_mode_id.clone();
                    self.staged.display.selected_mode_id = out.current_mode_id.clone();
                    self.applied.color.vibrance = out.vibrance;
                    self.staged.color.vibrance = out.vibrance;
                }
                self.chart_caches.invalidate_monitor();
                self.chart_caches.invalidate_color();
                Task::none()
            }
            Message::SelectMode(id) => {
                self.staged.display.selected_mode_id = id;
                self.chart_caches.invalidate_monitor();
                Task::none()
            }
            Message::SelectRefreshForCurrentRes(label) => {
                let target_hz = label
                    .trim_end_matches(" Hz")
                    .trim()
                    .parse::<f64>()
                    .unwrap_or(0.0);
                if let Some(out) = self.active_output() {
                    let cur_id = &self.staged.display.selected_mode_id;
                    if let Some(cur_mode) = out.modes.iter().find(|m| &m.id == cur_id) {
                        if let Some(found) = out.modes.iter().find(|m| {
                            m.width == cur_mode.width
                                && m.height == cur_mode.height
                                && ((f64::from(m.refresh_mhz) / 1000.0) - target_hz).abs() < 0.05
                        }) {
                            self.staged.display.selected_mode_id = found.id.clone();
                            self.chart_caches.invalidate_monitor();
                        }
                    }
                }
                Task::none()
            }
            Message::ToggleCustomModeForm => {
                self.custom_mode_form.expanded = !self.custom_mode_form.expanded;
                Task::none()
            }
            Message::CustomWidthChanged(v) => {
                self.custom_mode_form.width = v;
                Task::none()
            }
            Message::CustomHeightChanged(v) => {
                self.custom_mode_form.height = v;
                Task::none()
            }
            Message::CustomRefreshChanged(v) => {
                self.custom_mode_form.refresh_hz = v;
                Task::none()
            }
            Message::CustomTimingSelected(t) => {
                self.custom_mode_form.timing = t;
                Task::none()
            }
            Message::AddCustomMode => {
                let Some(out_name) = self.selected_output.clone() else {
                    self.show_toast(ToastLevel::Error, "Nenhuma saida de video selecionada.");
                    return Task::none();
                };
                match self.custom_mode_form.build_request(&out_name) {
                    Ok(req) => {
                        self.busy_action = true;
                        Task::perform(ipc::add_custom_mode(req), Message::CustomModeAdded)
                    }
                    Err(err) => {
                        self.show_toast(ToastLevel::Error, err);
                        Task::none()
                    }
                }
            }
            Message::CustomModeAdded(res) => {
                self.busy_action = false;
                match res {
                    Ok(()) => {
                        self.show_toast(
                            ToastLevel::Success,
                            "Modo customizado adicionado no KWin.",
                        );
                        self.fetch_kde_snapshot_task()
                    }
                    Err(err) => {
                        self.show_toast(ToastLevel::Error, err);
                        Task::none()
                    }
                }
            }
            Message::RemoveCustomMode(idx) => {
                let Some(out_name) = self.selected_output.clone() else {
                    self.show_toast(ToastLevel::Error, "Nenhuma saida de video selecionada.");
                    return Task::none();
                };
                self.busy_action = true;
                Task::perform(
                    ipc::remove_custom_mode(out_name, idx),
                    Message::CustomModeRemoved,
                )
            }
            Message::CustomModeRemoved(res) => {
                self.busy_action = false;
                match res {
                    Ok(()) => {
                        self.show_toast(ToastLevel::Success, "Modo customizado removido.");
                        self.fetch_kde_snapshot_task()
                    }
                    Err(err) => {
                        self.show_toast(ToastLevel::Error, err);
                        Task::none()
                    }
                }
            }
            Message::ConfirmDisplayChange => {
                let token = self.pending_change.token.clone();
                if token.is_empty() {
                    return Task::none();
                }
                self.busy_action = true;
                Task::perform(
                    ipc::confirm_display_change(token),
                    Message::DisplayChangeActionFinished,
                )
            }
            Message::RevertDisplayChange => {
                self.busy_action = true;
                Task::perform(
                    ipc::revert_display_change(),
                    Message::DisplayChangeActionFinished,
                )
            }
            Message::DisplayChangeActionFinished(res) => {
                self.busy_action = false;
                match res {
                    Ok(()) => {
                        self.pending_change = PendingDisplayChange::none();
                        self.show_toast(ToastLevel::Info, "Alteracao de display concluida.");
                        self.fetch_kde_snapshot_task()
                    }
                    Err(err) => {
                        self.show_toast(ToastLevel::Error, err);
                        Task::none()
                    }
                }
            }
            Message::CopyGamescopeCommand(cmd) => clipboard::write(cmd)
                .map(|()| Message::ClipboardCopied(String::from("Comando Gamescope copiado."))),
            Message::SelectColorTarget(target) => {
                self.staged.color.target = target;
                Task::none()
            }
            Message::SelectColorChannel(ch) => {
                self.selected_color_channel = ch;
                Task::none()
            }
            Message::VibranceChanged(v) => {
                self.staged.color.vibrance = v.clamp(-1024, 1023);
                self.chart_caches.invalidate_color();
                Task::none()
            }
            Message::CalibrationGammaChanged(g) => {
                if g.is_finite() {
                    let milli = (g * 1000.0).round().clamp(500.0, 2500.0) as u32;
                    match self.selected_color_channel {
                        ColorChannelSelection::All => {
                            self.staged.color.calibration.gamma_r_milli = milli;
                            self.staged.color.calibration.gamma_g_milli = milli;
                            self.staged.color.calibration.gamma_b_milli = milli;
                        }
                        ColorChannelSelection::Red => {
                            self.staged.color.calibration.gamma_r_milli = milli;
                        }
                        ColorChannelSelection::Green => {
                            self.staged.color.calibration.gamma_g_milli = milli;
                        }
                        ColorChannelSelection::Blue => {
                            self.staged.color.calibration.gamma_b_milli = milli;
                        }
                    }
                    self.chart_caches.invalidate_color();
                }
                Task::none()
            }
            Message::CalibrationBrightnessChanged(b) => {
                if b.is_finite() {
                    self.staged.color.calibration.brightness_milli =
                        (b * 1000.0).round().clamp(-500.0, 500.0) as i32;
                    self.chart_caches.invalidate_color();
                }
                Task::none()
            }
            Message::CalibrationContrastChanged(c) => {
                if c.is_finite() {
                    self.staged.color.calibration.contrast_milli =
                        (c * 1000.0).round().clamp(500.0, 2000.0) as u32;
                    self.chart_caches.invalidate_color();
                }
                Task::none()
            }
            Message::ColorSpaceSelected(space) => {
                self.staged.color.color_space = space;
                Task::none()
            }
            Message::ColorRangeSelected(range) => {
                self.staged.color.color_range = range;
                Task::none()
            }
            Message::ReapplySavedColor => {
                Task::perform(ipc::reapply_saved_color(), Message::SavedColorReapplied)
            }
            Message::SavedColorReapplied(res) => {
                match res {
                    Ok(count) => self.show_toast(
                        ToastLevel::Success,
                        format!("Configuracoes de cor reaplicadas ({count} item(ns))."),
                    ),
                    Err(err) => self.show_toast(ToastLevel::Error, err),
                }
                self.fetch_kde_snapshot_task()
            }
            Message::ResetDesktopColorStaged => {
                self.staged.color.vibrance = 0;
                self.staged.color.calibration = ColorCalibration::identity();
                self.staged.color.color_space = ColorSpaceKind::Rgb;
                self.staged.color.color_range = ColorRangeKind::Full;
                self.chart_caches.invalidate_color();
                Task::none()
            }
            other => self.update_three_d_profiles_and_logs(other),
        }
    }
}
