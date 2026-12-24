//! Fluxo de aplicacao em lote (`Applied -> Staged`), rollback de display e logs combinados.

use crate::app::{current_unix_ms, NvPanelApp};
use crate::ipc;
use crate::staged::{compute_diff, AppSettingsSnapshot, ChangeDomain, ColorState};
use crate::state::{BatchApplyOutcome, LogRecord, Message, Screen, ThreeDScope, ToastLevel};
use iced::Task;
use nvpanel_core::{CoreMode, GpuProfile, PendingDisplayChange};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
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
    pub(crate) vf_edit_revision: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct BatchApplyProgress {
    pub(crate) recorded: bool,
    pub(crate) tuning_done: bool,
    pub(crate) vf_done: bool,
    pub(crate) profile_saved: bool,
    pub(crate) boot_updated: bool,
    pub(crate) display_done: bool,
    pub(crate) vibrance_done: bool,
    pub(crate) cal_done: bool,
    pub(crate) color_out_done: bool,
    pub(crate) three_d_done: bool,
    pub(crate) pending_display_change: Option<PendingDisplayChange>,
}

pub(crate) type SharedBatchApplyProgress = Arc<Mutex<BatchApplyProgress>>;

fn lock_progress(
    progress: &SharedBatchApplyProgress,
) -> std::sync::MutexGuard<'_, BatchApplyProgress> {
    match progress.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

fn update_progress(progress: &SharedBatchApplyProgress, f: impl FnOnce(&mut BatchApplyProgress)) {
    let mut guard = lock_progress(progress);
    f(&mut guard);
}

fn is_confirmed_profile_not_found(err: &str) -> bool {
    let lower = err.to_ascii_lowercase();
    let non_not_found_markers = [
        "indisponivel",
        "timeout",
        "tempo limite",
        "noreply",
        "timedout",
        "disconnected",
        "serviceunknown",
        "namehasnoowner",
        "accessdenied",
        "authfailed",
        "polkit",
        "permission denied",
        "permissao negada",
        "acesso negado",
        "deserialize",
        "deserializ",
        "parse",
        "corrupt",
        "toml",
        "inputoutput",
        "io error",
    ];
    if non_not_found_markers.iter().any(|m| lower.contains(m)) {
        return false;
    }
    if lower.contains("nao encontrado")
        || lower.contains("não encontrado")
        || lower.contains("not found")
        || lower.contains("notfound")
        || lower.contains("no such file")
        || lower.contains("enoent")
    {
        return true;
    }
    let marker = "os error 2";
    lower.match_indices(marker).any(|(idx, _)| {
        lower
            .as_bytes()
            .get(idx + marker.len())
            .is_none_or(|b| !b.is_ascii_digit())
    })
}

pub(crate) fn classify_fetch_profile_result(
    res: Result<GpuProfile, String>,
) -> Result<Option<GpuProfile>, String> {
    match res {
        Ok(profile) => Ok(Some(profile)),
        Err(err) if is_confirmed_profile_not_found(&err) => Ok(None),
        Err(err) => Err(err),
    }
}

fn pending_matches_tuning(
    pending: &BatchApplyPlan,
    effective_staged: &AppSettingsSnapshot,
) -> bool {
    let mut staged_cmp = effective_staged.tuning.clone();
    if pending.promoted_to_custom && staged_cmp.profile_name == "stock" {
        staged_cmp.profile_name = pending.snapshot_for_apply.tuning.profile_name.clone();
    }
    staged_cmp == pending.snapshot_for_apply.tuning
}

impl BatchApplyPlan {
    pub(crate) fn profile_handles_vf(&self) -> bool {
        self.need_tuning
            && self.profile_opt.as_ref().is_some_and(|p| {
                p.core.mode == CoreMode::NvApiVfCurve
                    || (p.core.mode == CoreMode::NvmlOffset && self.vf_offsets.is_empty())
            })
    }

    pub(crate) fn has_separate_vf_apply(&self) -> bool {
        self.need_vf && self.vf_validated && !self.profile_handles_vf()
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
    let owned = screen_owned_domains(app.active_screen);
    let effective_staged =
        revert_foreign_failed_domains(&app.staged, &app.applied, &app.failed_domains, owned);
    let diff = compute_diff(&app.applied, &effective_staged);
    if diff.is_empty() {
        if let Some(pending) = &app.pending_profile_persistence {
            if pending_matches_tuning(pending, &effective_staged)
                && (pending.save_profile_to_disk || pending.update_boot_profile)
            {
                let mut retry = pending.clone();
                retry.need_tuning = false;
                retry.need_vf = false;
                retry.need_display = false;
                retry.need_vibrance = false;
                retry.need_cal = false;
                retry.need_color_out = false;
                retry.need_three_d = false;
                retry.attempted_domains.clear();
                retry.vf_edit_revision = app.vf_edit_revision;
                return Ok(Some(retry));
            }
        }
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
            .and_then(|sel| app.three_d_program_detail.clone().filter(|p| p.name == sel))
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

    let mut plan = BatchApplyPlan {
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
        vf_edit_revision: app.vf_edit_revision,
    };

    if let Some(pending) = &app.pending_profile_persistence {
        if !plan.need_tuning
            && !plan.need_vf
            && pending_matches_tuning(pending, &plan.snapshot_for_apply)
        {
            if pending.save_profile_to_disk {
                plan.save_profile_to_disk = true;
            }
            if pending.update_boot_profile {
                plan.update_boot_profile = true;
            }
            if plan.profile_opt.is_none() && (plan.save_profile_to_disk || plan.update_boot_profile)
            {
                plan.profile_opt = pending.profile_opt.clone();
            }
            plan.persist_boot = pending.persist_boot;
            plan.promoted_to_custom |= pending.promoted_to_custom;
        }
    }

    Ok(Some(plan))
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

        self.advance_apply_generation();
        self.invalidate_vf_curve_request();
        self.apply_in_flight = true;
        self.pending_apply_plan = Some(plan.clone());
        let progress = Arc::new(Mutex::new(BatchApplyProgress::default()));
        self.pending_apply_progress = Some(Arc::clone(&progress));
        let epoch = self.daemon_epoch;
        Task::perform(execute_batch_apply(plan, progress), move |res| {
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
        let progress = self
            .pending_apply_progress
            .take()
            .map(|p| lock_progress(&p).clone())
            .unwrap_or_default();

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
                    if submitted_plan
                        .as_ref()
                        .is_none_or(|p| p.vf_edit_revision == self.vf_edit_revision)
                    {
                        self.vf_offsets_explicitly_cleared = false;
                    }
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
                if progress.recorded {
                    if let Some(ref plan) = submitted_plan {
                        self.apply_completed_progress(plan, &progress, persistence_pending);
                        if persistence_pending {
                            self.pending_profile_persistence = plan.retry_with_progress(&progress);
                        } else {
                            self.pending_profile_persistence = None;
                        }
                    }
                } else if persistence_pending {
                    if let Some(ref plan) = submitted_plan {
                        for &dom in &plan.attempted_domains {
                            apply_domain_snapshot(&mut self.applied, &plan.snapshot_for_apply, dom);
                            self.failed_domains.remove(&dom);
                        }
                        if plan.promoted_to_custom && self.staged.tuning.profile_name == "stock" {
                            self.staged.tuning.profile_name =
                                plan.snapshot_for_apply.tuning.profile_name.clone();
                        }
                        if plan.need_tuning || plan.need_vf {
                            if plan.vf_edit_revision == self.vf_edit_revision {
                                self.vf_offsets_explicitly_cleared = false;
                            }
                            self.awaiting_post_apply_snapshot = true;
                            if let Some(ref mut t) = self.telemetry {
                                t.core_offset_mhz = self.applied.tuning.core_offset_mhz;
                            }
                        }
                        self.pending_profile_persistence = Some(plan.persistence_only_retry());
                    }
                } else if let Some(ref plan) = submitted_plan {
                    self.failed_domains
                        .extend(plan.attempted_domains.iter().copied());
                }
                if let Some(chg) = progress.pending_display_change {
                    self.pending_change = chg;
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

    fn apply_completed_progress(
        &mut self,
        plan: &BatchApplyPlan,
        progress: &BatchApplyProgress,
        persistence_pending: bool,
    ) {
        if progress.tuning_done {
            for dom in [ChangeDomain::Tuning, ChangeDomain::Fan] {
                if plan.attempted_domains.contains(&dom) {
                    apply_domain_snapshot(&mut self.applied, &plan.snapshot_for_apply, dom);
                    self.failed_domains.remove(&dom);
                }
            }
            if plan.promoted_to_custom && self.staged.tuning.profile_name == "stock" {
                self.staged.tuning.profile_name =
                    plan.snapshot_for_apply.tuning.profile_name.clone();
            }
        }
        if progress.vf_done && plan.attempted_domains.contains(&ChangeDomain::VfCurve) {
            apply_domain_snapshot(
                &mut self.applied,
                &plan.snapshot_for_apply,
                ChangeDomain::VfCurve,
            );
            self.failed_domains.remove(&ChangeDomain::VfCurve);
            if plan.vf_edit_revision == self.vf_edit_revision {
                self.vf_offsets_explicitly_cleared = false;
            }
        }
        if progress.display_done && plan.attempted_domains.contains(&ChangeDomain::Display) {
            apply_domain_snapshot(
                &mut self.applied,
                &plan.snapshot_for_apply,
                ChangeDomain::Display,
            );
            self.failed_domains.remove(&ChangeDomain::Display);
        }
        if progress.vibrance_done {
            self.applied.color.vibrance = plan.snapshot_for_apply.color.vibrance;
        }
        if progress.cal_done {
            self.applied.color.calibration = plan.snapshot_for_apply.color.calibration;
            self.applied.color.target = plan.snapshot_for_apply.color.target;
        }
        let color_complete = (!plan.need_vibrance || progress.vibrance_done)
            && (!plan.need_cal || progress.cal_done);
        if color_complete && plan.attempted_domains.contains(&ChangeDomain::Color) {
            apply_domain_snapshot(
                &mut self.applied,
                &plan.snapshot_for_apply,
                ChangeDomain::Color,
            );
            self.failed_domains.remove(&ChangeDomain::Color);
        }
        if progress.color_out_done && plan.attempted_domains.contains(&ChangeDomain::ColorOutput) {
            apply_domain_snapshot(
                &mut self.applied,
                &plan.snapshot_for_apply,
                ChangeDomain::ColorOutput,
            );
            self.failed_domains.remove(&ChangeDomain::ColorOutput);
        }
        if progress.three_d_done && plan.attempted_domains.contains(&ChangeDomain::ThreeD) {
            apply_domain_snapshot(
                &mut self.applied,
                &plan.snapshot_for_apply,
                ChangeDomain::ThreeD,
            );
            self.failed_domains.remove(&ChangeDomain::ThreeD);
        }

        if progress.tuning_done || progress.vf_done {
            self.awaiting_post_apply_snapshot = true;
            if let Some(ref mut t) = self.telemetry {
                t.core_offset_mhz = self.applied.tuning.core_offset_mhz;
            }
        }

        if !persistence_pending {
            for &dom in &plan.attempted_domains {
                let done = match dom {
                    ChangeDomain::Tuning | ChangeDomain::Fan => progress.tuning_done,
                    ChangeDomain::VfCurve => progress.vf_done,
                    ChangeDomain::Display => progress.display_done,
                    ChangeDomain::Color => color_complete,
                    ChangeDomain::ColorOutput => progress.color_out_done,
                    ChangeDomain::ThreeD => progress.three_d_done,
                };
                if !done {
                    self.failed_domains.insert(dom);
                }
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

    fn retry_with_progress(&self, progress: &BatchApplyProgress) -> Option<Self> {
        let mut retry = self.clone();
        if progress.tuning_done {
            retry.need_tuning = false;
            retry.attempted_domains.remove(&ChangeDomain::Tuning);
            retry.attempted_domains.remove(&ChangeDomain::Fan);
        }
        if progress.vf_done {
            retry.need_vf = false;
            retry.attempted_domains.remove(&ChangeDomain::VfCurve);
        }
        if progress.profile_saved {
            retry.save_profile_to_disk = false;
        }
        if progress.boot_updated {
            retry.update_boot_profile = false;
        }
        if progress.display_done {
            retry.need_display = false;
            retry.attempted_domains.remove(&ChangeDomain::Display);
        }
        if progress.vibrance_done {
            retry.need_vibrance = false;
        }
        if progress.cal_done {
            retry.need_cal = false;
        }
        if !retry.need_vibrance && !retry.need_cal {
            retry.attempted_domains.remove(&ChangeDomain::Color);
        }
        if progress.color_out_done {
            retry.need_color_out = false;
            retry.attempted_domains.remove(&ChangeDomain::ColorOutput);
        }
        if progress.three_d_done {
            retry.need_three_d = false;
            retry.attempted_domains.remove(&ChangeDomain::ThreeD);
        }
        let has_work = retry.need_tuning
            || retry.need_vf
            || retry.save_profile_to_disk
            || retry.update_boot_profile
            || retry.need_display
            || retry.need_vibrance
            || retry.need_cal
            || retry.need_color_out
            || retry.need_three_d;
        has_work.then_some(retry)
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

async fn execute_batch_apply(
    plan: BatchApplyPlan,
    progress: SharedBatchApplyProgress,
) -> Result<BatchApplyOutcome, BatchApplyError> {
    update_progress(&progress, |p| {
        p.recorded = true;
    });
    let mut done = Vec::new();
    let mut pending_display_change = None;
    let profile_handles_vf = plan.profile_handles_vf();
    let separate_vf = plan.has_separate_vf_apply();

    if let Some(ref prof) = plan.profile_opt {
        if plan.need_tuning {
            ipc::apply_profile(prof.clone()).await?;
            update_progress(&progress, |p| {
                p.tuning_done = true;
                if plan.need_vf && profile_handles_vf {
                    p.vf_done = true;
                }
            });
            done.push(String::from("Tuning"));
            if prof.core.mode == CoreMode::NvApiVfCurve {
                done.push(String::from("Curva V/F"));
            }
        }
    }

    if separate_vf {
        ipc::apply_vf_curve(plan.vf_offsets).await?;
        update_progress(&progress, |p| {
            p.vf_done = true;
        });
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
            let existing =
                classify_fetch_profile_result(ipc::fetch_profile(prof.name.clone()).await)
                    .map_err(BatchApplyError::persistence)?;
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
                update_progress(&progress, |p| {
                    if actions.save_profile {
                        p.profile_saved = true;
                    }
                    if merged_three_d {
                        p.three_d_done = true;
                    }
                });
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
                update_progress(&progress, |p| {
                    p.boot_updated = true;
                });
                done.push(String::from("Boot"));
            }
        }
        if actions.reset_boot_to_stock {
            ipc::set_boot_profile(GpuProfile::stock_default())
                .await
                .map_err(BatchApplyError::persistence)?;
            update_progress(&progress, |p| {
                p.boot_updated = true;
            });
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
        update_progress(&progress, |p| {
            p.display_done = true;
            p.pending_display_change = Some(chg.clone());
        });
        pending_display_change = Some(chg);
        done.push(String::from("Modo de Video"));
    }

    if plan.need_vibrance {
        let Some(ref out_name) = plan.output_name else {
            return Err(String::from(MISSING_OUTPUT_ERROR).into());
        };
        let applied_vib = ipc::set_vibrance(out_name.clone(), plan.color.vibrance).await?;
        update_progress(&progress, |p| {
            p.vibrance_done = true;
        });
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
        update_progress(&progress, |p| {
            p.cal_done = true;
        });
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
        update_progress(&progress, |p| {
            p.color_out_done = true;
        });
        done.push(String::from("Saida de Cor"));
    }

    if plan.need_three_d && !three_d_already_saved {
        let Some(prof) = plan.three_d_target else {
            return Err(String::from(THREE_D_GLOBAL_ERROR).into());
        };
        let existing = classify_fetch_profile_result(ipc::fetch_profile(prof.name.clone()).await)
            .map_err(BatchApplyError::persistence)?;
        let disk_prof = merge_three_d_only(&prof, existing);
        ipc::save_profile(disk_prof)
            .await
            .map_err(BatchApplyError::persistence)?;
        update_progress(&progress, |p| {
            p.three_d_done = true;
        });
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
