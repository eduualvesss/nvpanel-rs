//! Gerenciador privilegiado de override EDID (`DisplayID 1.2`) no `nvpanel-daemon`.
//!
//! No driver NVIDIA `nvidia-drm` + KWin Wayland (Plasma 6), modos customizados criados
//! apenas em userspace (`kscreen-doctor addCustomMode`) sao rejeitados no `atomic_check`
//! quando ausentes no pool EDID/NVKMS do conector. Este modulo anexa um bloco valido
//! `DisplayID 1.2` (Type I Detailed Timings) ao EDID real do monitor, escreve em
//! `/sys/kernel/debug/dri/<N>/<OUT>/edid_override`, dispara re-probe em
//! `/sys/class/drm/card<N>-<OUT>/status` (`detect`) e emite uevent `change` em
//! `/sys/class/drm/card<N>/uevent` para que o KWin exponha e aplique os modos
//! nativamente no desktop.

use nvpanel_core::{
    analyze_edid_capabilities, build_edid_with_custom_modes, compute_edid_aware_timing_preview,
    max_cvt_refresh_mhz_for_limits, parse_base_edid_range_limits, validate_output_name, CoreError,
    CustomModeRequest, DisplayScalingCapabilities, TimingStandard,
    MAX_EDID_CUSTOM_MODES_PER_OUTPUT,
};
use std::collections::BTreeMap;
use std::ffi::{c_char, c_int, c_void};
use std::fs;
use std::io::{ErrorKind, Write};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use thiserror::Error;
use tracing::{debug, error, info, warn};

pub const DEFAULT_EDID_MODES_CONFIG_PATH: &str = "/etc/nvpanel/edid-modes.conf";
pub const DEFAULT_EDID_ORIG_CACHE_DIR: &str = "/var/lib/nvpanel/edid-orig";
pub const DEFAULT_DRM_SYSFS_ROOT: &str = "/sys/class/drm";
pub const DEFAULT_DRI_DEBUGFS_ROOT: &str = "/sys/kernel/debug/dri";

#[derive(Debug, Error)]
pub enum EdidOverrideError {
    #[error(transparent)]
    Core(#[from] CoreError),
    #[error("modo customizado excede os limites EDID do monitor: {0}")]
    OutOfEdidRange(String),
    #[error("conector DRM '{output}' nao encontrado em {sysfs_root}")]
    ConnectorNotFound { output: String, sysfs_root: String },
    #[error(
        "debugfs edid_override indisponivel em '{path}' (verifique debugfs montado e permissoes root)"
    )]
    DebugfsUnavailable { path: String },
    #[error(
        "indice de modo customizado EDID invalido ({index}) para saida '{output}' (total: {len})"
    )]
    InvalidModeIndex {
        output: String,
        index: u32,
        len: usize,
    },
    #[error("limite maximo de {max} modos customizados EDID atingido na saida '{output}'")]
    TooManyModes { output: String, max: usize },
    #[error("falha de E/S em '{path}': {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
}

#[derive(Debug, Clone)]
struct ConnectorSysPaths {
    card_num: String,
    edid_sysfs: PathBuf,
    status_sysfs: PathBuf,
    card_uevent: PathBuf,
    edid_override_debugfs: PathBuf,
}

#[derive(Debug, Clone)]
pub struct EdidOverrideConfig {
    pub modes_config_path: PathBuf,
    pub orig_cache_dir: PathBuf,
    pub drm_sysfs_root: PathBuf,
    pub dri_debugfs_root: PathBuf,
}

impl Default for EdidOverrideConfig {
    fn default() -> Self {
        Self {
            modes_config_path: PathBuf::from(DEFAULT_EDID_MODES_CONFIG_PATH),
            orig_cache_dir: PathBuf::from(DEFAULT_EDID_ORIG_CACHE_DIR),
            drm_sysfs_root: PathBuf::from(DEFAULT_DRM_SYSFS_ROOT),
            dri_debugfs_root: PathBuf::from(DEFAULT_DRI_DEBUGFS_ROOT),
        }
    }
}

/// Gerenciador thread-safe (serializado por `Mutex`) de modos customizados via EDID override.
pub struct EdidOverrideManager {
    cfg: EdidOverrideConfig,
    lock: Mutex<()>,
}

impl EdidOverrideManager {
    pub fn new(cfg: EdidOverrideConfig) -> Self {
        Self {
            cfg,
            lock: Mutex::new(()),
        }
    }

    pub fn list_modes(
        &self,
        output_name: &str,
    ) -> Result<Vec<CustomModeRequest>, EdidOverrideError> {
        validate_output_name(output_name)?;
        let _guard = match self.lock.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        let all = load_persisted_modes(&self.cfg.modes_config_path)?;
        Ok(all.get(output_name).cloned().unwrap_or_default())
    }

    /// Detecta dinamicamente as capacidades de scaling de uma saida combinando:
    /// 1) propriedade KMS `"scaling mode"` do conector DRM via `libdrm.so.2` (GPU Scaling vs Display Scaling);
    /// 2) analise do EDID real de hardware (modo nativo, H-freq/Pclk nativos, maior refresh nao-nativo).
    pub fn get_scaling_capabilities(
        &self,
        output_name: &str,
    ) -> Result<DisplayScalingCapabilities, EdidOverrideError> {
        validate_output_name(output_name)?;
        let _guard = match self.lock.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };

        let paths = find_connector_paths(
            &self.cfg.drm_sysfs_root,
            &self.cfg.dri_debugfs_root,
            output_name,
        )?;

        let hw_edid = self.read_hw_edid_readonly(output_name, &paths)?;
        let (kms_scaling_mode_supported, kms_scaling_modes) =
            probe_kms_scaling_mode(&paths.card_num, output_name);

        let mut caps = DisplayScalingCapabilities {
            output_name: output_name.to_owned(),
            kms_scaling_mode_supported,
            kms_scaling_modes,
            ..DisplayScalingCapabilities::default()
        };

        if let Some(edid_caps) = analyze_edid_capabilities(&hw_edid) {
            caps.native_width = edid_caps.native_width;
            caps.native_height = edid_caps.native_height;
            caps.max_native_refresh_mhz = edid_caps.max_native_refresh_mhz;
            caps.max_native_hfreq_hz = edid_caps.max_native_hfreq_hz;
            caps.max_native_pclk_khz = edid_caps.max_native_pclk_khz;
            caps.max_non_native_refresh_mhz = edid_caps.max_non_native_refresh_mhz;
            caps.native_matched_available = edid_caps.native_width > 0
                && edid_caps.native_height > 0
                && edid_caps.max_native_hfreq_hz > 0;
        }

        Ok(caps)
    }

    fn read_hw_edid_readonly(
        &self,
        output_name: &str,
        paths: &ConnectorSysPaths,
    ) -> Result<Vec<u8>, EdidOverrideError> {
        let current_edid = fs::read(&paths.edid_sysfs).map_err(|source| EdidOverrideError::Io {
            path: paths.edid_sysfs.display().to_string(),
            source,
        })?;
        let cache_path = self.cfg.orig_cache_dir.join(format!("{output_name}.bin"));
        if let Ok(cached) = fs::read(&cache_path) {
            if cached.len() >= 128
                && cached.len().is_multiple_of(128)
                && current_edid.len() >= 18
                && cached.get(8..18) == current_edid.get(8..18)
            {
                return Ok(cached);
            }
        }
        Ok(current_edid)
    }

    pub fn add_custom_mode(&self, req: &CustomModeRequest) -> Result<(), EdidOverrideError> {
        req.validate()?;
        let _guard = match self.lock.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };

        let paths = find_connector_paths(
            &self.cfg.drm_sysfs_root,
            &self.cfg.dri_debugfs_root,
            &req.output_name,
        )?;
        ensure_debugfs_writable(&paths.edid_override_debugfs)?;

        let mut all = load_persisted_modes(&self.cfg.modes_config_path)?;
        let existing_list = all.get(&req.output_name).cloned().unwrap_or_default();

        let hw_edid = self.load_or_capture_hw_edid(&req.output_name, &paths)?;
        validate_against_hw_edid(req, &hw_edid)?;

        // Idempotente: se o mesmo modo ja existe, reaplica o override atual para garantir sincronia.
        let mut next_list = existing_list.clone();
        let duplicate = next_list.iter().any(|m| {
            m.width == req.width
                && m.height == req.height
                && m.refresh_mhz == req.refresh_mhz
                && m.timing == req.timing
        });
        if !duplicate {
            if next_list.len() >= MAX_EDID_CUSTOM_MODES_PER_OUTPUT {
                return Err(EdidOverrideError::TooManyModes {
                    output: req.output_name.clone(),
                    max: MAX_EDID_CUSTOM_MODES_PER_OUTPUT,
                });
            }
            next_list.push(req.clone());
        }

        let new_edid = build_edid_with_custom_modes(&hw_edid, &next_list)?;
        apply_edid_override_bytes(&paths, &new_edid)?;

        all.insert(req.output_name.clone(), next_list);
        if let Err(err) = save_persisted_modes(&self.cfg.modes_config_path, &all) {
            // Roll back kernel override if disk persistence fails.
            rollback_kernel_after_persist_error(
                "add_custom_mode",
                &req.output_name,
                &paths,
                &hw_edid,
                &existing_list,
                &err,
            );
            return Err(err);
        }

        info!(
            output = %req.output_name,
            width = req.width,
            height = req.height,
            refresh_mhz = req.refresh_mhz,
            timing = req.timing.as_config_str(),
            "modo customizado injetado via DisplayID EDID override"
        );
        Ok(())
    }

    pub fn remove_custom_mode(
        &self,
        output_name: &str,
        mode_index: u32,
    ) -> Result<(), EdidOverrideError> {
        validate_output_name(output_name)?;
        let _guard = match self.lock.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };

        let mut all = load_persisted_modes(&self.cfg.modes_config_path)?;
        let existing_list = all.get(output_name).cloned().unwrap_or_default();
        let idx = usize::try_from(mode_index).unwrap_or(usize::MAX);
        if idx >= existing_list.len() {
            return Err(EdidOverrideError::InvalidModeIndex {
                output: output_name.to_owned(),
                index: mode_index,
                len: existing_list.len(),
            });
        }

        let paths = find_connector_paths(
            &self.cfg.drm_sysfs_root,
            &self.cfg.dri_debugfs_root,
            output_name,
        )?;
        ensure_debugfs_writable(&paths.edid_override_debugfs)?;
        let hw_edid = self.load_or_capture_hw_edid(output_name, &paths)?;

        let mut next_list = existing_list.clone();
        next_list.remove(idx);

        reapply_or_reset_list(&paths, &hw_edid, &next_list)?;

        if next_list.is_empty() {
            all.remove(output_name);
        } else {
            all.insert(output_name.to_owned(), next_list);
        }
        if let Err(err) = save_persisted_modes(&self.cfg.modes_config_path, &all) {
            rollback_kernel_after_persist_error(
                "remove_custom_mode",
                output_name,
                &paths,
                &hw_edid,
                &existing_list,
                &err,
            );
            return Err(err);
        }

        info!(
            output = output_name,
            mode_index, "modo customizado EDID removido"
        );
        Ok(())
    }

    pub fn reset_output(&self, output_name: &str) -> Result<(), EdidOverrideError> {
        validate_output_name(output_name)?;
        let _guard = match self.lock.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };

        let paths = match find_connector_paths(
            &self.cfg.drm_sysfs_root,
            &self.cfg.dri_debugfs_root,
            output_name,
        ) {
            Ok(paths) => Some(paths),
            Err(EdidOverrideError::ConnectorNotFound { output, sysfs_root }) => {
                // Se o conector foi desconectado ou movido de porta, ainda permitimos
                // limpar modos orfaos persistidos em `edid-modes.conf`.
                let mut all = load_persisted_modes(&self.cfg.modes_config_path)?;
                if all.remove(output_name).is_some() {
                    save_persisted_modes(&self.cfg.modes_config_path, &all)?;
                    warn!(
                        output = output_name,
                        "conector DRM ausente ao executar reset_output; modos persistidos removidos de edid-modes.conf"
                    );
                    return Ok(());
                }
                return Err(EdidOverrideError::ConnectorNotFound { output, sysfs_root });
            }
            Err(err) => return Err(err),
        };

        if let Some(paths) = paths {
            ensure_debugfs_writable(&paths.edid_override_debugfs)?;
            reset_edid_override_kernel(&paths)?;
        }

        let mut all = load_persisted_modes(&self.cfg.modes_config_path)?;
        all.remove(output_name);
        if let Err(err) = save_persisted_modes(&self.cfg.modes_config_path, &all) {
            error!(
                output = output_name,
                "edid_override foi resetado no kernel, mas falhou ao atualizar edid-modes.conf (possivel divergencia ate o proximo boot): {err}"
            );
            return Err(err);
        }

        info!(
            output = output_name,
            "edid_override restaurado para o EDID original de hardware"
        );
        Ok(())
    }

    /// Retorna `true` se houver ao menos um modo EDID customizado persistido em disco.
    pub fn has_persisted_modes(&self) -> bool {
        let _guard = match self.lock.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        load_persisted_modes(&self.cfg.modes_config_path)
            .map(|all| all.values().any(|modes| !modes.is_empty()))
            .unwrap_or(false)
    }

    /// Restaura no kernel (best-effort) o EDID original de todas as saidas com modos
    /// persistidos em `edid-modes.conf`, sem remover a configuracao em disco.
    /// Usado por `nvpanel-daemon --reset` (`ExecStopPost`).
    pub fn reset_all_persisted_kernel_overrides(&self) -> usize {
        let _guard = match self.lock.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        let all = match load_persisted_modes(&self.cfg.modes_config_path) {
            Ok(map) => map,
            Err(err) => {
                warn!("falha ao ler modos EDID persistidos durante --reset: {err}");
                return 0;
            }
        };
        let mut reset_count = 0usize;
        for (output, modes) in all {
            if modes.is_empty() {
                continue;
            }
            let Ok(paths) = find_connector_paths(
                &self.cfg.drm_sysfs_root,
                &self.cfg.dri_debugfs_root,
                &output,
            ) else {
                continue;
            };
            if ensure_debugfs_writable(&paths.edid_override_debugfs).is_err() {
                continue;
            }
            match reset_edid_override_kernel(&paths) {
                Ok(()) => {
                    info!(
                        output = %output,
                        "edid_override restaurado para hardware original durante --reset"
                    );
                    reset_count += 1;
                }
                Err(err) => {
                    warn!(
                        output = %output,
                        "falha ao restaurar edid_override durante --reset: {err}"
                    );
                }
            }
        }
        reset_count
    }

    /// Reaplica modos EDID salvos em `/etc/nvpanel/edid-modes.conf` durante o boot
    /// (best-effort por saida para nao impedir a subida do daemon caso o monitor mude).
    /// Valida cada modo contra os limites EDID do monitor fisicamente conectado antes
    /// de injeta-lo, descartando modos incompativeis (ex.: apos troca de monitor).
    /// Retorna a quantidade de saidas que receberam override aplicado com sucesso.
    pub fn reapply_persisted_on_startup(&self) -> usize {
        let _guard = match self.lock.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        let all = match load_persisted_modes(&self.cfg.modes_config_path) {
            Ok(map) => map,
            Err(err) => {
                warn!("falha ao ler modos EDID persistidos no startup: {err}");
                return 0;
            }
        };
        let mut applied_outputs = 0usize;
        for (output, modes) in all {
            if modes.is_empty() {
                continue;
            }
            let paths = match find_connector_paths(
                &self.cfg.drm_sysfs_root,
                &self.cfg.dri_debugfs_root,
                &output,
            ) {
                Ok(p) => p,
                Err(err) => {
                    warn!(output = %output, "saida ausente ao reaplicar modos EDID no startup: {err}");
                    continue;
                }
            };
            if let Err(err) = ensure_debugfs_writable(&paths.edid_override_debugfs) {
                warn!(output = %output, "edid_override indisponivel no startup: {err}");
                continue;
            }
            let hw_edid = match self.load_or_capture_hw_edid(&output, &paths) {
                Ok(bytes) => bytes,
                Err(err) => {
                    warn!(output = %output, "falha ao obter EDID base no startup: {err}");
                    continue;
                }
            };

            let mut valid_modes = Vec::with_capacity(modes.len());
            for mode in modes {
                if let Err(err) = validate_against_hw_edid(&mode, &hw_edid) {
                    warn!(
                        output = %output,
                        width = mode.width,
                        height = mode.height,
                        refresh_mhz = mode.refresh_mhz,
                        "modo EDID persistido ignorado no startup por exceder limites do monitor atual: {err}"
                    );
                } else {
                    valid_modes.push(mode);
                }
            }
            if valid_modes.is_empty() {
                warn!(
                    output = %output,
                    "nenhum modo EDID persistido compativel com o monitor atual no startup; override ignorado"
                );
                continue;
            }

            match build_edid_with_custom_modes(&hw_edid, &valid_modes)
                .map_err(EdidOverrideError::from)
                .and_then(|blob| apply_edid_override_bytes(&paths, &blob))
            {
                Ok(()) => {
                    info!(
                        output = %output,
                        count = valid_modes.len(),
                        "modos customizados EDID reaplicados no startup"
                    );
                    applied_outputs += 1;
                }
                Err(err) => {
                    warn!(output = %output, "falha ao reaplicar modos EDID no startup: {err}");
                }
            }
        }
        applied_outputs
    }

    fn load_or_capture_hw_edid(
        &self,
        output_name: &str,
        paths: &ConnectorSysPaths,
    ) -> Result<Vec<u8>, EdidOverrideError> {
        let cache_path = self.cfg.orig_cache_dir.join(format!("{output_name}.bin"));
        let current_edid = fs::read(&paths.edid_sysfs).map_err(|source| EdidOverrideError::Io {
            path: paths.edid_sysfs.display().to_string(),
            source,
        })?;

        if let Ok(cached) = fs::read(&cache_path) {
            // Bytes 8..18 identificam fabricante/modelo/serial/data do monitor no bloco 0.
            // Se baterem com o monitor conectado atual, reutilizamos o snapshot limpo.
            if cached.len() >= 128
                && cached.len().is_multiple_of(128)
                && current_edid.len() >= 18
                && cached.get(8..18) == current_edid.get(8..18)
            {
                return Ok(cached);
            }
        }

        // Garante que estamos capturando o EDID real de hardware (sem override previo).
        // Nao ignora erro de reset para evitar envenenar o cache com um EDID ja sobrescrito.
        reset_edid_override_kernel(paths)?;
        let fresh = fs::read(&paths.edid_sysfs).map_err(|source| EdidOverrideError::Io {
            path: paths.edid_sysfs.display().to_string(),
            source,
        })?;
        if fresh.len() < 128 || !fresh.len().is_multiple_of(128) {
            return Err(EdidOverrideError::Core(CoreError::InvalidCvtTiming(
                format!(
                    "EDID de hardware invalido em '{}' ({} bytes)",
                    paths.edid_sysfs.display(),
                    fresh.len()
                ),
            )));
        }
        atomic_write_bytes(&cache_path, &fresh)?;
        Ok(fresh)
    }
}

fn find_connector_paths(
    drm_sysfs_root: &Path,
    dri_debugfs_root: &Path,
    output_name: &str,
) -> Result<ConnectorSysPaths, EdidOverrideError> {
    let entries = fs::read_dir(drm_sysfs_root).map_err(|source| EdidOverrideError::Io {
        path: drm_sysfs_root.display().to_string(),
        source,
    })?;
    let suffix = format!("-{output_name}");
    let mut candidates: Vec<(u8, u32, ConnectorSysPaths)> = Vec::new();

    for entry_res in entries {
        let Ok(entry) = entry_res else {
            continue;
        };
        let fname = entry.file_name();
        let name = fname.to_string_lossy();
        if !name.starts_with("card") || !name.ends_with(&suffix) {
            continue;
        }
        let Some(card_num_str) = name
            .strip_prefix("card")
            .and_then(|rest| rest.strip_suffix(&suffix))
        else {
            continue;
        };
        if card_num_str.is_empty() || !card_num_str.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }

        let connector_dir = entry.path();
        let edid_sysfs = connector_dir.join("edid");
        if !edid_sysfs.exists() {
            continue;
        }
        let status_sysfs = connector_dir.join("status");
        let card_uevent = drm_sysfs_root
            .join(format!("card{card_num_str}"))
            .join("uevent");
        let edid_override_debugfs = dri_debugfs_root
            .join(card_num_str)
            .join(output_name)
            .join("edid_override");

        let is_connected = fs::read_to_string(&status_sysfs)
            .map(|s| s.trim().eq_ignore_ascii_case("connected"))
            .unwrap_or(false);
        let has_edid_payload = fs::read(&edid_sysfs)
            .map(|b| b.len() >= 128)
            .unwrap_or(false);
        // Prioridade (menor e melhor):
        // 0 = conectado + EDID >= 128 bytes; 1 = EDID >= 128 bytes ou conectado; 2 = fallback.
        let priority = match (is_connected, has_edid_payload) {
            (true, true) => 0u8,
            (true, false) | (false, true) => 1u8,
            (false, false) => 2u8,
        };
        let card_num_sort = card_num_str.parse::<u32>().unwrap_or(u32::MAX);

        candidates.push((
            priority,
            card_num_sort,
            ConnectorSysPaths {
                card_num: card_num_str.to_owned(),
                edid_sysfs,
                status_sysfs,
                card_uevent,
                edid_override_debugfs,
            },
        ));
    }

    candidates.sort_by_key(|(prio, card_num, _)| (*prio, *card_num));
    if let Some((_, _, best)) = candidates.into_iter().next() {
        return Ok(best);
    }

    Err(EdidOverrideError::ConnectorNotFound {
        output: output_name.to_owned(),
        sysfs_root: drm_sysfs_root.display().to_string(),
    })
}

fn ensure_debugfs_writable(path: &Path) -> Result<(), EdidOverrideError> {
    if !path.exists() {
        return Err(EdidOverrideError::DebugfsUnavailable {
            path: path.display().to_string(),
        });
    }
    Ok(())
}

fn apply_edid_override_bytes(
    paths: &ConnectorSysPaths,
    edid_bytes: &[u8],
) -> Result<(), EdidOverrideError> {
    fs::write(&paths.edid_override_debugfs, edid_bytes).map_err(|source| {
        EdidOverrideError::Io {
            path: paths.edid_override_debugfs.display().to_string(),
            source,
        }
    })?;
    trigger_drm_reprobe(paths)
}

fn reset_edid_override_kernel(paths: &ConnectorSysPaths) -> Result<(), EdidOverrideError> {
    // O debugfs `edid_override` do kernel Linux exige exatamente 5 bytes `"reset"` (sem '\n').
    fs::write(&paths.edid_override_debugfs, b"reset").map_err(|source| EdidOverrideError::Io {
        path: paths.edid_override_debugfs.display().to_string(),
        source,
    })?;
    trigger_drm_reprobe(paths)
}

fn trigger_drm_reprobe(paths: &ConnectorSysPaths) -> Result<(), EdidOverrideError> {
    fs::write(&paths.status_sysfs, b"detect").map_err(|source| EdidOverrideError::Io {
        path: paths.status_sysfs.display().to_string(),
        source,
    })?;
    if let Err(err) = fs::write(&paths.card_uevent, b"change") {
        warn!(
            path = %paths.card_uevent.display(),
            "falha ao emitir uevent DRM change (modo foi registrado no kernel): {err}"
        );
    }
    Ok(())
}

fn reapply_or_reset_list(
    paths: &ConnectorSysPaths,
    hw_edid: &[u8],
    modes: &[CustomModeRequest],
) -> Result<(), EdidOverrideError> {
    if modes.is_empty() {
        reset_edid_override_kernel(paths)
    } else {
        let blob = build_edid_with_custom_modes(hw_edid, modes)?;
        apply_edid_override_bytes(paths, &blob)
    }
}

fn rollback_kernel_after_persist_error(
    operation: &str,
    output: &str,
    paths: &ConnectorSysPaths,
    hw_edid: &[u8],
    previous_list: &[CustomModeRequest],
    persist_err: &EdidOverrideError,
) -> bool {
    if let Err(rollback_err) = reapply_or_reset_list(paths, hw_edid, previous_list) {
        error!(
            operation,
            output,
            persist_error = %persist_err,
            rollback_error = %rollback_err,
            "failed to rollback kernel edid_override after edid-modes.conf persistence failure; kernel state may diverge from disk"
        );
        return false;
    }
    true
}

fn validate_against_hw_edid(
    req: &CustomModeRequest,
    hw_edid: &[u8],
) -> Result<(), EdidOverrideError> {
    let Some(limits) = parse_base_edid_range_limits(hw_edid) else {
        return Ok(());
    };
    let preview = compute_edid_aware_timing_preview(
        Some(hw_edid),
        req.width,
        req.height,
        req.refresh_mhz,
        req.timing,
    )?;

    let min_v_mhz = limits.min_v_hz.saturating_mul(1000);
    let max_v_mhz = limits.max_v_hz.saturating_mul(1000);
    let min_h_hz = limits.min_h_khz.saturating_mul(1000);
    let max_h_hz = limits.max_h_khz.saturating_mul(1000);
    let max_pclk_khz = u64::from(limits.max_pclk_mhz).saturating_mul(1000);

    let min_v_exceeded = limits.min_v_hz > 0 && req.refresh_mhz < min_v_mhz;
    let max_v_exceeded = limits.max_v_hz > 0 && req.refresh_mhz > max_v_mhz;
    let min_h_exceeded = limits.min_h_khz > 0
        && limits.min_h_khz < limits.max_h_khz
        && preview.horizontal_freq_hz < min_h_hz;
    let max_h_exceeded = limits.max_h_khz > 0 && preview.horizontal_freq_hz > max_h_hz;
    let pclk_exceeded = limits.max_pclk_mhz > 0 && preview.pixel_clock_khz > max_pclk_khz;

    if !min_v_exceeded && !max_v_exceeded && !min_h_exceeded && !max_h_exceeded && !pclk_exceeded {
        return Ok(());
    }

    let mut reasons = Vec::new();
    if min_v_exceeded {
        reasons.push(format!(
            "V-freq {:.3} Hz < minimo {} Hz",
            f64::from(req.refresh_mhz) / 1000.0,
            limits.min_v_hz
        ));
    }
    if max_v_exceeded {
        reasons.push(format!(
            "V-freq {:.3} Hz > limite {} Hz",
            f64::from(req.refresh_mhz) / 1000.0,
            limits.max_v_hz
        ));
    }
    if min_h_exceeded {
        reasons.push(format!(
            "H-freq {:.3} kHz < minimo {} kHz",
            f64::from(preview.horizontal_freq_hz) / 1000.0,
            limits.min_h_khz
        ));
    }
    if max_h_exceeded {
        reasons.push(format!(
            "H-freq {:.3} kHz > limite {} kHz",
            f64::from(preview.horizontal_freq_hz) / 1000.0,
            limits.max_h_khz
        ));
    }
    if pclk_exceeded {
        reasons.push(format!(
            "Pixel Clock {:.2} MHz > limite {} MHz",
            preview.pixel_clock_khz as f64 / 1000.0,
            limits.max_pclk_mhz
        ));
    }

    let suggestion = if max_v_exceeded || max_h_exceeded || pclk_exceeded {
        max_cvt_refresh_mhz_for_limits(
            req.width,
            req.height,
            TimingStandard::Reduced,
            max_h_hz,
            if limits.max_v_hz > 0 {
                limits.max_v_hz
            } else {
                540
            },
            max_pclk_khz,
        )
        .map(|mhz| format!(" Maior taxa compativel em CVT-RB: {} Hz.", mhz / 1000))
        .unwrap_or_default()
    } else {
        String::new()
    };

    Err(EdidOverrideError::OutOfEdidRange(format!(
        "{}x{}@{:.3} Hz em {} ({}).{suggestion}",
        req.width,
        req.height,
        f64::from(req.refresh_mhz) / 1000.0,
        req.output_name,
        reasons.join(", ")
    )))
}

fn load_persisted_modes(
    path: &Path,
) -> Result<BTreeMap<String, Vec<CustomModeRequest>>, EdidOverrideError> {
    let raw = match fs::read_to_string(path) {
        Ok(content) => content,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(source) => {
            return Err(EdidOverrideError::Io {
                path: path.display().to_string(),
                source,
            })
        }
    };

    let mut map: BTreeMap<String, Vec<CustomModeRequest>> = BTreeMap::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let (Some(out), Some(w), Some(h), Some(mhz), Some(timing_s)) = (
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
        ) else {
            warn!(
                line = trimmed,
                "linha malformada ignorada em edid-modes.conf"
            );
            continue;
        };
        let Some(timing) = TimingStandard::from_config_str(timing_s) else {
            continue;
        };
        let (Ok(width), Ok(height), Ok(refresh_mhz)) =
            (w.parse::<u32>(), h.parse::<u32>(), mhz.parse::<u32>())
        else {
            continue;
        };
        let req = CustomModeRequest {
            output_name: out.to_owned(),
            width,
            height,
            refresh_mhz,
            timing,
        };
        if req.validate().is_ok() {
            let entry = map.entry(out.to_owned()).or_default();
            if entry.len() < MAX_EDID_CUSTOM_MODES_PER_OUTPUT {
                entry.push(req);
            }
        }
    }
    Ok(map)
}

fn save_persisted_modes(
    path: &Path,
    all: &BTreeMap<String, Vec<CustomModeRequest>>,
) -> Result<(), EdidOverrideError> {
    let mut buf =
        String::from("# nvpanel-rs custom EDID modes (output width height refresh_mhz timing)\n");
    for modes in all.values() {
        for m in modes {
            buf.push_str(&format!(
                "{} {} {} {} {}\n",
                m.output_name,
                m.width,
                m.height,
                m.refresh_mhz,
                m.timing.as_config_str()
            ));
        }
    }
    atomic_write_bytes(path, buf.as_bytes())
}

fn atomic_write_bytes(path: &Path, bytes: &[u8]) -> Result<(), EdidOverrideError> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|source| EdidOverrideError::Io {
                path: parent.display().to_string(),
                source,
            })?;
        }
    }
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let fname = path.file_name().and_then(|n| n.to_str()).unwrap_or("edid");
    let tmp = path.with_file_name(format!(".{fname}.{}.{seq}.tmp", std::process::id()));

    let write_res = (|| -> std::io::Result<()> {
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, path)?;
        Ok(())
    })();

    if let Err(source) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(EdidOverrideError::Io {
            path: path.display().to_string(),
            source,
        });
    }
    Ok(())
}

/// Mapeia prefixo de nome DRM do conector (ex.: `DP-1`, `HDMI-A-1`, `eDP-1`) para
/// `(DRM_MODE_CONNECTOR_*, type_id)` conforme `include/uapi/drm/drm_mode.h`.
fn parse_drm_connector_type_and_id(output_name: &str) -> Option<(u32, u32)> {
    let (prefix, id_str) = output_name.rsplit_once('-')?;
    let type_id = id_str.parse::<u32>().ok()?;
    let conn_type = match prefix {
        "VGA" => 1,
        "DVI-I" => 2,
        "DVI-D" => 3,
        "DVI-A" => 4,
        "Composite" => 5,
        "SVIDEO" => 6,
        "LVDS" => 7,
        "Component" => 8,
        "DIN" => 9,
        "DP" => 10,
        "HDMI-A" => 11,
        "HDMI-B" => 12,
        "TV" => 13,
        "eDP" => 14,
        "Virtual" => 15,
        "DSI" => 16,
        "DPI" => 17,
        "Writeback" => 18,
        "SPI" => 19,
        "USB" => 20,
        _ => return None,
    };
    Some((conn_type, type_id))
}

#[repr(C)]
struct DrmModeRes {
    count_fbs: c_int,
    fbs: *mut u32,
    count_crtcs: c_int,
    crtcs: *mut u32,
    count_connectors: c_int,
    connectors: *mut u32,
    count_encoders: c_int,
    encoders: *mut u32,
    min_width: u32,
    max_width: u32,
    min_height: u32,
    max_height: u32,
}

#[repr(C)]
struct DrmModeConnector {
    connector_id: u32,
    encoder_id: u32,
    connector_type: u32,
    connector_type_id: u32,
    connection: u32,
    mm_width: u32,
    mm_height: u32,
    subpixel: u32,
    count_modes: c_int,
    modes: *mut c_void,
    count_props: c_int,
    props: *mut u32,
    prop_values: *mut u64,
    count_encoders: c_int,
    encoders: *mut u32,
}

#[repr(C)]
struct DrmModePropEnum {
    value: u64,
    name: [c_char; 32],
}

#[repr(C)]
struct DrmModeProperty {
    prop_id: u32,
    flags: u32,
    name: [c_char; 32],
    count_values: c_int,
    values: *mut u64,
    count_enums: c_int,
    enums: *mut DrmModePropEnum,
    count_blobs: c_int,
    blob_ids: *mut u32,
}

/// Decodifica um buffer C de tamanho fixo (`[c_char; N]`) de forma estritamente limitada
/// ao comprimento do slice, sem depender de terminacao NUL para evitar leitura fora dos limites.
fn c_char_array_to_string(buf: &[c_char]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let bytes: Vec<u8> = buf[..len].iter().map(|&c| c as u8).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Consulta dinamicamente via `libdrm.so.2` se o conector DRM expoe a propriedade KMS
/// `"scaling mode"` (GPU Scaling via KMS) e quais valores enum ela aceita.
fn probe_kms_scaling_mode(card_num: &str, output_name: &str) -> (bool, Vec<String>) {
    let Some((target_type, target_type_id)) = parse_drm_connector_type_and_id(output_name) else {
        return (false, Vec::new());
    };
    let dev_path = format!("/dev/dri/card{card_num}");
    let Ok(file) = fs::File::open(&dev_path) else {
        debug!(path = %dev_path, "dispositivo DRM inacessivel para sonda de scaling mode");
        return (false, Vec::new());
    };
    let fd = file.as_raw_fd();

    // SAFETY: Carregamento dinamico somente leitura da biblioteca padrao `libdrm.so.2`.
    let Ok(lib) = (unsafe { libloading::Library::new("libdrm.so.2") }) else {
        debug!("libdrm.so.2 indisponivel para sonda KMS scaling mode");
        return (false, Vec::new());
    };

    type GetResourcesFn = unsafe extern "C" fn(c_int) -> *mut DrmModeRes;
    type FreeResourcesFn = unsafe extern "C" fn(*mut DrmModeRes);
    type GetConnectorFn = unsafe extern "C" fn(c_int, u32) -> *mut DrmModeConnector;
    type FreeConnectorFn = unsafe extern "C" fn(*mut DrmModeConnector);
    type GetPropertyFn = unsafe extern "C" fn(c_int, u32) -> *mut DrmModeProperty;
    type FreePropertyFn = unsafe extern "C" fn(*mut DrmModeProperty);

    // SAFETY: Assinaturas C estaveis da ABI publica de `xf86drmMode.h` (`libdrm.so.2`).
    let (get_res, free_res, get_conn, free_conn, get_prop, free_prop) = unsafe {
        let Ok(get_res) = lib.get::<GetResourcesFn>(b"drmModeGetResources\0") else {
            return (false, Vec::new());
        };
        let Ok(free_res) = lib.get::<FreeResourcesFn>(b"drmModeFreeResources\0") else {
            return (false, Vec::new());
        };
        let Ok(get_conn) = lib.get::<GetConnectorFn>(b"drmModeGetConnectorCurrent\0") else {
            return (false, Vec::new());
        };
        let Ok(free_conn) = lib.get::<FreeConnectorFn>(b"drmModeFreeConnector\0") else {
            return (false, Vec::new());
        };
        let Ok(get_prop) = lib.get::<GetPropertyFn>(b"drmModeGetProperty\0") else {
            return (false, Vec::new());
        };
        let Ok(free_prop) = lib.get::<FreePropertyFn>(b"drmModeFreeProperty\0") else {
            return (false, Vec::new());
        };
        (
            *get_res, *free_res, *get_conn, *free_conn, *get_prop, *free_prop,
        )
    };

    // SAFETY: `fd` e um descritor DRM valido aberto neste escopo; ponteiros retornados
    // pela libdrm sao verificados contra null e liberados via `drmModeFree*`.
    let res_ptr = unsafe { get_res(fd) };
    if res_ptr.is_null() {
        return (false, Vec::new());
    }

    let mut result = (false, Vec::new());
    // SAFETY: `res_ptr` nao e nulo; `count_connectors >= 0` delimita o slice `connectors`.
    unsafe {
        let res = &*res_ptr;
        if res.count_connectors > 0 && !res.connectors.is_null() {
            let conn_ids =
                std::slice::from_raw_parts(res.connectors, res.count_connectors as usize);
            for &cid in conn_ids {
                let conn_ptr = get_conn(fd, cid);
                if conn_ptr.is_null() {
                    continue;
                }
                let conn = &*conn_ptr;
                let matches =
                    conn.connector_type == target_type && conn.connector_type_id == target_type_id;
                if matches && conn.count_props > 0 && !conn.props.is_null() {
                    let prop_ids =
                        std::slice::from_raw_parts(conn.props, conn.count_props as usize);
                    for &pid in prop_ids {
                        let prop_ptr = get_prop(fd, pid);
                        if prop_ptr.is_null() {
                            continue;
                        }
                        let prop = &*prop_ptr;
                        let prop_name = c_char_array_to_string(&prop.name);
                        if prop_name.eq_ignore_ascii_case("scaling mode") {
                            let mut modes = Vec::new();
                            if prop.count_enums > 0 && !prop.enums.is_null() {
                                let enums = std::slice::from_raw_parts(
                                    prop.enums,
                                    prop.count_enums as usize,
                                );
                                for e in enums {
                                    let ename = c_char_array_to_string(&e.name);
                                    if !ename.is_empty() {
                                        modes.push(ename);
                                    }
                                }
                            }
                            result = (true, modes);
                            free_prop(prop_ptr);
                            break;
                        }
                        free_prop(prop_ptr);
                    }
                }
                free_conn(conn_ptr);
                if matches {
                    break;
                }
            }
        }
        free_res(res_ptr);
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(label: &str) -> Self {
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let dir = std::env::temp_dir().join(format!(
                "nvpanel_edid_override_{label}_{}_{}",
                std::process::id(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn make_valid_256_edid() -> Vec<u8> {
        let mut edid = vec![0u8; 256];
        edid[0..8].copy_from_slice(&[0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00]);
        edid[8..18].copy_from_slice(&[0x05, 0xE3, 0x02, 0xBA, 0, 0, 0, 0, 0x25, 0x22]);
        edid[18] = 1;
        edid[19] = 4;
        edid[72..82].copy_from_slice(&[0x00, 0x00, 0x00, 0xFD, 0x00, 48, 180, 223, 223, 40]);
        edid[126] = 1;
        let s0: u32 = edid[..127].iter().map(|&b| u32::from(b)).sum();
        edid[127] = ((256 - (s0 % 256)) % 256) as u8;
        edid[128] = 0x02;
        edid[129] = 0x03;
        edid[130] = 0x04;
        let s1: u32 = edid[128..255].iter().map(|&b| u32::from(b)).sum();
        edid[255] = ((256 - (s1 % 256)) % 256) as u8;
        edid
    }

    #[test]
    fn add_list_remove_and_reset_edid_override_lifecycle() {
        let root = TempDir::new("lifecycle");
        let sysfs = root.0.join("sys_drm");
        let debugfs = root.0.join("debug_dri");
        let conn_dir = sysfs.join("card1-DP-1");
        let card_dir = sysfs.join("card1");
        let dbg_conn = debugfs.join("1").join("DP-1");
        fs::create_dir_all(&conn_dir).unwrap();
        fs::create_dir_all(&card_dir).unwrap();
        fs::create_dir_all(&dbg_conn).unwrap();

        let hw_edid = make_valid_256_edid();
        fs::write(conn_dir.join("edid"), &hw_edid).unwrap();
        fs::write(conn_dir.join("status"), b"connected").unwrap();
        fs::write(card_dir.join("uevent"), b"").unwrap();
        fs::write(dbg_conn.join("edid_override"), b"").unwrap();

        let mgr = EdidOverrideManager::new(EdidOverrideConfig {
            modes_config_path: root.0.join("edid-modes.conf"),
            orig_cache_dir: root.0.join("edid-orig"),
            drm_sysfs_root: sysfs.clone(),
            dri_debugfs_root: debugfs.clone(),
        });

        let req1 = CustomModeRequest {
            output_name: String::from("DP-1"),
            width: 1280,
            height: 1080,
            refresh_mhz: 180_000,
            timing: TimingStandard::Reduced,
        };
        let req2 = CustomModeRequest {
            output_name: String::from("DP-1"),
            width: 1024,
            height: 768,
            refresh_mhz: 180_000,
            timing: TimingStandard::Reduced,
        };

        mgr.add_custom_mode(&req1).unwrap();
        mgr.add_custom_mode(&req2).unwrap();
        assert_eq!(
            mgr.list_modes("DP-1").unwrap(),
            vec![req1.clone(), req2.clone()]
        );

        let written = fs::read(dbg_conn.join("edid_override")).unwrap();
        assert_eq!(written.len(), 384);
        assert_eq!(
            fs::read_to_string(conn_dir.join("status")).unwrap(),
            "detect"
        );
        assert_eq!(
            fs::read_to_string(card_dir.join("uevent")).unwrap(),
            "change"
        );

        // Rejeita modo acima do limite EDID (240 Hz > 180 Hz)
        let bad = CustomModeRequest {
            output_name: String::from("DP-1"),
            width: 1280,
            height: 1080,
            refresh_mhz: 240_000,
            timing: TimingStandard::Reduced,
        };
        assert!(matches!(
            mgr.add_custom_mode(&bad),
            Err(EdidOverrideError::OutOfEdidRange(_))
        ));

        // Remove os dois modos -> deve gravar "reset" exato (5 bytes sem '\n')
        mgr.remove_custom_mode("DP-1", 0).unwrap();
        assert_eq!(mgr.list_modes("DP-1").unwrap(), vec![req2]);
        mgr.remove_custom_mode("DP-1", 0).unwrap();
        assert!(mgr.list_modes("DP-1").unwrap().is_empty());
        assert_eq!(fs::read(dbg_conn.join("edid_override")).unwrap(), b"reset");
    }

    #[test]
    fn parse_drm_connector_type_and_id_maps_known_connectors_and_rejects_invalid() {
        assert_eq!(parse_drm_connector_type_and_id("DP-1"), Some((10, 1)));
        assert_eq!(parse_drm_connector_type_and_id("HDMI-A-2"), Some((11, 2)));
        assert_eq!(parse_drm_connector_type_and_id("eDP-1"), Some((14, 1)));
        assert_eq!(parse_drm_connector_type_and_id("DVI-D-1"), Some((3, 1)));
        assert_eq!(parse_drm_connector_type_and_id("UNKNOWN-1"), None);
        assert_eq!(parse_drm_connector_type_and_id("DP"), None);
        assert_eq!(parse_drm_connector_type_and_id("DP-abc"), None);
    }

    #[test]
    fn get_scaling_capabilities_extracts_dynamic_edid_envelope() {
        let root = TempDir::new("scaling_caps");
        let sysfs = root.0.join("sys_drm");
        let debugfs = root.0.join("debug_dri");
        let conn_dir = sysfs.join("card99-DP-2");
        fs::create_dir_all(&conn_dir).unwrap();
        fs::create_dir_all(&debugfs).unwrap();

        let mut hw_edid = make_valid_256_edid();
        // Established Timing: 1024x768@75.029Hz (byte 36 bit 1).
        hw_edid[36] = 0x02;
        // Native DTD 1920x1080 @ ~144 Hz em Block 0 slot 0 (offset 54):
        // pclk = 325.08 MHz -> 32508 (0x7EFC), h_active=1920, h_blank=160, v_active=1080, v_blank=64.
        let pclk_10khz: u16 = 32_508;
        let h_active: u16 = 1920;
        let h_blank: u16 = 160;
        let v_active: u16 = 1080;
        let v_blank: u16 = 64;
        hw_edid[54] = (pclk_10khz & 0xFF) as u8;
        hw_edid[55] = (pclk_10khz >> 8) as u8;
        hw_edid[56] = (h_active & 0xFF) as u8;
        hw_edid[57] = (h_blank & 0xFF) as u8;
        hw_edid[58] = (((h_active >> 8) & 0x0F) << 4) as u8 | ((h_blank >> 8) & 0x0F) as u8;
        hw_edid[59] = (v_active & 0xFF) as u8;
        hw_edid[60] = (v_blank & 0xFF) as u8;
        hw_edid[61] = (((v_active >> 8) & 0x0F) << 4) as u8 | ((v_blank >> 8) & 0x0F) as u8;
        hw_edid[62] = 48;
        hw_edid[63] = 32;
        hw_edid[64] = (3 << 4) | 5;
        hw_edid[65] = 0;
        hw_edid[71] = 0x1A; // digital separate, H+ V-
        let s0: u32 = hw_edid[..127].iter().map(|&b| u32::from(b)).sum();
        hw_edid[127] = ((256 - (s0 % 256)) % 256) as u8;

        fs::write(conn_dir.join("edid"), &hw_edid).unwrap();

        let mgr = EdidOverrideManager::new(EdidOverrideConfig {
            modes_config_path: root.0.join("edid-modes.conf"),
            orig_cache_dir: root.0.join("edid-orig"),
            drm_sysfs_root: sysfs,
            dri_debugfs_root: debugfs,
        });

        let caps = mgr.get_scaling_capabilities("DP-2").unwrap();
        assert_eq!(caps.output_name, "DP-2");
        assert!(!caps.kms_scaling_mode_supported);
        assert!(caps.kms_scaling_modes.is_empty());
        assert_eq!(caps.native_width, 1920);
        assert_eq!(caps.native_height, 1080);
        assert!(caps.max_native_refresh_mhz >= 135_000);
        assert!(caps.max_native_hfreq_hz >= 150_000);
        assert_eq!(caps.max_native_pclk_khz, 325_080);
        assert_eq!(caps.max_non_native_refresh_mhz, 75_029);
        assert!(caps.native_matched_available);
    }

    fn make_60hz_edid_different_monitor() -> Vec<u8> {
        let mut edid = make_valid_256_edid();
        // Bytes 8..18 diferentes (outro fabricante/modelo).
        edid[8..18].copy_from_slice(&[0x1E, 0x6D, 0x01, 0x02, 1, 2, 3, 4, 0x10, 0x20]);
        // Range Limits 0xFD: 50-60 Hz, 30-80 kHz, 170 MHz.
        edid[72..82].copy_from_slice(&[0x00, 0x00, 0x00, 0xFD, 0x00, 50, 60, 30, 80, 17]);
        let s0: u32 = edid[..127].iter().map(|&b| u32::from(b)).sum();
        edid[127] = ((256 - (s0 % 256)) % 256) as u8;
        edid
    }

    #[test]
    fn reapply_persisted_on_startup_filters_out_of_range_modes_after_monitor_swap() {
        let root = TempDir::new("startup_swap");
        let sysfs = root.0.join("sys_drm");
        let debugfs = root.0.join("debug_dri");
        let conn_dir = sysfs.join("card1-DP-1");
        let card_dir = sysfs.join("card1");
        let dbg_conn = debugfs.join("1").join("DP-1");
        fs::create_dir_all(&conn_dir).unwrap();
        fs::create_dir_all(&card_dir).unwrap();
        fs::create_dir_all(&dbg_conn).unwrap();

        let edid_180 = make_valid_256_edid();
        fs::write(conn_dir.join("edid"), &edid_180).unwrap();
        fs::write(conn_dir.join("status"), b"connected").unwrap();
        fs::write(card_dir.join("uevent"), b"").unwrap();
        fs::write(dbg_conn.join("edid_override"), b"").unwrap();

        let mgr = EdidOverrideManager::new(EdidOverrideConfig {
            modes_config_path: root.0.join("edid-modes.conf"),
            orig_cache_dir: root.0.join("edid-orig"),
            drm_sysfs_root: sysfs,
            dri_debugfs_root: debugfs,
        });

        // Persiste um modo 180 Hz (incompativel com monitor 60 Hz) e um 60 Hz (compativel).
        mgr.add_custom_mode(&CustomModeRequest {
            output_name: String::from("DP-1"),
            width: 1280,
            height: 1080,
            refresh_mhz: 180_000,
            timing: TimingStandard::ReducedV2,
        })
        .unwrap();
        mgr.add_custom_mode(&CustomModeRequest {
            output_name: String::from("DP-1"),
            width: 1024,
            height: 768,
            refresh_mhz: 60_000,
            timing: TimingStandard::ReducedV2,
        })
        .unwrap();

        // Troca o monitor fisico na mesma porta por um painel 60 Hz (80 kHz max).
        let edid_60 = make_60hz_edid_different_monitor();
        fs::write(conn_dir.join("edid"), &edid_60).unwrap();
        fs::write(dbg_conn.join("edid_override"), b"").unwrap();

        let applied = mgr.reapply_persisted_on_startup();
        assert_eq!(applied, 1);

        // Apenas o modo 60 Hz deve ter sido gravado no bloco DisplayID (1 descritor = 20 bytes).
        let written = fs::read(dbg_conn.join("edid_override")).unwrap();
        assert_eq!(written.len(), 384);
        let did_block = &written[256..384];
        assert_eq!(did_block[0], 0x70);
        assert_eq!(
            did_block[7], 20,
            "somente 1 modo compativel deve ser injetado"
        );

        // Se todos os modos salvos excederem o novo monitor, nenhum override e aplicado.
        fs::write(
            &mgr.cfg.modes_config_path,
            "DP-1 1280 1080 180000 cvt-rb2\n",
        )
        .unwrap();
        fs::write(dbg_conn.join("edid_override"), b"sentinel").unwrap();
        assert_eq!(mgr.reapply_persisted_on_startup(), 0);
        assert_eq!(
            fs::read(dbg_conn.join("edid_override")).unwrap(),
            b"sentinel"
        );
    }

    #[test]
    fn load_or_capture_hw_edid_propagates_reset_error_and_does_not_poison_cache() {
        let root = TempDir::new("reset_err_cache");
        let sysfs = root.0.join("sys_drm");
        let debugfs = root.0.join("debug_dri");
        let conn_dir = sysfs.join("card1-DP-1");
        let card_dir = sysfs.join("card1");
        let dbg_conn = debugfs.join("1").join("DP-1");
        fs::create_dir_all(&conn_dir).unwrap();
        fs::create_dir_all(&card_dir).unwrap();
        fs::create_dir_all(&dbg_conn).unwrap();

        let hw_edid = make_valid_256_edid();
        fs::write(conn_dir.join("edid"), &hw_edid).unwrap();
        // `status` como diretorio forca erro de E/S em `trigger_drm_reprobe` durante reset.
        fs::create_dir_all(conn_dir.join("status")).unwrap();
        fs::write(card_dir.join("uevent"), b"").unwrap();
        fs::write(dbg_conn.join("edid_override"), b"").unwrap();

        let cache_dir = root.0.join("edid-orig");
        let mgr = EdidOverrideManager::new(EdidOverrideConfig {
            modes_config_path: root.0.join("edid-modes.conf"),
            orig_cache_dir: cache_dir.clone(),
            drm_sysfs_root: sysfs,
            dri_debugfs_root: debugfs,
        });

        let res = mgr.add_custom_mode(&CustomModeRequest {
            output_name: String::from("DP-1"),
            width: 1024,
            height: 768,
            refresh_mhz: 120_000,
            timing: TimingStandard::ReducedV2,
        });
        assert!(matches!(res, Err(EdidOverrideError::Io { .. })));
        assert!(
            !cache_dir.join("DP-1.bin").exists(),
            "cache de EDID original nao pode ser gravado quando reset falha"
        );
    }

    #[test]
    fn add_custom_mode_rolls_back_kernel_when_persist_fails() {
        let root = TempDir::new("persist_rollback");
        let sysfs = root.0.join("sys_drm");
        let debugfs = root.0.join("debug_dri");
        let conn_dir = sysfs.join("card1-DP-1");
        let card_dir = sysfs.join("card1");
        let dbg_conn = debugfs.join("1").join("DP-1");
        fs::create_dir_all(&conn_dir).unwrap();
        fs::create_dir_all(&card_dir).unwrap();
        fs::create_dir_all(&dbg_conn).unwrap();

        let hw_edid = make_valid_256_edid();
        fs::write(conn_dir.join("edid"), &hw_edid).unwrap();
        fs::write(conn_dir.join("status"), b"connected").unwrap();
        fs::write(card_dir.join("uevent"), b"").unwrap();
        fs::write(dbg_conn.join("edid_override"), b"").unwrap();

        // Diretorio pai somente leitura (0555): `load_persisted_modes` recebe NotFound -> Ok(vazio),
        // `apply_edid_override_bytes` grava no kernel e `save_persisted_modes` falha ao criar .tmp,
        // devendo disparar rollback automatico para `"reset"` no kernel.
        use std::os::unix::fs::PermissionsExt;
        let ro_dir = root.0.join("ro_etc");
        fs::create_dir_all(&ro_dir).unwrap();
        fs::set_permissions(&ro_dir, fs::Permissions::from_mode(0o555)).unwrap();

        let mgr_ro = EdidOverrideManager::new(EdidOverrideConfig {
            modes_config_path: ro_dir.join("edid-modes.conf"),
            orig_cache_dir: root.0.join("edid-orig"),
            drm_sysfs_root: sysfs.clone(),
            dri_debugfs_root: debugfs.clone(),
        });
        let res = mgr_ro.add_custom_mode(&CustomModeRequest {
            output_name: String::from("DP-1"),
            width: 1024,
            height: 768,
            refresh_mhz: 120_000,
            timing: TimingStandard::ReducedV2,
        });
        // Restaura permissao antes das assercoes para garantir limpeza no Drop.
        let _ = fs::set_permissions(&ro_dir, fs::Permissions::from_mode(0o755));
        assert!(matches!(res, Err(EdidOverrideError::Io { .. })));
        assert_eq!(
            fs::read(dbg_conn.join("edid_override")).unwrap(),
            b"reset",
            "kernel deve ser revertido para 'reset' quando persistencia falha"
        );
    }

    #[test]
    fn reset_output_cleans_persisted_modes_when_connector_disconnected_and_resets_all() {
        let root = TempDir::new("reset_disconnected");
        let sysfs = root.0.join("sys_drm");
        let debugfs = root.0.join("debug_dri");
        let conn_dir = sysfs.join("card1-DP-1");
        let card_dir = sysfs.join("card1");
        let dbg_conn = debugfs.join("1").join("DP-1");
        fs::create_dir_all(&conn_dir).unwrap();
        fs::create_dir_all(&card_dir).unwrap();
        fs::create_dir_all(&dbg_conn).unwrap();

        let hw_edid = make_valid_256_edid();
        fs::write(conn_dir.join("edid"), &hw_edid).unwrap();
        fs::write(conn_dir.join("status"), b"connected").unwrap();
        fs::write(card_dir.join("uevent"), b"").unwrap();
        fs::write(dbg_conn.join("edid_override"), b"").unwrap();

        let cfg_path = root.0.join("edid-modes.conf");
        let mgr = EdidOverrideManager::new(EdidOverrideConfig {
            modes_config_path: cfg_path.clone(),
            orig_cache_dir: root.0.join("edid-orig"),
            drm_sysfs_root: sysfs.clone(),
            dri_debugfs_root: debugfs,
        });

        mgr.add_custom_mode(&CustomModeRequest {
            output_name: String::from("DP-1"),
            width: 1024,
            height: 768,
            refresh_mhz: 120_000,
            timing: TimingStandard::NativeMatched,
        })
        .unwrap();
        assert!(mgr.has_persisted_modes());

        // `--reset` restaura kernel sem apagar `edid-modes.conf`.
        assert_eq!(mgr.reset_all_persisted_kernel_overrides(), 1);
        assert_eq!(fs::read(dbg_conn.join("edid_override")).unwrap(), b"reset");
        assert!(mgr.has_persisted_modes());

        // Remove o conector fisico e verifica limpeza de modos orfaos via `reset_output`.
        fs::remove_dir_all(&conn_dir).unwrap();
        mgr.reset_output("DP-1").unwrap();
        assert!(!mgr.has_persisted_modes());

        // Nova chamada para saida inexistente sem modos persistidos deve retornar ConnectorNotFound.
        assert!(matches!(
            mgr.reset_output("DP-1"),
            Err(EdidOverrideError::ConnectorNotFound { .. })
        ));
    }

    #[test]
    fn find_connector_paths_prefers_connected_card_on_multigpu() {
        let root = TempDir::new("multigpu");
        let sysfs = root.0.join("sys_drm");
        let debugfs = root.0.join("debug_dri");

        // card0 (iGPU): DP-1 desconectado com arquivo `edid` vazio (0 bytes).
        let c0 = sysfs.join("card0-DP-1");
        fs::create_dir_all(&c0).unwrap();
        fs::write(c0.join("edid"), b"").unwrap();
        fs::write(c0.join("status"), b"disconnected\n").unwrap();

        // card1 (dGPU): DP-1 conectado com EDID real de 256 bytes.
        let c1 = sysfs.join("card1-DP-1");
        fs::create_dir_all(&c1).unwrap();
        fs::write(c1.join("edid"), make_valid_256_edid()).unwrap();
        fs::write(c1.join("status"), b"connected\n").unwrap();

        let paths = find_connector_paths(&sysfs, &debugfs, "DP-1").unwrap();
        assert_eq!(paths.card_num, "1");
        assert_eq!(paths.edid_sysfs, c1.join("edid"));
    }

    #[test]
    fn load_persisted_modes_ignores_malformed_lines_and_caps_max_modes() {
        let root = TempDir::new("malformed_conf");
        let cfg = root.0.join("edid-modes.conf");
        let content = "\
# comentario
linha_incompleta DP-1 1280
DP-1 1280 1080 180000 timing_invalido
DP-1 abc 1080 180000 native
DP-1 100 100 180000 native
DP-1 1024 768 120000 native
DP-1 1280 960 144000 cvt-rb2
DP-1 1280 1024 144000 reduced
DP-1 1280 1080 165000 full
DP-1 1440 1080 180000 native
DP-1 1600 1080 180000 native
";
        fs::write(&cfg, content).unwrap();
        let map = load_persisted_modes(&cfg).unwrap();
        let modes = map.get("DP-1").unwrap();
        assert_eq!(modes.len(), MAX_EDID_CUSTOM_MODES_PER_OUTPUT);
        assert_eq!(modes[0].timing, TimingStandard::NativeMatched);
        assert_eq!(modes[1].timing, TimingStandard::ReducedV2);
        assert_eq!(modes[2].timing, TimingStandard::Reduced);
        assert_eq!(modes[3].timing, TimingStandard::Full);
    }

    #[test]
    fn c_char_array_to_string_handles_unterminated_and_nul_buffers() {
        let mut with_nul = [0 as c_char; 32];
        for (i, &b) in b"scaling mode".iter().enumerate() {
            with_nul[i] = b as c_char;
        }
        assert_eq!(c_char_array_to_string(&with_nul), "scaling mode");

        let unterminated = [b'X' as c_char; 32];
        assert_eq!(c_char_array_to_string(&unterminated), "X".repeat(32));
    }

    #[test]
    fn rollback_kernel_after_persist_error_logs_explicit_error_on_double_failure() {
        use std::sync::{Arc, Mutex};

        #[derive(Clone, Default)]
        struct CaptureBuf(Arc<Mutex<Vec<u8>>>);

        struct CaptureWriter(Arc<Mutex<Vec<u8>>>);

        impl Write for CaptureWriter {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(buf);
                Ok(buf.len())
            }

            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for CaptureBuf {
            type Writer = CaptureWriter;

            fn make_writer(&'a self) -> Self::Writer {
                CaptureWriter(Arc::clone(&self.0))
            }
        }

        let root = TempDir::new("double_failure_rollback");
        let dbg_dir = root.0.join("missing_debugfs");
        let paths = ConnectorSysPaths {
            card_num: String::from("1"),
            edid_sysfs: root.0.join("edid"),
            status_sysfs: root.0.join("status"),
            card_uevent: root.0.join("uevent"),
            // Point to a non-existent directory so kernel rollback fails with Io error.
            edid_override_debugfs: dbg_dir.join("edid_override"),
        };
        let hw_edid = make_valid_256_edid();
        let persist_err = EdidOverrideError::Io {
            path: String::from("/etc/nvpanel/edid-modes.conf"),
            source: std::io::Error::new(ErrorKind::PermissionDenied, "read-only filesystem"),
        };

        let capture = CaptureBuf::default();
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_writer(capture.clone())
            .finish();

        tracing::subscriber::with_default(subscriber, || {
            let add_ok = rollback_kernel_after_persist_error(
                "add_custom_mode",
                "DP-1",
                &paths,
                &hw_edid,
                &[],
                &persist_err,
            );
            assert!(
                !add_ok,
                "rollback must report failure when kernel reset fails"
            );

            let prev_modes = vec![CustomModeRequest {
                output_name: String::from("DP-1"),
                width: 1024,
                height: 768,
                refresh_mhz: 120_000,
                timing: TimingStandard::ReducedV2,
            }];
            let remove_ok = rollback_kernel_after_persist_error(
                "remove_custom_mode",
                "DP-1",
                &paths,
                &hw_edid,
                &prev_modes,
                &persist_err,
            );
            assert!(
                !remove_ok,
                "rollback must report failure when kernel reapply fails"
            );
        });

        let logged = String::from_utf8(capture.0.lock().unwrap().clone()).unwrap();
        assert!(logged.contains("ERROR"), "expected ERROR log: {logged}");
        assert!(logged.contains("operation=\"add_custom_mode\""), "{logged}");
        assert!(
            logged.contains("operation=\"remove_custom_mode\""),
            "{logged}"
        );
        assert!(logged.contains("output=\"DP-1\""), "{logged}");
        assert!(logged.contains("persist_error="), "{logged}");
        assert!(logged.contains("rollback_error="), "{logged}");
        assert!(logged.contains("read-only filesystem"), "{logged}");
    }

    #[test]
    fn remove_custom_mode_rolls_back_kernel_when_persist_fails() {
        use std::os::unix::fs::PermissionsExt;

        let root = TempDir::new("remove_persist_rollback");
        let sysfs = root.0.join("sys_drm");
        let debugfs = root.0.join("debug_dri");
        let conn_dir = sysfs.join("card1-DP-1");
        let card_dir = sysfs.join("card1");
        let dbg_conn = debugfs.join("1").join("DP-1");
        fs::create_dir_all(&conn_dir).unwrap();
        fs::create_dir_all(&card_dir).unwrap();
        fs::create_dir_all(&dbg_conn).unwrap();

        let hw_edid = make_valid_256_edid();
        fs::write(conn_dir.join("edid"), &hw_edid).unwrap();
        fs::write(conn_dir.join("status"), b"connected").unwrap();
        fs::write(card_dir.join("uevent"), b"").unwrap();
        fs::write(dbg_conn.join("edid_override"), b"").unwrap();

        let etc_dir = root.0.join("etc_dir");
        fs::create_dir_all(&etc_dir).unwrap();
        let mgr = EdidOverrideManager::new(EdidOverrideConfig {
            modes_config_path: etc_dir.join("edid-modes.conf"),
            orig_cache_dir: root.0.join("edid-orig"),
            drm_sysfs_root: sysfs,
            dri_debugfs_root: debugfs,
        });

        let req = CustomModeRequest {
            output_name: String::from("DP-1"),
            width: 1024,
            height: 768,
            refresh_mhz: 120_000,
            timing: TimingStandard::ReducedV2,
        };
        mgr.add_custom_mode(&req).unwrap();
        let edid_before_remove = fs::read(dbg_conn.join("edid_override")).unwrap();
        assert!(
            edid_before_remove.len() >= 384,
            "expected DisplayID-extended EDID before remove"
        );

        // Lock parent directory read-only so save_persisted_modes fails during remove_custom_mode.
        fs::set_permissions(&etc_dir, fs::Permissions::from_mode(0o555)).unwrap();
        let res = mgr.remove_custom_mode("DP-1", 0);
        let _ = fs::set_permissions(&etc_dir, fs::Permissions::from_mode(0o755));

        assert!(matches!(res, Err(EdidOverrideError::Io { .. })));
        assert_eq!(
            fs::read(dbg_conn.join("edid_override")).unwrap(),
            edid_before_remove,
            "kernel override must be restored to previous custom mode when remove persistence fails"
        );
    }
}
