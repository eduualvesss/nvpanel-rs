//! Leitura informativa de limites EDID em `/sys/class/drm/*/edid` para preview CVT.

use std::path::Path;
use tracing::{debug, warn};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EdidLimitsUi {
    pub max_v_hz: u32,
    pub min_v_hz: u32,
    pub max_h_khz: u32,
    pub max_pclk_mhz: u32,
}

pub fn read_output_edid_limits(output_name: &str) -> Option<EdidLimitsUi> {
    let drm_dir = Path::new("/sys/class/drm");
    let entries = match std::fs::read_dir(drm_dir) {
        Ok(entries) => entries,
        Err(err) => {
            warn!(error = %err, path = %drm_dir.display(), "falha ao listar /sys/class/drm para leitura de EDID");
            return None;
        }
    };

    let suffix = format!("-{output_name}");
    for entry_res in entries {
        let entry = match entry_res {
            Ok(entry) => entry,
            Err(err) => {
                debug!(error = %err, "entrada ilegivel em /sys/class/drm");
                continue;
            }
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with("card") || !name.ends_with(&suffix) {
            continue;
        }
        let edid_path = entry.path().join("edid");
        let edid_bytes = match std::fs::read(&edid_path) {
            Ok(bytes) => bytes,
            Err(err) => {
                warn!(
                    error = %err,
                    output = output_name,
                    path = %edid_path.display(),
                    "falha ao ler arquivo EDID da saida"
                );
                return None;
            }
        };
        let parsed = parse_edid_range_limits_simple(&edid_bytes);
        if parsed.is_none() {
            debug!(
                output = output_name,
                bytes = edid_bytes.len(),
                "EDID sem descritor 0xFD de limites de faixa"
            );
        }
        return parsed;
    }

    debug!(
        output = output_name,
        "nenhum conector /sys/class/drm encontrado para a saida"
    );
    None
}

pub fn parse_edid_range_limits_simple(edid: &[u8]) -> Option<EdidLimitsUi> {
    if edid.len() < 128 || edid[0..8] != [0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00] {
        return None;
    }
    for slot in 0..4 {
        let off = 54 + slot * 18;
        let desc = edid.get(off..off + 18)?;
        if desc[0] == 0 && desc[1] == 0 && desc[2] == 0 && desc[3] == 0xFD {
            let flags = desc[4];
            let min_v = u32::from(desc[5]) + if (flags & 0x01) != 0 { 255 } else { 0 };
            let max_v = u32::from(desc[6]) + if (flags & 0x02) != 0 { 255 } else { 0 };
            let max_h = u32::from(desc[8]) + if (flags & 0x08) != 0 { 255 } else { 0 };
            let max_pclk = u32::from(desc[9]) * 10;
            return Some(EdidLimitsUi {
                min_v_hz: min_v,
                max_v_hz: max_v,
                max_h_khz: max_h,
                max_pclk_mhz: max_pclk,
            });
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_edid_range_descriptor_and_rejects_short_header() {
        assert!(parse_edid_range_limits_simple(&[]).is_none());
        let mut edid = vec![0u8; 128];
        edid[0..8].copy_from_slice(&[0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00]);
        let off = 54;
        edid[off + 3] = 0xFD;
        edid[off + 4] = 0x00;
        edid[off + 5] = 48;
        edid[off + 6] = 180;
        edid[off + 8] = 210;
        edid[off + 9] = 45;
        let parsed = parse_edid_range_limits_simple(&edid);
        assert_eq!(
            parsed,
            Some(EdidLimitsUi {
                min_v_hz: 48,
                max_v_hz: 180,
                max_h_khz: 210,
                max_pclk_mhz: 450,
            })
        );
    }
}
