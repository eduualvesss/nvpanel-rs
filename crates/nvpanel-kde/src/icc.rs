//! Gerador leve de perfis ICC v2.4 (RGB Display) em Rust puro com tag `vcgt`
//! para calibracao de brilho, contraste e gama por canal R/G/B no KWin 6.

use nvpanel_core::{validate_output_name, ColorCalibration, ColorProfileTarget, CoreError};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use thiserror::Error;

const ICC_HEADER_LEN: usize = 128;
const ICC_VERSION_2_4: u32 = 0x0240_0000;
const D50_X_FIXED: i32 = 0x0000_F6D6;
const D50_Y_FIXED: i32 = 0x0001_0000;
const D50_Z_FIXED: i32 = 0x0000_D32D;

const WTPT_D50: (f64, f64, f64) = (0.96420288, 1.0, 0.82490540);
const SRGB_R_XYZ_D50: (f64, f64, f64) = (0.43606567, 0.22248840, 0.01391602);
const SRGB_G_XYZ_D50: (f64, f64, f64) = (0.38514709, 0.71687317, 0.09707642);
const SRGB_B_XYZ_D50: (f64, f64, f64) = (0.14306641, 0.06060791, 0.71409607);

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Error)]
pub enum IccError {
    #[error(transparent)]
    Core(#[from] CoreError),
    #[error("caminho de destino ICC invalido ou inseguro: {0}")]
    UnsafePath(String),
    #[error("falha de E/S ao gravar perfil ICC em '{path}': {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
}

/// Gera um perfil ICC v2.4 RGB Display valido em memoria contendo cabecalho D50,
/// matriz sRGB adaptada para D50 via Bradford, curvas EOTF sRGB (`rTRC`/`gTRC`/`bTRC`)
/// e tabela `vcgt` (3 canais x 256 entradas u16 big-endian) com brilho, contraste e gama.
pub fn build_calibration_icc(
    output_name: &str,
    calibration: &ColorCalibration,
) -> Result<Vec<u8>, IccError> {
    validate_output_name(output_name)?;
    calibration.validate()?;

    let desc_data = build_text_description_tag(&format!("nvpanel-rs Calibration ({output_name})"));
    let cprt_data = build_text_tag("nvpanel-rs MIT");
    let wtpt_data = build_xyz_tag(WTPT_D50);
    let rxyz_data = build_xyz_tag(SRGB_R_XYZ_D50);
    let gxyz_data = build_xyz_tag(SRGB_G_XYZ_D50);
    let bxyz_data = build_xyz_tag(SRGB_B_XYZ_D50);
    let srgb_trc = build_srgb_trc_tag();
    let vcgt_data = build_vcgt_tag(calibration);

    let tags: [([u8; 4], Vec<u8>); 10] = [
        (*b"desc", desc_data),
        (*b"cprt", cprt_data),
        (*b"wtpt", wtpt_data),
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

    pub fn default_dir() -> PathBuf {
        if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
            if !xdg.is_empty() {
                return PathBuf::from(xdg).join("nvpanel").join("icc");
            }
        }
        if let Some(home) = std::env::var_os("HOME") {
            if !home.is_empty() {
                return PathBuf::from(home)
                    .join(".local")
                    .join("share")
                    .join("nvpanel")
                    .join("icc");
            }
        }
        PathBuf::from("/tmp/nvpanel/icc")
    }

    pub fn base_dir(&self) -> &Path {
        &self.base_dir
    }

    /// Gera e grava atomicamente `<output_name>_<sdr|hdr>.icc` dentro do diretorio base.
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
        let file_name = format!("{output_name}_{suffix}.icc");
        if file_name.contains("..")
            || file_name.contains('/')
            || file_name.contains('\\')
            || file_name.contains('\0')
        {
            return Err(IccError::UnsafePath(file_name));
        }

        if self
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
            let _ = fs::remove_file(&tmp_path);
            return Err(IccError::Io {
                path: final_path,
                source,
            });
        }

        Ok(final_path)
    }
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
        assert_eq!(count, 10);

        let tags = parse_tag_table(&icc);
        for required in [
            b"desc", b"cprt", b"wtpt", b"rXYZ", b"gXYZ", b"bXYZ", b"rTRC", b"gTRC", b"bTRC",
            b"vcgt",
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
        assert_eq!(written.file_name().unwrap(), "DP-1_sdr.icc");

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
            vec![vec![
                format!("output.DP-1.iccprofile.{path_str}"),
                String::from("output.DP-1.colorProfileSource.ICC"),
            ]]
        );

        let _ = fs::remove_dir_all(&temp_dir);
    }
}
