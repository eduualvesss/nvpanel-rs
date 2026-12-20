//! Trava estrita de ABI NVKMS, leitura da versao ativa do driver e descoberta
//! sem root de `rmDeviceId` via `/proc/driver/nvidia/`.

use crate::error::NvkmsError;
use crate::ffi;
use std::ffi::c_char;
use std::fs;
use std::path::{Path, PathBuf};

/// Versao exata dos headers MIT vendorizados em `headers/nvidia-580.196.11/`.
/// Esta constante compilada e a UNICA fonte permitida para `AllocDevice::versionString`.
pub const NVKMS_HEADER_VERSION: &str = env!("NVKMS_HEADER_VERSION");

pub const NVIDIA_VERSION_PROC_PATH: &str = "/proc/driver/nvidia/version";
pub const NVIDIA_GPUS_PROC_DIR: &str = "/proc/driver/nvidia/gpus";
pub const NVIDIA_MODESET_DEVICE_PATH: &str = "/dev/nvidia-modeset";

pub const DIGITAL_VIBRANCE_MIN: i32 = -1024;
pub const DIGITAL_VIBRANCE_MAX: i32 = 1023;

pub const VERSION_STRING_BUF_LEN: usize = ffi::NVKMS_NVIDIA_DRIVER_VERSION_STRING_LENGTH as usize;

/// Extrai a versao do modulo de kernel NVIDIA a partir do conteudo de
/// `/proc/driver/nvidia/version`.
///
/// Suporta os formatos proprietario e open kernel module:
/// - `NVRM version: NVIDIA UNIX x86_64 Kernel Module  580.196.11  Sat Nov 14 ...`
/// - `NVRM version: NVIDIA UNIX Open Kernel Module for x86_64  580.196.11  ...`
pub fn parse_nvidia_version_file(contents: &str) -> Result<String, NvkmsError> {
    let nvrm_line = contents
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with("NVRM version:"))
        .ok_or_else(|| {
            NvkmsError::VersionParseFailed(String::from("linha 'NVRM version:' ausente"))
        })?;

    let after_marker = nvrm_line
        .split_once("Kernel Module")
        .map(|(_, tail)| tail)
        .unwrap_or_else(|| nvrm_line.trim_start_matches("NVRM version:"));

    for token in after_marker.split_whitespace() {
        if is_driver_version_token(token) {
            return Ok(token.to_owned());
        }
    }

    Err(NvkmsError::VersionParseFailed(format!(
        "token de versao nao encontrado em '{nvrm_line}'"
    )))
}

fn is_driver_version_token(token: &str) -> bool {
    let mut parts = token.split('.');
    let Some(first) = parts.next() else {
        return false;
    };
    let Some(second) = parts.next() else {
        return false;
    };

    if first.is_empty() || second.is_empty() {
        return false;
    }

    std::iter::once(first)
        .chain(std::iter::once(second))
        .chain(parts)
        .all(|segment| !segment.is_empty() && segment.bytes().all(|b| b.is_ascii_digit()))
}

/// Le `/proc/driver/nvidia/version` e extrai a versao ativa do modulo de kernel.
pub fn read_active_driver_version() -> Result<String, NvkmsError> {
    read_active_driver_version_from(Path::new(NVIDIA_VERSION_PROC_PATH))
}

pub fn read_active_driver_version_from(path: &Path) -> Result<String, NvkmsError> {
    let contents = fs::read_to_string(path).map_err(|source| NvkmsError::VersionReadFailed {
        path: PathBuf::from(path),
        source,
    })?;
    parse_nvidia_version_file(&contents)
}

/// Compara estritamente a versao ativa do driver contra `NVKMS_HEADER_VERSION`.
pub fn verify_driver_abi(active_version: &str) -> Result<(), NvkmsError> {
    if active_version == NVKMS_HEADER_VERSION {
        Ok(())
    } else {
        Err(NvkmsError::AbiMismatch {
            expected: NVKMS_HEADER_VERSION.to_owned(),
            actual: active_version.to_owned(),
        })
    }
}

/// Preenche o buffer `versionString` de `NvKmsAllocDeviceRequest` exclusivamente
/// a partir da constante compilada `NVKMS_HEADER_VERSION`, sempre terminada em `\0`.
///
/// Nao aceita parametros externos para impedir que `/proc/driver/nvidia/version`
/// seja copiado para o handshake com o kernel.
pub fn encode_build_version_string() -> [c_char; VERSION_STRING_BUF_LEN] {
    let mut buf = [0 as c_char; VERSION_STRING_BUF_LEN];
    let bytes = NVKMS_HEADER_VERSION.as_bytes();
    assert!(
        bytes.len() < VERSION_STRING_BUF_LEN,
        "NVKMS_HEADER_VERSION excede o buffer de versionString"
    );
    assert!(
        !bytes.contains(&0),
        "NVKMS_HEADER_VERSION nao pode conter byte nulo"
    );

    for (dst, &byte) in buf.iter_mut().zip(bytes.iter()) {
        *dst = byte as c_char;
    }
    buf[bytes.len()] = 0;
    buf
}

/// Extrai `Device Minor` de `/proc/driver/nvidia/gpus/<pci>/information`, ignorando
/// GPUs marcadas como `GPU Excluded: Yes`.
pub fn parse_gpu_information_minor(contents: &str) -> Option<u32> {
    let mut minor: Option<u32> = None;
    let mut excluded = false;

    for line in contents.lines() {
        let Some((raw_key, raw_value)) = line.split_once(':') else {
            continue;
        };
        let key = raw_key.trim();
        let value = raw_value.trim();

        if key.eq_ignore_ascii_case("Device Minor") {
            if let Ok(parsed) = value.parse::<u32>() {
                if parsed < ffi::NV_MAX_DEVICES {
                    minor = Some(parsed);
                }
            }
        } else if key.eq_ignore_ascii_case("GPU Excluded") && value.eq_ignore_ascii_case("yes") {
            excluded = true;
        }
    }

    if excluded {
        None
    } else {
        minor
    }
}

/// Descobre candidatos de `rmDeviceId` sem root inspecionando `/proc/driver/nvidia/gpus/`.
/// Retorna `[0]` como fallback conservador caso o diretorio nao esteja disponivel.
pub fn discover_rm_device_ids() -> Vec<u32> {
    discover_rm_device_ids_from_dir(Path::new(NVIDIA_GPUS_PROC_DIR))
}

pub fn discover_rm_device_ids_from_dir(gpus_dir: &Path) -> Vec<u32> {
    let Ok(entries) = fs::read_dir(gpus_dir) else {
        return vec![0];
    };

    let mut ids = Vec::new();
    for entry in entries.flatten() {
        let info_path = entry.path().join("information");
        if let Ok(contents) = fs::read_to_string(info_path) {
            if let Some(minor) = parse_gpu_information_minor(&contents) {
                ids.push(minor);
            }
        }
    }

    ids.sort_unstable();
    ids.dedup();
    if ids.is_empty() {
        vec![0]
    } else {
        ids
    }
}

pub(crate) fn validate_output_name(output_name: &str) -> Result<(), NvkmsError> {
    let bytes = output_name.as_bytes();
    if bytes.is_empty()
        || bytes.len() > 64
        || !bytes[0].is_ascii_alphanumeric()
        || output_name.contains("..")
        || !bytes
            .iter()
            .all(|&b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err(NvkmsError::InvalidOutputName(output_name.to_owned()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CStr;

    #[test]
    fn parse_nvidia_version_file_supports_proprietary_and_open_formats() {
        let real_gtx1060 = "\
NVRM version: NVIDIA UNIX x86_64 Kernel Module  580.196.11  Sat Nov 14 01:55:18 UTC 2026
GCC version:  gcc version 16.2.1 20261122 (GCC)
";
        assert_eq!(
            parse_nvidia_version_file(real_gtx1060).unwrap(),
            "580.196.11"
        );

        let open_module = "\
NVRM version: NVIDIA UNIX Open Kernel Module for x86_64  580.196.11  Release Build  (builder@arch)
GCC version:  gcc version 15.1.1 20250425 (GCC)
";
        assert_eq!(
            parse_nvidia_version_file(open_module).unwrap(),
            "580.196.11"
        );

        let two_part =
            "NVRM version: NVIDIA UNIX x86_64 Kernel Module  565.77  Thu Nov 14 01:00:00 UTC 2024\n";
        assert_eq!(parse_nvidia_version_file(two_part).unwrap(), "565.77");

        let two_part_580 =
            "NVRM version: NVIDIA UNIX Open Kernel Module for x86_64  580.142  Release Build\r\nGCC version: gcc 15.2.1\r\n";
        assert_eq!(parse_nvidia_version_file(two_part_580).unwrap(), "580.142");

        let crlf_with_extra_lines = "\
# comentario ou linha extra inicial\r\n\
Driver Info: CachyOS\r\n\
  NVRM version: NVIDIA UNIX x86_64 Kernel Module  580.196.11  Sat Nov 14 01:55:18 UTC 2026  \r\n\
GCC version:  gcc version 16.2.1 20261122 (GCC)\r\n\
Extra line: 999.999.999\r\n";
        assert_eq!(
            parse_nvidia_version_file(crlf_with_extra_lines).unwrap(),
            "580.196.11"
        );
    }

    #[test]
    fn vendorized_version_txt_matches_compiled_nvkms_header_version() {
        let version_txt_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../headers/nvidia-580.196.11/VERSION.txt");
        let content = fs::read_to_string(&version_txt_path).unwrap_or_else(|err| {
            panic!(
                "falha ao ler {}: {err}",
                version_txt_path.display()
            )
        });
        let declared = content
            .lines()
            .find_map(|line| line.trim().strip_prefix("NVIDIA_VERSION="))
            .map(str::trim)
            .expect("chave NVIDIA_VERSION= deve existir em headers/nvidia-580.196.11/VERSION.txt");
        assert_eq!(declared, NVKMS_HEADER_VERSION);
    }

    #[test]
    fn parse_nvidia_version_file_rejects_empty_and_malformed_inputs() {
        assert!(matches!(
            parse_nvidia_version_file(""),
            Err(NvkmsError::VersionParseFailed(_))
        ));
        assert!(matches!(
            parse_nvidia_version_file("GCC version: gcc version 16.2.1 20261122 (GCC)\n"),
            Err(NvkmsError::VersionParseFailed(_))
        ));
        assert!(matches!(
            parse_nvidia_version_file("NVRM version: NVIDIA UNIX x86_64 Kernel Module  invalid\n"),
            Err(NvkmsError::VersionParseFailed(_))
        ));
    }

    #[test]
    fn verify_driver_abi_requires_exact_version_match() {
        assert!(verify_driver_abi("580.196.11").is_ok());

        match verify_driver_abi("580.196.07") {
            Err(NvkmsError::AbiMismatch { expected, actual }) => {
                assert_eq!(expected, "580.196.11");
                assert_eq!(actual, "580.196.07");
            }
            other => panic!("esperado AbiMismatch, obtido: {other:?}"),
        }

        match verify_driver_abi("590.10.01") {
            Err(NvkmsError::AbiMismatch { expected, actual }) => {
                assert_eq!(expected, "580.196.11");
                assert_eq!(actual, "590.10.01");
            }
            other => panic!("esperado AbiMismatch, obtido: {other:?}"),
        }
    }

    #[test]
    fn encode_build_version_string_always_uses_compiled_constant_nul_terminated() {
        let encoded = encode_build_version_string();
        assert_eq!(encoded[NVKMS_HEADER_VERSION.len()], 0);
        assert_eq!(*encoded.last().unwrap(), 0);

        // SAFETY: `encode_build_version_string` garante terminacao em '\0' dentro do array.
        let as_cstr = unsafe { CStr::from_ptr(encoded.as_ptr()) };
        assert_eq!(as_cstr.to_str().unwrap(), NVKMS_HEADER_VERSION);
        assert_eq!(NVKMS_HEADER_VERSION, "580.196.11");
    }

    #[test]
    fn parse_gpu_information_minor_extracts_non_excluded_gpu() {
        let info = "\
Model: \t\t NVIDIA GeForce GTX 1060 6GB
IRQ:   \t\t 32
Bus Location: \t 0000:03:00.0
Device Minor: \t 0
GPU Excluded:\t No
";
        assert_eq!(parse_gpu_information_minor(info), Some(0));

        let excluded = "\
Model: \t\t NVIDIA Compute GPU
Device Minor: \t 1
GPU Excluded:\t Yes
";
        assert_eq!(parse_gpu_information_minor(excluded), None);
    }

    #[test]
    fn discover_rm_device_ids_from_dir_filters_excluded_and_falls_back_to_zero() {
        let dir = std::env::temp_dir().join(format!("nvpanel-nvkms-gpus-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("0000:03:00.0")).unwrap();
        fs::create_dir_all(dir.join("0000:04:00.0")).unwrap();
        fs::create_dir_all(dir.join("0000:05:00.0")).unwrap();

        fs::write(
            dir.join("0000:03:00.0/information"),
            "Device Minor: 2\nGPU Excluded: No\n",
        )
        .unwrap();
        fs::write(
            dir.join("0000:04:00.0/information"),
            "Device Minor: 1\nGPU Excluded: Yes\n",
        )
        .unwrap();
        fs::write(
            dir.join("0000:05:00.0/information"),
            "Device Minor: 0\nGPU Excluded: No\n",
        )
        .unwrap();

        assert_eq!(discover_rm_device_ids_from_dir(&dir), vec![0, 2]);

        let empty_dir = dir.join("empty");
        fs::create_dir_all(&empty_dir).unwrap();
        assert_eq!(discover_rm_device_ids_from_dir(&empty_dir), vec![0]);

        let missing_dir = dir.join("does-not-exist");
        assert_eq!(discover_rm_device_ids_from_dir(&missing_dir), vec![0]);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn validate_output_name_accepts_drm_names_and_rejects_traversal_or_leading_punct() {
        for valid in ["DP-1", "HDMI-A-1", "DVI-I-1", "eDP-1.0"] {
            assert!(
                validate_output_name(valid).is_ok(),
                "esperado nome valido: {valid}"
            );
        }

        let too_long = "a".repeat(65);
        for invalid in [
            "",
            "..",
            "DP..1",
            "-DP-1",
            ".DP-1",
            "DP/1",
            "DP\0-1",
            too_long.as_str(),
        ] {
            assert!(
                matches!(
                    validate_output_name(invalid),
                    Err(NvkmsError::InvalidOutputName(_))
                ),
                "esperado InvalidOutputName para {invalid:?}"
            );
        }
    }

    #[test]
    fn read_active_driver_version_from_handles_valid_missing_dir_and_malformed_files() {
        let dir = std::env::temp_dir().join(format!(
            "nvpanel-nvkms-version-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let prop_path = dir.join("version_prop");
        fs::write(
            &prop_path,
            "NVRM version: NVIDIA UNIX x86_64 Kernel Module  580.196.11  Sat Nov 14 01:55:18 UTC 2026\nGCC version: gcc version 16.2.1\n",
        )
        .unwrap();
        let ver_prop = read_active_driver_version_from(&prop_path).unwrap();
        assert_eq!(ver_prop, "580.196.11");
        assert!(verify_driver_abi(&ver_prop).is_ok());

        let open_path = dir.join("version_open");
        fs::write(
            &open_path,
            "NVRM version: NVIDIA UNIX Open Kernel Module for x86_64  580.196.11  Release Build\n",
        )
        .unwrap();
        let ver_open = read_active_driver_version_from(&open_path).unwrap();
        assert_eq!(ver_open, "580.196.11");
        assert!(verify_driver_abi(&ver_open).is_ok());

        let missing_path = dir.join("does_not_exist");
        match read_active_driver_version_from(&missing_path) {
            Err(NvkmsError::VersionReadFailed { source, .. }) => {
                assert_eq!(source.kind(), std::io::ErrorKind::NotFound);
            }
            other => panic!("esperado VersionReadFailed(NotFound), obtido: {other:?}"),
        }

        assert!(matches!(
            read_active_driver_version_from(&dir),
            Err(NvkmsError::VersionReadFailed { .. })
        ));

        let empty_path = dir.join("version_empty");
        fs::write(&empty_path, "").unwrap();
        assert!(matches!(
            read_active_driver_version_from(&empty_path),
            Err(NvkmsError::VersionParseFailed(_))
        ));

        let bad_path = dir.join("version_bad");
        fs::write(&bad_path, "NVRM version: malformed output\n").unwrap();
        assert!(matches!(
            read_active_driver_version_from(&bad_path),
            Err(NvkmsError::VersionParseFailed(_))
        ));

        let _ = fs::remove_dir_all(&dir);
    }
}
