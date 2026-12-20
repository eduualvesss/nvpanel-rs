//! Gerador leve de perfis ICC v2.4 (RGB Display) em Rust puro com tag `vcgt`
//! para calibracao de brilho, contraste e gama por canal R/G/B no KWin 6.

use nvpanel_core::{validate_output_name, ColorCalibration, ColorProfileTarget, CoreError};
use std::ffi::OsStr;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use thiserror::Error;
use tracing::warn;

const ICC_HEADER_LEN: usize = 128;
const ICC_VERSION_2_4: u32 = 0x0240_0000;
const D50_X_FIXED: i32 = 0x0000_F6D6;
const D50_Y_FIXED: i32 = 0x0001_0000;
const D50_Z_FIXED: i32 = 0x0000_D32D;

const WTPT_D50: (f64, f64, f64) = (0.96420288, 1.0, 0.82490540);
// Primarias sRGB adaptadas para D50 via matriz Bradford (alinhadas ao liblcms2 `cmsCreate_sRGBProfile`).
const SRGB_R_XYZ_D50: (f64, f64, f64) = (0.43603516, 0.22248840, 0.01391602);
const SRGB_G_XYZ_D50: (f64, f64, f64) = (0.38511658, 0.71690369, 0.09706116);
const SRGB_B_XYZ_D50: (f64, f64, f64) = (0.14305115, 0.06060791, 0.71391296);
// Matriz de adaptacao cromatica Bradford D65 -> D50 (tag `chad`, `sf32` 3x3 row-major).
const BRADFORD_D65_TO_D50: [f64; 9] = [
    1.04788208,
    0.02291870,
    -0.05021667,
    0.02958679,
    0.99047852,
    -0.01707458,
    -0.00924683,
    0.01507568,
    0.75167847,
];

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Error)]
pub enum IccError {
    #[error(transparent)]
    Core(#[from] CoreError),
    #[error("caminho de destino ICC invalido ou inseguro: {0}")]
    UnsafePath(String),
    #[error("nenhum diretorio privado de usuario disponivel (XDG_DATA_HOME, HOME e XDG_RUNTIME_DIR ausentes)")]
    NoPrivateDir,
    #[error("falha de E/S ao gravar perfil ICC em '{path}': {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
}

/// Gera um perfil ICC v2.4 RGB Display valido em memoria contendo cabecalho D50,
/// tag `chad` (Bradford D65->D50), matriz sRGB adaptada para D50, curvas EOTF sRGB
/// (`rTRC`/`gTRC`/`bTRC`) e tabela `vcgt` (3 canais x 256 entradas u16 big-endian).
pub fn build_calibration_icc(
    output_name: &str,
    calibration: &ColorCalibration,
) -> Result<Vec<u8>, IccError> {
    validate_output_name(output_name)?;
    calibration.validate()?;

    let desc_data = build_text_description_tag(&format!("nvpanel-rs Calibration ({output_name})"));
    let cprt_data = build_text_tag("nvpanel-rs MIT");
    let wtpt_data = build_xyz_tag(WTPT_D50);
    let chad_data = build_sf32_matrix_tag(&BRADFORD_D65_TO_D50);
    let rxyz_data = build_xyz_tag(SRGB_R_XYZ_D50);
    let gxyz_data = build_xyz_tag(SRGB_G_XYZ_D50);
    let bxyz_data = build_xyz_tag(SRGB_B_XYZ_D50);
    let srgb_trc = build_srgb_trc_tag();
    let vcgt_data = build_vcgt_tag(calibration);

    let tags: [([u8; 4], Vec<u8>); 11] = [
        (*b"desc", desc_data),
        (*b"cprt", cprt_data),
        (*b"wtpt", wtpt_data),
        (*b"chad", chad_data),
        (*b"rXYZ", rxyz_data),
        (*b"gXYZ", gxyz_data),
        (*b"bXYZ", bxyz_data),
        (*b"rTRC", srgb_trc.clone()),
        (*b"gTRC", srgb_trc.clone()),
        (*b"bTRC", srgb_trc),
        (*b"vcgt", vcgt_data),
    ];

    let tag_count = tags.len() as u32;
    let tag_table_len = 4 + tags.len() * 12;
    let mut data_offset = align_up_4(ICC_HEADER_LEN + tag_table_len);

    let mut entries: Vec<([u8; 4], u32, u32)> = Vec::with_capacity(tags.len());
    for (sig, data) in &tags {
        let size = data.len() as u32;
        entries.push((*sig, data_offset as u32, size));
        data_offset = align_up_4(data_offset + data.len());
    }

    let total_size = data_offset;
    let mut profile = Vec::with_capacity(total_size);

    // Cabecalho ICC de 128 bytes big-endian
    profile.extend_from_slice(&(total_size as u32).to_be_bytes()); // 0..4: profile size
    profile.extend_from_slice(&0u32.to_be_bytes()); // 4..8: preferred CMM
    profile.extend_from_slice(&ICC_VERSION_2_4.to_be_bytes()); // 8..12: version 2.4.0
    profile.extend_from_slice(b"mntr"); // 12..16: display device class
    profile.extend_from_slice(b"RGB "); // 16..20: color space
    profile.extend_from_slice(b"XYZ "); // 20..24: PCS
    for part in [2026u16, 1, 1, 0, 0, 0] {
        profile.extend_from_slice(&part.to_be_bytes()); // 24..36: date/time
    }
    profile.extend_from_slice(b"acsp"); // 36..40: signature
    profile.extend_from_slice(&0u32.to_be_bytes()); // 40..44: primary platform
    profile.extend_from_slice(&0u32.to_be_bytes()); // 44..48: flags
    profile.extend_from_slice(b"NVPN"); // 48..52: device manufacturer
    profile.extend_from_slice(&0u32.to_be_bytes()); // 52..56: device model
    profile.extend_from_slice(&0u64.to_be_bytes()); // 56..64: device attributes
    profile.extend_from_slice(&0u32.to_be_bytes()); // 64..68: rendering intent (Perceptual)
    profile.extend_from_slice(&D50_X_FIXED.to_be_bytes()); // 68..72: PCS illuminant X
    profile.extend_from_slice(&D50_Y_FIXED.to_be_bytes()); // 72..76: PCS illuminant Y
    profile.extend_from_slice(&D50_Z_FIXED.to_be_bytes()); // 76..80: PCS illuminant Z
    profile.extend_from_slice(b"NVPN"); // 80..84: profile creator
    profile.resize(ICC_HEADER_LEN, 0); // 84..128: profile ID + reserved
    debug_assert_eq!(profile.len(), ICC_HEADER_LEN);

    // Tabela de tags
    profile.extend_from_slice(&tag_count.to_be_bytes());
    for (sig, offset, size) in &entries {
        profile.extend_from_slice(sig);
        profile.extend_from_slice(&offset.to_be_bytes());
        profile.extend_from_slice(&size.to_be_bytes());
    }
    pad_to_4(&mut profile);

    // Blocos de dados de cada tag com alinhamento de 4 bytes
    for ((_, data), (_, expected_offset, _)) in tags.into_iter().zip(entries.iter()) {
        debug_assert_eq!(profile.len(), *expected_offset as usize);
        profile.extend_from_slice(&data);
        pad_to_4(&mut profile);
    }

    debug_assert_eq!(profile.len(), total_size);
    Ok(profile)
}

fn align_up_4(len: usize) -> usize {
    (len + 3) & !3
}

fn pad_to_4(buf: &mut Vec<u8>) {
    let target = align_up_4(buf.len());
    buf.resize(target, 0);
}

fn f64_to_s15fixed16(value: f64) -> i32 {
    (value * 65536.0).round() as i32
}

fn build_xyz_tag((x, y, z): (f64, f64, f64)) -> Vec<u8> {
    let mut out = Vec::with_capacity(20);
    out.extend_from_slice(b"XYZ ");
    out.extend_from_slice(&0u32.to_be_bytes());
    out.extend_from_slice(&f64_to_s15fixed16(x).to_be_bytes());
    out.extend_from_slice(&f64_to_s15fixed16(y).to_be_bytes());
    out.extend_from_slice(&f64_to_s15fixed16(z).to_be_bytes());
    out
}

fn build_sf32_matrix_tag(matrix: &[f64; 9]) -> Vec<u8> {
    let mut out = Vec::with_capacity(44);
    out.extend_from_slice(b"sf32");
    out.extend_from_slice(&0u32.to_be_bytes());
    for &val in matrix {
        out.extend_from_slice(&f64_to_s15fixed16(val).to_be_bytes());
    }
    out
}

fn build_text_tag(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + text.len() + 1);
    out.extend_from_slice(b"text");
    out.extend_from_slice(&0u32.to_be_bytes());
    out.extend_from_slice(text.as_bytes());
    out.push(0);
    out
}

fn build_text_description_tag(desc: &str) -> Vec<u8> {
    let ascii_count = (desc.len() + 1) as u32;
    let mut out = Vec::with_capacity(90 + desc.len() + 1);
    out.extend_from_slice(b"desc");
    out.extend_from_slice(&0u32.to_be_bytes());
    out.extend_from_slice(&ascii_count.to_be_bytes());
    out.extend_from_slice(desc.as_bytes());
    out.push(0);
    out.extend_from_slice(&0u32.to_be_bytes()); // Unicode language code
    out.extend_from_slice(&0u32.to_be_bytes()); // Unicode count
    out.extend_from_slice(&0u16.to_be_bytes()); // ScriptCode code
    out.push(0); // ScriptCode count
    out.resize(out.len() + 67, 0); // ScriptCode 67-byte description
    out
}

fn build_srgb_trc_tag() -> Vec<u8> {
    let mut out = Vec::with_capacity(12 + 256 * 2);
    out.extend_from_slice(b"curv");
    out.extend_from_slice(&0u32.to_be_bytes());
    out.extend_from_slice(&256u32.to_be_bytes());

    for i in 0..256u32 {
        let x = f64::from(i) / 255.0;
        let y = if x <= 0.04045 {
            x / 12.92
        } else {
            ((x + 0.055) / 1.055).powf(2.4)
        };
        let entry = (y.clamp(0.0, 1.0) * 65535.0).round() as u16;
        out.extend_from_slice(&entry.to_be_bytes());
    }

    out
}

fn build_vcgt_tag(calibration: &ColorCalibration) -> Vec<u8> {
    let brightness = f64::from(calibration.brightness_milli) / 1000.0;
    let contrast = f64::from(calibration.contrast_milli) / 1000.0;
    let gammas = [
        f64::from(calibration.gamma_r_milli) / 1000.0,
        f64::from(calibration.gamma_g_milli) / 1000.0,
        f64::from(calibration.gamma_b_milli) / 1000.0,
    ];

    let mut out = Vec::with_capacity(18 + 3 * 256 * 2);
    out.extend_from_slice(b"vcgt");
    out.extend_from_slice(&0u32.to_be_bytes()); // reserved
    out.extend_from_slice(&0u32.to_be_bytes()); // table type 0 (table-based)
    out.extend_from_slice(&3u16.to_be_bytes()); // channels: R, G, B
    out.extend_from_slice(&256u16.to_be_bytes()); // entries per channel
    out.extend_from_slice(&2u16.to_be_bytes()); // entry size: 2 bytes (u16)

    for gamma in gammas {
        let inv_gamma = 1.0 / gamma;
        for i in 0..256u32 {
            let x = f64::from(i) / 255.0;
            let adjusted = ((x - 0.5) * contrast + 0.5 + brightness).clamp(0.0, 1.0);
            let curved = adjusted.powf(inv_gamma).clamp(0.0, 1.0);
            let entry = (curved * 65535.0).round() as u16;
            out.extend_from_slice(&entry.to_be_bytes());
        }
    }

    out
}

/// Repositorio de perfis ICC gerados localmente em `$XDG_DATA_HOME/nvpanel/icc`.
#[derive(Debug, Clone)]
pub struct IccStore {
    base_dir: PathBuf,
}

impl IccStore {
    pub fn new(base_dir: PathBuf) -> Self {
        Self { base_dir }
    }

    pub fn default_dir() -> Result<PathBuf, IccError> {
        let xdg = std::env::var_os("XDG_DATA_HOME");
        let home = std::env::var_os("HOME");
        let runtime = std::env::var_os("XDG_RUNTIME_DIR");
        resolve_icc_dir_from_env(xdg.as_deref(), home.as_deref(), runtime.as_deref())
    }

    pub fn base_dir(&self) -> &Path {
        &self.base_dir
    }

    /// Calcula hash FNV-1a de 32 bits deterministico sobre os parametros de calibracao
    /// para versionar o nome do arquivo ICC e forcar reload no KWin 6.
    pub fn calibration_hash8(calibration: &ColorCalibration) -> String {
        let mut hash: u32 = 0x811c_9dc5;
        let feed = |h: &mut u32, bytes: &[u8]| {
            for &b in bytes {
                *h ^= u32::from(b);
                *h = h.wrapping_mul(0x0100_0193);
            }
        };
        feed(&mut hash, &calibration.brightness_milli.to_le_bytes());
        feed(&mut hash, &calibration.contrast_milli.to_le_bytes());
        feed(&mut hash, &calibration.gamma_r_milli.to_le_bytes());
        feed(&mut hash, &calibration.gamma_g_milli.to_le_bytes());
        feed(&mut hash, &calibration.gamma_b_milli.to_le_bytes());
        format!("{hash:08x}")
    }

    /// Gera e grava atomicamente `<output_name>_<sdr|hdr>_<hash8>.icc` dentro do diretorio base.
    pub fn write_calibration_profile(
        &self,
        output_name: &str,
        target: ColorProfileTarget,
        calibration: &ColorCalibration,
    ) -> Result<PathBuf, IccError> {
        validate_output_name(output_name)?;
        calibration.validate()?;

        let suffix = match target {
            ColorProfileTarget::Sdr => "sdr",
            ColorProfileTarget::Hdr => "hdr",
        };
        let hash8 = Self::calibration_hash8(calibration);
        let file_name = format!("{output_name}_{suffix}_{hash8}.icc");
        if file_name.contains("..")
            || file_name.contains('/')
            || file_name.contains('\\')
            || file_name.contains('\0')
        {
            return Err(IccError::UnsafePath(file_name));
        }

        if !self.base_dir.is_absolute()
            || self
                .base_dir
                .components()
                .any(|c| matches!(c, Component::ParentDir))
        {
            return Err(IccError::UnsafePath(self.base_dir.display().to_string()));
        }

        let bytes = build_calibration_icc(output_name, calibration)?;
        fs::create_dir_all(&self.base_dir).map_err(|source| IccError::Io {
            path: self.base_dir.clone(),
            source,
        })?;

        let final_path = self.base_dir.join(&file_name);
        if final_path.parent() != Some(self.base_dir.as_path()) {
            return Err(IccError::UnsafePath(final_path.display().to_string()));
        }

        let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let tmp_name = format!(".{file_name}.tmp.{}.{seq}", std::process::id());
        let tmp_path = self.base_dir.join(tmp_name);

        let write_result = (|| -> std::io::Result<()> {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&tmp_path)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
            fs::rename(&tmp_path, &final_path)?;
            Ok(())
        })();

        if let Err(source) = write_result {
            if let Err(rm_err) = fs::remove_file(&tmp_path) {
                if rm_err.kind() != std::io::ErrorKind::NotFound {
                    warn!(path = %tmp_path.display(), "falha ao remover ICC temporario apos erro de escrita: {rm_err}");
                }
            }
            return Err(IccError::Io {
                path: final_path,
                source,
            });
        }

        Ok(final_path)
    }

    /// Remove arquivos ICC antigos desta saida/alvo apos o novo perfil ter sido confirmado
    /// no KWin, mantendo apenas `keep_path` (quando informado).
    pub fn cleanup_old_profiles(
        &self,
        output_name: &str,
        target: ColorProfileTarget,
        keep_path: Option<&Path>,
    ) {
        let suffix = match target {
            ColorProfileTarget::Sdr => "sdr",
            ColorProfileTarget::Hdr => "hdr",
        };
        let exact_legacy = format!("{output_name}_{suffix}.icc");
        let versioned_prefix = format!("{output_name}_{suffix}_");

        let entries = match fs::read_dir(&self.base_dir) {
            Ok(entries) => entries,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return,
            Err(err) => {
                warn!(
                    dir = %self.base_dir.display(),
                    "falha ao listar diretorio ICC para limpeza de perfis antigos: {err}"
                );
                return;
            }
        };
        for entry_res in entries {
            let entry = match entry_res {
                Ok(e) => e,
                Err(err) => {
                    warn!(
                        dir = %self.base_dir.display(),
                        "falha ao ler entrada ao limpar perfis ICC antigos: {err}"
                    );
                    continue;
                }
            };
            let path = entry.path();
            if keep_path.is_some_and(|keep| keep == path.as_path()) {
                continue;
            }
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            let is_old = name_str == exact_legacy
                || (name_str.starts_with(&versioned_prefix) && name_str.ends_with(".icc"));
            if is_old {
                if let Err(err) = fs::remove_file(&path) {
                    warn!(
                        path = %path.display(),
                        "falha ao remover perfil ICC antigo: {err}"
                    );
                }
            }
        }
    }
}

fn is_valid_private_root(value: &OsStr) -> bool {
    if value.is_empty() {
        return false;
    }
    let path = Path::new(value);
    path.is_absolute() && !path.components().any(|c| matches!(c, Component::ParentDir))
}

pub fn resolve_icc_dir_from_env(
    xdg_data_home: Option<&OsStr>,
    home: Option<&OsStr>,
    xdg_runtime_dir: Option<&OsStr>,
) -> Result<PathBuf, IccError> {
    if let Some(xdg) = xdg_data_home.filter(|v| is_valid_private_root(v)) {
        return Ok(PathBuf::from(xdg).join("nvpanel").join("icc"));
    }
    if let Some(home) = home.filter(|v| is_valid_private_root(v)) {
        return Ok(PathBuf::from(home)
            .join(".local")
            .join("share")
            .join("nvpanel")
            .join("icc"));
    }
    if let Some(runtime) = xdg_runtime_dir.filter(|v| is_valid_private_root(v)) {
        return Ok(PathBuf::from(runtime).join("nvpanel").join("icc"));
    }
    Err(IccError::NoPrivateDir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kscreen::tests::{sample_plasma6_json_with_ansi, MockKScreenRunner};
    use crate::kscreen::{KScreenBridge, KScreenRunner};
    use std::collections::HashMap;
    use std::sync::Arc;

    fn read_u32_be(buf: &[u8], offset: usize) -> u32 {
        u32::from_be_bytes(buf[offset..offset + 4].try_into().unwrap())
    }

    fn read_i32_be(buf: &[u8], offset: usize) -> i32 {
        i32::from_be_bytes(buf[offset..offset + 4].try_into().unwrap())
    }

    fn read_u16_be(buf: &[u8], offset: usize) -> u16 {
        u16::from_be_bytes(buf[offset..offset + 2].try_into().unwrap())
    }

    fn parse_tag_table(icc: &[u8]) -> HashMap<[u8; 4], (usize, usize)> {
        let count = read_u32_be(icc, 128) as usize;
        let mut map = HashMap::with_capacity(count);
        for i in 0..count {
            let base = 132 + i * 12;
            let sig: [u8; 4] = icc[base..base + 4].try_into().unwrap();
            let offset = read_u32_be(icc, base + 4) as usize;
            let size = read_u32_be(icc, base + 8) as usize;
            map.insert(sig, (offset, size));
        }
        map
    }

    fn extract_vcgt_channels(icc: &[u8]) -> ([u16; 256], [u16; 256], [u16; 256]) {
        let tags = parse_tag_table(icc);
        let (offset, size) = tags[b"vcgt"];
        assert_eq!(&icc[offset..offset + 4], b"vcgt");
        assert_eq!(read_u32_be(icc, offset + 8), 0); // table type 0
        assert_eq!(read_u16_be(icc, offset + 12), 3); // 3 channels
        assert_eq!(read_u16_be(icc, offset + 14), 256); // 256 entries
        assert_eq!(read_u16_be(icc, offset + 16), 2); // u16
        assert_eq!(size, 18 + 3 * 256 * 2);

        let mut r = [0u16; 256];
        let mut g = [0u16; 256];
        let mut b = [0u16; 256];

        let mut cursor = offset + 18;
        for channel in [&mut r, &mut g, &mut b] {
            for slot in channel.iter_mut() {
                *slot = read_u16_be(icc, cursor);
                cursor += 2;
            }
        }
        (r, g, b)
    }

    #[test]
    fn build_calibration_icc_produces_valid_v2_4_structure_and_d50_primaries() {
        let icc = build_calibration_icc("DP-1", &ColorCalibration::identity()).unwrap();

        assert_eq!(icc.len() % 4, 0);
        assert_eq!(read_u32_be(&icc, 0) as usize, icc.len());
        assert_eq!(read_u32_be(&icc, 8), ICC_VERSION_2_4);
        assert_eq!(&icc[12..16], b"mntr");
        assert_eq!(&icc[16..20], b"RGB ");
        assert_eq!(&icc[20..24], b"XYZ ");
        assert_eq!(&icc[36..40], b"acsp");
        assert_eq!(read_i32_be(&icc, 68), D50_X_FIXED);
        assert_eq!(read_i32_be(&icc, 72), D50_Y_FIXED);
        assert_eq!(read_i32_be(&icc, 76), D50_Z_FIXED);
        assert_eq!(&icc[80..84], b"NVPN");

        let count = read_u32_be(&icc, 128);
        assert_eq!(count, 11);

        let tags = parse_tag_table(&icc);
        for required in [
            b"desc", b"cprt", b"wtpt", b"chad", b"rXYZ", b"gXYZ", b"bXYZ", b"rTRC", b"gTRC",
            b"bTRC", b"vcgt",
        ] {
            let (offset, size) = tags[required];
            assert_eq!(offset % 4, 0, "tag {:?} desalinhada", required);
            assert!(size > 0);
            assert!(offset + size <= icc.len());
        }

        // Soma rXYZ + gXYZ + bXYZ deve aproximar D50 (wtpt)
        let read_xyz = |sig: &[u8; 4]| -> (f64, f64, f64) {
            let (off, size) = tags[sig];
            assert_eq!(size, 20);
            assert_eq!(&icc[off..off + 4], b"XYZ ");
            (
                f64::from(read_i32_be(&icc, off + 8)) / 65536.0,
                f64::from(read_i32_be(&icc, off + 12)) / 65536.0,
                f64::from(read_i32_be(&icc, off + 16)) / 65536.0,
            )
        };

        let wtpt = read_xyz(b"wtpt");
        let r = read_xyz(b"rXYZ");
        let g = read_xyz(b"gXYZ");
        let b = read_xyz(b"bXYZ");

        assert!((r.0 + g.0 + b.0 - wtpt.0).abs() < 0.001);
        assert!((r.1 + g.1 + b.1 - wtpt.1).abs() < 0.001);
        assert!((r.2 + g.2 + b.2 - wtpt.2).abs() < 0.001);
    }

    #[test]
    fn identity_calibration_generates_exact_linear_vcgt() {
        let icc = build_calibration_icc("DP-1", &ColorCalibration::identity()).unwrap();
        let (r, g, b) = extract_vcgt_channels(&icc);

        assert_eq!(r, g);
        assert_eq!(g, b);
        assert_eq!(r[0], 0);
        assert_eq!(r[255], 65535);
        for (i, &val) in r.iter().enumerate() {
            assert_eq!(val, (i * 257) as u16);
        }
        for pair in r.windows(2) {
            assert!(pair[0] < pair[1]);
        }
    }

    #[test]
    fn gamma_channel_override_and_brightness_contrast_clamping_work_correctly() {
        let base_icc = build_calibration_icc("DP-1", &ColorCalibration::identity()).unwrap();
        let (base_r, base_g, base_b) = extract_vcgt_channels(&base_icc);

        let red_gamma = ColorCalibration {
            gamma_r_milli: 1500,
            ..ColorCalibration::identity()
        };
        let red_icc = build_calibration_icc("DP-1", &red_gamma).unwrap();
        let (r, g, b) = extract_vcgt_channels(&red_icc);
        assert_eq!(g, base_g);
        assert_eq!(b, base_b);
        assert_ne!(r[128], base_r[128]);
        assert!(r[128] > base_r[128]); // gamma > 1.0 eleva meio-tom com x^(1/gamma)

        // Brilho e contraste extremos devem respeitar clamping 0..=65535 sem overflow
        let bright = ColorCalibration {
            brightness_milli: 500,
            contrast_milli: 2000,
            ..ColorCalibration::identity()
        };
        let bright_icc = build_calibration_icc("DP-1", &bright).unwrap();
        let (br, _, _) = extract_vcgt_channels(&bright_icc);
        assert_eq!(br[128], 65535);
        assert_eq!(br[255], 65535);

        let dark = ColorCalibration {
            brightness_milli: -500,
            contrast_milli: 2000,
            ..ColorCalibration::identity()
        };
        let dark_icc = build_calibration_icc("DP-1", &dark).unwrap();
        let (dr, _, _) = extract_vcgt_channels(&dark_icc);
        assert_eq!(dr[0], 0);
        // i=127 => x = 127/255 < 0.5 => (x-0.5)*2 + 0.5 - 0.5 < 0 => clamp em 0
        assert_eq!(dr[127], 0);
        assert_eq!(dr[255], 65535);
    }

    #[tokio::test]
    async fn icc_store_writes_atomically_and_is_accepted_by_kscreen_bridge() {
        let temp_dir = std::env::temp_dir().join(format!(
            "nvpanel-icc-test-{}-{}",
            std::process::id(),
            TMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let store = IccStore::new(temp_dir.clone());

        // Path traversal no nome da saida deve ser rejeitado antes de criar arquivos
        assert!(matches!(
            store.write_calibration_profile(
                "../evil",
                ColorProfileTarget::Sdr,
                &ColorCalibration::identity()
            ),
            Err(IccError::Core(CoreError::InvalidOutputName(_)))
        ));

        let cal = ColorCalibration {
            brightness_milli: 25,
            contrast_milli: 1050,
            gamma_r_milli: 1100,
            gamma_g_milli: 1000,
            gamma_b_milli: 950,
        };
        let written = store
            .write_calibration_profile("DP-1", ColorProfileTarget::Sdr, &cal)
            .unwrap();
        assert!(written.is_file());
        let written_name = written.file_name().unwrap().to_string_lossy();
        assert!(
            written_name.starts_with("DP-1_sdr_") && written_name.ends_with(".icc"),
            "nome inesperado: {written_name}"
        );

        // Deve ser aceito pelo validador real de arquivo do KScreenBridge
        let runner = MockKScreenRunner::new(sample_plasma6_json_with_ansi());
        let bridge = KScreenBridge::new(Arc::clone(&runner) as Arc<dyn KScreenRunner>);
        let path_str = written.to_str().unwrap();
        bridge
            .set_icc_profile("DP-1", ColorProfileTarget::Sdr, path_str)
            .await
            .unwrap();

        let calls = runner.calls();
        assert_eq!(
            calls,
            vec![
                vec![
                    format!("output.DP-1.iccprofile.{path_str}"),
                    String::from("output.DP-1.colorProfileSource.ICC"),
                ],
                vec![String::from("-o")],
            ]
        );

        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[derive(Debug)]
    struct ParsedIccProfile {
        version: u32,
        device_class: [u8; 4],
        color_space: [u8; 4],
        pcs: [u8; 4],
        signature: [u8; 4],
        illuminant: (i32, i32, i32),
        creator: [u8; 4],
        desc_ascii: String,
        cprt_ascii: String,
        wtpt: (f64, f64, f64),
        r_xyz: (f64, f64, f64),
        g_xyz: (f64, f64, f64),
        b_xyz: (f64, f64, f64),
        r_trc: Vec<u16>,
        g_trc: Vec<u16>,
        b_trc: Vec<u16>,
        vcgt: [[u16; 256]; 3],
    }

    fn verify_and_parse_icc_v2_4(bytes: &[u8]) -> Result<ParsedIccProfile, String> {
        if bytes.len() < ICC_HEADER_LEN + 4 {
            return Err(format!("perfil muito curto: {} bytes", bytes.len()));
        }
        if !bytes.len().is_multiple_of(4) {
            return Err(format!(
                "tamanho total desalinhado em 4 bytes: {}",
                bytes.len()
            ));
        }

        let declared_size = read_u32_be(bytes, 0) as usize;
        if declared_size != bytes.len() {
            return Err(format!(
                "profile size no cabecalho ({declared_size}) difere do tamanho real ({})",
                bytes.len()
            ));
        }

        let version = read_u32_be(bytes, 8);
        let device_class: [u8; 4] = bytes[12..16].try_into().unwrap();
        let color_space: [u8; 4] = bytes[16..20].try_into().unwrap();
        let pcs: [u8; 4] = bytes[20..24].try_into().unwrap();
        let signature: [u8; 4] = bytes[36..40].try_into().unwrap();
        let illuminant = (
            read_i32_be(bytes, 68),
            read_i32_be(bytes, 72),
            read_i32_be(bytes, 76),
        );
        let creator: [u8; 4] = bytes[80..84].try_into().unwrap();

        let tag_count = read_u32_be(bytes, 128) as usize;
        let table_end = 132 + tag_count * 12;
        if table_end > bytes.len() {
            return Err(format!(
                "tabela de tags excede tamanho do arquivo ({table_end})"
            ));
        }

        let mut tags: HashMap<[u8; 4], &[u8]> = HashMap::with_capacity(tag_count);
        let mut ranges: Vec<(usize, usize)> = Vec::with_capacity(tag_count);
        for i in 0..tag_count {
            let base = 132 + i * 12;
            let sig: [u8; 4] = bytes[base..base + 4].try_into().unwrap();
            let offset = read_u32_be(bytes, base + 4) as usize;
            let size = read_u32_be(bytes, base + 8) as usize;

            if offset < table_end {
                return Err(format!(
                    "tag {sig:?} sobrepoe tabela de tags (offset={offset})"
                ));
            }
            if !offset.is_multiple_of(4) {
                return Err(format!(
                    "tag {sig:?} sem alinhamento de 4 bytes (offset={offset})"
                ));
            }
            let end = offset
                .checked_add(size)
                .ok_or_else(|| format!("overflow de offset+size na tag {sig:?}"))?;
            if size == 0 || end > bytes.len() {
                return Err(format!(
                    "tag {sig:?} fora dos limites ({offset}..{end} > {})",
                    bytes.len()
                ));
            }
            if tags.insert(sig, &bytes[offset..end]).is_some() {
                return Err(format!("tag duplicada: {sig:?}"));
            }
            ranges.push((offset, end));
        }

        ranges.sort_by_key(|&(start, _)| start);
        for pair in ranges.windows(2) {
            if pair[0].1 > pair[1].0 {
                return Err(format!(
                    "sobreposicao de dados entre tags: {:?} e {:?}",
                    pair[0], pair[1]
                ));
            }
        }

        let require = |sig: &[u8; 4]| -> Result<&[u8], String> {
            tags.get(sig)
                .copied()
                .ok_or_else(|| format!("tag obrigatoria ausente: {:?}", std::str::from_utf8(sig)))
        };

        // desc (textDescriptionType)
        let desc_raw = require(b"desc")?;
        if desc_raw.len() < 12 || &desc_raw[0..4] != b"desc" {
            return Err(String::from("tag desc malformada"));
        }
        let ascii_len = read_u32_be(desc_raw, 8) as usize;
        if ascii_len == 0 || 12 + ascii_len > desc_raw.len() || desc_raw[12 + ascii_len - 1] != 0 {
            return Err(String::from("string ASCII da tag desc invalida ou sem NUL"));
        }
        let desc_ascii = std::str::from_utf8(&desc_raw[12..12 + ascii_len - 1])
            .map_err(|e| format!("desc nao e UTF-8 valido: {e}"))?
            .to_owned();

        // cprt (textType)
        let cprt_raw = require(b"cprt")?;
        if cprt_raw.len() < 9 || &cprt_raw[0..4] != b"text" || *cprt_raw.last().unwrap() != 0 {
            return Err(String::from("tag cprt malformada"));
        }
        let cprt_ascii = std::str::from_utf8(&cprt_raw[8..cprt_raw.len() - 1])
            .map_err(|e| format!("cprt nao e UTF-8 valido: {e}"))?
            .to_owned();

        let parse_xyz = |sig: &[u8; 4]| -> Result<(f64, f64, f64), String> {
            let raw = require(sig)?;
            if raw.len() != 20 || &raw[0..4] != b"XYZ " {
                return Err(format!("tag XYZ {sig:?} malformada"));
            }
            Ok((
                f64::from(read_i32_be(raw, 8)) / 65536.0,
                f64::from(read_i32_be(raw, 12)) / 65536.0,
                f64::from(read_i32_be(raw, 16)) / 65536.0,
            ))
        };

        let parse_curv = |sig: &[u8; 4]| -> Result<Vec<u16>, String> {
            let raw = require(sig)?;
            if raw.len() < 12 || &raw[0..4] != b"curv" {
                return Err(format!("tag curv {sig:?} malformada"));
            }
            let count = read_u32_be(raw, 8) as usize;
            if raw.len() != 12 + count * 2 {
                return Err(format!("tamanho da tag curv {sig:?} inconsistente"));
            }
            let mut values = Vec::with_capacity(count);
            for i in 0..count {
                values.push(read_u16_be(raw, 12 + i * 2));
            }
            Ok(values)
        };

        let vcgt_raw = require(b"vcgt")?;
        if vcgt_raw.len() != 18 + 3 * 256 * 2 || &vcgt_raw[0..4] != b"vcgt" {
            return Err(String::from("tag vcgt malformada"));
        }
        if read_u32_be(vcgt_raw, 8) != 0
            || read_u16_be(vcgt_raw, 12) != 3
            || read_u16_be(vcgt_raw, 14) != 256
            || read_u16_be(vcgt_raw, 16) != 2
        {
            return Err(String::from("cabecalho da tabela vcgt invalido"));
        }
        let mut vcgt = [[0u16; 256]; 3];
        let mut cursor = 18;
        for ch in &mut vcgt {
            for slot in ch.iter_mut() {
                *slot = read_u16_be(vcgt_raw, cursor);
                cursor += 2;
            }
        }

        Ok(ParsedIccProfile {
            version,
            device_class,
            color_space,
            pcs,
            signature,
            illuminant,
            creator,
            desc_ascii,
            cprt_ascii,
            wtpt: parse_xyz(b"wtpt")?,
            r_xyz: parse_xyz(b"rXYZ")?,
            g_xyz: parse_xyz(b"gXYZ")?,
            b_xyz: parse_xyz(b"bXYZ")?,
            r_trc: parse_curv(b"rTRC")?,
            g_trc: parse_curv(b"gTRC")?,
            b_trc: parse_curv(b"bTRC")?,
            vcgt,
        })
    }

    #[test]
    fn independent_icc_roundtrip_parser_verifies_structure_and_vcgt_monotonicity() {
        let test_cases = [
            ("identity", ColorCalibration::identity()),
            (
                "extreme_dark_low_contrast",
                ColorCalibration {
                    brightness_milli: -500,
                    contrast_milli: 500,
                    gamma_r_milli: 500,
                    gamma_g_milli: 1000,
                    gamma_b_milli: 3000,
                },
            ),
            (
                "extreme_dark_high_contrast",
                ColorCalibration {
                    brightness_milli: -500,
                    contrast_milli: 2000,
                    gamma_r_milli: 3000,
                    gamma_g_milli: 500,
                    gamma_b_milli: 1200,
                },
            ),
            (
                "extreme_bright_low_contrast",
                ColorCalibration {
                    brightness_milli: 500,
                    contrast_milli: 500,
                    gamma_r_milli: 800,
                    gamma_g_milli: 1400,
                    gamma_b_milli: 2600,
                },
            ),
            (
                "extreme_bright_high_contrast",
                ColorCalibration {
                    brightness_milli: 500,
                    contrast_milli: 2000,
                    gamma_r_milli: 2200,
                    gamma_g_milli: 2200,
                    gamma_b_milli: 500,
                },
            ),
            (
                "per_channel_mixed",
                ColorCalibration {
                    brightness_milli: 75,
                    contrast_milli: 1180,
                    gamma_r_milli: 900,
                    gamma_g_milli: 1100,
                    gamma_b_milli: 1600,
                },
            ),
        ];

        for (label, cal) in test_cases {
            let bytes = build_calibration_icc("DP-1", &cal).unwrap();
            let parsed = verify_and_parse_icc_v2_4(&bytes)
                .unwrap_or_else(|e| panic!("falha ao reparsear caso '{label}': {e}"));

            assert_eq!(parsed.version, ICC_VERSION_2_4);
            assert_eq!(&parsed.device_class, b"mntr");
            assert_eq!(&parsed.color_space, b"RGB ");
            assert_eq!(&parsed.pcs, b"XYZ ");
            assert_eq!(&parsed.signature, b"acsp");
            assert_eq!(parsed.illuminant, (D50_X_FIXED, D50_Y_FIXED, D50_Z_FIXED));
            assert_eq!(&parsed.creator, b"NVPN");
            assert!(parsed.desc_ascii.contains("DP-1"));
            assert_eq!(parsed.cprt_ascii, "nvpanel-rs MIT");

            assert!(
                (parsed.r_xyz.0 + parsed.g_xyz.0 + parsed.b_xyz.0 - parsed.wtpt.0).abs() < 0.001
            );
            assert!(
                (parsed.r_xyz.1 + parsed.g_xyz.1 + parsed.b_xyz.1 - parsed.wtpt.1).abs() < 0.001
            );
            assert!(
                (parsed.r_xyz.2 + parsed.g_xyz.2 + parsed.b_xyz.2 - parsed.wtpt.2).abs() < 0.001
            );

            for trc in [&parsed.r_trc, &parsed.g_trc, &parsed.b_trc] {
                assert_eq!(trc.len(), 256);
                assert_eq!(trc[0], 0);
                assert_eq!(trc[255], 65535);
                for pair in trc.windows(2) {
                    assert!(
                        pair[0] <= pair[1],
                        "curva TRC nao monotonica no caso '{label}'"
                    );
                }
            }

            for (ch_idx, channel) in parsed.vcgt.iter().enumerate() {
                for (i, pair) in channel.windows(2).enumerate() {
                    assert!(
                        pair[0] <= pair[1],
                        "canal vcgt {ch_idx} decresceu no caso '{label}' indice {i}: {} > {}",
                        pair[0],
                        pair[1]
                    );
                }
            }
        }
    }

    #[test]
    fn resolve_icc_dir_from_env_uses_private_dirs_and_never_falls_back_to_tmp() {
        assert_eq!(
            resolve_icc_dir_from_env(
                Some(OsStr::new("/xdg/data")),
                Some(OsStr::new("/home/u")),
                Some(OsStr::new("/run/user/1000")),
            )
            .unwrap(),
            PathBuf::from("/xdg/data/nvpanel/icc")
        );
        assert_eq!(
            resolve_icc_dir_from_env(
                None,
                Some(OsStr::new("/home/u")),
                Some(OsStr::new("/run/user/1000")),
            )
            .unwrap(),
            PathBuf::from("/home/u/.local/share/nvpanel/icc")
        );
        assert_eq!(
            resolve_icc_dir_from_env(None, None, Some(OsStr::new("/run/user/1000"))).unwrap(),
            PathBuf::from("/run/user/1000/nvpanel/icc")
        );
        assert!(matches!(
            resolve_icc_dir_from_env(None, None, Some(OsStr::new(""))),
            Err(IccError::NoPrivateDir)
        ));
        assert_eq!(
            resolve_icc_dir_from_env(
                Some(OsStr::new("relative/xdg")),
                Some(OsStr::new("/home/u/../escape")),
                Some(OsStr::new("/run/user/1000")),
            )
            .unwrap(),
            PathBuf::from("/run/user/1000/nvpanel/icc")
        );
        assert!(matches!(
            resolve_icc_dir_from_env(
                Some(OsStr::new("relative/xdg")),
                Some(OsStr::new("relative/home")),
                Some(OsStr::new("/run/../tmp")),
            ),
            Err(IccError::NoPrivateDir)
        ));
    }

    #[test]
    fn rejects_out_of_range_calibration_and_unsafe_base_dir_without_creating_files() {
        let out_of_range_cases = [
            ColorCalibration {
                brightness_milli: 501,
                ..ColorCalibration::identity()
            },
            ColorCalibration {
                brightness_milli: -501,
                ..ColorCalibration::identity()
            },
            ColorCalibration {
                contrast_milli: 499,
                ..ColorCalibration::identity()
            },
            ColorCalibration {
                contrast_milli: 2001,
                ..ColorCalibration::identity()
            },
            ColorCalibration {
                gamma_r_milli: 499,
                ..ColorCalibration::identity()
            },
            ColorCalibration {
                gamma_g_milli: 3001,
                ..ColorCalibration::identity()
            },
            ColorCalibration {
                gamma_b_milli: 0,
                ..ColorCalibration::identity()
            },
        ];

        let base_dir = std::env::temp_dir().join(format!(
            "nvpanel-icc-invalid-{}-{}",
            std::process::id(),
            TMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let store = IccStore::new(base_dir.clone());

        for bad in &out_of_range_cases {
            assert!(matches!(
                build_calibration_icc("DP-1", bad),
                Err(IccError::Core(CoreError::InvalidColorCalibration(_)))
            ));
            assert!(matches!(
                store.write_calibration_profile("DP-1", ColorProfileTarget::Sdr, bad),
                Err(IccError::Core(CoreError::InvalidColorCalibration(_)))
            ));
        }
        assert!(
            !base_dir.exists(),
            "nenhum diretorio deve ser criado em erro"
        );

        let unsafe_store = IccStore::new(PathBuf::from("/safe/../escape"));
        assert!(matches!(
            unsafe_store.write_calibration_profile(
                "DP-1",
                ColorProfileTarget::Sdr,
                &ColorCalibration::identity()
            ),
            Err(IccError::UnsafePath(_))
        ));

        let relative_store = IccStore::new(PathBuf::from("relative/icc"));
        assert!(matches!(
            relative_store.write_calibration_profile(
                "DP-1",
                ColorProfileTarget::Sdr,
                &ColorCalibration::identity()
            ),
            Err(IccError::UnsafePath(_))
        ));
    }

    #[test]
    fn icc_store_writes_hdr_and_overwrites_atomically_without_tmp_residue() {
        let temp_dir = std::env::temp_dir().join(format!(
            "nvpanel-icc-hdr-atomic-{}-{}",
            std::process::id(),
            TMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let store = IccStore::new(temp_dir.clone());

        let first_cal = ColorCalibration {
            gamma_r_milli: 1200,
            ..ColorCalibration::identity()
        };
        let second_cal = ColorCalibration {
            gamma_b_milli: 1400,
            ..ColorCalibration::identity()
        };

        let path1 = store
            .write_calibration_profile("DP-1", ColorProfileTarget::Hdr, &first_cal)
            .unwrap();
        let name1 = path1.file_name().unwrap().to_string_lossy().into_owned();
        assert!(name1.starts_with("DP-1_hdr_") && name1.ends_with(".icc"));
        let bytes1 = fs::read(&path1).unwrap();

        let path2 = store
            .write_calibration_profile("DP-1", ColorProfileTarget::Hdr, &second_cal)
            .unwrap();
        assert_ne!(path1, path2);
        let bytes2 = fs::read(&path2).unwrap();
        assert_ne!(bytes1, bytes2);
        verify_and_parse_icc_v2_4(&bytes2).unwrap();

        store.cleanup_old_profiles("DP-1", ColorProfileTarget::Hdr, Some(&path2));
        assert!(
            !path1.exists(),
            "perfil antigo deve ser removido apos cleanup"
        );
        assert!(path2.exists(), "perfil atual deve ser preservado");

        let tmp_entries: Vec<_> = fs::read_dir(&temp_dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp."))
            .collect();
        assert!(
            tmp_entries.is_empty(),
            "residuo .tmp.* encontrado: {tmp_entries:?}"
        );

        let _ = fs::remove_dir_all(&temp_dir);
    }
}
