//! Fluxo de aplicacao em lote (`Applied -> Staged`), rollback de display e logs combinados.

use crate::app::{current_unix_ms, NvPanelApp};
use crate::ipc;
use crate::staged::{compute_diff, AppSettingsSnapshot, ChangeDomain, ColorState};
use crate::state::{BatchApplyOutcome, LogRecord, Message, Screen, ThreeDScope, ToastLevel};
use iced::Task;
use nvpanel_core::{CoreMode, GpuProfile};
use std::collections::{BTreeMap, BTreeSet};
use tracing::{debug, warn};

const THREE_D_GLOBAL_ERROR: &str =
    "Persistencia global de variaveis 3D exige selecionar um perfil em 'Programa' ou salvar um perfil base.";
const MISSING_OUTPUT_ERROR: &str =
    "Nenhuma saida de video selecionada para aplicar alteracoes de display ou cor.";

#[derive(Debug, Clone)]
pub(crate) struct BatchApplyPlan {
    pub(crate) need_tuning: bool,
    pub(crate) need_vf: bool,
    pub(crate) need_display: bool,
    pub(crate) need_vibrance: bool,
    pub(crate) need_cal: bool,
    pub(crate) need_color_out: bool,
    pub(crate) need_three_d: bool,
    pub(crate) vf_validated: bool,
    pub(crate) profile_opt: Option<GpuProfile>,
    pub(crate) persist_boot: bool,
    pub(crate) save_profile_to_disk: bool,
    pub(crate) update_boot_profile: bool,
    pub(crate) promoted_to_custom: bool,
    pub(crate) vf_offsets: BTreeMap<u8, i32>,
    pub(crate) output_name: Option<String>,
    pub(crate) mode_id: String,
    pub(crate) color: ColorState,
    pub(crate) three_d_target: Option<GpuProfile>,
    pub(crate) snapshot_for_apply: AppSettingsSnapshot,
    pub(crate) attempted_domains: BTreeSet<ChangeDomain>,
}

impl BatchApplyPlan {
    pub(crate) fn has_separate_vf_apply(&self) -> bool {
        let profile_handles_vf = self.need_tuning
            && self.profile_opt.as_ref().is_some_and(|p| {
                p.core.mode == CoreMode::NvApiVfCurve
                    || (p.core.mode == CoreMode::NvmlOffset && self.vf_offsets.is_empty())
            });
        self.need_vf && self.vf_validated && !profile_handles_vf
    }
}

pub(crate) fn screen_owned_domains(screen: Screen) -> &'static [ChangeDomain] {
    match screen {
        Screen::ClocksPower => &[ChangeDomain::Tuning],
        Screen::VfCurve => &[ChangeDomain::VfCurve],
        Screen::FanControl => &[ChangeDomain::Fan],
        Screen::Resolution => &[ChangeDomain::Display],
        Screen::DesktopColor => &[ChangeDomain::Color, ChangeDomain::ColorOutput],
        Screen::Manage3d => &[ChangeDomain::ThreeD],
        Screen::Overview | Screen::Realtime | Screen::AppProfiles | Screen::DaemonLogs => &[],
    }
}

pub(crate) fn apply_domain_snapshot(
    target: &mut AppSettingsSnapshot,
    source: &AppSettingsSnapshot,
    domain: ChangeDomain,
) {
    match domain {
        ChangeDomain::Tuning => {
            target.tuning.profile_name = source.tuning.profile_name.clone();
            target.tuning.core_offset_mhz = source.tuning.core_offset_mhz;
            target.tuning.mem_offset_mhz = source.tuning.mem_offset_mhz;
            target.tuning.power_limit_mw = source.tuning.power_limit_mw;
            target.tuning.temp_limit_c = source.tuning.temp_limit_c;
            target.tuning.persist_boot = source.tuning.persist_boot;
        }
        ChangeDomain::VfCurve => {
            target.tuning.vf_offsets_khz = source.tuning.vf_offsets_khz.clone();
        }
        ChangeDomain::Fan => {
            target.tuning.fan_mode = source.tuning.fan_mode;
            target.tuning.manual_fan_speed = source.tuning.manual_fan_speed;
            target.tuning.zero_rpm = source.tuning.zero_rpm;
            target.tuning.fan_curve = source.tuning.fan_curve.clone();
            target.tuning.fan_update_interval_ms = source.tuning.fan_update_interval_ms;
        }
        ChangeDomain::Display => {
            target.display = source.display.clone();
        }
        ChangeDomain::Color => {
            target.color.vibrance = source.color.vibrance;
            target.color.target = source.color.target;
            target.color.calibration = source.color.calibration;
        }
        ChangeDomain::ColorOutput => {
            target.color.color_space = source.color.color_space;
            target.color.color_range = source.color.color_range;
        }
        ChangeDomain::ThreeD => {
            target.three_d = source.three_d.clone();
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BootPersistenceActions {
    pub(crate) save_profile: bool,
    pub(crate) set_boot_to_profile: bool,
    pub(crate) reset_boot_to_stock: bool,
}

impl BootPersistenceActions {
    pub(crate) fn need_disk_profile(self) -> bool {
        self.save_profile || self.set_boot_to_profile
    }
}

pub(crate) fn boot_profile_persistence_actions(
    save_profile_to_disk: bool,
    update_boot_profile: bool,
    persist_boot: bool,
) -> BootPersistenceActions {
    BootPersistenceActions {
        save_profile: save_profile_to_disk,
        set_boot_to_profile: update_boot_profile && persist_boot,
        reset_boot_to_stock: update_boot_profile && !persist_boot,
    }
}

pub(crate) fn merge_disk_profile_for_save(
    prof: &GpuProfile,
    existing: Option<&GpuProfile>,
    three_d_target: Option<&GpuProfile>,
    need_three_d: bool,
) -> (GpuProfile, bool) {
    let mut disk_prof = prof.clone();
    if let Some(ex) = existing {
        disk_prof.process_name = ex.process_name.clone();
        disk_prof.auto_switch = ex.auto_switch;
        disk_prof.has_vibrance_override = ex.has_vibrance_override;
        disk_prof.vibrance_override = ex.vibrance_override;
        disk_prof.gamescope = ex.gamescope.clone();
        disk_prof.env_3d = ex.env_3d.clone();
    }
    let merged_three_d = match three_d_target {
        Some(td) if need_three_d && td.name == prof.name => {
            disk_prof.env_3d = td.env_3d.clone();
            true
        }
        _ => false,
    };
    (disk_prof, merged_three_d)
}

pub(crate) fn merge_three_d_only(target: &GpuProfile, existing: Option<GpuProfile>) -> GpuProfile {
    let mut disk_prof = existing.unwrap_or_else(|| target.clone());
    disk_prof.env_3d = target.env_3d.clone();
    disk_prof
}

fn revert_foreign_failed_domains(
    staged: &AppSettingsSnapshot,
    applied: &AppSettingsSnapshot,
    failed_domains: &BTreeSet<ChangeDomain>,
    owned: &[ChangeDomain],
) -> AppSettingsSnapshot {
    let mut effective = staged.clone();
    if owned.is_empty() {
        return effective;
    }
    for &dom in failed_domains {
        if !owned.contains(&dom) {
            let keep_zeroed_core_offset = dom == ChangeDomain::Tuning
                && owned.contains(&ChangeDomain::VfCurve)
                && applied.tuning.core_offset_mhz != 0
                && effective.tuning.core_offset_mhz == 0;
            apply_domain_snapshot(&mut effective, applied, dom);
            if keep_zeroed_core_offset {
                effective.tuning.core_offset_mhz = 0;
            }
        }
    }
    effective
}

#[cfg(test)]
pub(crate) fn validate_batch_apply_plan(
    app: &NvPanelApp,
) -> Result<Option<BatchApplyPlan>, String> {
    validate_batch_apply_plan_with_domains(app).map_err(|(_, msg)| msg)
}

pub(crate) fn validate_batch_apply_plan_with_domains(
    app: &NvPanelApp,
) -> Result<Option<BatchApplyPlan>, (BTreeSet<ChangeDomain>, String)> {
    if app.apply_in_flight {
        return Ok(None);
    }
    if let Some(plan) = &app.pending_profile_persistence {
        return Ok(Some(plan.clone()));
    }

    let owned = screen_owned_domains(app.active_screen);
    let effective_staged =
        revert_foreign_failed_domains(&app.staged, &app.applied, &app.failed_domains, owned);
    let diff = compute_diff(&app.applied, &effective_staged);
    if diff.is_empty() {
        return Ok(None);
    }

    let attempted_domains: BTreeSet<ChangeDomain> = diff.iter().map(|c| c.domain).collect();

    let need_tuning = diff
        .iter()
        .any(|c| matches!(c.domain, ChangeDomain::Tuning | ChangeDomain::Fan));
    let need_vf = diff.iter().any(|c| c.domain == ChangeDomain::VfCurve);
    let need_display = diff.iter().any(|c| c.domain == ChangeDomain::Display);
    let need_vibrance = app.applied.color.vibrance != effective_staged.color.vibrance;
    let need_cal = app.applied.color.calibration != effective_staged.color.calibration;
    let need_color_out = diff.iter().any(|c| c.domain == ChangeDomain::ColorOutput);
    let need_three_d = diff.iter().any(|c| c.domain == ChangeDomain::ThreeD);

    let needs_output = need_display || need_vibrance || need_cal || need_color_out;
    let output_name = app
        .selected_output
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    if needs_output && output_name.is_none() {
        let mut fail_doms = BTreeSet::new();
        if need_display {
            fail_doms.insert(ChangeDomain::Display);
        }
        if need_vibrance || need_cal {
            fail_doms.insert(ChangeDomain::Color);
        }
        if need_color_out {
            fail_doms.insert(ChangeDomain::ColorOutput);
        }
        return Err((fail_doms, String::from(MISSING_OUTPUT_ERROR)));
    }
    if need_display && effective_staged.display.selected_mode_id.is_empty() {
        return Err((
            BTreeSet::from([ChangeDomain::Display]),
            String::from("Nenhum modo de video selecionado para aplicar na saida atual."),
        ));
    }

    let three_d_target = if app.three_d_scope == ThreeDScope::Program {
        app.selected_three_d_program
            .as_deref()
            .filter(|s| !s.is_empty())
            .and_then(|_| app.three_d_program_detail.clone())
            .map(|mut p| {
                p.env_3d = effective_staged.three_d.env_3d.clone();
                p
            })
    } else {
        None
    };
    if need_three_d && three_d_target.is_none() {
        return Err((
            BTreeSet::from([ChangeDomain::ThreeD]),
            String::from(THREE_D_GLOBAL_ERROR),
        ));
    }

    let vf_validated = app
        .daemon_diagnostics
        .as_ref()
        .is_some_and(|d| d.vf_write_validated);

    let def_pw = app
        .telemetry
        .as_ref()
        .map(|t| t.power_default_mw)
        .filter(|&v| v > 0)
        .unwrap_or(120_000);
    let def_temp = app
        .telemetry
        .as_ref()
        .map(|t| t.default_temp_limit_c)
        .filter(|&v| v > 0)
        .unwrap_or(83);
    let staged_is_pure_stock = effective_staged.tuning.profile_name == "stock"
        && effective_staged.tuning.core_offset_mhz == 0
        && effective_staged.tuning.mem_offset_mhz == 0
        && effective_staged.tuning.power_limit_mw == def_pw
        && effective_staged.tuning.temp_limit_c == def_temp
        && effective_staged.tuning.fan_mode == nvpanel_core::FanMode::Auto
        && effective_staged.tuning.vf_offsets_khz.is_empty();
    let explicit_stock_switch = staged_is_pure_stock && app.applied.tuning.profile_name != "stock";

    let promoted_to_custom = (effective_staged.tuning.profile_name.is_empty()
        || (effective_staged.tuning.profile_name == "stock" && !staged_is_pure_stock))
        && (need_tuning || need_vf);
    let target_profile_name = if promoted_to_custom {
        String::from("custom")
    } else {
        effective_staged.tuning.profile_name.clone()
    };

    let same_profile = app.applied.tuning.profile_name == target_profile_name;
    let save_profile_to_disk = target_profile_name != "stock"
        && (need_tuning || need_vf)
        && app.saved_profiles.iter().any(|p| p == &target_profile_name);
    let update_boot_profile = if effective_staged.tuning.persist_boot {
        !same_profile || !app.applied.tuning.persist_boot || need_tuning || need_vf
    } else {
        (same_profile && app.applied.tuning.persist_boot)
            || app
                .boot_profile
                .as_ref()
                .is_some_and(|b| b.name == target_profile_name && b.name != "stock")
    };
    let temp_supported = app.temp_limit_range_c().is_some();

    let profile_opt = if explicit_stock_switch {
        Some(GpuProfile::stock_default())
    } else if need_tuning || need_vf || save_profile_to_disk || update_boot_profile {
        let prof = effective_staged
            .tuning
            .build_profile_with_temp(&target_profile_name, vf_validated, temp_supported)
            .map_err(|err| {
                let mut fail_doms = BTreeSet::new();
                if !owned.is_empty() {
                    for &d in owned {
                        if attempted_domains.contains(&d) {
                            fail_doms.insert(d);
                        }
                    }
                }
                if fail_doms.is_empty() {
                    for &d in &attempted_domains {
                        if matches!(
                            d,
                            ChangeDomain::Tuning | ChangeDomain::Fan | ChangeDomain::VfCurve
                        ) {
                            fail_doms.insert(d);
                        }
                    }
                }
                (fail_doms, err)
            })?;
        Some(prof)
    } else {
        None
    };

    let vf_offsets = effective_staged.tuning.vf_offsets_khz.clone();
    let mode_id = effective_staged.display.selected_mode_id.clone();
    let color = effective_staged.color.clone();
    let mut snapshot_for_apply = effective_staged;
    snapshot_for_apply.tuning.profile_name = target_profile_name;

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
        persist_boot: snapshot_for_apply.tuning.persist_boot,
        save_profile_to_disk,
        update_boot_profile,
        promoted_to_custom,
        vf_offsets,
        output_name,
        mode_id,
        color,
        three_d_target,
        snapshot_for_apply,
        attempted_domains,
    }))
}

impl NvPanelApp {
    pub(crate) fn start_batch_apply(&mut self) -> Task<Message> {
        let plan = match validate_batch_apply_plan_with_domains(self) {
            Ok(Some(plan)) => plan,
            Ok(None) => return Task::none(),
            Err((domains, err)) => {
                self.failed_domains.extend(domains);
                self.last_apply_error = Some(err.clone());
                self.show_toast(ToastLevel::Error, err);
                return Task::none();
            }
        };

        self.invalidate_vf_curve_request();
        self.apply_in_flight = true;
        self.pending_apply_plan = Some(plan.clone());
        let epoch = self.daemon_epoch;
        Task::perform(execute_batch_apply(plan), move |res| {
            Message::BatchApplyFinished(
                epoch,
                res.map_err(|err| (err.message, err.persistence_pending)),
            )
        })
    }

    pub(crate) fn handle_batch_apply_finished(
        &mut self,
        epoch: u64,
        res: Result<BatchApplyOutcome, (String, bool)>,
    ) -> Task<Message> {
        if epoch != self.daemon_epoch {
            return Task::none();
        }
        self.apply_in_flight = false;
        let submitted_plan = self.pending_apply_plan.take();

        match res {
            Ok(outcome) => {
                self.pending_profile_persistence = None;
                if let Some(ref plan) = submitted_plan {
                    for &dom in &plan.attempted_domains {
                        apply_domain_snapshot(&mut self.applied, &plan.snapshot_for_apply, dom);
                        self.failed_domains.remove(&dom);
                    }
                    if plan.promoted_to_custom && self.staged.tuning.profile_name == "stock" {
                        self.staged.tuning.profile_name =
                            plan.snapshot_for_apply.tuning.profile_name.clone();
                    }
                    if self.failed_domains.is_empty() {
                        self.last_apply_error = None;
                    }
                } else {
                    self.applied = self.staged.clone();
                    self.failed_domains.clear();
                    self.last_apply_error = None;
                }

                if submitted_plan
                    .as_ref()
                    .is_none_or(|p| p.need_tuning || p.need_vf)
                {
                    self.awaiting_post_apply_snapshot = true;
                    if let Some(ref mut t) = self.telemetry {
                        t.core_offset_mhz = self.applied.tuning.core_offset_mhz;
                    }
                }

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
                    self.fetch_vf_curve_task(),
                    self.fetch_kde_snapshot_task(),
                    self.fetch_logs_task(),
                ])
            }
            Err((err, persistence_pending)) => {
                if persistence_pending {
                    if let Some(ref plan) = submitted_plan {
                        for &dom in &plan.attempted_domains {
                            apply_domain_snapshot(&mut self.applied, &plan.snapshot_for_apply, dom);
                            self.failed_domains.remove(&dom);
                        }
                        self.pending_profile_persistence = Some(plan.persistence_only_retry());
                    }
                } else if let Some(ref plan) = submitted_plan {
                    self.failed_domains
                        .extend(plan.attempted_domains.iter().copied());
                }
                self.last_apply_error = Some(err.clone());
                self.show_toast(ToastLevel::Error, err);
                Task::batch([
                    self.fetch_daemon_snapshot_task(),
                    self.fetch_vf_curve_task(),
                    self.fetch_kde_snapshot_task(),
                    self.fetch_logs_task(),
                ])
            }
        }
    }
}

impl BatchApplyPlan {
    fn persistence_only_retry(&self) -> Self {
        let mut retry = self.clone();
        retry.need_tuning = false;
        retry.need_vf = false;
        retry.need_display = false;
        retry.need_vibrance = false;
        retry.need_cal = false;
        retry.need_color_out = false;
        retry.attempted_domains.clear();
        retry
    }
}

#[derive(Debug)]
struct BatchApplyError {
    message: String,
    persistence_pending: bool,
}

impl From<String> for BatchApplyError {
    fn from(message: String) -> Self {
        Self {
            message,
            persistence_pending: false,
        }
    }
}

impl BatchApplyError {
    fn persistence(message: String) -> Self {
        Self {
            message,
            persistence_pending: true,
        }
    }
}

async fn execute_batch_apply(plan: BatchApplyPlan) -> Result<BatchApplyOutcome, BatchApplyError> {
    let mut done = Vec::new();
    let mut pending_display_change = None;
    let separate_vf = plan.has_separate_vf_apply();

    if let Some(ref prof) = plan.profile_opt {
        if plan.need_tuning {
            ipc::apply_profile(prof.clone()).await?;
            done.push(String::from("Tuning"));
            if prof.core.mode == CoreMode::NvApiVfCurve {
                done.push(String::from("Curva V/F"));
            }
        }
    }

    if separate_vf {
        ipc::apply_vf_curve(plan.vf_offsets).await?;
        done.push(String::from("Curva V/F"));
    }

    let mut three_d_already_saved = false;

    if let Some(ref prof) = plan.profile_opt {
        let actions = boot_profile_persistence_actions(
            plan.save_profile_to_disk,
            plan.update_boot_profile,
            plan.persist_boot,
        );
        if actions.need_disk_profile() {
            let existing = ipc::fetch_profile(prof.name.clone()).await.ok();
            let (disk_prof, merged_three_d) = merge_disk_profile_for_save(
                prof,
                existing.as_ref(),
                plan.three_d_target.as_ref(),
                plan.need_three_d,
            );
            if actions.save_profile || merged_three_d {
                ipc::save_profile(disk_prof.clone())
                    .await
                    .map_err(BatchApplyError::persistence)?;
                if actions.save_profile {
                    done.push(String::from("Perfil Salvo"));
                }
                if merged_three_d {
                    done.push(String::from("Configuracoes 3D"));
                    three_d_already_saved = true;
                }
            }
            if actions.set_boot_to_profile {
                ipc::set_boot_profile(disk_prof)
                    .await
                    .map_err(BatchApplyError::persistence)?;
                done.push(String::from("Boot"));
            }
        }
        if actions.reset_boot_to_stock {
            ipc::set_boot_profile(GpuProfile::stock_default())
                .await
                .map_err(BatchApplyError::persistence)?;
            done.push(String::from("Boot"));
        }
    }

    if plan.need_display {
        let Some(ref out_name) = plan.output_name else {
            return Err(String::from(MISSING_OUTPUT_ERROR).into());
        };
        if plan.mode_id.is_empty() {
            return Err(String::from(
                "Nenhum modo de video selecionado para aplicar na saida atual.",
            )
            .into());
        }
        let chg = ipc::apply_mode(out_name.clone(), plan.mode_id).await?;
        pending_display_change = Some(chg);
        done.push(String::from("Modo de Video"));
    }

    if plan.need_vibrance {
        let Some(ref out_name) = plan.output_name else {
            return Err(String::from(MISSING_OUTPUT_ERROR).into());
        };
        let applied_vib = ipc::set_vibrance(out_name.clone(), plan.color.vibrance).await?;
        debug!(output = %out_name, vibrance = applied_vib, "Digital Vibrance aplicado");
        done.push(String::from("Digital Vibrance"));
    }

    if plan.need_cal {
        let Some(ref out_name) = plan.output_name else {
            return Err(String::from(MISSING_OUTPUT_ERROR).into());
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
            return Err(String::from(MISSING_OUTPUT_ERROR).into());
        };
        ipc::set_color_output(
            out_name.clone(),
            plan.color.color_space,
            plan.color.color_range,
        )
        .await?;
        done.push(String::from("Saida de Cor"));
    }

    if plan.need_three_d && !three_d_already_saved {
        let Some(prof) = plan.three_d_target else {
            return Err(String::from(THREE_D_GLOBAL_ERROR).into());
        };
        let existing = ipc::fetch_profile(prof.name.clone()).await.ok();
        let disk_prof = merge_three_d_only(&prof, existing);
        ipc::save_profile(disk_prof)
            .await
            .map_err(BatchApplyError::persistence)?;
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
