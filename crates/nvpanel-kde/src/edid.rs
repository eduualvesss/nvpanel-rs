//! Leitura e validacao de limites de faixa do EDID (`/sys/class/drm/card*-<OUT>/edid`)
//! antes de criar ou aplicar modos customizados no KWin 6.

use nvpanel_core::{
    compute_cvt_timing, max_cvt_refresh_mhz_for_limits, CustomModeRequest, TimingStandard,
};
use std::fs;
use std::io::ErrorKind;
use std::path::Path;
use tracing::{debug, warn};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EdidRangeLimits {
    pub min_v_hz: u32,
    pub max_v_hz: u32,
    pub min_h_khz: u32,
    pub max_h_khz: u32,
    pub max_pclk_mhz: u32,
}

/// Interpreta o descritor Monitor Range Limits (tag `0xFD`) nos 4 blocos de 18 bytes
/// do bloco base EDID (bytes `54..126`), suportando offsets de extensao EDID 1.4.
pub fn parse_edid_range_limits(edid: &[u8]) -> Option<EdidRangeLimits> {
    if edid.len() < 128 {
        return None;
    }

    for start in [54usize, 72, 90, 108] {
        let block = edid.get(start..start + 18)?;
        if block[0] == 0 && block[1] == 0 && block[2] == 0 && block[3] == 0xFD {
            let offset_flags = block[4];
            let min_v_off = if (offset_flags & 0x01) != 0 { 255 } else { 0 };
            let max_v_off = if (offset_flags & 0x02) != 0 { 255 } else { 0 };
            let min_h_off = if (offset_flags & 0x04) != 0 { 255 } else { 0 };
            let max_h_off = if (offset_flags & 0x08) != 0 { 255 } else { 0 };

            let min_v_hz = u32::from(block[5]) + min_v_off;
            let max_v_hz = u32::from(block[6]) + max_v_off;
            let min_h_khz = u32::from(block[7]) + min_h_off;
            let max_h_khz = u32::from(block[8]) + max_h_off;
            let max_pclk_mhz = u32::from(block[9]).saturating_mul(10);

            if max_v_hz == 0 && max_h_khz == 0 && max_pclk_mhz == 0 {
                return None;
            }

            return Some(EdidRangeLimits {
                min_v_hz,
                max_v_hz,
                min_h_khz,
                max_h_khz,
                max_pclk_mhz,
            });
        }
    }

    None
}

/// Le os limites de EDID da saida DRM correspondente em `/sys/class/drm/card*-<output_name>/edid`.
pub fn read_output_edid_limits(output_name: &str) -> Option<EdidRangeLimits> {
    read_output_edid_limits_from_dir(Path::new("/sys/class/drm"), output_name)
}

pub fn read_output_edid_limits_from_dir(
    drm_dir: &Path,
    output_name: &str,
) -> Option<EdidRangeLimits> {
    let entries = match fs::read_dir(drm_dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == ErrorKind::NotFound => {
            debug!(dir = %drm_dir.display(), "diretorio DRM ausente ao ler EDID");
            return None;
        }
        Err(err) => {
            warn!(dir = %drm_dir.display(), "falha ao listar diretorio DRM para leitura de EDID: {err}");
            return None;
        }
    };
    let suffix = format!("-{output_name}");
    for entry_res in entries {
        let entry = match entry_res {
            Ok(e) => e,
            Err(err) => {
                debug!(dir = %drm_dir.display(), "falha ao ler entrada DRM ao buscar EDID: {err}");
                continue;
            }
        };
        let file_name = entry.file_name();
        let name = file_name.to_string_lossy();
        if !name.starts_with("card") || !name.ends_with(&suffix) {
            continue;
        }
        let edid_path = entry.path().join("edid");
        let bytes = match fs::read(&edid_path) {
            Ok(b) => b,
            Err(err)
                if matches!(
                    err.kind(),
                    ErrorKind::NotFound | ErrorKind::PermissionDenied
                ) =>
            {
                debug!(path = %edid_path.display(), "EDID indisponivel para leitura: {err}");
                continue;
            }
            Err(err) => {
                warn!(path = %edid_path.display(), "falha ao ler arquivo EDID: {err}");
                continue;
            }
        };
        if let Some(limits) = parse_edid_range_limits(&bytes) {
            return Some(limits);
        }
    }
    None
}

/// Valida uma solicitacao de modo customizado contra os limites do EDID usando
/// o calculo CVT do `nvpanel-core`. Retorna erro acionavel com sugestao em CVT-RB
/// quando o modo excede H-freq, V-freq ou Pixel Clock do monitor.
pub fn validate_custom_mode_against_edid(
    req: &CustomModeRequest,
    limits: &EdidRangeLimits,
) -> Result<(), String> {
    let preview = compute_cvt_timing(req.width, req.height, req.refresh_mhz, req.timing)
        .map_err(|err| err.to_string())?;

    let max_v_mhz = limits.max_v_hz.saturating_mul(1000);
    let max_h_hz = limits.max_h_khz.saturating_mul(1000);
    let max_pclk_khz = u64::from(limits.max_pclk_mhz).saturating_mul(1000);

    let v_exceeded = limits.max_v_hz > 0 && req.refresh_mhz > max_v_mhz;
    let h_exceeded = limits.max_h_khz > 0 && preview.horizontal_freq_hz > max_h_hz;
    let pclk_exceeded = limits.max_pclk_mhz > 0 && preview.pixel_clock_khz > max_pclk_khz;

    if !v_exceeded && !h_exceeded && !pclk_exceeded {
        return Ok(());
    }

    let timing_label = match req.timing {
        TimingStandard::Reduced => "CVT-RB (Reduzido)",
        TimingStandard::Full => "CVT Padrao (Full Blanking)",
    };

    let mut reasons = Vec::new();
    if v_exceeded {
        reasons.push(format!(
            "V-freq {:.3} Hz > limite {} Hz",
            f64::from(req.refresh_mhz) / 1000.0,
            limits.max_v_hz
        ));
    }
    if h_exceeded {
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

    let suggestion = max_cvt_refresh_mhz_for_limits(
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
    .map(|mhz| {
        format!(
            " Maior taxa compativel estimada em CVT-RB: {} Hz.",
            mhz / 1000
        )
    })
    .unwrap_or_default();

    Err(format!(
        "Modo {}x{} @ {:.3} Hz ({timing_label}) excede os limites EDID de {} ({}).{suggestion}",
        req.width,
        req.height,
        f64::from(req.refresh_mhz) / 1000.0,
        req.output_name,
        reasons.join(", ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn philips_24m2n3200l_edid() -> [u8; 128] {
        // Bloco base com Range Limits reais: V=48..180 Hz, H=200..200 kHz, MaxPClk=600 MHz
        let mut edid = [0u8; 128];
        edid[108..118].copy_from_slice(&[0x00, 0x00, 0x00, 0xFD, 0x00, 48, 180, 200, 200, 60]);
        edid
    }

    #[test]
    fn parse_edid_range_limits_reads_philips_24m2n3200l_descriptor() {
        let edid = philips_24m2n3200l_edid();
        let limits = parse_edid_range_limits(&edid).unwrap();
        assert_eq!(
            limits,
            EdidRangeLimits {
                min_v_hz: 48,
                max_v_hz: 180,
                min_h_khz: 200,
                max_h_khz: 200,
                max_pclk_mhz: 600,
            }
        );
    }

    #[test]
    fn validate_custom_mode_rejects_1280x1024_180hz_full_and_suggests_cvt_rb() {
        let limits = parse_edid_range_limits(&philips_24m2n3200l_edid()).unwrap();
        let req_full = CustomModeRequest {
            output_name: String::from("DP-1"),
            width: 1280,
            height: 1024,
            refresh_mhz: 180_000,
            timing: TimingStandard::Full,
        };
        let err = validate_custom_mode_against_edid(&req_full, &limits).unwrap_err();
        assert!(err.contains("205.095 kHz"), "erro inesperado: {err}");
        assert!(err.contains("200 kHz"), "erro inesperado: {err}");
        assert!(err.contains("CVT-RB"), "erro sem sugestao CVT-RB: {err}");

        let req_ok = CustomModeRequest {
            refresh_mhz: 165_000,
            timing: TimingStandard::Reduced,
            ..req_full
        };
        assert!(validate_custom_mode_against_edid(&req_ok, &limits).is_ok());
    }
}
