//! E2E 06: Validacao de perfil ICC v2.4 gerado por `nvpanel_kde::icc::IccStore`
//! usando `liblcms2` real (`/usr/lib/liblcms2.so.2` via `libloading`), parse binario
//! independente de monotonicidade das TRCs e ciclo de versionamento por hash + limpeza.

use libloading::Library;
use nvpanel_core::{ColorCalibration, ColorProfileTarget};
use nvpanel_e2e::TempDir;
use nvpanel_kde::icc::IccStore;
use std::collections::HashMap;
use std::ffi::{c_char, c_double, c_int, c_void, CString};
use std::fs;

const LCMS2_PATH: &str = "/usr/lib/liblcms2.so.2";

type CmsOpenProfileFromFileFn = unsafe extern "C" fn(*const c_char, *const c_char) -> *mut c_void;
type CmsIsTagFn = unsafe extern "C" fn(*mut c_void, u32) -> c_int;
type CmsGetProfileVersionFn = unsafe extern "C" fn(*mut c_void) -> c_double;
type CmsCloseProfileFn = unsafe extern "C" fn(*mut c_void) -> c_int;

struct LcmsProfileGuard<'lib> {
    handle: *mut c_void,
    close_fn: libloading::Symbol<'lib, CmsCloseProfileFn>,
}

impl Drop for LcmsProfileGuard<'_> {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe {
                let _ = (self.close_fn)(self.handle);
            }
            self.handle = std::ptr::null_mut();
        }
    }
}

fn read_u32_be(buf: &[u8], off: usize) -> u32 {
    u32::from_be_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
}

fn read_u16_be(buf: &[u8], off: usize) -> u16 {
    u16::from_be_bytes([buf[off], buf[off + 1]])
}

fn parse_tag_slices(icc: &[u8]) -> HashMap<[u8; 4], &[u8]> {
    let count = read_u32_be(icc, 128) as usize;
    let mut map = HashMap::with_capacity(count);
    for i in 0..count {
        let base = 132 + i * 12;
        let sig = [icc[base], icc[base + 1], icc[base + 2], icc[base + 3]];
        let offset = read_u32_be(icc, base + 4) as usize;
        let size = read_u32_be(icc, base + 8) as usize;
        map.insert(sig, &icc[offset..offset + size]);
    }
    map
}

fn assert_curv_monotonic(tag_name: &str, raw: &[u8]) {
    assert!(raw.len() >= 12, "tag {tag_name} muito curta: {}", raw.len());
    assert_eq!(&raw[0..4], b"curv", "tag {tag_name} nao tem tipo 'curv'");
    let count = read_u32_be(raw, 8) as usize;
    assert_eq!(count, 256, "tag {tag_name} deve ter 256 entradas");
    assert_eq!(raw.len(), 12 + count * 2);

    let mut values = Vec::with_capacity(count);
    for i in 0..count {
        values.push(read_u16_be(raw, 12 + i * 2));
    }
    assert_eq!(values[0], 0, "tag {tag_name} deve iniciar em 0");
    assert_eq!(values[255], 65535, "tag {tag_name} deve terminar em 65535");
    for (idx, pair) in values.windows(2).enumerate() {
        assert!(
            pair[0] <= pair[1],
            "tag {tag_name} nao e monotonica no indice {idx}: {} > {}",
            pair[0],
            pair[1]
        );
    }
}

#[test]
fn icc_profile_passes_lcms2_validation_monotonic_trc_and_hash_rotation() {
    let workdir = TempDir::new("e2e06").unwrap();
    let store = IccStore::new(workdir.path().join("icc"));

    let cal_v1 = ColorCalibration {
        brightness_milli: 25,
        contrast_milli: 1050,
        gamma_r_milli: 1120,
        gamma_g_milli: 1000,
        gamma_b_milli: 920,
    };
    let path_v1 = store
        .write_calibration_profile("DP-1", ColorProfileTarget::Sdr, &cal_v1)
        .unwrap();
    assert!(path_v1.is_file());

    let hash_v1 = IccStore::calibration_hash8(&cal_v1);
    let name_v1 = path_v1.file_name().unwrap().to_string_lossy().into_owned();
    assert_eq!(name_v1, format!("DP-1_sdr_{hash_v1}.icc"));

    // Carrega e valida via liblcms2 real.
    let lib = unsafe { Library::new(LCMS2_PATH) }
        .expect("liblcms2.so.2 deve estar instalada em /usr/lib/liblcms2.so.2");
    unsafe {
        let open_fn: libloading::Symbol<'_, CmsOpenProfileFromFileFn> =
            lib.get(b"cmsOpenProfileFromFile\0").unwrap();
        let is_tag_fn: libloading::Symbol<'_, CmsIsTagFn> = lib.get(b"cmsIsTag\0").unwrap();
        let version_fn: libloading::Symbol<'_, CmsGetProfileVersionFn> =
            lib.get(b"cmsGetProfileVersion\0").unwrap();
        let close_fn: libloading::Symbol<'_, CmsCloseProfileFn> =
            lib.get(b"cmsCloseProfile\0").unwrap();

        let c_path = CString::new(path_v1.to_str().unwrap()).unwrap();
        let c_mode = CString::new("r").unwrap();
        let handle = open_fn(c_path.as_ptr(), c_mode.as_ptr());
        assert!(
            !handle.is_null(),
            "liblcms2 rejeitou o perfil ICC gerado em {}",
            path_v1.display()
        );
        let guard = LcmsProfileGuard { handle, close_fn };

        let version = version_fn(guard.handle);
        assert!(
            (version - 2.4).abs() < 0.01,
            "versao ICC esperada ~2.4, liblcms2 reportou {version}"
        );

        for tag in [b"chad", b"wtpt", b"vcgt", b"rTRC", b"gTRC", b"bTRC"] {
            let sig = u32::from_be_bytes(*tag);
            let present = is_tag_fn(guard.handle, sig);
            assert_ne!(
                present,
                0,
                "tag obrigatoria '{}' ausente segundo liblcms2",
                std::str::from_utf8(tag).unwrap()
            );
        }
        drop(guard);
    }

    // Parse binario independente das TRCs para validar monotonicidade.
    let icc_bytes = fs::read(&path_v1).unwrap();
    let tags = parse_tag_slices(&icc_bytes);
    assert_curv_monotonic("rTRC", tags[b"rTRC"]);
    assert_curv_monotonic("gTRC", tags[b"gTRC"]);
    assert_curv_monotonic("bTRC", tags[b"bTRC"]);

    // Recalibracao gera novo nome versionado por hash e limpa o antigo.
    let cal_v2 = ColorCalibration {
        brightness_milli: -15,
        contrast_milli: 1100,
        gamma_r_milli: 980,
        gamma_g_milli: 1020,
        gamma_b_milli: 1080,
    };
    let hash_v2 = IccStore::calibration_hash8(&cal_v2);
    assert_ne!(hash_v1, hash_v2);

    let path_v2 = store
        .write_calibration_profile("DP-1", ColorProfileTarget::Sdr, &cal_v2)
        .unwrap();
    let name_v2 = path_v2.file_name().unwrap().to_string_lossy().into_owned();
    assert_eq!(name_v2, format!("DP-1_sdr_{hash_v2}.icc"));
    assert!(path_v1.is_file());
    assert!(path_v2.is_file());

    store.cleanup_old_profiles("DP-1", ColorProfileTarget::Sdr, Some(&path_v2));
    assert!(
        !path_v1.exists(),
        "arquivo ICC antigo deveria ter sido removido apos recalibracao"
    );
    assert!(path_v2.is_file());
}
