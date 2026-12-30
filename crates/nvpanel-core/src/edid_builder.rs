//! Construtor puro de EDID com extensao DisplayID 1.2 (Type I Detailed Timing),
//! parser generico de DTDs (Bloco Base + CTA-861), estrategia Native-Matched Blanking,
//! CVT-RB v2 e analise dinamica de capacidades EDID.
//!
//! Sem I/O, sem `unsafe` e sem hardcode de modelos/fabricantes: todos os envelopes de
//! blanking, polaridades, limites e taxas maximas sao derivados dinamicamente do EDID
//! de hardware conectado em tempo de execucao.

use crate::cvt::{
    aspect_vsync_lines, compute_cvt_timing, RB2_H_FPORCH, RB2_H_SYNC, RB2_V_BPORCH, RB2_V_SYNC,
};
use crate::{CoreError, CustomModeRequest, CvtTimingPreview, TimingStandard};

/// Quantidade maxima de modos customizados por bloco DisplayID 1.2 Type I (5 * 20 + 3 = 103 <= 121 bytes).
pub const MAX_EDID_CUSTOM_MODES_PER_OUTPUT: usize = 5;

const EDID_BLOCK_SIZE: usize = 128;
const EDID_HEADER_MAGIC: [u8; 8] = [0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00];
const CTA861_EXTENSION_TAG: u8 = 0x02;
const DISPLAYID_EXTENSION_TAG: u8 = 0x70;
const DISPLAYID_VERSION_1_2: u8 = 0x12;
const DISPLAYID_TYPE1_TIMING_TAG: u8 = 0x03;
const DEFAULT_NORMALIZED_MIN_H_KHZ: u8 = 30;

// Codigos oficiais de proporcao (bits 3..0 do byte `options` em DisplayID 1.2/1.3 Type I,
// validados contra `edid-decode` da especificacao VESA DisplayID).
const DISPLAYID_ASPECT_1_1: u8 = 0x00;
const DISPLAYID_ASPECT_5_4: u8 = 0x01;
const DISPLAYID_ASPECT_4_3: u8 = 0x02;
const DISPLAYID_ASPECT_15_9: u8 = 0x03;
const DISPLAYID_ASPECT_16_9: u8 = 0x04;
const DISPLAYID_ASPECT_16_10: u8 = 0x05;
const DISPLAYID_ASPECT_64_27: u8 = 0x06;
const DISPLAYID_ASPECT_256_135: u8 = 0x07;
const DISPLAYID_ASPECT_UNDEFINED: u8 = 0x08;

/// Limites de faixa extraidos do descritor `0xFD` (Display Range Limits) do bloco base EDID.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BaseEdidRangeLimits {
    pub min_v_hz: u32,
    pub max_v_hz: u32,
    pub min_h_khz: u32,
    pub max_h_khz: u32,
    pub max_pclk_mhz: u32,
}

/// Detailed Timing Descriptor (DTD de 18 bytes) extraido dinamicamente do EDID base ou CTA-861.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EdidDetailedTiming {
    pub pixel_clock_khz: u64,
    pub h_active: u32,
    pub h_blank: u32,
    pub h_front_porch: u32,
    pub h_sync: u32,
    pub h_pol_positive: bool,
    pub v_active: u32,
    pub v_blank: u32,
    pub v_front_porch: u32,
    pub v_sync: u32,
    pub v_pol_positive: bool,
    pub horizontal_freq_hz: u32,
    pub refresh_mhz: u32,
}

/// Capacidades derivadas dinamicamente do EDID de hardware conectado.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EdidCapabilities {
    pub native_width: u32,
    pub native_height: u32,
    pub max_native_refresh_mhz: u32,
    pub max_native_hfreq_hz: u32,
    pub max_native_pclk_khz: u64,
    pub max_non_native_refresh_mhz: u32,
    pub range_limits: Option<BaseEdidRangeLimits>,
    pub detailed_timings: Vec<EdidDetailedTiming>,
}

/// Parametros detalhados de timing prontos para codificacao em DisplayID 1.2 Type I (20 bytes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DisplayIdTimingParams {
    pub pixel_clock_10khz: u32,
    pub aspect_bits: u8,
    pub h_active: u16,
    pub h_blank: u16,
    pub h_front_porch: u16,
    pub h_sync: u16,
    pub h_pol_positive: bool,
    pub v_active: u16,
    pub v_blank: u16,
    pub v_front_porch: u16,
    pub v_sync: u16,
    pub v_pol_positive: bool,
}

/// Mapeia a razao de aspecto exata `(width, height)` para o campo de 4 bits (bits 3..0)
/// do descritor DisplayID 1.2/1.3 Type I. Proporcoes nao-padrao (ex.: `1280x1080`) recebem
/// `0x08` (`aspect undefined`), evitando marcacao incorreta como `1:1`.
pub fn displayid_aspect_ratio_bits(width: u32, height: u32) -> u8 {
    let w = u64::from(width);
    let h = u64::from(height);
    if w == 0 || h == 0 {
        return DISPLAYID_ASPECT_UNDEFINED;
    }
    if w == h {
        DISPLAYID_ASPECT_1_1
    } else if w * 4 == h * 5 {
        DISPLAYID_ASPECT_5_4
    } else if w * 3 == h * 4 {
        DISPLAYID_ASPECT_4_3
    } else if w * 9 == h * 15 {
        DISPLAYID_ASPECT_15_9
    } else if w * 9 == h * 16 {
        DISPLAYID_ASPECT_16_9
    } else if w * 10 == h * 16 {
        DISPLAYID_ASPECT_16_10
    } else if w * 27 == h * 64 {
        DISPLAYID_ASPECT_64_27
    } else if w * 135 == h * 256 {
        DISPLAYID_ASPECT_256_135
    } else {
        DISPLAYID_ASPECT_UNDEFINED
    }
}

/// Extrai o descritor Monitor Range Limits (`0xFD`) do bloco base EDID (bytes `54..126`).
pub fn parse_base_edid_range_limits(edid: &[u8]) -> Option<BaseEdidRangeLimits> {
    if edid.len() < EDID_BLOCK_SIZE || edid.get(0..8) != Some(&EDID_HEADER_MAGIC[..]) {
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
            return Some(BaseEdidRangeLimits {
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

fn parse_dtd_18(desc: &[u8]) -> Option<EdidDetailedTiming> {
    if desc.len() < 18 {
        return None;
    }
    let pclk_10khz = u16::from_le_bytes([desc[0], desc[1]]);
    if pclk_10khz == 0 {
        return None;
    }
    // Ignora modos entrelacados (bit 7 do byte 17).
    if (desc[17] & 0x80) != 0 {
        return None;
    }

    let pixel_clock_khz = u64::from(pclk_10khz).saturating_mul(10);
    let h_active = u32::from(desc[2]) | (u32::from(desc[4] >> 4) << 8);
    let h_blank = u32::from(desc[3]) | (u32::from(desc[4] & 0x0F) << 8);
    let v_active = u32::from(desc[5]) | (u32::from(desc[7] >> 4) << 8);
    let v_blank = u32::from(desc[6]) | (u32::from(desc[7] & 0x0F) << 8);
    let h_front_porch = u32::from(desc[8]) | (u32::from((desc[11] >> 6) & 0x03) << 8);
    let h_sync = u32::from(desc[9]) | (u32::from((desc[11] >> 4) & 0x03) << 8);
    let v_front_porch = u32::from(desc[10] >> 4) | (u32::from((desc[11] >> 2) & 0x03) << 4);
    let v_sync = u32::from(desc[10] & 0x0F) | (u32::from(desc[11] & 0x03) << 4);

    if h_active == 0 || v_active == 0 || h_blank == 0 || v_blank == 0 || h_sync == 0 || v_sync == 0
    {
        return None;
    }
    if h_front_porch.saturating_add(h_sync) >= h_blank
        || v_front_porch.saturating_add(v_sync) >= v_blank
    {
        return None;
    }

    let h_total = h_active.checked_add(h_blank)?;
    let v_total = v_active.checked_add(v_blank)?;
    let total_pixels = u128::from(h_total).checked_mul(u128::from(v_total))?;
    if total_pixels == 0 {
        return None;
    }

    let h_freq_hz = u32::try_from(
        u128::from(pixel_clock_khz)
            .saturating_mul(1000)
            .checked_div(u128::from(h_total))?,
    )
    .ok()?;
    let refresh_mhz = u32::try_from(
        u128::from(pixel_clock_khz)
            .saturating_mul(1_000_000)
            .checked_div(total_pixels)?,
    )
    .ok()?;

    // Digital separate sync (bits 4..3 == 0b11): bit 1 = Hpol, bit 2 = Vpol.
    let (h_pol_positive, v_pol_positive) = if (desc[17] & 0x18) == 0x18 {
        ((desc[17] & 0x02) != 0, (desc[17] & 0x04) != 0)
    } else {
        (true, false)
    };

    Some(EdidDetailedTiming {
        pixel_clock_khz,
        h_active,
        h_blank,
        h_front_porch,
        h_sync,
        h_pol_positive,
        v_active,
        v_blank,
        v_front_porch,
        v_sync,
        v_pol_positive,
        horizontal_freq_hz: h_freq_hz,
        refresh_mhz,
    })
}

/// Extrai todos os Detailed Timing Descriptors (DTDs progressivos de 18 bytes) do bloco base
/// EDID (`54..126`) e de quaisquer blocos de extensao CTA-861 (`tag 0x02`).
pub fn parse_edid_detailed_timings(edid: &[u8]) -> Vec<EdidDetailedTiming> {
    if edid.len() < EDID_BLOCK_SIZE || edid.get(0..8) != Some(&EDID_HEADER_MAGIC[..]) {
        return Vec::new();
    }

    let mut timings = Vec::new();

    // Bloco 0: 4 descritores de 18 bytes em 54..126.
    for start in [54usize, 72, 90, 108] {
        if let Some(desc) = edid.get(start..start + 18) {
            if let Some(dtd) = parse_dtd_18(desc) {
                timings.push(dtd);
            }
        }
    }

    // Blocos de extensao CTA-861 (tag 0x02).
    let block_count = edid.len() / EDID_BLOCK_SIZE;
    for blk_idx in 1..block_count {
        let Some(blk) = edid.get(blk_idx * EDID_BLOCK_SIZE..(blk_idx + 1) * EDID_BLOCK_SIZE) else {
            break;
        };
        if blk[0] != CTA861_EXTENSION_TAG {
            continue;
        }
        let dtd_offset = usize::from(blk[2]);
        if !(4..=127).contains(&dtd_offset) {
            continue;
        }
        let mut cursor = dtd_offset;
        while cursor + 18 <= 127 {
            if let Some(dtd) = parse_dtd_18(&blk[cursor..cursor + 18]) {
                timings.push(dtd);
            }
            cursor += 18;
        }
    }

    timings
}

fn established_timing_modes(edid: &[u8]) -> Vec<(u32, u32, u32)> {
    let mut modes = Vec::new();
    let Some(bytes) = edid.get(35..38) else {
        return modes;
    };
    // Tabela oficial VESA EDID 1.4 Established Timings I & II (width, height, refresh_mhz).
    let table_b0: [(u8, u32, u32, u32); 8] = [
        (0x80, 720, 400, 70_082),
        (0x40, 720, 400, 88_000),
        (0x20, 640, 480, 59_940),
        (0x10, 640, 480, 66_667),
        (0x08, 640, 480, 72_809),
        (0x04, 640, 480, 75_000),
        (0x02, 800, 600, 56_250),
        (0x01, 800, 600, 60_317),
    ];
    let table_b1: [(u8, u32, u32, u32); 8] = [
        (0x80, 800, 600, 72_188),
        (0x40, 800, 600, 75_000),
        (0x20, 832, 624, 74_551),
        (0x10, 1024, 768, 87_000), // entrelacado, filtrado abaixo se necessario
        (0x08, 1024, 768, 60_004),
        (0x04, 1024, 768, 70_069),
        (0x02, 1024, 768, 75_029),
        (0x01, 1280, 1024, 75_025),
    ];
    for (mask, w, h, mhz) in table_b0 {
        if (bytes[0] & mask) != 0 {
            modes.push((w, h, mhz));
        }
    }
    for (mask, w, h, mhz) in table_b1 {
        if mask != 0x10 && (bytes[1] & mask) != 0 {
            modes.push((w, h, mhz));
        }
    }
    if (bytes[2] & 0x80) != 0 {
        modes.push((1152, 870, 75_062));
    }
    modes
}

fn standard_timing_modes(edid: &[u8]) -> Vec<(u32, u32, u32)> {
    let mut modes = Vec::new();
    let Some(bytes) = edid.get(38..54) else {
        return modes;
    };
    let edid_rev = edid.get(19).copied().unwrap_or(3);
    for pair in bytes.as_chunks::<2>().0 {
        if (pair[0] == 0x01 && pair[1] == 0x01) || pair[0] == 0x00 {
            continue;
        }
        let width = (u32::from(pair[0]) + 31) * 8;
        let height = match (pair[1] >> 6) & 0x03 {
            0 => {
                if edid_rev >= 3 {
                    (width * 10) / 16
                } else {
                    width
                }
            }
            1 => (width * 3) / 4,
            2 => (width * 4) / 5,
            _ => (width * 9) / 16,
        };
        let refresh_mhz = (u32::from(pair[1] & 0x3F) + 60).saturating_mul(1000);
        modes.push((width, height, refresh_mhz));
    }
    modes
}

fn cta_vic_mode(vic: u8) -> Option<(u32, u32, u32)> {
    // Subconjunto progressivo comum da tabela CTA-861-G para calculo dinamico do maior refresh
    // declarado em modos nao-nativos.
    match vic {
        1 => Some((640, 480, 59_940)),
        2 | 3 => Some((720, 480, 59_940)),
        4 => Some((1280, 720, 60_000)),
        14 | 15 => Some((1440, 480, 59_940)),
        16 => Some((1920, 1080, 60_000)),
        17 | 18 => Some((720, 576, 50_000)),
        19 => Some((1280, 720, 50_000)),
        31 => Some((1920, 1080, 50_000)),
        32 => Some((1920, 1080, 24_000)),
        33 => Some((1920, 1080, 25_000)),
        34 => Some((1920, 1080, 30_000)),
        41 => Some((1280, 720, 100_000)),
        47 => Some((1280, 720, 120_000)),
        63 => Some((1920, 1080, 120_000)),
        64 => Some((1920, 1080, 100_000)),
        76 | 77 => Some((1920, 1080, 100_000)),
        95 => Some((3840, 2160, 30_000)),
        96 => Some((3840, 2160, 50_000)),
        97 => Some((3840, 2160, 60_000)),
        117 => Some((3840, 2160, 100_000)),
        118 => Some((3840, 2160, 120_000)),
        _ => None,
    }
}

fn cta_vdb_modes(edid: &[u8]) -> Vec<(u32, u32, u32)> {
    let mut modes = Vec::new();
    let block_count = edid.len() / EDID_BLOCK_SIZE;
    for blk_idx in 1..block_count {
        let Some(blk) = edid.get(blk_idx * EDID_BLOCK_SIZE..(blk_idx + 1) * EDID_BLOCK_SIZE) else {
            break;
        };
        if blk[0] != CTA861_EXTENSION_TAG {
            continue;
        }
        let dtd_offset = usize::from(blk[2]).min(127);
        let mut cursor = 4usize;
        while cursor < dtd_offset {
            let hdr = blk[cursor];
            let tag = (hdr >> 5) & 0x07;
            let len = usize::from(hdr & 0x1F);
            cursor += 1;
            let end = cursor.saturating_add(len).min(dtd_offset);
            if tag == 2 {
                // Video Data Block (Short Video Descriptors).
                for &svd in &blk[cursor..end] {
                    let vic = if (1..=64).contains(&(svd & 0x7F)) {
                        svd & 0x7F
                    } else {
                        svd
                    };
                    if let Some(m) = cta_vic_mode(vic) {
                        modes.push(m);
                    }
                }
            }
            cursor = end;
        }
    }
    modes
}

/// Analisa dinamicamente um blob EDID de hardware para descobrir resolucao nativa,
/// envelope maximo dos DTDs nativos (refresh, H-freq, pixel clock) e maior refresh
/// declarado pelo fabricante em modos nao-nativos.
pub fn analyze_edid_capabilities(edid: &[u8]) -> Option<EdidCapabilities> {
    if edid.len() < EDID_BLOCK_SIZE || edid.get(0..8) != Some(&EDID_HEADER_MAGIC[..]) {
        return None;
    }

    let range_limits = parse_base_edid_range_limits(edid);
    let detailed_timings = parse_edid_detailed_timings(edid);

    // Pela especificacao EDID 1.4, o primeiro DTD do bloco base define o formato nativo do painel.
    let (native_width, native_height) = detailed_timings
        .first()
        .map(|d| (d.h_active, d.v_active))
        .unwrap_or((0, 0));

    let mut max_native_refresh_mhz = 0u32;
    let mut max_native_hfreq_hz = 0u32;
    let mut max_native_pclk_khz = 0u64;
    let mut max_non_native_refresh_mhz = 0u32;

    for dtd in &detailed_timings {
        if dtd.h_active == native_width && dtd.v_active == native_height {
            max_native_refresh_mhz = max_native_refresh_mhz.max(dtd.refresh_mhz);
            max_native_hfreq_hz = max_native_hfreq_hz.max(dtd.horizontal_freq_hz);
            max_native_pclk_khz = max_native_pclk_khz.max(dtd.pixel_clock_khz);
        } else {
            max_non_native_refresh_mhz = max_non_native_refresh_mhz.max(dtd.refresh_mhz);
        }
    }

    for (w, h, mhz) in established_timing_modes(edid)
        .into_iter()
        .chain(standard_timing_modes(edid))
        .chain(cta_vdb_modes(edid))
    {
        if (w, h) != (native_width, native_height) {
            max_non_native_refresh_mhz = max_non_native_refresh_mhz.max(mhz);
        }
    }

    Some(EdidCapabilities {
        native_width,
        native_height,
        max_native_refresh_mhz,
        max_native_hfreq_hz,
        max_native_pclk_khz,
        max_non_native_refresh_mhz,
        range_limits,
        detailed_timings,
    })
}

fn quantize_displayid_pclk_10khz(
    h_total: u32,
    v_total: u32,
    refresh_mhz: u32,
    max_v_hz: Option<u32>,
    max_hfreq_hz: Option<u32>,
    max_pclk_khz: Option<u64>,
) -> Result<u32, CoreError> {
    let total_pixels = u128::from(h_total)
        .checked_mul(u128::from(v_total))
        .ok_or_else(|| CoreError::InvalidCvtTiming(String::from("overflow em total_pixels")))?;
    let ideal_10khz_num = u128::from(refresh_mhz)
        .checked_mul(total_pixels)
        .ok_or_else(|| CoreError::InvalidCvtTiming(String::from("overflow em pixel_clock")))?;
    let denom = 10_000_000u128; // 1000 (mHz->Hz) * 10_000 (Hz->10kHz)
    let mut pclk_10khz = ((ideal_10khz_num + (denom / 2)) / denom).max(1);

    if let Some(limit_hz) = max_v_hz.filter(|&v| v > 0) {
        let max_pclk = u128::from(limit_hz)
            .saturating_mul(total_pixels)
            .checked_div(10_000)
            .unwrap_or(0);
        if max_pclk == 0 {
            return Err(CoreError::InvalidCvtTiming(format!(
                "limite max_v_hz ({limit_hz} Hz) incompativel com passo de 10 kHz"
            )));
        }
        pclk_10khz = pclk_10khz.min(max_pclk);
    }
    if let Some(limit_hfreq) = max_hfreq_hz.filter(|&h| h > 0) {
        let max_pclk = u128::from(limit_hfreq)
            .saturating_mul(u128::from(h_total))
            .checked_div(10_000)
            .unwrap_or(0);
        if max_pclk == 0 {
            return Err(CoreError::InvalidCvtTiming(format!(
                "limite max_hfreq_hz ({limit_hfreq} Hz) incompativel com passo de 10 kHz"
            )));
        }
        pclk_10khz = pclk_10khz.min(max_pclk);
    }
    if let Some(limit_pclk_khz) = max_pclk_khz.filter(|&p| p > 0) {
        let max_10khz = u128::from(limit_pclk_khz / 10);
        if max_10khz == 0 {
            return Err(CoreError::InvalidCvtTiming(format!(
                "limite max_pclk_khz ({limit_pclk_khz} kHz) menor que 10 kHz"
            )));
        }
        pclk_10khz = pclk_10khz.min(max_10khz);
    }

    let pixel_clock_10khz = u32::try_from(pclk_10khz).map_err(|_| {
        CoreError::InvalidCvtTiming(String::from("pixel_clock_10khz excede 24 bits/u32"))
    })?;
    if pixel_clock_10khz == 0 || pixel_clock_10khz > 0x00FF_FFFF {
        return Err(CoreError::InvalidCvtTiming(format!(
            "pixel_clock_10khz fora da faixa DisplayID 24-bit: {pixel_clock_10khz}"
        )));
    }
    Ok(pixel_clock_10khz)
}

struct RawDisplayIdTiming {
    width: u32,
    height: u32,
    h_blank: u32,
    h_front_porch: u32,
    h_sync: u32,
    h_pol_positive: bool,
    v_blank: u32,
    v_front_porch: u32,
    v_sync: u32,
    v_pol_positive: bool,
    pixel_clock_10khz: u32,
}

fn build_displayid_params(raw: RawDisplayIdTiming) -> Result<DisplayIdTimingParams, CoreError> {
    let to_u16 = |val: u32, label: &str| -> Result<u16, CoreError> {
        if val == 0 || val > u32::from(u16::MAX) {
            return Err(CoreError::InvalidCvtTiming(format!(
                "{label} fora da faixa DisplayID 1..=65535: {val}"
            )));
        }
        Ok(val as u16)
    };

    let h_blank_u16 = to_u16(raw.h_blank, "h_blank")?;
    let h_front_porch_u16 = to_u16(raw.h_front_porch, "h_front_porch")?;
    let h_sync_u16 = to_u16(raw.h_sync, "h_sync")?;
    let v_blank_u16 = to_u16(raw.v_blank, "v_blank")?;
    let v_front_porch_u16 = to_u16(raw.v_front_porch, "v_front_porch")?;
    let v_sync_u16 = to_u16(raw.v_sync, "v_sync")?;
    if h_front_porch_u16 > 0x8000 || v_front_porch_u16 > 0x8000 {
        return Err(CoreError::InvalidCvtTiming(String::from(
            "front porch excede limite de 15 bits do DisplayID Type I",
        )));
    }
    if h_front_porch_u16
        .checked_add(h_sync_u16)
        .is_none_or(|sum| sum >= h_blank_u16)
    {
        return Err(CoreError::InvalidCvtTiming(format!(
            "back porch horizontal invalido (h_fp={h_front_porch_u16}, h_sync={h_sync_u16}, h_blank={h_blank_u16})"
        )));
    }
    if v_front_porch_u16
        .checked_add(v_sync_u16)
        .is_none_or(|sum| sum >= v_blank_u16)
    {
        return Err(CoreError::InvalidCvtTiming(format!(
            "back porch vertical invalido (v_fp={v_front_porch_u16}, v_sync={v_sync_u16}, v_blank={v_blank_u16})"
        )));
    }

    Ok(DisplayIdTimingParams {
        pixel_clock_10khz: raw.pixel_clock_10khz,
        aspect_bits: displayid_aspect_ratio_bits(raw.width, raw.height),
        h_active: to_u16(raw.width, "h_active")?,
        h_blank: h_blank_u16,
        h_front_porch: h_front_porch_u16,
        h_sync: h_sync_u16,
        h_pol_positive: raw.h_pol_positive,
        v_active: to_u16(raw.height, "v_active")?,
        v_blank: v_blank_u16,
        v_front_porch: v_front_porch_u16,
        v_sync: v_sync_u16,
        v_pol_positive: raw.v_pol_positive,
    })
}

/// Gera parametros DisplayID Type I usando **Native-Matched Blanking** derivado
/// dinamicamente dos DTDs nativos presentes no EDID do monitor conectado.
///
/// Retorna `None` quando o EDID nao possui DTD nativo que comporte `(width, height)`
/// (por exemplo, `width > native_width` ou `height > native_height`), permitindo fallback
/// limpo para CVT-RB v2.
pub fn compute_native_matched_timing_params(
    base_edid: &[u8],
    width: u32,
    height: u32,
    refresh_mhz: u32,
    max_v_hz: Option<u32>,
) -> Option<DisplayIdTimingParams> {
    crate::validate_custom_mode_params(width, height, refresh_mhz).ok()?;
    let caps = analyze_edid_capabilities(base_edid)?;
    if caps.native_width == 0 || caps.native_height == 0 {
        return None;
    }
    if width > caps.native_width || height > caps.native_height {
        return None;
    }

    let native_dtds: Vec<EdidDetailedTiming> = caps
        .detailed_timings
        .iter()
        .copied()
        .filter(|d| d.h_active == caps.native_width && d.v_active == caps.native_height)
        .collect();
    if native_dtds.is_empty() {
        return None;
    }

    // Ordena candidatos nativos priorizando o DTD cujo refresh seja mais proximo do alvo
    // (com desempate pelo menor v_blank, mantendo a frequencia horizontal mais folgada).
    let mut candidates = native_dtds.clone();
    candidates.sort_by_key(|d| (d.refresh_mhz.abs_diff(refresh_mhz), d.v_blank, d.h_blank));

    // Adiciona tambem o DTD nativo de maior refresh como fallback de blanking mais compacto.
    if let Some(fastest) = native_dtds.iter().max_by_key(|d| d.refresh_mhz).copied() {
        if !candidates.contains(&fastest) {
            candidates.push(fastest);
        }
    }

    let max_h_envelope = caps.max_native_hfreq_hz;
    let max_pclk_envelope = caps.max_native_pclk_khz;

    for cand in candidates {
        let Some(h_total) = width.checked_add(cand.h_blank) else {
            continue;
        };
        let Some(v_total) = height.checked_add(cand.v_blank) else {
            continue;
        };
        let Ok(pclk_10khz) =
            quantize_displayid_pclk_10khz(h_total, v_total, refresh_mhz, max_v_hz, None, None)
        else {
            continue;
        };
        let pclk_khz = u64::from(pclk_10khz).saturating_mul(10);
        let Some(h_freq_raw) = u128::from(pclk_khz)
            .saturating_mul(1000)
            .checked_div(u128::from(h_total))
        else {
            continue;
        };
        let Ok(h_freq_hz) = u32::try_from(h_freq_raw) else {
            continue;
        };

        // Garante que o modo gerado respeite o envelope real de H-freq e pixel clock do DTD nativo
        // (com tolerancia de 100 Hz para quantizacao em 10 kHz).
        let fits_h = max_h_envelope == 0 || h_freq_hz <= max_h_envelope.saturating_add(100);
        let fits_pclk = max_pclk_envelope == 0 || pclk_khz <= max_pclk_envelope;
        if fits_h && fits_pclk {
            if let Ok(params) = build_displayid_params(RawDisplayIdTiming {
                width,
                height,
                h_blank: cand.h_blank,
                h_front_porch: cand.h_front_porch,
                h_sync: cand.h_sync,
                h_pol_positive: cand.h_pol_positive,
                v_blank: cand.v_blank,
                v_front_porch: cand.v_front_porch,
                v_sync: cand.v_sync,
                v_pol_positive: cand.v_pol_positive,
                pixel_clock_10khz: pclk_10khz,
            }) {
                return Some(params);
            }
        }
    }

    None
}

/// Calcula parametros detalhados DisplayID 1.2 Type I (CVT-RB v2, CVT-RB v1 ou CVT Full)
/// sem EDID de referencia. Para `TimingStandard::NativeMatched`, prefira
/// `compute_displayid_timing_params_for_edid` passando o EDID real do monitor.
pub fn compute_displayid_timing_params(
    width: u32,
    height: u32,
    refresh_mhz: u32,
    timing: TimingStandard,
    max_v_hz: Option<u32>,
) -> Result<DisplayIdTimingParams, CoreError> {
    let preview = compute_cvt_timing(width, height, refresh_mhz, timing)?;

    let (h_front_porch, h_sync, h_pol_positive, v_front_porch, v_sync, v_pol_positive) =
        match timing {
            TimingStandard::Reduced => (
                48u32,
                32u32,
                true,
                3u32,
                aspect_vsync_lines(width, height),
                false,
            ),
            TimingStandard::ReducedV2 | TimingStandard::NativeMatched => {
                // VESA CVT 1.2 RB v2: Hfp=8, Hsync=32, Hbp=40; Vsync=8, Vbp=6, Vfp=v_blank-14.
                let v_fp = preview
                    .v_blank
                    .saturating_sub(RB2_V_SYNC.saturating_add(RB2_V_BPORCH))
                    .max(1);
                (RB2_H_FPORCH, RB2_H_SYNC, true, v_fp, RB2_V_SYNC, false)
            }
            TimingStandard::Full => {
                let raw_sync = ((u64::from(preview.h_total) * 8) / 100 / 8) * 8;
                let h_sync = u32::try_from(raw_sync)
                    .unwrap_or(32)
                    .max(8)
                    .min(preview.h_blank.saturating_sub(16).max(8));
                let h_back_porch = preview.h_blank / 2;
                let h_front_porch = preview
                    .h_blank
                    .saturating_sub(h_back_porch)
                    .saturating_sub(h_sync)
                    .max(8);
                (
                    h_front_porch,
                    h_sync,
                    false,
                    3u32,
                    aspect_vsync_lines(width, height),
                    true,
                )
            }
        };

    let pixel_clock_10khz = quantize_displayid_pclk_10khz(
        preview.h_total,
        preview.v_total,
        refresh_mhz,
        max_v_hz,
        None,
        None,
    )?;

    build_displayid_params(RawDisplayIdTiming {
        width,
        height,
        h_blank: preview.h_blank,
        h_front_porch,
        h_sync,
        h_pol_positive,
        v_blank: preview.v_blank,
        v_front_porch,
        v_sync,
        v_pol_positive,
        pixel_clock_10khz,
    })
}

/// Calcula parametros DisplayID 1.2 Type I usando o EDID real do monitor conectado:
/// para `TimingStandard::NativeMatched`, deriva o blanking diretamente do envelope de DTDs
/// nativos (com fallback limpo para CVT-RB v2 quando nao aplicavel).
pub fn compute_displayid_timing_params_for_edid(
    base_edid: &[u8],
    width: u32,
    height: u32,
    refresh_mhz: u32,
    timing: TimingStandard,
    max_v_hz: Option<u32>,
) -> Result<DisplayIdTimingParams, CoreError> {
    if timing == TimingStandard::NativeMatched {
        if let Some(native_params) =
            compute_native_matched_timing_params(base_edid, width, height, refresh_mhz, max_v_hz)
        {
            return Ok(native_params);
        }
        return compute_displayid_timing_params(
            width,
            height,
            refresh_mhz,
            TimingStandard::ReducedV2,
            max_v_hz,
        );
    }
    compute_displayid_timing_params(width, height, refresh_mhz, timing, max_v_hz)
}

/// Calcula um `CvtTimingPreview` ciente do EDID do monitor (ex.: refletindo o H-freq e o
/// Pixel Clock reais do modo `NativeMatched` ou `CVT-RB v2` que sera gravado no DisplayID).
pub fn compute_edid_aware_timing_preview(
    base_edid: Option<&[u8]>,
    width: u32,
    height: u32,
    refresh_mhz: u32,
    timing: TimingStandard,
) -> Result<CvtTimingPreview, CoreError> {
    let Some(edid) = base_edid else {
        return compute_cvt_timing(width, height, refresh_mhz, timing);
    };
    if timing != TimingStandard::NativeMatched {
        return compute_cvt_timing(width, height, refresh_mhz, timing);
    }
    crate::validate_custom_mode_params(width, height, refresh_mhz)?;
    let max_v_hz = parse_base_edid_range_limits(edid)
        .map(|l| l.max_v_hz)
        .filter(|&v| v > 0);
    let params = compute_displayid_timing_params_for_edid(
        edid,
        width,
        height,
        refresh_mhz,
        timing,
        max_v_hz,
    )?;

    let h_blank = u32::from(params.h_blank);
    let v_blank = u32::from(params.v_blank);
    let h_total = width
        .checked_add(h_blank)
        .ok_or_else(|| CoreError::InvalidCvtTiming(String::from("overflow em h_total")))?;
    let v_total = height
        .checked_add(v_blank)
        .ok_or_else(|| CoreError::InvalidCvtTiming(String::from("overflow em v_total")))?;
    let pixel_clock_khz = u64::from(params.pixel_clock_10khz).saturating_mul(10);

    let pclk_u128 = u128::from(pixel_clock_khz);
    let h_total_u128 = u128::from(h_total);
    let total_pixels_u128 = h_total_u128
        .checked_mul(u128::from(v_total))
        .ok_or_else(|| CoreError::InvalidCvtTiming(String::from("overflow em total_pixels")))?;

    let horizontal_freq_hz = u32::try_from(
        pclk_u128
            .saturating_mul(1000)
            .checked_div(h_total_u128)
            .ok_or_else(|| CoreError::InvalidCvtTiming(String::from("divisao por zero")))?,
    )
    .map_err(|_| CoreError::InvalidCvtTiming(String::from("horizontal_freq_hz excede u32")))?;
    let actual_refresh_mhz = u32::try_from(
        pclk_u128
            .saturating_mul(1_000_000)
            .checked_div(total_pixels_u128)
            .ok_or_else(|| CoreError::InvalidCvtTiming(String::from("divisao por zero")))?,
    )
    .map_err(|_| CoreError::InvalidCvtTiming(String::from("actual_refresh_mhz excede u32")))?;

    let bandwidth_rgb8_mbps =
        u64::try_from((pclk_u128.saturating_mul(24) + 500) / 1000).unwrap_or(u64::MAX);
    let bandwidth_rgb10_mbps =
        u64::try_from((pclk_u128.saturating_mul(30) + 500) / 1000).unwrap_or(u64::MAX);

    Ok(CvtTimingPreview {
        width,
        height,
        refresh_mhz,
        timing,
        h_total,
        v_total,
        h_blank,
        v_blank,
        pixel_clock_khz,
        horizontal_freq_hz,
        actual_refresh_mhz,
        bandwidth_rgb8_mbps,
        bandwidth_rgb10_mbps,
    })
}

fn encode_displayid_type1_descriptor(t: &DisplayIdTimingParams) -> [u8; 20] {
    let mut b = [0u8; 20];
    let pclk_minus_1 = t.pixel_clock_10khz - 1;
    b[0] = (pclk_minus_1 & 0xFF) as u8;
    b[1] = ((pclk_minus_1 >> 8) & 0xFF) as u8;
    b[2] = ((pclk_minus_1 >> 16) & 0xFF) as u8;
    b[3] = t.aspect_bits & 0x0F; // bits 3..0 = proporcao exata ou 0x08 (undefined), progressivo, sem 3D

    let write_le16 = |buf: &mut [u8; 20], offset: usize, val: u16| {
        let bytes = val.to_le_bytes();
        buf[offset] = bytes[0];
        buf[offset + 1] = bytes[1];
    };

    let h_fp_field = (t.h_front_porch - 1) | if t.h_pol_positive { 0x8000 } else { 0 };
    let v_fp_field = (t.v_front_porch - 1) | if t.v_pol_positive { 0x8000 } else { 0 };

    write_le16(&mut b, 4, t.h_active - 1);
    write_le16(&mut b, 6, t.h_blank - 1);
    write_le16(&mut b, 8, h_fp_field);
    write_le16(&mut b, 10, t.h_sync - 1);
    write_le16(&mut b, 12, t.v_active - 1);
    write_le16(&mut b, 14, t.v_blank - 1);
    write_le16(&mut b, 16, v_fp_field);
    write_le16(&mut b, 18, t.v_sync - 1);
    b
}

fn fix_edid_block_checksum(block: &mut [u8]) {
    if block.len() != EDID_BLOCK_SIZE {
        return;
    }
    let sum: u32 = block[..127].iter().map(|&b| u32::from(b)).sum();
    block[127] = ((256 - (sum % 256)) % 256) as u8;
}

/// Normaliza um descritor `0xFD` degenerado (`min_h_khz == max_h_khz`) para
/// `min_h_khz = 30 kHz`, evitando rejeicoes espurias no validador de modos do driver DRM.
fn normalize_degenerate_range_limits(block0: &mut [u8]) {
    if block0.len() != EDID_BLOCK_SIZE {
        return;
    }
    for start in [54usize, 72, 90, 108] {
        let Some(desc) = block0.get_mut(start..start + 18) else {
            continue;
        };
        if desc[0] == 0 && desc[1] == 0 && desc[2] == 0 && desc[3] == 0xFD {
            let offset_flags = desc[4];
            let min_h_off = if (offset_flags & 0x04) != 0 {
                255u32
            } else {
                0
            };
            let max_h_off = if (offset_flags & 0x08) != 0 {
                255u32
            } else {
                0
            };
            let min_h = u32::from(desc[7]) + min_h_off;
            let max_h = u32::from(desc[8]) + max_h_off;
            if min_h > 0 && min_h == max_h && max_h > u32::from(DEFAULT_NORMALIZED_MIN_H_KHZ) {
                desc[4] &= !0x04;
                desc[7] = DEFAULT_NORMALIZED_MIN_H_KHZ;
            }
        }
    }
}

fn edid_block_checksum_valid(block: &[u8]) -> bool {
    if block.len() != EDID_BLOCK_SIZE {
        return false;
    }
    let sum: u32 = block.iter().map(|&b| u32::from(b)).sum();
    sum.is_multiple_of(256)
}

/// Gera um novo blob EDID valido contendo o EDID de hardware original acrescido de um
/// bloco de extensao DisplayID 1.2 (`0x70`) com os modos customizados informados.
pub fn build_edid_with_custom_modes(
    base_edid: &[u8],
    modes: &[CustomModeRequest],
) -> Result<Vec<u8>, CoreError> {
    if base_edid.len() < EDID_BLOCK_SIZE
        || !base_edid.len().is_multiple_of(EDID_BLOCK_SIZE)
        || base_edid.get(0..8) != Some(&EDID_HEADER_MAGIC[..])
    {
        return Err(CoreError::InvalidCvtTiming(String::from(
            "EDID base invalido: cabecalho ou tamanho diferente de multiplo de 128 bytes",
        )));
    }
    let existing_ext_count = (base_edid.len() / EDID_BLOCK_SIZE).saturating_sub(1);
    if usize::from(base_edid[126]) != existing_ext_count {
        return Err(CoreError::InvalidCvtTiming(format!(
            "EDID base inconsistente: byte de extensoes edid[126]={} diverge de {} bloco(s) presente(s)",
            base_edid[126], existing_ext_count
        )));
    }
    let (blocks, _) = base_edid.as_chunks::<EDID_BLOCK_SIZE>();
    for (idx, block) in blocks.iter().enumerate() {
        if !edid_block_checksum_valid(block) {
            return Err(CoreError::InvalidCvtTiming(format!(
                "EDID base com checksum invalido no bloco {idx}"
            )));
        }
    }
    if modes.is_empty() {
        return Ok(base_edid.to_vec());
    }
    if modes.len() > MAX_EDID_CUSTOM_MODES_PER_OUTPUT {
        return Err(CoreError::InvalidCvtTiming(format!(
            "limite maximo de {MAX_EDID_CUSTOM_MODES_PER_OUTPUT} modos customizados EDID por saida excedido ({})",
            modes.len()
        )));
    }

    let range_limits = parse_base_edid_range_limits(base_edid);
    let max_v_hz = range_limits.map(|l| l.max_v_hz).filter(|&v| v > 0);

    let mut descriptors = Vec::with_capacity(modes.len());
    for req in modes {
        req.validate()?;
        let params = compute_displayid_timing_params_for_edid(
            base_edid,
            req.width,
            req.height,
            req.refresh_mhz,
            req.timing,
            max_v_hz,
        )?;
        descriptors.push(encode_displayid_type1_descriptor(&params));
    }

    let new_ext_count = existing_ext_count
        .checked_add(1)
        .filter(|&n| n <= usize::from(u8::MAX))
        .ok_or_else(|| {
            CoreError::InvalidCvtTiming(String::from("numero de blocos EDID excede limite"))
        })?;

    let mut out = base_edid.to_vec();
    out[126] = new_ext_count as u8;
    normalize_degenerate_range_limits(&mut out[..EDID_BLOCK_SIZE]);
    fix_edid_block_checksum(&mut out[..EDID_BLOCK_SIZE]);

    let mut did = [0u8; EDID_BLOCK_SIZE];
    did[0] = DISPLAYID_EXTENSION_TAG;
    did[1] = DISPLAYID_VERSION_1_2;
    let data_bytes = descriptors.len() * 20;
    let payload_len = 3 + data_bytes;
    did[2] = payload_len as u8;
    did[3] = 0x00;
    did[4] = 0x00;
    did[5] = DISPLAYID_TYPE1_TIMING_TAG;
    did[6] = 0x00;
    did[7] = data_bytes as u8;

    let mut cursor = 8usize;
    for desc in &descriptors {
        did[cursor..cursor + 20].copy_from_slice(desc);
        cursor += 20;
    }

    let inner_sum: u32 = did[1..cursor].iter().map(|&b| u32::from(b)).sum();
    did[cursor] = ((256 - (inner_sum % 256)) % 256) as u8;
    fix_edid_block_checksum(&mut did);

    out.extend_from_slice(&did);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[allow(clippy::too_many_arguments)]
    fn encode_dtd_18(
        pclk_10khz: u16,
        h_active: u16,
        h_blank: u16,
        h_fp: u16,
        h_sync: u16,
        v_active: u16,
        v_blank: u16,
        v_fp: u16,
        v_sync: u16,
        h_pol_pos: bool,
        v_pol_pos: bool,
    ) -> [u8; 18] {
        let mut d = [0u8; 18];
        d[0..2].copy_from_slice(&pclk_10khz.to_le_bytes());
        d[2] = (h_active & 0xFF) as u8;
        d[3] = (h_blank & 0xFF) as u8;
        d[4] = ((((h_active >> 8) & 0x0F) << 4) | ((h_blank >> 8) & 0x0F)) as u8;
        d[5] = (v_active & 0xFF) as u8;
        d[6] = (v_blank & 0xFF) as u8;
        d[7] = ((((v_active >> 8) & 0x0F) << 4) | ((v_blank >> 8) & 0x0F)) as u8;
        d[8] = (h_fp & 0xFF) as u8;
        d[9] = (h_sync & 0xFF) as u8;
        d[10] = (((v_fp & 0x0F) << 4) | (v_sync & 0x0F)) as u8;
        d[11] = ((((h_fp >> 8) & 0x03) << 6)
            | (((h_sync >> 8) & 0x03) << 4)
            | (((v_fp >> 4) & 0x03) << 2)
            | ((v_sync >> 4) & 0x03)) as u8;
        d[17] = 0x18 | if h_pol_pos { 0x02 } else { 0 } | if v_pol_pos { 0x04 } else { 0 };
        d
    }

    /// Fixture generica de EDID 1.4 + CTA-861 com painel 1920x1080 (60/144/180 Hz) e
    /// Established Timings ate 75 Hz em modos nao-nativos.
    fn generic_1080p_high_refresh_edid() -> Vec<u8> {
        let mut edid = vec![0u8; 256];
        edid[0..8].copy_from_slice(&EDID_HEADER_MAGIC);
        edid[18] = 1;
        edid[19] = 4;
        // Established Timings: 1024x768@75 (0x02) + 1280x1024@75 (0x01)
        edid[36] = 0x03;
        // DTD 1 (nativo 60 Hz): 1920x1080, Hblank=280, Vblank=45, 148.50 MHz
        let dtd60 = encode_dtd_18(14850, 1920, 280, 48, 32, 1080, 45, 4, 6, true, false);
        edid[54..72].copy_from_slice(&dtd60);
        // Range Limits (0xFD): 48-180 Hz, 220-220 kHz (degenerado), 420 MHz
        edid[72..82].copy_from_slice(&[0x00, 0x00, 0x00, 0xFD, 0x00, 48, 180, 220, 220, 42]);
        edid[126] = 1;
        fix_edid_block_checksum(&mut edid[..128]);

        // Bloco 1 CTA-861 com DTD 144 Hz (Hblank=136, Vblank=45, +/+) e DTD 180 Hz (Hblank=100, Vblank=32, +/-).
        edid[128] = CTA861_EXTENSION_TAG;
        edid[129] = 0x03;
        edid[130] = 4; // DTDs comecam logo apos o cabecalho CTA
        let dtd144 = encode_dtd_18(33307, 1920, 136, 23, 32, 1080, 45, 3, 5, true, true);
        let dtd180 = encode_dtd_18(40432, 1920, 100, 48, 32, 1080, 32, 3, 5, true, false);
        edid[132..150].copy_from_slice(&dtd144);
        edid[150..168].copy_from_slice(&dtd180);
        fix_edid_block_checksum(&mut edid[128..256]);
        edid
    }

    fn req(w: u32, h: u32, hz: u32, timing: TimingStandard) -> CustomModeRequest {
        CustomModeRequest {
            output_name: String::from("OUT-1"),
            width: w,
            height: h,
            refresh_mhz: hz * 1000,
            timing,
        }
    }

    #[test]
    fn displayid_aspect_ratio_bits_maps_exact_standards_and_undefined_for_custom() {
        assert_eq!(
            displayid_aspect_ratio_bits(1080, 1080),
            DISPLAYID_ASPECT_1_1
        );
        assert_eq!(
            displayid_aspect_ratio_bits(1280, 1024),
            DISPLAYID_ASPECT_5_4
        );
        assert_eq!(displayid_aspect_ratio_bits(1024, 768), DISPLAYID_ASPECT_4_3);
        assert_eq!(
            displayid_aspect_ratio_bits(1280, 768),
            DISPLAYID_ASPECT_15_9
        );
        assert_eq!(
            displayid_aspect_ratio_bits(1920, 1080),
            DISPLAYID_ASPECT_16_9
        );
        assert_eq!(
            displayid_aspect_ratio_bits(1680, 1050),
            DISPLAYID_ASPECT_16_10
        );
        assert_eq!(
            displayid_aspect_ratio_bits(2560, 1080),
            DISPLAYID_ASPECT_64_27
        );
        assert_eq!(
            displayid_aspect_ratio_bits(4096, 2160),
            DISPLAYID_ASPECT_256_135
        );
        // Proporcoes customizadas nao-padrao (ex.: 1280x1080 = 32:27) devem usar undefined (0x08).
        assert_eq!(
            displayid_aspect_ratio_bits(1280, 1080),
            DISPLAYID_ASPECT_UNDEFINED
        );
        assert_eq!(
            displayid_aspect_ratio_bits(1440, 1080),
            DISPLAYID_ASPECT_4_3
        );
    }

    #[test]
    fn cvt_rb2_uses_80px_hblank_and_10khz_displayid_granularity() {
        let rb1 = compute_cvt_timing(1280, 1080, 144_000, TimingStandard::Reduced).unwrap();
        let rb2 = compute_cvt_timing(1280, 1080, 144_000, TimingStandard::ReducedV2).unwrap();
        assert_eq!(rb1.h_blank, 160);
        assert_eq!(rb2.h_blank, 80);
        assert!(
            rb2.pixel_clock_khz < rb1.pixel_clock_khz,
            "CVT-RB v2 deve exigir menos pixel clock que RB v1 ({} vs {})",
            rb2.pixel_clock_khz,
            rb1.pixel_clock_khz
        );

        let did_rb2 = compute_displayid_timing_params(
            1280,
            1080,
            144_000,
            TimingStandard::ReducedV2,
            Some(180),
        )
        .unwrap();
        assert_eq!(did_rb2.h_blank, 80);
        assert_eq!(did_rb2.h_front_porch, 8);
        assert_eq!(did_rb2.h_sync, 32);
        assert_eq!(did_rb2.v_sync, 8);
        assert_eq!(did_rb2.aspect_bits, DISPLAYID_ASPECT_UNDEFINED);
    }

    #[test]
    fn native_matched_blanking_respects_native_dtd_hfreq_and_pclk_envelopes() {
        let base = generic_1080p_high_refresh_edid();
        let caps = analyze_edid_capabilities(&base).unwrap();
        assert_eq!(caps.native_width, 1920);
        assert_eq!(caps.native_height, 1080);
        assert_eq!(caps.detailed_timings.len(), 3);
        assert!(caps.max_native_refresh_mhz >= 179_900);
        assert_eq!(caps.max_non_native_refresh_mhz, 75_029);

        // 1280x1080 @ 180 Hz em Native-Matched deve casar o envelope do DTD nativo 180 Hz
        // (Hblank=100, Vblank=32, H-freq ~200.16 kHz <= max_native_hfreq_hz).
        let nm180 = compute_native_matched_timing_params(&base, 1280, 1080, 180_000, Some(180))
            .expect("Native-Matched deve casar DTD 180 Hz");
        assert_eq!(nm180.h_blank, 100);
        assert_eq!(nm180.v_blank, 32);
        assert_eq!(nm180.h_front_porch, 48);
        assert_eq!(nm180.h_sync, 32);
        assert_eq!(nm180.v_front_porch, 3);
        assert_eq!(nm180.v_sync, 5);
        assert!(nm180.h_pol_positive);
        assert!(!nm180.v_pol_positive);
        assert_eq!(nm180.aspect_bits, DISPLAYID_ASPECT_UNDEFINED);

        let nm_preview = compute_edid_aware_timing_preview(
            Some(&base),
            1280,
            1080,
            180_000,
            TimingStandard::NativeMatched,
        )
        .unwrap();
        assert!(
            nm_preview.horizontal_freq_hz <= caps.max_native_hfreq_hz + 100,
            "H-freq Native-Matched ({}) nao deve exceder DTD nativo ({})",
            nm_preview.horizontal_freq_hz,
            caps.max_native_hfreq_hz
        );
        assert!(nm_preview.pixel_clock_khz <= caps.max_native_pclk_khz);

        // 1280x1080 @ 144 Hz deve herdar polaridades +/+ e blanking do DTD nativo 144 Hz.
        let nm144 = compute_native_matched_timing_params(&base, 1280, 1080, 144_000, Some(180))
            .expect("Native-Matched deve casar DTD 144 Hz");
        assert_eq!(nm144.h_blank, 136);
        assert_eq!(nm144.v_blank, 45);
        assert!(nm144.h_pol_positive);
        assert!(nm144.v_pol_positive);

        // 1024x768 @ 180 Hz deve receber aspect 4:3 (0x02) e H-freq muito abaixo do teto nativo.
        let nm1024 = compute_native_matched_timing_params(&base, 1024, 768, 180_000, Some(180))
            .expect("Native-Matched deve casar 1024x768@180");
        assert_eq!(nm1024.aspect_bits, DISPLAYID_ASPECT_4_3);

        // Resolucao acima do painel nativo (2560x1440 > 1920x1080) retorna None e faz fallback para RB v2.
        assert!(
            compute_native_matched_timing_params(&base, 2560, 1440, 120_000, Some(180)).is_none()
        );
        let fallback = compute_displayid_timing_params_for_edid(
            &base,
            2560,
            1440,
            120_000,
            TimingStandard::NativeMatched,
            Some(180),
        )
        .unwrap();
        assert_eq!(fallback.h_blank, 80);
        assert_eq!(fallback.aspect_bits, DISPLAYID_ASPECT_16_9);
    }

    #[test]
    fn builds_valid_displayid_edid_with_correct_aspect_and_checksums() {
        let base = generic_1080p_high_refresh_edid();
        let modes = vec![
            req(1024, 768, 180, TimingStandard::NativeMatched),
            req(1280, 1080, 144, TimingStandard::NativeMatched),
            req(1280, 1080, 180, TimingStandard::NativeMatched),
            req(1280, 960, 165, TimingStandard::ReducedV2),
        ];

        let out = build_edid_with_custom_modes(&base, &modes).unwrap();
        assert_eq!(out.len(), 384);
        assert_eq!(out[126], 2);

        for blk_idx in 0..3 {
            let blk = &out[blk_idx * 128..(blk_idx + 1) * 128];
            let sum: u32 = blk.iter().map(|&b| u32::from(b)).sum();
            assert_eq!(sum % 256, 0, "checksum invalido no bloco {blk_idx}");
        }

        let limits = parse_base_edid_range_limits(&out).unwrap();
        assert_eq!(limits.min_h_khz, 30);
        assert_eq!(limits.max_h_khz, 220);

        // Verifica os bits de aspecto gravados diretamente nos 4 descritores DisplayID Type I.
        let did = &out[256..384];
        assert_eq!(did[8 + 3] & 0x0F, DISPLAYID_ASPECT_4_3); // 1024x768
        assert_eq!(did[28 + 3] & 0x0F, DISPLAYID_ASPECT_UNDEFINED); // 1280x1080
        assert_eq!(did[48 + 3] & 0x0F, DISPLAYID_ASPECT_UNDEFINED); // 1280x1080
        assert_eq!(did[68 + 3] & 0x0F, DISPLAYID_ASPECT_4_3); // 1280x960

        let inner_end = 5 + usize::from(did[2]);
        let inner_sum: u32 = did[1..=inner_end].iter().map(|&b| u32::from(b)).sum();
        assert_eq!(inner_sum % 256, 0, "checksum interno DisplayID invalido");
    }

    #[test]
    fn rejects_invalid_base_edid_and_excessive_mode_count() {
        assert!(build_edid_with_custom_modes(
            &[0u8; 64],
            &[req(1280, 1080, 180, TimingStandard::ReducedV2)]
        )
        .is_err());
        let base = generic_1080p_high_refresh_edid();
        assert_eq!(build_edid_with_custom_modes(&base, &[]).unwrap(), base);

        let too_many = vec![
            req(1024, 768, 180, TimingStandard::NativeMatched),
            req(1280, 1080, 144, TimingStandard::NativeMatched),
            req(1280, 1080, 165, TimingStandard::NativeMatched),
            req(1280, 1080, 180, TimingStandard::NativeMatched),
            req(1440, 1080, 180, TimingStandard::NativeMatched),
            req(1600, 1080, 180, TimingStandard::NativeMatched),
        ];
        assert!(build_edid_with_custom_modes(&base, &too_many).is_err());
    }

    #[test]
    fn quantize_displayid_pclk_10khz_clamps_extreme_limits_in_o1() {
        // 4K@540Hz com teto max_v_hz = 60 deve ser clampado imediatamente em O(1)
        // garantindo actual_refresh <= 60 Hz e h_freq <= max_hfreq_hz.
        let pclk = quantize_displayid_pclk_10khz(
            4000,
            2250,
            540_000,
            Some(60),
            Some(140_000),
            Some(600_000),
        )
        .unwrap();
        assert!(u128::from(pclk) * 10_000 <= 60u128 * 4000 * 2250);
        assert!(u128::from(pclk) * 10_000 <= 140_000u128 * 4000);
        assert!(u64::from(pclk) * 10 <= 600_000);

        // Limite de pixel clock abaixo da granularidade de 10 kHz deve falhar fechado em vez de ignorar o teto.
        assert!(quantize_displayid_pclk_10khz(1920, 1080, 60_000, None, None, Some(5)).is_err());
    }

    #[test]
    fn build_displayid_params_rejects_zero_or_negative_back_porch() {
        assert!(build_displayid_params(RawDisplayIdTiming {
            width: 1280,
            height: 720,
            h_blank: 80,
            h_front_porch: 48,
            h_sync: 32,
            h_pol_positive: true,
            v_blank: 30,
            v_front_porch: 3,
            v_sync: 5,
            v_pol_positive: false,
            pixel_clock_10khz: 7_425,
        })
        .is_err());
        assert!(build_displayid_params(RawDisplayIdTiming {
            width: 1280,
            height: 720,
            h_blank: 80,
            h_front_porch: 8,
            h_sync: 32,
            h_pol_positive: true,
            v_blank: 10,
            v_front_porch: 5,
            v_sync: 5,
            v_pol_positive: false,
            pixel_clock_10khz: 7_425,
        })
        .is_err());
    }
}
