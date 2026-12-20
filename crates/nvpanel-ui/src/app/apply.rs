//! Fluxo de aplicacao em lote (`Applied -> Staged`), rollback de display e logs combinados.

use crate::app::{current_unix_ms, NvPanelApp};
use crate::ipc;
use crate::staged::{compute_diff, ChangeDomain, ColorState};
use crate::state::{BatchApplyOutcome, LogRecord, Message, ThreeDScope, ToastLevel};
use iced::Task;
use nvpanel_core::GpuProfile;
use std::collections::BTreeMap;
use tracing::{debug, warn};

const THREE_D_GLOBAL_ERROR: &str =
    "Persistencia global de variaveis 3D exige selecionar um perfil em 'Programa' ou salvar um perfil base.";
const MISSING_OUTPUT_ERROR: &str =
    "Nenhuma saida de video selecionada para aplicar alteracoes de display ou cor.";

#[derive(Debug, Clone)]
pub(crate) struct BatchApplyPlan {
    need_tuning: bool,
    need_vf: bool,
    need_display: bool,
    need_vibrance: bool,
    need_cal: bool,
    need_color_out: bool,
    need_three_d: bool,
    vf_validated: bool,
    profile_opt: Option<GpuProfile>,
    persist_boot: bool,
    persist_changed: bool,
    vf_offsets: BTreeMap<u8, i32>,
    output_name: Option<String>,
    mode_id: String,
    color: ColorState,
    three_d_target: Option<GpuProfile>,
}

pub(crate) fn validate_batch_apply_plan(
    app: &NvPanelApp,
) -> Result<Option<BatchApplyPlan>, String> {
    let diff = compute_diff(&app.applied, &app.staged);
    if diff.is_empty() || app.apply_in_flight {
        return Ok(None);
    }

    let need_tuning = diff
        .iter()
        .any(|c| matches!(c.domain, ChangeDomain::Tuning | ChangeDomain::Fan));
    let need_vf = diff.iter().any(|c| c.domain == ChangeDomain::VfCurve);
    let need_display = diff.iter().any(|c| c.domain == ChangeDomain::Display);
    let need_vibrance = app.applied.color.vibrance != app.staged.color.vibrance;
    let need_cal = app.applied.color.calibration != app.staged.color.calibration;
    let need_color_out = diff.iter().any(|c| c.domain == ChangeDomain::ColorOutput);
    let need_three_d = diff.iter().any(|c| c.domain == ChangeDomain::ThreeD);

    let needs_output = need_display || need_vibrance || need_cal || need_color_out;
    let output_name = app
        .selected_output
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    if needs_output && output_name.is_none() {
        return Err(String::from(MISSING_OUTPUT_ERROR));
    }
    if need_display && app.staged.display.selected_mode_id.is_empty() {
        return Err(String::from(
            "Nenhum modo de video selecionado para aplicar na saida atual.",
        ));
    }

    let three_d_target = if app.three_d_scope == ThreeDScope::Program {
        app.selected_three_d_program
            .as_deref()
            .filter(|s| !s.is_empty())
            .and_then(|_| app.selected_profile_detail.clone())
            .map(|mut p| {
                p.env_3d = app.staged.three_d.env_3d.clone();
                p
            })
    } else {
        None
    };
    if need_three_d && three_d_target.is_none() {
        return Err(String::from(THREE_D_GLOBAL_ERROR));
    }

    let vf_validated = app
        .daemon_diagnostics
        .as_ref()
        .is_some_and(|d| d.vf_write_validated);

    let target_profile_name = if app.staged.tuning.profile_name.is_empty()
        || (app.staged.tuning.profile_name == "stock" && need_tuning)
    {
        String::from("custom")
    } else {
        app.staged.tuning.profile_name.clone()
    };

    let persist_changed = app.applied.tuning.persist_boot != app.staged.tuning.persist_boot;
    let profile_opt = if need_tuning || persist_changed {
        Some(
            app.staged
                .tuning
                .build_profile(&target_profile_name, vf_validated)?,
        )
    } else {
        None
    };

    Ok(Some(BatchApplyPlan {
        need_tuning,
        need_vf,
        need_display,
        need_vibrance,
        need_cal,
        need_color_out,
        need_three_d,
        vf_validated,
        profile_opt,
        persist_boot: app.staged.tuning.persist_boot,
        persist_changed,
        vf_offsets: app.staged.tuning.vf_offsets_khz.clone(),
        output_name,
        mode_id: app.staged.display.selected_mode_id.clone(),
        color: app.staged.color.clone(),
        three_d_target,
    }))
}

impl NvPanelApp {
    pub(crate) fn start_batch_apply(&mut self) -> Task<Message> {
        let plan = match validate_batch_apply_plan(self) {
            Ok(Some(plan)) => plan,
            Ok(None) => return Task::none(),
            Err(err) => {
                self.show_toast(ToastLevel::Error, err);
                return Task::none();
            }
        };

        self.apply_in_flight = true;
        let epoch = self.daemon_epoch;
        Task::perform(execute_batch_apply(plan), move |res| {
            Message::BatchApplyFinished(epoch, res)
        })
    }

    pub(crate) fn handle_batch_apply_finished(
        &mut self,
        epoch: u64,
        res: Result<BatchApplyOutcome, String>,
    ) -> Task<Message> {
        if epoch != self.daemon_epoch {
            return Task::none();
        }
        self.apply_in_flight = false;
        match res {
            Ok(outcome) => {
                self.applied = self.staged.clone();
                if let Some(chg) = outcome.pending_display_change {
                    self.pending_change = chg;
                }
                self.chart_caches.invalidate_vf();
                self.chart_caches.invalidate_fan();
                self.chart_caches.invalidate_color();
                self.chart_caches.invalidate_monitor();

                let summary = if outcome.done.is_empty() {
                    String::from("Alteracoes aplicadas via zbus.")
                } else {
                    format!("Aplicado: {}", outcome.done.join(", "))
                };
                self.show_toast(ToastLevel::Success, summary);
                Task::batch([
                    self.fetch_daemon_snapshot_task(),
                    self.fetch_kde_snapshot_task(),
                    self.fetch_logs_task(),
                ])
            }
            Err(err) => {
                self.show_toast(ToastLevel::Error, err);
                self.fetch_logs_task()
            }
        }
    }
}

async fn execute_batch_apply(plan: BatchApplyPlan) -> Result<BatchApplyOutcome, String> {
    let mut done = Vec::new();
    let mut pending_display_change = None;

    if let Some(ref prof) = plan.profile_opt {
        if plan.need_tuning {
            ipc::apply_profile(prof.clone()).await?;
            done.push(String::from("Tuning"));
        }
        if plan.persist_changed {
            let boot_prof = if plan.persist_boot {
                prof.clone()
            } else {
                GpuProfile::stock_default()
            };
            ipc::set_boot_profile(boot_prof).await?;
            done.push(String::from("Boot"));
        }
    }

    if plan.need_vf && plan.vf_validated {
        ipc::apply_vf_curve(plan.vf_offsets).await?;
        done.push(String::from("Curva V/F"));
    }

    if plan.need_display {
        let Some(ref out_name) = plan.output_name else {
            return Err(String::from(MISSING_OUTPUT_ERROR));
        };
        if plan.mode_id.is_empty() {
            return Err(String::from(
                "Nenhum modo de video selecionado para aplicar na saida atual.",
            ));
        }
        let chg = ipc::apply_mode(out_name.clone(), plan.mode_id).await?;
        pending_display_change = Some(chg);
        done.push(String::from("Modo de Video"));
    }

    if plan.need_vibrance {
        let Some(ref out_name) = plan.output_name else {
            return Err(String::from(MISSING_OUTPUT_ERROR));
        };
        let applied_vib = ipc::set_vibrance(out_name.clone(), plan.color.vibrance).await?;
        debug!(output = %out_name, vibrance = applied_vib, "Digital Vibrance aplicado");
        done.push(String::from("Digital Vibrance"));
    }

    if plan.need_cal {
        let Some(ref out_name) = plan.output_name else {
            return Err(String::from(MISSING_OUTPUT_ERROR));
        };
        let icc_path = ipc::apply_color_calibration(
            out_name.clone(),
            plan.color.target,
            plan.color.calibration,
        )
        .await?;
        debug!(output = %out_name, %icc_path, "calibracao ICC aplicada");
        done.push(String::from("Calibracao ICC"));
    }

    if plan.need_color_out {
        let Some(ref out_name) = plan.output_name else {
            return Err(String::from(MISSING_OUTPUT_ERROR));
        };
        ipc::set_color_output(
            out_name.clone(),
            plan.color.color_space,
            plan.color.color_range,
        )
        .await?;
        done.push(String::from("Saida de Cor"));
    }

    if plan.need_three_d {
        let Some(prof) = plan.three_d_target else {
            return Err(String::from(THREE_D_GLOBAL_ERROR));
        };
        ipc::save_profile(prof).await?;
        done.push(String::from("Configuracoes 3D"));
    }

    Ok(BatchApplyOutcome {
        done,
        pending_display_change,
    })
}

pub(crate) fn combine_log_results(
    daemon_res: Result<Vec<(u64, String, String)>, String>,
    kde_res: Result<Vec<(u64, String, String)>, String>,
) -> Result<Vec<LogRecord>, String> {
    let mut out = Vec::new();
    let now_ms = current_unix_ms();

    match (daemon_res, kde_res) {
        (Err(e_d), Err(e_k)) => {
            return Err(format!(
                "Falha ao consultar logs. Daemon: {e_d} | KDE: {e_k}"
            ));
        }
        (Ok(d_logs), Ok(k_logs)) => {
            for (ts_ms, category, message) in d_logs {
                out.push(LogRecord {
                    ts_ms,
                    source: String::from("daemon"),
                    category,
                    message,
                });
            }
            for (ts_ms, category, message) in k_logs {
                out.push(LogRecord {
                    ts_ms,
                    source: String::from("kde"),
                    category,
                    message,
                });
            }
        }
        (Ok(d_logs), Err(e_k)) => {
            warn!(error = %e_k, "falha ao consultar logs do agente KDE");
            for (ts_ms, category, message) in d_logs {
                out.push(LogRecord {
                    ts_ms,
                    source: String::from("daemon"),
                    category,
                    message,
                });
            }
            out.push(LogRecord {
                ts_ms: now_ms,
                source: String::from("kde"),
                category: String::from("Aviso"),
                message: format!("Falha ao consultar logs do agente KDE: {e_k}"),
            });
        }
        (Err(e_d), Ok(k_logs)) => {
            warn!(error = %e_d, "falha ao consultar logs do daemon");
            out.push(LogRecord {
                ts_ms: now_ms,
                source: String::from("daemon"),
                category: String::from("Aviso"),
                message: format!("Falha ao consultar logs do daemon: {e_d}"),
            });
            for (ts_ms, category, message) in k_logs {
                out.push(LogRecord {
                    ts_ms,
                    source: String::from("kde"),
                    category,
                    message,
                });
            }
        }
    }

    out.sort_by_key(|r| r.ts_ms);
    Ok(out)
}

pub(crate) async fn fetch_combined_logs() -> Result<Vec<LogRecord>, String> {
    let daemon_res = ipc::fetch_daemon_logs().await;
    let kde_res = ipc::fetch_kde_logs().await;
    combine_log_results(daemon_res, kde_res)
}
