//! Logica pura e generica da curva Tensao/Frequencia (V/F) estilo MSI Afterburner:
//! - quantizacao no passo Pascal (`12.5 MHz` = `12_500 kHz`),
//! - incorporacao do `core_offset_mhz` global (positivo, negativo ou zero) na
//!   transicao `NvmlOffset -> NvApiVfCurve` sem dupla contagem,
//! - achatamento generico `flatten_from` para qualquer par `(v_cap_mv, f_cap_khz)`,
//! - validacao, normalizacao de jitter sub-1 MHz e estabilizacao termica de plato
//!   compartilhadas entre `nvpanel-core`, `nvpanel-daemon` e `nvpanel-ui`.

use crate::{CoreMode, VfPoint};
use std::collections::BTreeMap;
use thiserror::Error;

/// Limite minimo seguro de offset por ponto na curva V/F (`GPCCLK` nominal em kHz).
pub const VF_POINT_OFFSET_MIN_KHZ: i32 = -500_000;

/// Limite maximo seguro de offset por ponto na curva V/F (`GPCCLK` nominal em kHz).
pub const VF_POINT_OFFSET_MAX_KHZ: i32 = 300_000;

/// Passo nominal de clock da arquitetura NVIDIA Pascal (`12.5 MHz` em kHz).
pub const VF_PASCAL_CLOCK_STEP_KHZ: i32 = 12_500;

/// Passo nominal de clock das arquiteturas NVIDIA Turing/Ampere/Ada/Blackwell (`15.0 MHz` em kHz).
pub const VF_TURING_PLUS_CLOCK_STEP_KHZ: i32 = 15_000;

/// Tolerancia maxima (`1.0 MHz`) para absorver jitter de arredondamento Pascal
/// (passos alternados de `12.5 MHz` vs `13.0 MHz` apos divisao de `GPC2CLK / 2`).
/// Quedas reais maiores que `1_000 kHz` continuam estritamente rejeitadas.
pub const VF_ROUNDING_SNAP_MAX_KHZ: u32 = 1_000;

/// Amplitude maxima (`50 MHz`, ~4 bins Pascal) aceita para nivelar oscilacoes de
/// drift termico do GPU Boost 3.0 dentro de um plato V/F achatado salvo.
pub const VF_THERMAL_FLATLINE_DRIFT_MAX_KHZ: u32 = 50_000;

/// Quantidade minima de pontos contiguos na cauda para caracteriza-la como plato V/F.
pub const VF_THERMAL_FLATLINE_MIN_POINTS: usize = 5;

/// Queda minima de offset entre a ancora inicial e o ultimo ponto do plato V/F
/// (`12 MHz`, ~1 bin Pascal), distinguindo um flatline real de um segmento plano comum.
pub const VF_THERMAL_FLATLINE_MIN_OFFSET_DROP_KHZ: i64 = 12_000;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum VfCurveError {
    #[error("curva V/F vazia; nenhum ponto disponivel para a operacao")]
    EmptyCurve,
    #[error("frequencia alvo invalida para achatamento da curva V/F")]
    InvalidTargetFreq,
    #[error(
        "offset global {global_offset_mhz:+} MHz (quantizado {quantized_khz:+} kHz) fora da faixa permitida ({min_khz}..={max_khz} kHz)"
    )]
    GlobalOffsetOutOfRange {
        global_offset_mhz: i32,
        quantized_khz: i64,
        min_khz: i32,
        max_khz: i32,
    },
    #[error(
        "offset do ponto V/F #{index} ({offset_khz:+} kHz) fora da faixa permitida ({min_khz}..={max_khz} kHz)"
    )]
    PointOffsetOutOfRange {
        index: u8,
        offset_khz: i64,
        min_khz: i32,
        max_khz: i32,
    },
    #[error(
        "tensao de corte ({} mV) fora da faixa suportada pela curva ({min_mv}..={max_mv} mV)",
        format_vf_voltage_mv(*v_cap_uv)
    )]
    VoltageCapOutOfRange {
        v_cap_uv: u32,
        min_mv: u32,
        max_mv: u32,
    },
    #[error("ponto ancora V/F #{index} nao encontrado na curva atual")]
    AnchorPointNotFound { index: u8 },
    #[error(
        "frequencia alvo ({requested_khz} kHz) inalcancavel no ponto #{index} (base {base_freq_khz} kHz, faixa alcancavel {min_reachable_khz}..={max_reachable_khz} kHz)"
    )]
    TargetFreqUnreachable {
        index: u8,
        requested_khz: u32,
        base_freq_khz: u32,
        min_reachable_khz: u32,
        max_reachable_khz: u32,
    },
    #[error(
        "curva V/F nao-monotonica: ponto #{index} ({freq_khz} kHz) abaixo do ponto anterior #{prev_index} ({prev_freq_khz} kHz)"
    )]
    NonMonotonicCurve {
        index: u8,
        prev_index: u8,
        prev_freq_khz: u32,
        freq_khz: u32,
    },
}

/// Resultado deterministico de `flatten_from`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VfFlattenResult {
    /// Mapa de offsets por ponto (kHz) pronto para `CoreMode::NvApiVfCurve`.
    pub point_offsets_khz: BTreeMap<u8, i32>,
    /// Indice do ponto ancora apos snap deterministico de `v_cap_mv`.
    pub anchor_index: u8,
    /// Tensao real (em uV) do ponto ancora selecionado.
    pub anchor_voltage_uv: u32,
    /// Frequencia efetiva aplicada no plato (em kHz).
    pub cap_freq_khz: u32,
    /// Offset global incorporado na transicao `NvmlOffset -> NvApiVfCurve` (em kHz; 0 se ja em `NvApiVfCurve`).
    pub incorporated_global_offset_khz: i32,
    /// Quantidade de pontos nivelados no plato (`pos >= anchor`).
    pub flattened_point_count: usize,
}

/// Metadados de estabilizacao de plato V/F contra drift termico Pascal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VfFlatlineStabilization {
    pub offsets: BTreeMap<u8, i32>,
    pub start_index: u8,
    pub end_index: u8,
    pub cap_khz: u32,
    pub adjusted_count: usize,
    pub max_trim_khz: u32,
}

/// Formata uma tensao em microvolts (`uV`) como milivolts (`mV`), mantendo
/// valores inteiros sem sufixo `.0` e preservando milivolts fracionarios
/// sem perda de precisao.
pub fn format_vf_voltage_mv(voltage_uv: u32) -> String {
    let whole_mv = voltage_uv / 1_000;
    let frac_uv = voltage_uv % 1_000;
    if frac_uv == 0 {
        whole_mv.to_string()
    } else {
        let mut frac = format!("{frac_uv:03}");
        while frac.ends_with('0') {
            frac.pop();
        }
        format!("{whole_mv}.{frac}")
    }
}

/// Retorna o passo nominal de clock (em kHz) esperado para o divisor de dominio
/// reportado pela NvAPI (`2` = Maxwell/Pascal `12.5 MHz`, `1` = Turing/Ampere/Ada `15.0 MHz`).
pub const fn vf_clock_step_for_divisor(clock_domain_divisor: u32) -> i32 {
    match clock_domain_divisor {
        1 => VF_TURING_PLUS_CLOCK_STEP_KHZ,
        _ => VF_PASCAL_CLOCK_STEP_KHZ,
    }
}

/// Infere o passo efetivo de quantizacao V/F (em kHz):
/// 1. Se `clock_domain_divisor` for `Some(1)` ou `Some(2)`, usa o passo canonico da arquitetura
///    (`15_000 kHz` para Turing+ e `12_500 kHz` para Pascal).
/// 2. Caso contrario, calcula a mediana dos deltas positivos adjacentes em `base_freq_khz`
///    (na faixa `5_000..=30_000 kHz`), classificando `>= 13_750 kHz` como `15_000 kHz` e
///    `< 13_750 kHz` como `12_500 kHz`, com fallback conservador para `12_500 kHz`.
pub fn infer_vf_clock_step_khz(points: &[VfPoint], clock_domain_divisor: Option<u32>) -> i32 {
    if let Some(div @ (1 | 2)) = clock_domain_divisor {
        return vf_clock_step_for_divisor(div);
    }

    if points.len() < 2 {
        return VF_PASCAL_CLOCK_STEP_KHZ;
    }

    let mut sorted: Vec<&VfPoint> = points.iter().collect();
    sorted.sort_by_key(|p| p.index);

    let mut deltas: Vec<u32> = Vec::new();
    for pair in sorted.windows(2) {
        let delta = pair[1].base_freq_khz.saturating_sub(pair[0].base_freq_khz);
        if (5_000..=30_000).contains(&delta) {
            deltas.push(delta);
        }
    }

    if deltas.len() < 3 {
        return VF_PASCAL_CLOCK_STEP_KHZ;
    }

    deltas.sort_unstable();
    let median = deltas[deltas.len() / 2];
    if median >= 13_750 {
        VF_TURING_PLUS_CLOCK_STEP_KHZ
    } else {
        VF_PASCAL_CLOCK_STEP_KHZ
    }
}

/// Formata um passo de clock em kHz para exibicao em MHz (`12_500` -> `"12.5"`, `15_000` -> `"15.0"`).
pub fn format_vf_clock_step_mhz(clock_step_khz: i32) -> String {
    let step = clock_step_khz.max(1);
    format!("{:.1}", f64::from(step) / 1000.0)
}

/// Quantiza um valor em kHz para o multiplo mais proximo de `clock_step_khz`
/// (ex.: `12_500` em Pascal, `15_000` em Turing/Ampere/Ada), com arredondamento
/// simetrico half-away-from-zero.
pub fn quantize_vf_khz(khz: i64, clock_step_khz: i32) -> i64 {
    let step = i64::from(clock_step_khz.max(1));
    if khz >= 0 {
        ((khz.saturating_add(step / 2)) / step).saturating_mul(step)
    } else {
        -(((khz.saturating_neg().saturating_add(step / 2)) / step).saturating_mul(step))
    }
}

/// Quantiza um valor em kHz para o multiplo mais proximo do passo Pascal
/// (`12_500 kHz` = `12.5 MHz`), com arredondamento simetrico half-away-from-zero.
pub fn quantize_pascal_khz(khz: i64) -> i64 {
    quantize_vf_khz(khz, VF_PASCAL_CLOCK_STEP_KHZ)
}

/// Converte uma frequencia alvo em MHz para kHz quantizados em `clock_step_khz`,
/// rejeitando valores nao-finitos, nulos, negativos ou fora de faixa razoavel.
pub fn mhz_to_vf_khz(freq_mhz: f64, clock_step_khz: i32) -> Result<u32, VfCurveError> {
    if !freq_mhz.is_finite() || freq_mhz <= 0.0 || freq_mhz > 10_000.0 {
        return Err(VfCurveError::InvalidTargetFreq);
    }
    let raw_khz = (freq_mhz * 1000.0).round() as i64;
    let quantized = quantize_vf_khz(raw_khz, clock_step_khz);
    if quantized <= 0 {
        return Err(VfCurveError::InvalidTargetFreq);
    }
    u32::try_from(quantized).map_err(|_| VfCurveError::InvalidTargetFreq)
}

/// Converte uma frequencia alvo em MHz (ex.: `1850.0` ou `1987.5`) para kHz
/// quantizados no passo Pascal (`12.5 MHz`), rejeitando valores nao-finitos,
/// nulos, negativos ou fora de faixa razoavel.
pub fn mhz_to_pascal_khz(freq_mhz: f64) -> Result<u32, VfCurveError> {
    mhz_to_vf_khz(freq_mhz, VF_PASCAL_CLOCK_STEP_KHZ)
}

/// Calcula a frequencia efetiva (em kHz) somando `base_freq_khz + offset_khz`
/// sem underflow ou wrap.
pub fn effective_vf_freq_khz(base_freq_khz: u32, offset_khz: i32) -> u32 {
    if offset_khz >= 0 {
        base_freq_khz.saturating_add(offset_khz as u32)
    } else {
        base_freq_khz.saturating_sub(offset_khz.unsigned_abs())
    }
}

fn checked_effective_freq_khz(p: &VfPoint, offset_khz: i64) -> Result<u32, VfCurveError> {
    if !(i64::from(VF_POINT_OFFSET_MIN_KHZ)..=i64::from(VF_POINT_OFFSET_MAX_KHZ))
        .contains(&offset_khz)
    {
        return Err(VfCurveError::PointOffsetOutOfRange {
            index: p.index,
            offset_khz,
            min_khz: VF_POINT_OFFSET_MIN_KHZ,
            max_khz: VF_POINT_OFFSET_MAX_KHZ,
        });
    }
    let sum = i64::from(p.base_freq_khz) + offset_khz;
    if sum < 0 {
        return Err(VfCurveError::PointOffsetOutOfRange {
            index: p.index,
            offset_khz,
            min_khz: VF_POINT_OFFSET_MIN_KHZ,
            max_khz: VF_POINT_OFFSET_MAX_KHZ,
        });
    }
    u32::try_from(sum).map_err(|_| VfCurveError::PointOffsetOutOfRange {
        index: p.index,
        offset_khz,
        min_khz: VF_POINT_OFFSET_MIN_KHZ,
        max_khz: VF_POINT_OFFSET_MAX_KHZ,
    })
}

/// Valida se todos os offsets do mapa estao dentro da faixa segura
/// `[VF_POINT_OFFSET_MIN_KHZ, VF_POINT_OFFSET_MAX_KHZ]`.
pub fn validate_vf_point_offsets(
    point_offsets_khz: &BTreeMap<u8, i32>,
) -> Result<(), VfCurveError> {
    for (&index, &offset_khz) in point_offsets_khz {
        if !(VF_POINT_OFFSET_MIN_KHZ..=VF_POINT_OFFSET_MAX_KHZ).contains(&offset_khz) {
            return Err(VfCurveError::PointOffsetOutOfRange {
                index,
                offset_khz: i64::from(offset_khz),
                min_khz: VF_POINT_OFFSET_MIN_KHZ,
                max_khz: VF_POINT_OFFSET_MAX_KHZ,
            });
        }
    }
    Ok(())
}

/// Normaliza jitter espurio de arredondamento (ate `VF_ROUNDING_SNAP_MAX_KHZ`)
/// exclusivamente em pontos explicitamente presentes em `point_offsets_khz`,
/// elevando o offset para igualar `prev_freq_khz` se permanecer dentro da faixa
/// segura. Quedas reais acima do limiar ou em pontos omitidos sao rejeitadas.
pub fn normalize_vf_rounding_jitter(
    current_points: &[VfPoint],
    point_offsets_khz: &BTreeMap<u8, i32>,
    clear_unmentioned: bool,
) -> Result<BTreeMap<u8, i32>, VfCurveError> {
    validate_vf_point_offsets(point_offsets_khz)?;
    let mut normalized = point_offsets_khz.clone();
    if current_points.len() < 2 {
        return Ok(normalized);
    }

    let mut sorted: Vec<&VfPoint> = current_points.iter().collect();
    sorted.sort_by_key(|p| p.index);

    let mut prev: Option<(u8, u32)> = None;
    for p in sorted {
        let mut eff = if let Some(&off) = point_offsets_khz.get(&p.index) {
            effective_vf_freq_khz(p.base_freq_khz, off)
        } else if clear_unmentioned {
            p.base_freq_khz
        } else {
            p.effective_freq_khz
        };

        if let Some((prev_index, prev_freq_khz)) = prev {
            if eff < prev_freq_khz {
                let deficit_khz = prev_freq_khz - eff;
                if deficit_khz <= VF_ROUNDING_SNAP_MAX_KHZ
                    && point_offsets_khz.contains_key(&p.index)
                {
                    let adjusted_off = i64::from(prev_freq_khz) - i64::from(p.base_freq_khz);
                    if (i64::from(VF_POINT_OFFSET_MIN_KHZ)..=i64::from(VF_POINT_OFFSET_MAX_KHZ))
                        .contains(&adjusted_off)
                    {
                        normalized.insert(p.index, adjusted_off as i32);
                        eff = prev_freq_khz;
                    } else {
                        return Err(VfCurveError::NonMonotonicCurve {
                            index: p.index,
                            prev_index,
                            prev_freq_khz,
                            freq_khz: eff,
                        });
                    }
                } else {
                    return Err(VfCurveError::NonMonotonicCurve {
                        index: p.index,
                        prev_index,
                        prev_freq_khz,
                        freq_khz: eff,
                    });
                }
            }
        }
        prev = Some((p.index, eff));
    }

    Ok(normalized)
}

/// Estabiliza um plato V/F achatado na cauda da curva contra drift termico do
/// GPU Boost usando `VF_PASCAL_CLOCK_STEP_KHZ` (`12.5 MHz`).
pub fn stabilize_vf_flatline_for_temp_drift(
    current_points: &[VfPoint],
    point_offsets_khz: &BTreeMap<u8, i32>,
) -> Option<VfFlatlineStabilization> {
    stabilize_vf_flatline_for_temp_drift_with_step(
        current_points,
        point_offsets_khz,
        VF_PASCAL_CLOCK_STEP_KHZ,
    )
}

/// Estabiliza um plato V/F achatado na cauda da curva contra drift termico do
/// GPU Boost usando `clock_step_khz` da arquitetura (`12_500 kHz` em Pascal,
/// `15_000 kHz` em Turing/Ampere/Ada/Blackwell). Apenas reduz pontos acima de
/// `min_eff` da cauda (nunca eleva), preservando a rejeicao de curvas quebradas.
pub fn stabilize_vf_flatline_for_temp_drift_with_step(
    current_points: &[VfPoint],
    point_offsets_khz: &BTreeMap<u8, i32>,
    clock_step_khz: i32,
) -> Option<VfFlatlineStabilization> {
    if current_points.len() < VF_THERMAL_FLATLINE_MIN_POINTS {
        return None;
    }

    let step_u32 = u32::try_from(clock_step_khz.max(1)).unwrap_or(12_500);
    // ~4 bins de drift termico (50 MHz em Pascal 12.5 MHz; 60 MHz em Turing+ 15 MHz)
    let max_drift_khz = step_u32.saturating_mul(4);
    // ~1 bin de queda minima no plato (12 MHz em Pascal; 14.5 MHz em Turing+)
    let min_offset_drop_khz = i64::from(step_u32).saturating_sub(500).max(1);

    let mut sorted: Vec<&VfPoint> = current_points.iter().collect();
    sorted.sort_by_key(|p| p.index);

    let last_pos = sorted.len() - 1;
    let last_pt = sorted[last_pos];
    let last_off = *point_offsets_khz.get(&last_pt.index)?;
    let last_eff = effective_vf_freq_khz(last_pt.base_freq_khz, last_off);

    let mut prev_off = last_off;
    let mut min_eff = last_eff;
    let mut max_eff = last_eff;
    let mut best_start: Option<usize> = None;

    for pos in (0..last_pos).rev() {
        let p = sorted[pos];
        let Some(&off) = point_offsets_khz.get(&p.index) else {
            break;
        };
        if off < prev_off {
            break;
        }
        let eff = effective_vf_freq_khz(p.base_freq_khz, off);
        let next_min = min_eff.min(eff);
        let next_max = max_eff.max(eff);
        if next_max.saturating_sub(next_min) > max_drift_khz {
            break;
        }
        // Somente promove `best_start` quando ha reducao real de offset logo apos,
        // impedindo que um prefixo constante (ex.: 0..=45 em +150 MHz) engula 44..=0.
        if off > prev_off {
            best_start = Some(pos);
        }
        min_eff = next_min;
        max_eff = next_max;
        prev_off = off;
    }

    let start_pos = best_start?;
    let tail = &sorted[start_pos..=last_pos];
    if tail.len() < VF_THERMAL_FLATLINE_MIN_POINTS {
        return None;
    }
    let start_off = *point_offsets_khz.get(&tail[0].index)?;
    if i64::from(start_off) - i64::from(last_off) < min_offset_drop_khz {
        return None;
    }

    let mut cap_khz = u32::MAX;
    for p in tail {
        let off = *point_offsets_khz.get(&p.index)?;
        cap_khz = cap_khz.min(effective_vf_freq_khz(p.base_freq_khz, off));
    }

    let mut stabilized = point_offsets_khz.clone();
    let mut adjusted_count = 0usize;
    let mut max_trim_khz = 0u32;

    for p in tail {
        let off = *point_offsets_khz.get(&p.index)?;
        let eff = effective_vf_freq_khz(p.base_freq_khz, off);
        if eff > cap_khz {
            let adjusted_off = i64::from(cap_khz) - i64::from(p.base_freq_khz);
            if !(i64::from(VF_POINT_OFFSET_MIN_KHZ)..=i64::from(VF_POINT_OFFSET_MAX_KHZ))
                .contains(&adjusted_off)
            {
                return None;
            }
            stabilized.insert(p.index, adjusted_off as i32);
            adjusted_count += 1;
            max_trim_khz = max_trim_khz.max(eff - cap_khz);
        }
    }

    // Quando a GPU esta mais quente (drift termico), a cauda `tail` pode cair
    // 1..2 bins abaixo dos pontos de prefixo imediatamente anteriores. Recorta tambem
    // esse prefixo contiguo excedente SOMENTE quando o prefixo ja era monotonico em
    // relacao ao ponto ancora bruto (`eff <= anchor_raw_eff`) e dentro de `max_drift_khz`.
    let anchor_raw_off = *point_offsets_khz.get(&tail[0].index)?;
    let anchor_raw_eff = effective_vf_freq_khz(tail[0].base_freq_khz, anchor_raw_off);
    let mut effective_start_index = tail[0].index;
    let mut next_raw_eff = anchor_raw_eff;
    for pos in (0..start_pos).rev() {
        let p = sorted[pos];
        let Some(&off) = point_offsets_khz.get(&p.index) else {
            break;
        };
        let eff = effective_vf_freq_khz(p.base_freq_khz, off);
        if eff <= cap_khz {
            break;
        }
        if eff > next_raw_eff {
            // Prefixo ja violava monotonia antes mesmo do recorte do plato; nao mascarar.
            break;
        }
        let trim_khz = eff - cap_khz;
        if trim_khz > max_drift_khz {
            return None;
        }
        let adjusted_off = i64::from(cap_khz) - i64::from(p.base_freq_khz);
        if !(i64::from(VF_POINT_OFFSET_MIN_KHZ)..=i64::from(VF_POINT_OFFSET_MAX_KHZ))
            .contains(&adjusted_off)
        {
            return None;
        }
        stabilized.insert(p.index, adjusted_off as i32);
        adjusted_count += 1;
        max_trim_khz = max_trim_khz.max(trim_khz);
        effective_start_index = p.index;
        next_raw_eff = eff;
    }

    if adjusted_count == 0 {
        return None;
    }

    Some(VfFlatlineStabilization {
        offsets: stabilized,
        start_index: effective_start_index,
        end_index: last_pt.index,
        cap_khz,
        adjusted_count,
        max_trim_khz,
    })
}

/// Normaliza jitter de arredondamento sub-1 MHz e, em caso de curva nao
/// monotonica causada por drift termico em plato V/F achatado, tenta estabilizar
/// a cauda usando o passo Pascal padrao (`12.5 MHz`).
pub fn normalize_and_stabilize_vf_offsets(
    current_points: &[VfPoint],
    point_offsets_khz: &BTreeMap<u8, i32>,
) -> Result<BTreeMap<u8, i32>, VfCurveError> {
    normalize_and_stabilize_vf_offsets_with_step(
        current_points,
        point_offsets_khz,
        VF_PASCAL_CLOCK_STEP_KHZ,
    )
}

/// Variante parametrizada por `clock_step_khz` (`12_500 kHz` Pascal, `15_000 kHz` Turing+).
pub fn normalize_and_stabilize_vf_offsets_with_step(
    current_points: &[VfPoint],
    point_offsets_khz: &BTreeMap<u8, i32>,
    clock_step_khz: i32,
) -> Result<BTreeMap<u8, i32>, VfCurveError> {
    match normalize_vf_rounding_jitter(current_points, point_offsets_khz, true) {
        Ok(offsets) => Ok(offsets),
        Err(err @ VfCurveError::NonMonotonicCurve { .. }) => {
            if let Some(stabilized) = stabilize_vf_flatline_for_temp_drift_with_step(
                current_points,
                point_offsets_khz,
                clock_step_khz,
            ) {
                normalize_vf_rounding_jitter(current_points, &stabilized.offsets, true)
            } else {
                Err(err)
            }
        }
        Err(err) => Err(err),
    }
}

fn sorted_points_by_index(points: &[VfPoint]) -> Result<Vec<&VfPoint>, VfCurveError> {
    if points.is_empty() {
        return Err(VfCurveError::EmptyCurve);
    }
    let mut sorted: Vec<&VfPoint> = points.iter().collect();
    sorted.sort_by_key(|p| p.index);
    Ok(sorted)
}

/// Resolve deterministicamente o indice (na curva ordenada por `index`) do ponto ancora
/// para `v_cap_uv` (em uV): primeiro ponto com `voltage_uv >= v_cap_uv` (com fallback ao
/// ultimo ponto apenas dentro da margem sub-mV superior `[max_uv, ceil(max_uv / 1000) * 1000]`).
/// Rejeita `v_cap_uv` fora de `[floor(min_uv / 1000) * 1000, ceil(max_uv / 1000) * 1000]`.
fn resolve_anchor_position_uv(sorted: &[&VfPoint], v_cap_uv: u32) -> Result<usize, VfCurveError> {
    let (Some(first), Some(last)) = (sorted.first(), sorted.last()) else {
        return Err(VfCurveError::EmptyCurve);
    };
    let mut min_uv = first.voltage_uv;
    let mut max_uv = last.voltage_uv;
    for p in sorted {
        min_uv = min_uv.min(p.voltage_uv);
        max_uv = max_uv.max(p.voltage_uv);
    }
    let min_mv = min_uv / 1_000;
    let max_mv = max_uv.div_ceil(1_000);
    let min_allowed_uv = min_mv.saturating_mul(1_000);
    let max_allowed_uv = max_mv.saturating_mul(1_000);
    if v_cap_uv < min_allowed_uv || v_cap_uv > max_allowed_uv {
        return Err(VfCurveError::VoltageCapOutOfRange {
            v_cap_uv,
            min_mv,
            max_mv,
        });
    }

    if let Some(pos) = sorted.iter().position(|p| p.voltage_uv >= v_cap_uv) {
        Ok(pos)
    } else {
        Ok(sorted.len() - 1)
    }
}

/// Resolve deterministicamente o indice (na curva ordenada por `index`) do ponto ancora
/// para `v_cap_mv`: primeiro ponto com `voltage_uv >= v_cap_mv * 1000` (com fallback ao
/// ultimo ponto quando `v_cap_mv == ceil(max_voltage_uv / 1000)` em tensao fracionaria).
/// Rejeita `v_cap_mv` fora da faixa `[floor(min_mv), ceil(max_mv)]` da curva.
fn resolve_anchor_position(sorted: &[&VfPoint], v_cap_mv: u32) -> Result<usize, VfCurveError> {
    let (Some(first), Some(last)) = (sorted.first(), sorted.last()) else {
        return Err(VfCurveError::EmptyCurve);
    };
    let mut min_uv = first.voltage_uv;
    let mut max_uv = last.voltage_uv;
    for p in sorted {
        min_uv = min_uv.min(p.voltage_uv);
        max_uv = max_uv.max(p.voltage_uv);
    }
    let min_mv = min_uv / 1_000;
    let max_mv = max_uv.div_ceil(1_000);
    if v_cap_mv < min_mv || v_cap_mv > max_mv {
        return Err(VfCurveError::VoltageCapOutOfRange {
            v_cap_uv: v_cap_mv.saturating_mul(1_000),
            min_mv,
            max_mv,
        });
    }

    resolve_anchor_position_uv(sorted, v_cap_mv.saturating_mul(1_000))
}

fn resolve_anchor_position_by_index(
    sorted: &[&VfPoint],
    anchor_index: u8,
) -> Result<usize, VfCurveError> {
    sorted
        .iter()
        .position(|p| p.index == anchor_index)
        .ok_or(VfCurveError::AnchorPointNotFound {
            index: anchor_index,
        })
}

/// Retorna o ponto ancora selecionado pelo snap deterministico de `v_cap_mv`.
pub fn find_vf_anchor_point(points: &[VfPoint], v_cap_mv: u32) -> Result<VfPoint, VfCurveError> {
    let sorted = sorted_points_by_index(points)?;
    let pos = resolve_anchor_position(&sorted, v_cap_mv)?;
    Ok(*sorted[pos])
}

/// Retorna o ponto ancora selecionado pelo snap deterministico de `v_cap_uv` (em uV),
/// preservando pontos em milivolts fracionarios (ex.: `893_750 uV`).
pub fn find_vf_anchor_point_uv(points: &[VfPoint], v_cap_uv: u32) -> Result<VfPoint, VfCurveError> {
    let sorted = sorted_points_by_index(points)?;
    let pos = resolve_anchor_position_uv(&sorted, v_cap_uv)?;
    Ok(*sorted[pos])
}

fn reachable_vf_cap_range_from_pos(sorted: &[&VfPoint], anchor_pos: usize) -> (u32, u32) {
    let mut min_cap = 0u32;
    let mut max_cap = u32::MAX;
    for p in &sorted[anchor_pos..] {
        let p_min = p
            .base_freq_khz
            .saturating_sub(VF_POINT_OFFSET_MIN_KHZ.unsigned_abs());
        let p_max = p
            .base_freq_khz
            .saturating_add(VF_POINT_OFFSET_MAX_KHZ as u32);
        min_cap = min_cap.max(p_min);
        max_cap = max_cap.min(p_max);
    }
    (min_cap, max_cap)
}

/// Calcula a faixa `(min_cap_khz, max_cap_khz)` de frequencias de plato alcancaveis
/// para todos os pontos a partir da ancora de `v_cap_mv` respeitando
/// `[VF_POINT_OFFSET_MIN_KHZ, VF_POINT_OFFSET_MAX_KHZ]`.
pub fn reachable_vf_cap_range_khz(
    points: &[VfPoint],
    v_cap_mv: u32,
) -> Result<(u32, u32), VfCurveError> {
    let sorted = sorted_points_by_index(points)?;
    let anchor_pos = resolve_anchor_position(&sorted, v_cap_mv)?;
    Ok(reachable_vf_cap_range_from_pos(&sorted, anchor_pos))
}

/// Calcula a faixa `(min_cap_khz, max_cap_khz)` de frequencias de plato alcancaveis
/// diretamente a partir de um `anchor_index` exato da curva.
pub fn reachable_vf_cap_range_for_anchor_khz(
    points: &[VfPoint],
    anchor_index: u8,
) -> Result<(u32, u32), VfCurveError> {
    let sorted = sorted_points_by_index(points)?;
    let anchor_pos = resolve_anchor_position_by_index(&sorted, anchor_index)?;
    Ok(reachable_vf_cap_range_from_pos(&sorted, anchor_pos))
}

/// Incorpora `global_core_offset_mhz` nos `point_offsets_khz` ao sair de
/// `CoreMode::NvmlOffset` para `CoreMode::NvApiVfCurve` (respeitando quantizacao
/// Pascal `12.5 MHz` e limites `VF_POINT_OFFSET_MIN_KHZ..=VF_POINT_OFFSET_MAX_KHZ`).
///
/// - Em `CoreMode::NvApiVfCurve` (ou quando `global_core_offset_mhz == 0`), NAO
///   duplica nem soma o offset global; preserva apenas os offsets existentes.
/// - Suporta offset global positivo, negativo ou zero.
///
/// Retorna `(point_offsets_khz, incorporated_global_offset_khz)`.
pub fn incorporate_global_core_offset(
    points: &[VfPoint],
    existing_offsets_khz: &BTreeMap<u8, i32>,
    current_mode: CoreMode,
    global_core_offset_mhz: i32,
) -> Result<(BTreeMap<u8, i32>, i32), VfCurveError> {
    incorporate_global_core_offset_with_step(
        points,
        existing_offsets_khz,
        current_mode,
        global_core_offset_mhz,
        VF_PASCAL_CLOCK_STEP_KHZ,
    )
}

/// Variante parametrizada por `clock_step_khz` (`12_500 kHz` Pascal, `15_000 kHz` Turing+).
pub fn incorporate_global_core_offset_with_step(
    points: &[VfPoint],
    existing_offsets_khz: &BTreeMap<u8, i32>,
    current_mode: CoreMode,
    global_core_offset_mhz: i32,
    clock_step_khz: i32,
) -> Result<(BTreeMap<u8, i32>, i32), VfCurveError> {
    let sorted = sorted_points_by_index(points)?;
    validate_vf_point_offsets(existing_offsets_khz)?;

    if current_mode == CoreMode::NvApiVfCurve || global_core_offset_mhz == 0 {
        let mut out = BTreeMap::new();
        for p in &sorted {
            let off = if current_mode == CoreMode::NvApiVfCurve {
                existing_offsets_khz
                    .get(&p.index)
                    .copied()
                    .unwrap_or(p.offset_khz)
            } else {
                existing_offsets_khz.get(&p.index).copied().unwrap_or(0)
            };
            let _ = checked_effective_freq_khz(p, i64::from(off))?;
            if off != 0 || existing_offsets_khz.contains_key(&p.index) {
                out.insert(p.index, off);
            }
        }
        return Ok((out, 0));
    }

    let raw_global_khz = i64::from(global_core_offset_mhz).saturating_mul(1_000);
    let quantized_global_khz = quantize_vf_khz(raw_global_khz, clock_step_khz);
    if !(i64::from(VF_POINT_OFFSET_MIN_KHZ)..=i64::from(VF_POINT_OFFSET_MAX_KHZ))
        .contains(&quantized_global_khz)
    {
        return Err(VfCurveError::GlobalOffsetOutOfRange {
            global_offset_mhz: global_core_offset_mhz,
            quantized_khz: quantized_global_khz,
            min_khz: VF_POINT_OFFSET_MIN_KHZ,
            max_khz: VF_POINT_OFFSET_MAX_KHZ,
        });
    }

    let mut out = BTreeMap::new();
    for p in &sorted {
        let existing_off = existing_offsets_khz.get(&p.index).copied().unwrap_or(0);
        let merged_off = i64::from(existing_off) + quantized_global_khz;
        let _ = checked_effective_freq_khz(p, merged_off)?;
        out.insert(p.index, merged_off as i32);
    }

    Ok((out, quantized_global_khz as i32))
}

/// Achatamento generico da curva V/F (fluxo MSI Afterburner OC + Undervolt) para
/// qualquer par `(v_cap_mv, f_cap_khz)` valido e qualquer `global_core_offset_mhz`.
///
/// Regras:
/// - `v_cap_mv`: resolve deterministicamente para o primeiro ponto com
///   `voltage_uv >= v_cap_mv * 1000` (rejeitando valores fora da faixa da curva).
/// - `global_core_offset_mhz`: quando `current_mode == CoreMode::NvmlOffset`, e
///   incorporado (quantizado em `12.5 MHz`) em todos os pontos antes do achatamento;
///   quando `current_mode == CoreMode::NvApiVfCurve`, nunca e duplicado.
/// - Pontos com `voltage_uv < anchor.voltage_uv`: preservam o offset efetivo base
///   + edicoes existentes (validando monotonicidade com tolerancia de jitter sub-1 MHz).
/// - Ponto ancora e todos os pontos com `voltage_uv >= anchor.voltage_uv`: nivelados
///   em `f_cap_khz` (quantizado em `12.5 MHz` quando explicitado; ou frequencia efetiva
///   do ponto ancora quando `f_cap_khz == None`), retornando erro explicito se algum
///   ponto violar `[VF_POINT_OFFSET_MIN_KHZ, VF_POINT_OFFSET_MAX_KHZ]` ou monotonicidade.
pub fn flatten_from(
    points: &[VfPoint],
    existing_offsets_khz: &BTreeMap<u8, i32>,
    current_mode: CoreMode,
    global_core_offset_mhz: i32,
    v_cap_mv: u32,
    f_cap_khz: Option<u32>,
) -> Result<VfFlattenResult, VfCurveError> {
    flatten_from_with_step(
        points,
        existing_offsets_khz,
        current_mode,
        global_core_offset_mhz,
        v_cap_mv,
        f_cap_khz,
        VF_PASCAL_CLOCK_STEP_KHZ,
    )
}

struct FlattenContext<'a> {
    points: &'a [VfPoint],
    sorted: &'a [&'a VfPoint],
    anchor_pos: usize,
    existing_offsets_khz: &'a BTreeMap<u8, i32>,
    current_mode: CoreMode,
    global_core_offset_mhz: i32,
    f_cap_khz: Option<u32>,
    clock_step_khz: i32,
}

/// Variante de `flatten_from` parametrizada por `clock_step_khz`.
pub fn flatten_from_with_step(
    points: &[VfPoint],
    existing_offsets_khz: &BTreeMap<u8, i32>,
    current_mode: CoreMode,
    global_core_offset_mhz: i32,
    v_cap_mv: u32,
    f_cap_khz: Option<u32>,
    clock_step_khz: i32,
) -> Result<VfFlattenResult, VfCurveError> {
    let sorted = sorted_points_by_index(points)?;
    let anchor_pos = resolve_anchor_position(&sorted, v_cap_mv)?;
    flatten_from_anchor_pos(FlattenContext {
        points,
        sorted: &sorted,
        anchor_pos,
        existing_offsets_khz,
        current_mode,
        global_core_offset_mhz,
        f_cap_khz,
        clock_step_khz,
    })
}

/// Achatamento generico da curva V/F a partir de `v_cap_uv` (em microvolts),
/// preservando precisao sub-mV para pontos fracionarios (ex.: `893_750 uV`).
pub fn flatten_from_uv(
    points: &[VfPoint],
    existing_offsets_khz: &BTreeMap<u8, i32>,
    current_mode: CoreMode,
    global_core_offset_mhz: i32,
    v_cap_uv: u32,
    f_cap_khz: Option<u32>,
) -> Result<VfFlattenResult, VfCurveError> {
    flatten_from_uv_with_step(
        points,
        existing_offsets_khz,
        current_mode,
        global_core_offset_mhz,
        v_cap_uv,
        f_cap_khz,
        VF_PASCAL_CLOCK_STEP_KHZ,
    )
}

/// Variante de `flatten_from_uv` parametrizada por `clock_step_khz`.
pub fn flatten_from_uv_with_step(
    points: &[VfPoint],
    existing_offsets_khz: &BTreeMap<u8, i32>,
    current_mode: CoreMode,
    global_core_offset_mhz: i32,
    v_cap_uv: u32,
    f_cap_khz: Option<u32>,
    clock_step_khz: i32,
) -> Result<VfFlattenResult, VfCurveError> {
    let sorted = sorted_points_by_index(points)?;
    let anchor_pos = resolve_anchor_position_uv(&sorted, v_cap_uv)?;
    flatten_from_anchor_pos(FlattenContext {
        points,
        sorted: &sorted,
        anchor_pos,
        existing_offsets_khz,
        current_mode,
        global_core_offset_mhz,
        f_cap_khz,
        clock_step_khz,
    })
}

/// Achatamento generico da curva V/F usando a identidade exata do ponto ancora
/// (`anchor_index`), evitando ambiguidade quando multiplos pontos compartilham o
/// mesmo milivolt inteiro ou tensao fracionaria.
pub fn flatten_from_anchor(
    points: &[VfPoint],
    existing_offsets_khz: &BTreeMap<u8, i32>,
    current_mode: CoreMode,
    global_core_offset_mhz: i32,
    anchor_index: u8,
    f_cap_khz: Option<u32>,
) -> Result<VfFlattenResult, VfCurveError> {
    flatten_from_anchor_with_step(
        points,
        existing_offsets_khz,
        current_mode,
        global_core_offset_mhz,
        anchor_index,
        f_cap_khz,
        VF_PASCAL_CLOCK_STEP_KHZ,
    )
}

/// Variante de `flatten_from_anchor` parametrizada por `clock_step_khz`.
pub fn flatten_from_anchor_with_step(
    points: &[VfPoint],
    existing_offsets_khz: &BTreeMap<u8, i32>,
    current_mode: CoreMode,
    global_core_offset_mhz: i32,
    anchor_index: u8,
    f_cap_khz: Option<u32>,
    clock_step_khz: i32,
) -> Result<VfFlattenResult, VfCurveError> {
    let sorted = sorted_points_by_index(points)?;
    let anchor_pos = resolve_anchor_position_by_index(&sorted, anchor_index)?;
    flatten_from_anchor_pos(FlattenContext {
        points,
        sorted: &sorted,
        anchor_pos,
        existing_offsets_khz,
        current_mode,
        global_core_offset_mhz,
        f_cap_khz,
        clock_step_khz,
    })
}

fn flatten_from_anchor_pos(ctx: FlattenContext<'_>) -> Result<VfFlattenResult, VfCurveError> {
    let FlattenContext {
        points,
        sorted,
        anchor_pos,
        existing_offsets_khz,
        current_mode,
        global_core_offset_mhz,
        f_cap_khz,
        clock_step_khz,
    } = ctx;
    let anchor = sorted[anchor_pos];

    let (mut working_offsets, incorporated_global_offset_khz) =
        incorporate_global_core_offset_with_step(
            points,
            existing_offsets_khz,
            current_mode,
            global_core_offset_mhz,
            clock_step_khz,
        )?;

    // 1. Valida prefixo estritamente abaixo da ancora preservando offsets efetivos
    //    e aplicando apenas snap de jitter sub-1 MHz consistente com o daemon.
    let mut prev_prefix: Option<(u8, u32)> = None;
    for p in &sorted[..anchor_pos] {
        let mut off = working_offsets.get(&p.index).copied().unwrap_or(0);
        let mut eff = checked_effective_freq_khz(p, i64::from(off))?;

        if let Some((prev_index, prev_freq_khz)) = prev_prefix {
            if eff < prev_freq_khz {
                let deficit = prev_freq_khz - eff;
                if deficit <= VF_ROUNDING_SNAP_MAX_KHZ && working_offsets.contains_key(&p.index) {
                    let adjusted = i64::from(prev_freq_khz) - i64::from(p.base_freq_khz);
                    let _ = checked_effective_freq_khz(p, adjusted)?;
                    off = adjusted as i32;
                    eff = prev_freq_khz;
                    working_offsets.insert(p.index, off);
                } else {
                    return Err(VfCurveError::NonMonotonicCurve {
                        index: p.index,
                        prev_index,
                        prev_freq_khz,
                        freq_khz: eff,
                    });
                }
            }
        }
        prev_prefix = Some((p.index, eff));
    }

    // 2. Determina a frequencia alvo do plato (`cap_khz`).
    let mut cap_khz = match f_cap_khz {
        Some(0) => return Err(VfCurveError::InvalidTargetFreq),
        Some(raw_khz) => {
            let quantized = quantize_vf_khz(i64::from(raw_khz), clock_step_khz);
            if quantized <= 0 {
                return Err(VfCurveError::InvalidTargetFreq);
            }
            u32::try_from(quantized).map_err(|_| VfCurveError::InvalidTargetFreq)?
        }
        None => {
            let anchor_off = working_offsets.get(&anchor.index).copied().unwrap_or(0);
            checked_effective_freq_khz(anchor, i64::from(anchor_off))?
        }
    };

    if let Some((prev_index, prev_freq_khz)) = prev_prefix {
        if cap_khz < prev_freq_khz {
            if prev_freq_khz - cap_khz <= VF_ROUNDING_SNAP_MAX_KHZ {
                cap_khz = prev_freq_khz;
            } else {
                return Err(VfCurveError::NonMonotonicCurve {
                    index: anchor.index,
                    prev_index,
                    prev_freq_khz,
                    freq_khz: cap_khz,
                });
            }
        }
    }

    // 3. Monta o mapa final: preserva prefixo e nivela ancora + cauda em `cap_khz`.
    let mut result_offsets = BTreeMap::new();
    for p in &sorted[..anchor_pos] {
        let off = working_offsets.get(&p.index).copied().unwrap_or(0);
        if off != 0 || existing_offsets_khz.contains_key(&p.index) || p.offset_khz != 0 {
            result_offsets.insert(p.index, off);
        }
    }

    let tail = &sorted[anchor_pos..];
    for p in tail {
        let needed_off = i64::from(cap_khz) - i64::from(p.base_freq_khz);
        if !(i64::from(VF_POINT_OFFSET_MIN_KHZ)..=i64::from(VF_POINT_OFFSET_MAX_KHZ))
            .contains(&needed_off)
        {
            return Err(VfCurveError::TargetFreqUnreachable {
                index: p.index,
                requested_khz: cap_khz,
                base_freq_khz: p.base_freq_khz,
                min_reachable_khz: p
                    .base_freq_khz
                    .saturating_sub(VF_POINT_OFFSET_MIN_KHZ.unsigned_abs()),
                max_reachable_khz: p
                    .base_freq_khz
                    .saturating_add(VF_POINT_OFFSET_MAX_KHZ as u32),
            });
        }
        result_offsets.insert(p.index, needed_off as i32);
    }

    // 4. Autoverificacao usando a mesma regra canonica de normalizacao do daemon.
    let validated_offsets =
        normalize_and_stabilize_vf_offsets_with_step(points, &result_offsets, clock_step_khz)?;

    Ok(VfFlattenResult {
        point_offsets_khz: validated_offsets,
        anchor_index: anchor.index,
        anchor_voltage_uv: anchor.voltage_uv,
        cap_freq_khz: cap_khz,
        incorporated_global_offset_khz,
        flattened_point_count: tail.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_pascal_curve() -> Vec<VfPoint> {
        // Curva sintetica fiel ao dominio GP106 Pascal (800..=1050 mV, passo 25 mV)
        let rows = [
            (0u8, 800_000u32, 1_550_000u32),
            (1, 825_000, 1_600_000),
            (2, 850_000, 1_650_000),
            (3, 875_000, 1_700_000),
            (4, 900_000, 1_750_000),
            (5, 925_000, 1_800_000),
            (6, 950_000, 1_850_000),
            (7, 975_000, 1_900_000),
            (8, 1_000_000, 1_950_000),
            (9, 1_025_000, 2_000_000),
            (10, 1_050_000, 2_050_000),
        ];
        rows.into_iter()
            .map(|(index, voltage_uv, base_freq_khz)| VfPoint {
                index,
                voltage_uv,
                base_freq_khz,
                effective_freq_khz: base_freq_khz,
                offset_khz: 0,
            })
            .collect()
    }

    #[test]
    fn quantize_pascal_and_mhz_conversion_handle_steps_and_edges() {
        assert_eq!(quantize_pascal_khz(0), 0);
        assert_eq!(quantize_pascal_khz(150_000), 150_000);
        assert_eq!(quantize_pascal_khz(-100_000), -100_000);
        assert_eq!(quantize_pascal_khz(140_000), 137_500);
        assert_eq!(quantize_pascal_khz(-140_000), -137_500);
        assert_eq!(quantize_pascal_khz(6_250), 12_500);
        assert_eq!(quantize_pascal_khz(-6_250), -12_500);

        assert_eq!(mhz_to_pascal_khz(1850.0).unwrap(), 1_850_000);
        assert_eq!(mhz_to_pascal_khz(1987.5).unwrap(), 1_987_500);
        assert_eq!(mhz_to_pascal_khz(1905.0).unwrap(), 1_900_000);
        assert!(matches!(
            mhz_to_pascal_khz(0.0),
            Err(VfCurveError::InvalidTargetFreq)
        ));
        assert!(matches!(
            mhz_to_pascal_khz(-50.0),
            Err(VfCurveError::InvalidTargetFreq)
        ));
        assert!(matches!(
            mhz_to_pascal_khz(f64::NAN),
            Err(VfCurveError::InvalidTargetFreq)
        ));
    }

    #[test]
    fn flatten_from_900mv_as_common_case_with_zero_offset() {
        let curve = sample_pascal_curve();
        let res = flatten_from(&curve, &BTreeMap::new(), CoreMode::NvmlOffset, 0, 900, None)
            .expect("flatten em 900 mV deve funcionar como caso comum");

        assert_eq!(res.anchor_index, 4);
        assert_eq!(res.anchor_voltage_uv, 900_000);
        assert_eq!(res.cap_freq_khz, 1_750_000);
        assert_eq!(res.incorporated_global_offset_khz, 0);
        assert_eq!(res.flattened_point_count, 7);

        // Pontos < 900 mV permanecem stock (omitidos por serem 0)
        for idx in 0..4u8 {
            assert!(!res.point_offsets_khz.contains_key(&idx));
        }
        // Ancora e cauda nivelados exatamente em 1750 MHz
        for p in &curve[4..] {
            let off = res.point_offsets_khz[&p.index];
            assert_eq!(effective_vf_freq_khz(p.base_freq_khz, off), 1_750_000);
        }
    }

    #[test]
    fn flatten_from_arbitrary_pairs_875mv_1850mhz_and_950mv_1987_5mhz() {
        let curve = sample_pascal_curve();

        // Caso (875 mV, 1850 MHz) com OC global +150 MHz incorporado
        let res_a = flatten_from(
            &curve,
            &BTreeMap::new(),
            CoreMode::NvmlOffset,
            150,
            875,
            Some(mhz_to_pascal_khz(1850.0).unwrap()),
        )
        .expect("flatten em (875 mV, 1850 MHz) com +150 MHz");
        assert_eq!(res_a.anchor_index, 3);
        assert_eq!(res_a.cap_freq_khz, 1_850_000);
        assert_eq!(res_a.incorporated_global_offset_khz, 150_000);
        for p in &curve[..3] {
            assert_eq!(res_a.point_offsets_khz[&p.index], 150_000);
            assert_eq!(
                effective_vf_freq_khz(p.base_freq_khz, res_a.point_offsets_khz[&p.index]),
                p.base_freq_khz + 150_000
            );
        }
        for p in &curve[3..] {
            assert_eq!(
                effective_vf_freq_khz(p.base_freq_khz, res_a.point_offsets_khz[&p.index]),
                1_850_000
            );
        }

        // Caso (950 mV, 1987.5 MHz) com OC global +100 MHz incorporado
        let res_b = flatten_from(
            &curve,
            &BTreeMap::new(),
            CoreMode::NvmlOffset,
            100,
            950,
            Some(mhz_to_pascal_khz(1987.5).unwrap()),
        )
        .expect("flatten em (950 mV, 1987.5 MHz) com +100 MHz");
        assert_eq!(res_b.anchor_index, 6);
        assert_eq!(res_b.cap_freq_khz, 1_987_500);
        assert_eq!(res_b.incorporated_global_offset_khz, 100_000);
        for p in &curve[..6] {
            assert_eq!(res_b.point_offsets_khz[&p.index], 100_000);
        }
        for p in &curve[6..] {
            assert_eq!(
                effective_vf_freq_khz(p.base_freq_khz, res_b.point_offsets_khz[&p.index]),
                1_987_500
            );
        }
        assert_eq!(res_b.point_offsets_khz[&6], 137_500);
        assert_eq!(res_b.point_offsets_khz[&10], -62_500);
    }

    #[test]
    fn flatten_from_incorporates_positive_negative_and_zero_global_offsets() {
        let curve = sample_pascal_curve();

        // Positivo +150 MHz sem f_cap explicito -> preserva +150 MHz abaixo da ancora e ancora +150 MHz
        let pos = flatten_from(
            &curve,
            &BTreeMap::new(),
            CoreMode::NvmlOffset,
            150,
            900,
            None,
        )
        .expect("+150 MHz");
        assert_eq!(pos.incorporated_global_offset_khz, 150_000);
        assert_eq!(pos.cap_freq_khz, 1_900_000);
        assert_eq!(pos.point_offsets_khz[&0], 150_000);
        assert_eq!(pos.point_offsets_khz[&4], 150_000);
        assert_eq!(pos.point_offsets_khz[&10], -150_000);

        // Negativo -100 MHz sem f_cap explicito -> preserva -100 MHz abaixo da ancora e plato em base-100
        let neg = flatten_from(
            &curve,
            &BTreeMap::new(),
            CoreMode::NvmlOffset,
            -100,
            900,
            None,
        )
        .expect("-100 MHz");
        assert_eq!(neg.incorporated_global_offset_khz, -100_000);
        assert_eq!(neg.cap_freq_khz, 1_650_000);
        assert_eq!(neg.point_offsets_khz[&0], -100_000);
        assert_eq!(neg.point_offsets_khz[&4], -100_000);
        assert_eq!(neg.point_offsets_khz[&10], -400_000);

        // Zero MHz
        let zero = flatten_from(&curve, &BTreeMap::new(), CoreMode::NvmlOffset, 0, 900, None)
            .expect("0 MHz");
        assert_eq!(zero.incorporated_global_offset_khz, 0);
        assert_eq!(zero.cap_freq_khz, 1_750_000);
    }

    #[test]
    fn reflatten_in_nvapi_vf_curve_mode_never_double_counts_offset() {
        let mut curve = sample_pascal_curve();
        // Primeiro achatamento vindo de NvmlOffset (+150 MHz) em 925 mV
        let first = flatten_from(
            &curve,
            &BTreeMap::new(),
            CoreMode::NvmlOffset,
            150,
            925,
            None,
        )
        .expect("primeiro flatten");
        assert_eq!(first.point_offsets_khz[&0], 150_000);
        assert_eq!(first.cap_freq_khz, 1_950_000);

        // Simula curva ja ativa no hardware em modo NvApiVfCurve
        for p in &mut curve {
            let off = first.point_offsets_khz.get(&p.index).copied().unwrap_or(0);
            p.offset_khz = off;
            p.effective_freq_khz = effective_vf_freq_khz(p.base_freq_khz, off);
        }

        // Re-achatamento em 875 mV ja em NvApiVfCurve (mesmo se chamador passasse global != 0, nao duplica)
        let second = flatten_from(
            &curve,
            &first.point_offsets_khz,
            CoreMode::NvApiVfCurve,
            150,
            875,
            None,
        )
        .expect("re-flatten em NvApiVfCurve");

        assert_eq!(second.incorporated_global_offset_khz, 0);
        assert_eq!(
            second.point_offsets_khz[&0], 150_000,
            "nao pode duplicar para +300 MHz"
        );
        assert_eq!(second.point_offsets_khz[&2], 150_000);
        assert_eq!(second.cap_freq_khz, 1_850_000);
        assert_eq!(second.point_offsets_khz[&3], 150_000);
        assert_eq!(second.point_offsets_khz[&10], -200_000);
    }

    #[test]
    fn flatten_from_handles_v_cap_between_points_and_out_of_range() {
        let curve = sample_pascal_curve();

        // 885 mV fica entre 875 mV (#3) e 900 mV (#4) -> snap deterministico para #4 (900 mV)
        let snapped = flatten_from(&curve, &BTreeMap::new(), CoreMode::NvmlOffset, 0, 885, None)
            .expect("v_cap entre dois pontos deve fazer snap deterministico");
        assert_eq!(snapped.anchor_index, 4);
        assert_eq!(snapped.anchor_voltage_uv, 900_000);

        // Abaixo do minimo (800 mV) -> erro explicito
        let low = flatten_from(&curve, &BTreeMap::new(), CoreMode::NvmlOffset, 0, 750, None);
        assert!(matches!(
            low,
            Err(VfCurveError::VoltageCapOutOfRange {
                v_cap_uv: 750_000,
                min_mv: 800,
                max_mv: 1050,
            })
        ));

        // Acima do maximo (1050 mV) -> erro explicito
        let high = flatten_from(
            &curve,
            &BTreeMap::new(),
            CoreMode::NvmlOffset,
            0,
            1100,
            None,
        );
        assert!(matches!(
            high,
            Err(VfCurveError::VoltageCapOutOfRange {
                v_cap_uv: 1_100_000,
                min_mv: 800,
                max_mv: 1050,
            })
        ));
    }

    #[test]
    fn flatten_from_rejects_empty_curve_unreachable_f_cap_and_non_monotonic_cap() {
        // Curva vazia
        assert!(matches!(
            flatten_from(&[], &BTreeMap::new(), CoreMode::NvmlOffset, 0, 900, None),
            Err(VfCurveError::EmptyCurve)
        ));

        let curve = sample_pascal_curve();

        // f_cap muito alto (2200 MHz no ponto #4 base 1750 MHz exigiria +450 MHz > +300 MHz max)
        let too_high = flatten_from(
            &curve,
            &BTreeMap::new(),
            CoreMode::NvmlOffset,
            0,
            900,
            Some(2_200_000),
        );
        assert!(matches!(
            too_high,
            Err(VfCurveError::TargetFreqUnreachable { index: 4, .. })
        ));

        // f_cap muito baixo (1500 MHz no ponto #10 base 2050 MHz exigiria -550 MHz < -500 MHz min)
        let too_low = flatten_from(
            &curve,
            &BTreeMap::new(),
            CoreMode::NvmlOffset,
            0,
            800,
            Some(1_500_000),
        );
        assert!(matches!(
            too_low,
            Err(VfCurveError::TargetFreqUnreachable { index: 10, .. })
        ));

        // Offset global fora da faixa permitida por ponto (+350 MHz > +300 MHz)
        let bad_global = flatten_from(
            &curve,
            &BTreeMap::new(),
            CoreMode::NvmlOffset,
            350,
            900,
            None,
        );
        assert!(matches!(
            bad_global,
            Err(VfCurveError::GlobalOffsetOutOfRange {
                global_offset_mhz: 350,
                ..
            })
        ));

        // f_cap abaixo da frequencia do ponto imediatamente anterior a ancora -> erro de monotonia
        let below_prefix = flatten_from(
            &curve,
            &BTreeMap::new(),
            CoreMode::NvmlOffset,
            150,
            900,
            Some(1_800_000), // #3 (875 mV) esta em 1700 + 150 = 1850 MHz > 1800 MHz
        );
        assert!(matches!(
            below_prefix,
            Err(VfCurveError::NonMonotonicCurve {
                index: 4,
                prev_index: 3,
                prev_freq_khz: 1_850_000,
                freq_khz: 1_800_000,
            })
        ));
    }

    #[test]
    fn flatten_from_anchor_rejects_large_drop_without_explicit_cap() {
        let curve = vec![
            VfPoint {
                index: 0,
                voltage_uv: 800_000,
                base_freq_khz: 1_600_000,
                effective_freq_khz: 1_600_000,
                offset_khz: 0,
            },
            VfPoint {
                index: 1,
                voltage_uv: 825_000,
                base_freq_khz: 1_500_000,
                effective_freq_khz: 1_500_000,
                offset_khz: 0,
            },
        ];

        assert!(matches!(
            flatten_from_anchor(&curve, &BTreeMap::new(), CoreMode::NvmlOffset, 0, 1, None,),
            Err(VfCurveError::NonMonotonicCurve {
                index: 1,
                prev_index: 0,
                prev_freq_khz: 1_600_000,
                freq_khz: 1_500_000,
            })
        ));
    }

    #[test]
    fn reachable_cap_range_and_daemon_normalization_stay_consistent() {
        let curve = sample_pascal_curve();
        let (min_cap, max_cap) = reachable_vf_cap_range_khz(&curve, 875).unwrap();
        // #10 base 2050 - 500 = 1550 MHz; #3 base 1700 + 300 = 2000 MHz
        assert_eq!(min_cap, 1_550_000);
        assert_eq!(max_cap, 2_000_000);

        let flattened = flatten_from(
            &curve,
            &BTreeMap::new(),
            CoreMode::NvmlOffset,
            150,
            875,
            Some(1_850_000),
        )
        .unwrap();
        let normalized =
            normalize_and_stabilize_vf_offsets(&curve, &flattened.point_offsets_khz).unwrap();
        assert_eq!(normalized, flattened.point_offsets_khz);
    }

    #[test]
    fn flatten_from_uv_and_anchor_preserve_fractional_mv_and_same_mv_identity() {
        let fractional_curve = vec![
            VfPoint {
                index: 43,
                voltage_uv: 887_500,
                base_freq_khz: 1_645_500,
                effective_freq_khz: 1_645_500,
                offset_khz: 0,
            },
            VfPoint {
                index: 44,
                voltage_uv: 893_750,
                base_freq_khz: 1_658_500,
                effective_freq_khz: 1_658_500,
                offset_khz: 0,
            },
            VfPoint {
                index: 45,
                voltage_uv: 900_000,
                base_freq_khz: 1_683_500,
                effective_freq_khz: 1_683_500,
                offset_khz: 0,
            },
        ];

        let anchor = find_vf_anchor_point_uv(&fractional_curve, 893_750).unwrap();
        assert_eq!(anchor.index, 44);
        assert_eq!(anchor.voltage_uv, 893_750);

        let uv_res = flatten_from_uv(
            &fractional_curve,
            &BTreeMap::new(),
            CoreMode::NvmlOffset,
            0,
            893_750,
            None,
        )
        .unwrap();
        assert_eq!(uv_res.anchor_index, 44);
        assert_eq!(uv_res.anchor_voltage_uv, 893_750);
        assert_eq!(uv_res.cap_freq_khz, 1_658_500);
        assert_eq!(uv_res.point_offsets_khz.get(&44), Some(&0));
        assert_eq!(uv_res.point_offsets_khz.get(&45), Some(&-25_000));

        // Dois pontos com a mesma tensao fracionaria: flatten_from_anchor retem identidade exata
        let same_mv_curve = vec![
            VfPoint {
                index: 20,
                voltage_uv: 893_500,
                base_freq_khz: 1_650_000,
                effective_freq_khz: 1_650_000,
                offset_khz: 0,
            },
            VfPoint {
                index: 21,
                voltage_uv: 893_500,
                base_freq_khz: 1_662_500,
                effective_freq_khz: 1_662_500,
                offset_khz: 0,
            },
            VfPoint {
                index: 22,
                voltage_uv: 900_000,
                base_freq_khz: 1_687_500,
                effective_freq_khz: 1_687_500,
                offset_khz: 0,
            },
        ];
        let anchor_res = flatten_from_anchor(
            &same_mv_curve,
            &BTreeMap::new(),
            CoreMode::NvmlOffset,
            0,
            21,
            None,
        )
        .unwrap();
        assert_eq!(anchor_res.anchor_index, 21);
        assert_eq!(anchor_res.cap_freq_khz, 1_662_500);
        assert!(!anchor_res.point_offsets_khz.contains_key(&20));
        assert_eq!(anchor_res.point_offsets_khz.get(&21), Some(&0));
        assert_eq!(anchor_res.point_offsets_khz.get(&22), Some(&-25_000));

        let (min_khz, max_khz) = reachable_vf_cap_range_for_anchor_khz(&same_mv_curve, 21).unwrap();
        assert_eq!(min_khz, 1_187_500);
        assert_eq!(max_khz, 1_962_500);

        assert!(matches!(
            flatten_from_anchor(
                &same_mv_curve,
                &BTreeMap::new(),
                CoreMode::NvmlOffset,
                0,
                99,
                None,
            ),
            Err(VfCurveError::AnchorPointNotFound { index: 99 })
        ));
    }

    #[test]
    fn voltage_cap_out_of_range_preserves_uv_precision_and_distinguishes_fractional_mv() {
        let curve = vec![
            VfPoint {
                index: 0,
                voltage_uv: 800_000,
                base_freq_khz: 1_550_000,
                effective_freq_khz: 1_550_000,
                offset_khz: 0,
            },
            VfPoint {
                index: 1,
                voltage_uv: 890_000,
                base_freq_khz: 1_730_000,
                effective_freq_khz: 1_730_000,
                offset_khz: 0,
            },
        ];

        let err_int = find_vf_anchor_point_uv(&curve, 900_000).unwrap_err();
        let err_frac = find_vf_anchor_point_uv(&curve, 900_500).unwrap_err();

        assert_eq!(
            err_int,
            VfCurveError::VoltageCapOutOfRange {
                v_cap_uv: 900_000,
                min_mv: 800,
                max_mv: 890,
            }
        );
        assert_eq!(
            err_frac,
            VfCurveError::VoltageCapOutOfRange {
                v_cap_uv: 900_500,
                min_mv: 800,
                max_mv: 890,
            }
        );

        let msg_int = err_int.to_string();
        let msg_frac = err_frac.to_string();
        assert_ne!(msg_int, msg_frac);
        assert!(
            msg_int.contains("(900 mV)"),
            "valor inteiro nao deve ter .0: {msg_int}"
        );
        assert!(
            !msg_int.contains("900.0"),
            "valor inteiro nao deve conter 900.0: {msg_int}"
        );
        assert!(
            msg_frac.contains("(900.5 mV)"),
            "valor fracionario deve preservar .5: {msg_frac}"
        );

        // Limite exato 900 mV: 900_500 uV fica acima do teto e exibe 900.5 mV em vez de 900 mV
        let curve_up_to_900 = vec![
            VfPoint {
                index: 0,
                voltage_uv: 800_000,
                base_freq_khz: 1_550_000,
                effective_freq_khz: 1_550_000,
                offset_khz: 0,
            },
            VfPoint {
                index: 1,
                voltage_uv: 900_000,
                base_freq_khz: 1_750_000,
                effective_freq_khz: 1_750_000,
                offset_khz: 0,
            },
        ];
        let err_above_900 = find_vf_anchor_point_uv(&curve_up_to_900, 900_500).unwrap_err();
        assert!(err_above_900.to_string().contains("(900.5 mV)"));
        assert_eq!(format_vf_voltage_mv(893_750), "893.75");
        assert_eq!(format_vf_voltage_mv(900_000), "900");
    }

    #[test]
    fn stabilize_vf_flatline_trims_warm_prefix_boundary_above_cap() {
        // Reproduz o caso real observado em GTX 1060 quente (>= 55 C):
        // idx 43..44 tem offset constante +212.5 MHz (prefixo), idx 45..50 formam a cauda
        // achatada; apos drift termico, idx 50 cai para 1870 MHz enquanto idx 44 fica em 1883 MHz.
        let points = vec![
            VfPoint {
                index: 43,
                voltage_uv: 881_250,
                base_freq_khz: 1_658_000,
                effective_freq_khz: 1_658_000,
                offset_khz: 0,
            },
            VfPoint {
                index: 44,
                voltage_uv: 893_750,
                base_freq_khz: 1_670_500,
                effective_freq_khz: 1_670_500,
                offset_khz: 0,
            },
            VfPoint {
                index: 45,
                voltage_uv: 900_000,
                base_freq_khz: 1_683_000,
                effective_freq_khz: 1_683_000,
                offset_khz: 0,
            },
            VfPoint {
                index: 46,
                voltage_uv: 912_500,
                base_freq_khz: 1_695_500,
                effective_freq_khz: 1_695_500,
                offset_khz: 0,
            },
            VfPoint {
                index: 47,
                voltage_uv: 925_000,
                base_freq_khz: 1_721_000,
                effective_freq_khz: 1_721_000,
                offset_khz: 0,
            },
            VfPoint {
                index: 48,
                voltage_uv: 937_500,
                base_freq_khz: 1_746_000,
                effective_freq_khz: 1_746_000,
                offset_khz: 0,
            },
            VfPoint {
                index: 49,
                voltage_uv: 950_000,
                base_freq_khz: 1_898_000,
                effective_freq_khz: 1_898_000,
                offset_khz: 0,
            },
        ];

        let mut offsets = BTreeMap::new();
        offsets.insert(43, 212_500); // 1_870_500 kHz -> 500 kHz acima do cap (1_870_000)
        offsets.insert(44, 212_500); // 1_883_000 kHz -> 13 MHz acima do cap
        offsets.insert(45, 212_500); // 1_895_500 kHz (ancora da cauda)
        offsets.insert(46, 200_000); // 1_895_500 kHz
        offsets.insert(47, 174_500); // 1_895_500 kHz
        offsets.insert(48, 149_500); // 1_895_500 kHz
        offsets.insert(49, -28_000); // 1_870_000 kHz (cap termico)

        let stabilized = stabilize_vf_flatline_for_temp_drift(&points, &offsets)
            .expect("deve estabilizar o plato e o prefixo excedente");
        assert_eq!(stabilized.cap_khz, 1_870_000);
        assert_eq!(stabilized.start_index, 43);
        assert_eq!(
            effective_vf_freq_khz(1_670_500, stabilized.offsets[&44]),
            1_870_000
        );
        assert_eq!(
            effective_vf_freq_khz(1_683_000, stabilized.offsets[&45]),
            1_870_000
        );

        let normalized = normalize_and_stabilize_vf_offsets(&points, &offsets)
            .expect("curva estabilizada deve passar na validacao de monotonia");
        for pt in &points {
            assert!(
                effective_vf_freq_khz(pt.base_freq_khz, normalized[&pt.index]) <= 1_870_000,
                "ponto #{} excedeu o cap estabilizado",
                pt.index
            );
        }
    }

    fn sample_turing_ada_curve() -> Vec<VfPoint> {
        // Curva sintetica Turing/Ampere/Ada (divisor 1x, bins de 15.0 MHz = 15_000 kHz)
        (0u8..12)
            .map(|idx| {
                let base = 1_800_000 + u32::from(idx) * 15_000;
                VfPoint {
                    index: idx,
                    voltage_uv: 800_000 + u32::from(idx) * 25_000,
                    base_freq_khz: base,
                    offset_khz: 0,
                    effective_freq_khz: base,
                }
            })
            .collect()
    }

    #[test]
    fn architecture_aware_step_quantizes_and_infers_pascal_12_5mhz_and_turing_15mhz() {
        assert_eq!(vf_clock_step_for_divisor(2), VF_PASCAL_CLOCK_STEP_KHZ);
        assert_eq!(vf_clock_step_for_divisor(1), VF_TURING_PLUS_CLOCK_STEP_KHZ);
        assert_eq!(format_vf_clock_step_mhz(12_500), "12.5");
        assert_eq!(format_vf_clock_step_mhz(15_000), "15.0");

        // Quantizacao em 15 MHz (Turing/Ampere/Ada)
        assert_eq!(quantize_vf_khz(150_000, 15_000), 150_000);
        assert_eq!(quantize_vf_khz(140_000, 15_000), 135_000);
        assert_eq!(quantize_vf_khz(-140_000, 15_000), -135_000);
        assert_eq!(quantize_vf_khz(7_500, 15_000), 15_000);
        assert_eq!(quantize_vf_khz(-7_500, 15_000), -15_000);
        assert_eq!(mhz_to_vf_khz(2_505.0, 15_000).unwrap(), 2_505_000);
        assert_eq!(mhz_to_vf_khz(2_510.0, 15_000).unwrap(), 2_505_000);
        assert_eq!(mhz_to_vf_khz(2_513.0, 15_000).unwrap(), 2_520_000);

        // Inferencia por divisor explicito e por mediana dos bins da curva
        let turing = sample_turing_ada_curve();
        assert_eq!(infer_vf_clock_step_khz(&turing, Some(1)), 15_000);
        assert_eq!(infer_vf_clock_step_khz(&turing, None), 15_000);

        let pascal_12_5: Vec<VfPoint> = (0u8..10)
            .map(|idx| {
                let base = 1_500_000 + u32::from(idx) * 12_500;
                VfPoint {
                    index: idx,
                    voltage_uv: 800_000 + u32::from(idx) * 12_500,
                    base_freq_khz: base,
                    offset_khz: 0,
                    effective_freq_khz: base,
                }
            })
            .collect();
        assert_eq!(infer_vf_clock_step_khz(&pascal_12_5, Some(2)), 12_500);
        assert_eq!(infer_vf_clock_step_khz(&pascal_12_5, None), 12_500);

        // Flatten em curva 15 MHz incorpora +100 MHz -> +105 MHz (multiplo de 15 MHz) e nivela plato em 2010 MHz
        let res = flatten_from_with_step(
            &turing,
            &BTreeMap::new(),
            CoreMode::NvmlOffset,
            100,
            900,
            Some(2_012_000),
            VF_TURING_PLUS_CLOCK_STEP_KHZ,
        )
        .unwrap();
        assert_eq!(res.incorporated_global_offset_khz, 105_000);
        assert_eq!(res.cap_freq_khz, 2_010_000);
        assert_eq!(res.anchor_index, 4);
        assert_eq!(res.point_offsets_khz[&0], 105_000);
        assert_eq!(
            effective_vf_freq_khz(turing[11].base_freq_khz, res.point_offsets_khz[&11]),
            2_010_000
        );
    }

    #[test]
    fn stabilize_vf_flatline_with_15mhz_step_accepts_60mhz_4bin_drift_rejected_by_pascal() {
        let turing = sample_turing_ada_curve();
        // Plato achatado nos pontos 5..=11 onde o ponto final sofreu drift de 60 MHz (4 bins de 15 MHz)
        let mut offsets = BTreeMap::new();
        for p in &turing[..5] {
            offsets.insert(p.index, 0);
        }
        // Plato alvo nominal 2_040_000 kHz em 5..=10, e ponto 11 caiu 60 MHz (1_980_000 kHz)
        for p in &turing[5..11] {
            offsets.insert(p.index, 2_040_000i32 - p.base_freq_khz as i32);
        }
        offsets.insert(11, 1_980_000i32 - turing[11].base_freq_khz as i32);

        // Passo Pascal (12.5 MHz -> max drift 50 MHz) rejeita 60 MHz de amplitude
        assert!(stabilize_vf_flatline_for_temp_drift_with_step(
            &turing,
            &offsets,
            VF_PASCAL_CLOCK_STEP_KHZ
        )
        .is_none());

        // Passo Turing+ (15.0 MHz -> max drift 60 MHz) estabiliza o plato com sucesso
        let stab = stabilize_vf_flatline_for_temp_drift_with_step(
            &turing,
            &offsets,
            VF_TURING_PLUS_CLOCK_STEP_KHZ,
        )
        .expect("passo 15 MHz deve estabilizar drift de 4 bins (60 MHz)");
        assert_eq!(stab.cap_khz, 1_980_000);
        assert!(normalize_and_stabilize_vf_offsets_with_step(
            &turing,
            &offsets,
            VF_TURING_PLUS_CLOCK_STEP_KHZ
        )
        .is_ok());
    }
}
