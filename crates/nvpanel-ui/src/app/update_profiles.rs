//! Handlers de eventos para Configuracoes 3D (Tela 8), Perfis/Leases (Tela 9) e Logs (Tela 10).

use crate::app::{current_unix_secs, NvPanelApp, PendingProfileApply};
use crate::ipc;
use crate::staged::{ChangeDomain, TuningState};
use crate::state::{Message, NewProfileModal, ThreeDScope, ToastLevel};
use crate::views::daemon_logs::build_diagnostics_report;
use iced::{clipboard, Task};
use nvpanel_core::{
    validate_profile_name, validate_vibrance, GpuProfile, CORE_OFFSET_MAX_MHZ, CORE_OFFSET_MIN_MHZ,
    MEM_OFFSET_MAX_MHZ, MEM_OFFSET_MIN_MHZ,
};
use std::ffi::OsStr;
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::Write;
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static DIAGNOSTICS_EXPORT_COUNTER: AtomicU64 = AtomicU64::new(0);

fn is_valid_private_root(value: &OsStr) -> bool {
    if value.is_empty() {
        return false;
    }
    let path = Path::new(value);
    path.is_absolute() && !path.components().any(|c| matches!(c, Component::ParentDir))
}

fn resolve_diagnostics_dir_from_env(
    xdg_data_home: Option<&OsStr>,
    home: Option<&OsStr>,
    xdg_runtime_dir: Option<&OsStr>,
) -> Result<PathBuf, String> {
    if let Some(xdg) = xdg_data_home.filter(|v| is_valid_private_root(v)) {
        return Ok(PathBuf::from(xdg).join("nvpanel").join("diagnostics"));
    }
    if let Some(home) = home.filter(|v| is_valid_private_root(v)) {
        return Ok(PathBuf::from(home)
            .join(".local")
            .join("share")
            .join("nvpanel")
            .join("diagnostics"));
    }
    if let Some(runtime) = xdg_runtime_dir.filter(|v| is_valid_private_root(v)) {
        return Ok(PathBuf::from(runtime).join("nvpanel").join("diagnostics"));
    }
    Err(String::from(
        "nenhum diretorio privado de usuario disponivel (XDG_DATA_HOME, HOME e XDG_RUNTIME_DIR ausentes ou invalidos)",
    ))
}

fn default_diagnostics_dir() -> Result<PathBuf, String> {
    let xdg = std::env::var_os("XDG_DATA_HOME");
    let home = std::env::var_os("HOME");
    let runtime = std::env::var_os("XDG_RUNTIME_DIR");
    resolve_diagnostics_dir_from_env(xdg.as_deref(), home.as_deref(), runtime.as_deref())
}

fn ensure_private_diagnostics_dir(dir: &Path) -> Result<(), String> {
    if !dir.is_absolute() || dir.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(format!(
            "diretorio de diagnostico invalido ou inseguro: {}",
            dir.display()
        ));
    }

    if let Some(parent) = dir.parent() {
        match fs::symlink_metadata(parent) {
            Ok(parent_meta) => {
                if parent_meta.file_type().is_symlink() {
                    return Err(format!(
                        "diretorio pai de diagnostico nao pode ser symlink: {}",
                        parent.display()
                    ));
                }
                if !parent_meta.file_type().is_dir() {
                    return Err(format!(
                        "caminho pai de diagnostico existe mas nao e um diretorio: {}",
                        parent.display()
                    ));
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                return Err(format!(
                    "falha ao inspecionar diretorio pai '{}': {err}",
                    parent.display()
                ));
            }
        }
    }

    match fs::symlink_metadata(dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(format!(
                    "diretorio de diagnostico nao pode ser symlink: {}",
                    dir.display()
                ));
            }
            if !meta.file_type().is_dir() {
                return Err(format!(
                    "caminho de diagnostico existe mas nao e um diretorio: {}",
                    dir.display()
                ));
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            let mut builder = DirBuilder::new();
            builder.recursive(true);
            #[cfg(unix)]
            {
                builder.mode(0o700);
            }
            builder.create(dir).map_err(|create_err| {
                format!(
                    "nao foi possivel criar diretorio privado '{}': {create_err}",
                    dir.display()
                )
            })?;

            let meta = fs::symlink_metadata(dir).map_err(|meta_err| {
                format!(
                    "falha ao validar diretorio privado '{}': {meta_err}",
                    dir.display()
                )
            })?;
            if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
                return Err(format!(
                    "diretorio de diagnostico invalido apos criacao: {}",
                    dir.display()
                ));
            }
        }
        Err(err) => {
            return Err(format!(
                "falha ao inspecionar diretorio '{}': {err}",
                dir.display()
            ));
        }
    }

    #[cfg(unix)]
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).map_err(|err| {
        format!(
            "falha ao aplicar permissao 0700 em '{}': {err}",
            dir.display()
        )
    })?;

    Ok(())
}

fn write_diagnostics_file_exclusive(
    dir: &Path,
    file_name: &str,
    report: &str,
) -> Result<PathBuf, String> {
    if file_name.is_empty()
        || file_name.contains("..")
        || file_name.contains('/')
        || file_name.contains('\\')
        || file_name.chars().any(char::is_control)
    {
        return Err(format!(
            "nome de arquivo de diagnostico invalido: {file_name}"
        ));
    }

    ensure_private_diagnostics_dir(dir)?;

    let path = dir.join(file_name);
    if path.parent() != Some(dir) {
        return Err(format!(
            "caminho de destino fora do diretorio privado: {}",
            path.display()
        ));
    }

    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        options.mode(0o600);
    }

    let mut file = options.open(&path).map_err(|err| {
        format!(
            "nao foi possivel criar arquivo exclusivo '{}': {err}",
            path.display()
        )
    })?;

    let write_result = (|| -> std::io::Result<()> {
        #[cfg(unix)]
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
        file.write_all(report.as_bytes())?;
        file.sync_all()?;
        Ok(())
    })();

    if let Err(err) = write_result {
        let _ = fs::remove_file(&path);
        return Err(format!(
            "falha ao gravar diagnostico em '{}': {err}",
            path.display()
        ));
    }

    Ok(path)
}

fn export_diagnostics_to_dir(dir: &Path, ts: u64, report: &str) -> Result<PathBuf, String> {
    let pid = std::process::id();
    let seq = DIAGNOSTICS_EXPORT_COUNTER.fetch_add(1, Ordering::Relaxed);
    let file_name = format!("nvpanel-diagnostics-{ts}-{pid}-{seq}.txt");
    write_diagnostics_file_exclusive(dir, &file_name, report)
}

impl NvPanelApp {
    pub(crate) fn selected_three_d_program_ready(&self) -> bool {
        matches!(
            (&self.selected_three_d_program, &self.three_d_program_detail),
            (Some(sel), Some(detail)) if !sel.is_empty() && detail.name == *sel
        )
    }

    pub(crate) fn update_three_d_profiles_and_logs(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::SelectThreeDScope(scope) => {
                let scope_changed = self.three_d_scope != scope;
                self.three_d_scope = scope;
                self.three_d_detail_request_id = self.three_d_detail_request_id.wrapping_add(1);
                if scope_changed {
                    self.three_d_program_detail = None;
                    self.applied.three_d.env_3d.clear();
                    self.staged.three_d.env_3d.clear();
                    if scope == ThreeDScope::Program {
                        if self.selected_three_d_program.is_none() {
                            self.selected_three_d_program = self.saved_profiles.first().cloned();
                        }
                        if let Some(prog) = self.selected_three_d_program.clone() {
                            return self.fetch_three_d_program_task(prog);
                        }
                    }
                }
                Task::none()
            }
            Message::SelectThreeDProgram(prog) => {
                self.three_d_detail_request_id = self.three_d_detail_request_id.wrapping_add(1);
                if prog != "(nenhum perfil salvo)" {
                    if self.selected_three_d_program.as_deref() != Some(prog.as_str()) {
                        self.three_d_program_detail = None;
                        self.applied.three_d.env_3d.clear();
                        self.staged.three_d.env_3d.clear();
                    } else if self
                        .three_d_program_detail
                        .as_ref()
                        .is_some_and(|p| p.name != prog)
                    {
                        self.three_d_program_detail = None;
                    }
                    self.selected_three_d_program = Some(prog.clone());
                    return self.fetch_three_d_program_task(prog);
                }
                self.selected_three_d_program = None;
                self.three_d_program_detail = None;
                Task::none()
            }
            Message::ThreeDProgramLoaded(epoch, req_id, res) => {
                if epoch != self.daemon_epoch
                    || req_id != self.three_d_detail_request_id
                    || self.three_d_scope != ThreeDScope::Program
                {
                    return Task::none();
                }
                match res {
                    Ok(prof) => {
                        let p = *prof;
                        if self.selected_three_d_program.as_deref() != Some(p.name.as_str()) {
                            return Task::none();
                        }
                        self.applied.three_d.env_3d = p.env_3d.clone();
                        self.staged.three_d.env_3d = p.env_3d.clone();
                        self.three_d_program_detail = Some(p);
                        Task::none()
                    }
                    Err(err) => {
                        self.show_toast(ToastLevel::Error, err);
                        Task::none()
                    }
                }
            }
            Message::QuickProfileLoaded(epoch, req_id, res) => {
                if epoch != self.daemon_epoch || req_id != self.quick_profile_request_id {
                    return Task::none();
                }
                match res {
                    Ok(prof) => {
                        let p = *prof;
                        let name = p.name.clone();
                        let def_pw = self
                            .telemetry
                            .as_ref()
                            .map(|t| t.power_default_mw)
                            .filter(|&v| v > 0)
                            .unwrap_or(120_000);
                        let def_temp = self
                            .telemetry
                            .as_ref()
                            .map(|t| t.default_temp_limit_c)
                            .filter(|&v| v > 0)
                            .unwrap_or(83);
                        let is_boot = self.boot_profile.as_ref().is_some_and(|b| b.name == name);
                        self.pending_profile_persistence = None;
                        self.vf_curve_error = None;
                        self.vf_active_cap = None;
                        self.vf_cap_anchor_index = None;
                        self.vf_offsets_explicitly_cleared = p.core.mode
                            == nvpanel_core::CoreMode::NvmlOffset
                            || p.core.point_offsets_khz.is_empty();
                        self.vf_cap_anchor_index = None;
                        self.vf_offsets_explicitly_cleared = p.core.mode
                            == nvpanel_core::CoreMode::NvmlOffset
                            || p.core.point_offsets_khz.is_empty();
                        self.bump_vf_edit_revision();
                        self.staged.tuning =
                            TuningState::from_profile(&p, def_pw, def_temp, is_boot);
                        self.sync_input_buffers_from_staged();
                        self.chart_caches.invalidate_vf();
                        self.chart_caches.invalidate_fan();
                        self.show_toast(
                            ToastLevel::Info,
                            format!("Perfil '{name}' carregado em staging. Clique em Aplicar."),
                        );
                        Task::none()
                    }
                    Err(err) => {
                        self.show_toast(ToastLevel::Error, err);
                        Task::none()
                    }
                }
            }
            Message::SelectThreeDRow(key) => {
                self.selected_three_d_key = key;
                Task::none()
            }
            Message::SetThreeDOption(key, value) => {
                if self.three_d_scope == ThreeDScope::Program
                    && !self.selected_three_d_program_ready()
                {
                    return Task::none();
                }
                self.selected_three_d_key = key.clone();
                if value.is_empty() {
                    self.staged.three_d.env_3d.remove(&key);
                } else {
                    self.staged.three_d.env_3d.insert(key, value);
                }
                Task::none()
            }
            Message::SaveProgramThreeD => {
                if self.three_d_scope == ThreeDScope::Program
                    && !self.selected_three_d_program_ready()
                {
                    self.show_toast(
                        ToastLevel::Error,
                        "Aguarde o carregamento do perfil selecionado antes de salvar configuracoes 3D.",
                    );
                    return Task::none();
                }
                self.start_batch_apply()
            }
            Message::SelectProfile(name) => {
                self.selected_profile_name = Some(name.clone());
                self.pending_delete_profile = None;
                self.fetch_profile_detail_task(name, None)
            }
            Message::ProfileDetailLoaded(epoch, req_id, expected_inspector_rev, res) => {
                if epoch != self.daemon_epoch || req_id != self.profile_detail_request_id {
                    return Task::none();
                }
                match res {
                    Ok(prof) => {
                        let p = *prof;
                        if expected_inspector_rev
                            .is_some_and(|rev| rev != self.inspector_edit_revision)
                        {
                            self.selected_profile_baseline = Some(p);
                            return Task::none();
                        }
                        self.inspector_gs_width = if p.gamescope.width > 0 {
                            p.gamescope.width.to_string()
                        } else {
                            String::from("1280")
                        };
                        self.inspector_gs_height = if p.gamescope.height > 0 {
                            p.gamescope.height.to_string()
                        } else {
                            String::from("1024")
                        };
                        self.inspector_gs_hz = if p.gamescope.refresh_hz > 0 {
                            p.gamescope.refresh_hz.to_string()
                        } else {
                            String::from("180")
                        };
                        self.selected_profile_baseline = Some(p.clone());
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
                    self.inspector_edit_revision = self.inspector_edit_revision.wrapping_add(1);
                }
                Task::none()
            }
            Message::InspectorExecChanged(v) => {
                if let Some(ref mut p) = self.selected_profile_detail {
                    p.process_name = v;
                    self.inspector_edit_revision = self.inspector_edit_revision.wrapping_add(1);
                }
                Task::none()
            }
            Message::InspectorPresetChanged(v) => {
                if let Some(ref mut p) = self.selected_profile_detail {
                    if v == "stock" {
                        p.core.mode = nvpanel_core::CoreMode::NvmlOffset;
                        p.core.offset_mhz = 0;
                        p.core.point_offsets_khz.clear();
                        p.mem_offset_mhz = 0;
                        p.power_limit_mw = 0;
                        p.temp_limit_c = 0;
                        self.inspector_edit_revision = self.inspector_edit_revision.wrapping_add(1);
                    }
                }
                Task::none()
            }
            Message::InspectorCoreOffsetChanged(mhz) => {
                if let Some(ref mut p) = self.selected_profile_detail {
                    let c = mhz.clamp(CORE_OFFSET_MIN_MHZ, CORE_OFFSET_MAX_MHZ);
                    p.core.offset_mhz = c;
                    if c != 0 {
                        p.core.mode = nvpanel_core::CoreMode::NvmlOffset;
                        p.core.point_offsets_khz.clear();
                    }
                    self.inspector_edit_revision = self.inspector_edit_revision.wrapping_add(1);
                }
                Task::none()
            }
            Message::InspectorMemOffsetChanged(mhz) => {
                if let Some(ref mut p) = self.selected_profile_detail {
                    p.mem_offset_mhz = mhz.clamp(MEM_OFFSET_MIN_MHZ, MEM_OFFSET_MAX_MHZ);
                    self.inspector_edit_revision = self.inspector_edit_revision.wrapping_add(1);
                }
                Task::none()
            }
            Message::InspectorPowerLimitWattsChanged(w) => {
                let min_mw = self.power_min_mw();
                let max_mw = self.power_max_mw();
                if let Some(ref mut p) = self.selected_profile_detail {
                    p.power_limit_mw =
                        ((f64::from(w) * 1000.0).round() as u32).clamp(min_mw, max_mw);
                    self.inspector_edit_revision = self.inspector_edit_revision.wrapping_add(1);
                }
                Task::none()
            }
            Message::InspectorTempLimitChanged(c) => {
                let range = self.temp_limit_range_c();
                if let Some(ref mut p) = self.selected_profile_detail {
                    p.temp_limit_c = if let Some((t_min, t_max)) = range {
                        c.clamp(t_min, t_max)
                    } else {
                        c
                    };
                    self.inspector_edit_revision = self.inspector_edit_revision.wrapping_add(1);
                }
                Task::none()
            }
            Message::InspectorFanModeChanged(mode) => {
                if let Some(ref mut p) = self.selected_profile_detail {
                    p.fan.mode = mode;
                    self.inspector_edit_revision = self.inspector_edit_revision.wrapping_add(1);
                }
                Task::none()
            }
            Message::InspectorHasVibranceToggled(v) => {
                if let Some(ref mut p) = self.selected_profile_detail {
                    p.has_vibrance_override = v;
                    self.inspector_edit_revision = self.inspector_edit_revision.wrapping_add(1);
                }
                Task::none()
            }
            Message::InspectorVibranceChanged(v) => {
                if let Some(ref mut p) = self.selected_profile_detail {
                    p.vibrance_override = v.clamp(-1024, 1023);
                    self.inspector_edit_revision = self.inspector_edit_revision.wrapping_add(1);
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
                    self.inspector_edit_revision = self.inspector_edit_revision.wrapping_add(1);
                }
                Task::none()
            }
            Message::InspectorGamescopeWidthChanged(v) => {
                self.inspector_gs_width = v.clone();
                if let (Some(ref mut p), Ok(w)) = (&mut self.selected_profile_detail, v.parse()) {
                    p.gamescope.width = w;
                }
                self.inspector_edit_revision = self.inspector_edit_revision.wrapping_add(1);
                Task::none()
            }
            Message::InspectorGamescopeHeightChanged(v) => {
                self.inspector_gs_height = v.clone();
                if let (Some(ref mut p), Ok(h)) = (&mut self.selected_profile_detail, v.parse()) {
                    p.gamescope.height = h;
                }
                self.inspector_edit_revision = self.inspector_edit_revision.wrapping_add(1);
                Task::none()
            }
            Message::InspectorGamescopeHzChanged(v) => {
                self.inspector_gs_hz = v.clone();
                if let (Some(ref mut p), Ok(hz)) = (&mut self.selected_profile_detail, v.parse()) {
                    p.gamescope.refresh_hz = hz;
                }
                self.inspector_edit_revision = self.inspector_edit_revision.wrapping_add(1);
                Task::none()
            }
            Message::InspectorGamescopeStretchToggled(v) => {
                if let Some(ref mut p) = self.selected_profile_detail {
                    p.gamescope.stretch = v;
                    self.inspector_edit_revision = self.inspector_edit_revision.wrapping_add(1);
                }
                Task::none()
            }
            Message::SaveSelectedProfileChanges => {
                let Some(prof) = self.selected_profile_detail.clone() else {
                    return Task::none();
                };
                let epoch = self.daemon_epoch;
                let inspector_rev = self.inspector_edit_revision;
                let msg = format!("Perfil '{}' salvo.", prof.name);
                Task::perform(ipc::save_profile(prof), move |res| {
                    Message::ProfileMutationFinished {
                        epoch,
                        ok_msg: msg.clone(),
                        refresh_selected: true,
                        expected_inspector_rev: Some(inspector_rev),
                        deleted_profile: None,
                        res,
                    }
                })
            }
            Message::ApplySelectedProfileNow => {
                if self.pending_profile_apply.is_some() {
                    return Task::none();
                }
                let Some(prof) = self.selected_profile_detail.clone() else {
                    return Task::none();
                };
                let dirty = self.selected_profile_baseline.as_ref() != Some(&prof);
                let name = prof.name.clone();
                let applied_core_offset = if prof.core.mode == nvpanel_core::CoreMode::NvApiVfCurve
                {
                    0
                } else {
                    prof.core.offset_mhz
                };
                self.advance_apply_generation();
                self.pending_profile_apply = Some(PendingProfileApply {
                    submitted_tuning: self.staged.tuning.clone(),
                    inspector_rev: self.inspector_edit_revision,
                    vf_edit_revision: self.vf_edit_revision,
                    applied_core_offset,
                });
                self.invalidate_vf_curve_request();
                let epoch = self.daemon_epoch;
                let msg = format!("Perfil '{name}' aplicado.");
                Task::perform(
                    async move {
                        if dirty {
                            ipc::save_profile(prof).await?;
                        }
                        ipc::apply_saved_profile(name).await
                    },
                    move |res| Message::ProfileAppliedFinished(epoch, msg.clone(), res),
                )
            }
            Message::SetSelectedProfileAsBoot => {
                let Some(prof) = self.selected_profile_detail.clone() else {
                    return Task::none();
                };
                let dirty = self.selected_profile_baseline.as_ref() != Some(&prof);
                let epoch = self.daemon_epoch;
                let inspector_rev = self.inspector_edit_revision;
                let msg = format!("Perfil '{}' definido para o boot.", prof.name);
                Task::perform(
                    async move {
                        if dirty {
                            ipc::save_profile(prof.clone()).await?;
                        }
                        ipc::set_boot_profile(prof).await
                    },
                    move |res| Message::ProfileMutationFinished {
                        epoch,
                        ok_msg: msg.clone(),
                        refresh_selected: true,
                        expected_inspector_rev: Some(inspector_rev),
                        deleted_profile: None,
                        res,
                    },
                )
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
                let epoch = self.daemon_epoch;
                let msg = format!("Perfil '{name}' removido.");
                Task::perform(ipc::delete_profile(name.clone()), move |res| {
                    Message::ProfileMutationFinished {
                        epoch,
                        ok_msg: msg.clone(),
                        refresh_selected: false,
                        expected_inspector_rev: None,
                        deleted_profile: Some(name.clone()),
                        res,
                    }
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
            Message::ProfileAppliedFinished(epoch, ok_msg, res) => {
                if epoch != self.daemon_epoch {
                    return Task::none();
                }
                let pending = self.pending_profile_apply.take();
                match res {
                    Ok(()) => {
                        self.pending_profile_persistence = None;
                        let staging_unchanged = pending
                            .as_ref()
                            .is_none_or(|p| self.staged.tuning == p.submitted_tuning);
                        let vf_revision_unchanged = pending
                            .as_ref()
                            .is_none_or(|p| self.vf_edit_revision == p.vf_edit_revision);
                        let expected_inspector_rev = pending.as_ref().map(|p| p.inspector_rev);
                        if staging_unchanged && vf_revision_unchanged {
                            self.clear_tuning_dirty_on_snapshot = true;
                            self.staged.tuning.vf_offsets_khz.clear();
                            self.vf_curve_error = None;
                            self.vf_active_cap = None;
                            self.vf_cap_anchor_index = None;
                            self.vf_offsets_explicitly_cleared = false;
                        }
                        self.applied.tuning.vf_offsets_khz.clear();
                        if let Some(p) = pending.as_ref() {
                            self.applied.tuning.core_offset_mhz = p.applied_core_offset;
                            if let Some(ref mut t) = self.telemetry {
                                t.core_offset_mhz = p.applied_core_offset;
                            }
                            self.awaiting_post_apply_snapshot = true;
                        }
                        self.failed_domains.remove(&ChangeDomain::Tuning);
                        self.failed_domains.remove(&ChangeDomain::Fan);
                        self.failed_domains.remove(&ChangeDomain::VfCurve);
                        if self.failed_domains.is_empty() {
                            self.last_apply_error = None;
                        }
                        self.chart_caches.invalidate_vf();
                        self.chart_caches.invalidate_fan();
                        self.show_toast(ToastLevel::Success, ok_msg);
                        let mut tasks = vec![
                            self.fetch_daemon_snapshot_task(),
                            self.fetch_vf_curve_task(),
                            self.fetch_logs_task(),
                        ];
                        if let Some(sel) = self.selected_profile_name.clone() {
                            tasks.push(self.fetch_profile_detail_task(sel, expected_inspector_rev));
                        }
                        Task::batch(tasks)
                    }
                    Err(err) => {
                        self.show_toast(ToastLevel::Error, err);
                        Task::batch([
                            self.fetch_daemon_snapshot_task(),
                            self.fetch_vf_curve_task(),
                            self.fetch_logs_task(),
                        ])
                    }
                }
            }
            Message::ProfileMutationFinished {
                epoch,
                ok_msg,
                refresh_selected,
                expected_inspector_rev,
                deleted_profile,
                res,
            } => {
                if epoch != self.daemon_epoch {
                    return Task::none();
                }
                match res {
                    Ok(()) => {
                        if let Some(name) = deleted_profile {
                            if self.selected_profile_name.as_deref() == Some(name.as_str()) {
                                self.selected_profile_name = None;
                                self.selected_profile_detail = None;
                                self.selected_profile_baseline = None;
                            }
                            if self.selected_three_d_program.as_deref() == Some(name.as_str()) {
                                self.selected_three_d_program = None;
                                self.three_d_program_detail = None;
                            }
                            if self.staged.tuning.profile_name == name {
                                self.staged.tuning.profile_name = String::from("custom");
                            }
                            if self.pending_profile_persistence.as_ref().is_some_and(|p| {
                                p.profile_opt.as_ref().is_some_and(|prof| prof.name == name)
                                    || p.three_d_target.as_ref().is_some_and(|td| td.name == name)
                            }) {
                                self.pending_profile_persistence = None;
                            }
                        }
                        self.show_toast(ToastLevel::Success, ok_msg);
                        let mut tasks = vec![self.fetch_daemon_snapshot_task()];
                        if refresh_selected {
                            if let Some(sel) = self.selected_profile_name.clone() {
                                tasks.push(
                                    self.fetch_profile_detail_task(sel, expected_inspector_rev),
                                );
                            }
                        }
                        Task::batch(tasks)
                    }
                    Err(err) => {
                        self.show_toast(ToastLevel::Error, err);
                        self.fetch_daemon_snapshot_task()
                    }
                }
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
                let dir = match default_diagnostics_dir() {
                    Ok(dir) => dir,
                    Err(err) => {
                        self.show_toast(ToastLevel::Error, format!("Falha ao exportar: {err}"));
                        return Task::none();
                    }
                };
                match export_diagnostics_to_dir(&dir, current_unix_secs(), &report) {
                    Ok(path) => {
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
        let preset = self.new_profile_modal.preset.trim().to_owned();
        let vf_validated = self
            .daemon_diagnostics
            .as_ref()
            .is_some_and(|d| d.vf_write_validated);
        let temp_supported = self.temp_limit_range_c().is_some();

        let mut base_profile = if preset.is_empty() || preset == "stock" {
            let mut p = GpuProfile::stock_default();
            p.name = name.clone();
            p
        } else if preset == "atual (staging)" || preset == "atual" {
            match self
                .staged
                .tuning
                .build_profile_with_temp(&name, vf_validated, temp_supported)
            {
                Ok(p) => p,
                Err(err) => {
                    self.new_profile_modal.error = Some(err);
                    return Task::none();
                }
            }
        } else {
            let mut p = GpuProfile::stock_default();
            p.name = name.clone();
            p
        };

        base_profile.process_name = self.new_profile_modal.executable.trim().to_owned();
        base_profile.auto_switch = self.new_profile_modal.auto_switch;
        let vib_raw = self.new_profile_modal.vibrance_override.trim();
        if !vib_raw.is_empty() {
            match vib_raw
                .parse::<i32>()
                .ok()
                .and_then(|v| validate_vibrance(v).ok().map(|()| v))
            {
                Some(v) => {
                    base_profile.has_vibrance_override = true;
                    base_profile.vibrance_override = v;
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
            base_profile.gamescope = nvpanel_core::GamescopeConfig {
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
        let preset_clone = if !preset.is_empty()
            && preset != "stock"
            && preset != "atual"
            && preset != "atual (staging)"
        {
            Some(preset)
        } else {
            None
        };
        Task::perform(
            async move {
                let mut profile = base_profile;
                if let Some(src_name) = preset_clone {
                    let src = ipc::fetch_profile(src_name).await?;
                    profile.power_limit_mw = src.power_limit_mw;
                    profile.temp_limit_c = src.temp_limit_c;
                    profile.mem_offset_mhz = src.mem_offset_mhz;
                    profile.core = src.core;
                    profile.fan = src.fan;
                    profile.fan_curve = src.fan_curve;
                    profile.fan_update_interval_ms = src.fan_update_interval_ms;
                    profile.env_3d = src.env_3d;
                }
                ipc::save_profile(profile).await
            },
            move |res| Message::ProfileMutationFinished {
                epoch,
                ok_msg: msg_ok.clone(),
                refresh_selected: true,
                expected_inspector_rev: None,
                deleted_profile: None,
                res,
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;
    #[cfg(unix)]
    use std::os::unix::fs::symlink;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

    fn make_test_root(label: &str) -> PathBuf {
        let seq = TEST_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "nvpanel-ui-diag-test-{label}-{}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn resolve_diagnostics_dir_precedence_and_no_tmp_fallback() {
        let xdg = OsString::from("/var/tmp/xdg-data");
        let home = OsString::from("/home/tester");
        let runtime = OsString::from("/run/user/1000");

        assert_eq!(
            resolve_diagnostics_dir_from_env(Some(&xdg), Some(&home), Some(&runtime)).unwrap(),
            PathBuf::from("/var/tmp/xdg-data/nvpanel/diagnostics")
        );
        assert_eq!(
            resolve_diagnostics_dir_from_env(None, Some(&home), Some(&runtime)).unwrap(),
            PathBuf::from("/home/tester/.local/share/nvpanel/diagnostics")
        );
        assert_eq!(
            resolve_diagnostics_dir_from_env(None, None, Some(&runtime)).unwrap(),
            PathBuf::from("/run/user/1000/nvpanel/diagnostics")
        );

        let relative = OsString::from("relative/path");
        let traversal = OsString::from("/home/tester/../evil");
        assert!(resolve_diagnostics_dir_from_env(Some(&relative), Some(&traversal), None).is_err());
        assert!(resolve_diagnostics_dir_from_env(None, None, None).is_err());
    }

    #[test]
    fn export_diagnostics_creates_private_dir_0700_and_file_0600_with_unique_names() {
        let root = make_test_root("perms");
        let diag_dir = root.join("nvpanel").join("diagnostics");

        let p1 = export_diagnostics_to_dir(&diag_dir, 1_700_000_000, "relatorio-1").unwrap();
        let p2 = export_diagnostics_to_dir(&diag_dir, 1_700_000_000, "relatorio-2").unwrap();

        assert_ne!(p1, p2);
        assert_eq!(fs::read_to_string(&p1).unwrap(), "relatorio-1");
        assert_eq!(fs::read_to_string(&p2).unwrap(), "relatorio-2");

        #[cfg(unix)]
        {
            let dir_mode = fs::symlink_metadata(&diag_dir)
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            let file_mode = fs::symlink_metadata(&p1).unwrap().permissions().mode() & 0o777;
            assert_eq!(dir_mode, 0o700);
            assert_eq!(file_mode, 0o600);
        }

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn write_diagnostics_file_exclusive_rejects_symlink_and_overwrite() {
        let root = make_test_root("symlink");
        let diag_dir = root.join("nvpanel").join("diagnostics");
        ensure_private_diagnostics_dir(&diag_dir).unwrap();

        // 1. Recusa sobrescrita de arquivo existente.
        let existing_name = "nvpanel-diagnostics-existing.txt";
        let existing_path = diag_dir.join(existing_name);
        fs::write(&existing_path, "conteudo-original").unwrap();
        assert!(write_diagnostics_file_exclusive(&diag_dir, existing_name, "novo").is_err());
        assert_eq!(
            fs::read_to_string(&existing_path).unwrap(),
            "conteudo-original"
        );

        #[cfg(unix)]
        {
            // 2. Recusa symlink apontando para arquivo alvo existente.
            let victim = root.join("victim.txt");
            fs::write(&victim, "intacto").unwrap();
            let link_name = "nvpanel-diagnostics-link.txt";
            symlink(&victim, diag_dir.join(link_name)).unwrap();
            assert!(write_diagnostics_file_exclusive(&diag_dir, link_name, "atacante").is_err());
            assert_eq!(fs::read_to_string(&victim).unwrap(), "intacto");

            // 3. Recusa symlink quebrado (dangling symlink).
            let dangling_target = root.join("should-not-exist.txt");
            let dangling_name = "nvpanel-diagnostics-dangling.txt";
            symlink(&dangling_target, diag_dir.join(dangling_name)).unwrap();
            assert!(
                write_diagnostics_file_exclusive(&diag_dir, dangling_name, "atacante").is_err()
            );
            assert!(!dangling_target.exists());

            // 4. Recusa symlink como diretorio de diagnostico.
            let real_target_dir = root.join("real-dir");
            fs::create_dir_all(&real_target_dir).unwrap();
            let symlink_dir = root.join("symlink-diag-dir");
            symlink(&real_target_dir, &symlink_dir).unwrap();
            assert!(write_diagnostics_file_exclusive(&symlink_dir, "ok.txt", "dados").is_err());
        }

        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn ensure_private_diagnostics_dir_rejects_symlink_parent_even_when_diagnostics_exists() {
        let root = make_test_root("parent-symlink-existing");
        let external_nvpanel = root.join("external-nvpanel");
        let external_diag = external_nvpanel.join("diagnostics");
        fs::create_dir_all(&external_diag).unwrap();

        let xdg_root = root.join("xdg-data");
        fs::create_dir_all(&xdg_root).unwrap();
        let symlinked_nvpanel = xdg_root.join("nvpanel");
        symlink(&external_nvpanel, &symlinked_nvpanel).unwrap();

        let diag_dir = symlinked_nvpanel.join("diagnostics");
        let err = write_diagnostics_file_exclusive(&diag_dir, "report.txt", "segredo").unwrap_err();
        assert!(
            err.contains("pai"),
            "esperado erro apontando diretorio pai symlink, obtido: {err}"
        );
        assert!(!external_diag.join("report.txt").exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn export_diagnostics_accepts_legitimate_symlinked_xdg_data_home() {
        let root = make_test_root("xdg-symlink-ok");
        let real_xdg = root.join("real-xdg-data");
        fs::create_dir_all(&real_xdg).unwrap();

        let symlink_xdg = root.join("xdg-data-link");
        symlink(&real_xdg, &symlink_xdg).unwrap();

        let diag_dir =
            resolve_diagnostics_dir_from_env(Some(symlink_xdg.as_os_str()), None, None).unwrap();
        let first = export_diagnostics_to_dir(&diag_dir, 1_700_000_001, "relatorio-a").unwrap();
        let second = export_diagnostics_to_dir(&diag_dir, 1_700_000_001, "relatorio-b").unwrap();

        assert_ne!(first, second);
        assert_eq!(fs::read_to_string(&first).unwrap(), "relatorio-a");
        assert_eq!(fs::read_to_string(&second).unwrap(), "relatorio-b");
        let dir_mode = fs::symlink_metadata(&diag_dir)
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        let file_mode = fs::symlink_metadata(&first).unwrap().permissions().mode() & 0o777;
        assert_eq!(dir_mode, 0o700);
        assert_eq!(file_mode, 0o600);

        let _ = fs::remove_dir_all(&root);
    }
}
