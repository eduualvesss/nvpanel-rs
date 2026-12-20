use std::env;
use std::fs;
use std::path::{Path, PathBuf};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR")?);
    let headers_dir = manifest_dir
        .join("..")
        .join("..")
        .join("headers")
        .join("nvidia-580.196.11");
    let wrapper_path = manifest_dir.join("wrapper.h");
    let version_file = headers_dir.join("VERSION.txt");

    println!("cargo:rerun-if-changed={}", wrapper_path.display());
    println!("cargo:rerun-if-changed={}", version_file.display());
    emit_rerun_for_headers(&headers_dir)?;

    let header_version = read_header_version(&version_file)?;
    println!("cargo:rustc-env=NVKMS_HEADER_VERSION={header_version}");

    let bindings = bindgen::Builder::default()
        .header(wrapper_path.to_string_lossy())
        .clang_arg(format!("-I{}", headers_dir.display()))
        .prepend_enum_name(false)
        .derive_debug(true)
        .derive_default(false)
        .allowlist_type("NvKmsIoctlParams")
        .allowlist_type("NvKmsIoctlCommand")
        .allowlist_type("NvKmsDeviceId")
        .allowlist_type("NvKmsAllocDeviceRequest")
        .allowlist_type("NvKmsAllocDeviceReply")
        .allowlist_type("NvKmsAllocDeviceParams")
        .allowlist_type("NvKmsAllocDeviceStatus")
        .allowlist_type("NvKmsFreeDeviceRequest")
        .allowlist_type("NvKmsFreeDeviceReply")
        .allowlist_type("NvKmsFreeDeviceParams")
        .allowlist_type("NvKmsQueryDispRequest")
        .allowlist_type("NvKmsQueryDispReply")
        .allowlist_type("NvKmsQueryDispParams")
        .allowlist_type("NvKmsQueryConnectorStaticDataRequest")
        .allowlist_type("NvKmsQueryConnectorStaticDataReply")
        .allowlist_type("NvKmsQueryConnectorStaticDataParams")
        .allowlist_type("NvKmsQueryConnectorDynamicDataRequest")
        .allowlist_type("NvKmsQueryConnectorDynamicDataReply")
        .allowlist_type("NvKmsQueryConnectorDynamicDataParams")
        .allowlist_type("NvKmsQueryDpyStaticDataRequest")
        .allowlist_type("NvKmsQueryDpyStaticDataReply")
        .allowlist_type("NvKmsQueryDpyStaticDataParams")
        .allowlist_type("NvKmsQueryDpyDynamicDataRequest")
        .allowlist_type("NvKmsQueryDpyDynamicDataReply")
        .allowlist_type("NvKmsQueryDpyDynamicDataParams")
        .allowlist_type("NvKmsGetDpyAttributeRequest")
        .allowlist_type("NvKmsGetDpyAttributeReply")
        .allowlist_type("NvKmsGetDpyAttributeParams")
        .allowlist_type("NvKmsSetDpyAttributeRequest")
        .allowlist_type("NvKmsSetDpyAttributeReply")
        .allowlist_type("NvKmsSetDpyAttributeParams")
        .allowlist_type("NvKmsGetDpyAttributeValidValuesRequest")
        .allowlist_type("NvKmsGetDpyAttributeValidValuesReply")
        .allowlist_type("NvKmsGetDpyAttributeValidValuesParams")
        .allowlist_type("NvKmsAttributeValidValuesCommonReply")
        .allowlist_type("NvKmsAttributeType")
        .allowlist_type("NvKmsDpyAttribute")
        .allowlist_type("NvKmsDpyAttributeColorRangeValue")
        .allowlist_type("NvKmsDpyAttributeCurrentColorSpaceValue")
        .allowlist_type("NvKmsDpyAttributeRequestedColorSpaceValue")
        .allowlist_type("NvKmsConnectorType")
        .allowlist_type("NvKmsConnectorSignalFormat")
        .allowlist_type("NVDpyId")
        .allowlist_type("NVDpyIdList")
        .allowlist_var("NVKMS_IOCTL_MAGIC")
        .allowlist_var("NVKMS_IOCTL_CMD")
        .allowlist_var("NVPANEL_NVKMS_IOCTL_IOWR")
        .allowlist_var("NVKMS_NVIDIA_DRIVER_VERSION_STRING_LENGTH")
        .allowlist_var("NVKMS_MAX_SUBDEVICES")
        .allowlist_var("NVKMS_MAX_CONNECTORS_PER_DISP")
        .allowlist_var("NVKMS_DPY_NAME_SIZE")
        .allowlist_var("NVKMS_DP_ADDRESS_STRING_LENGTH")
        .allowlist_var("NO_MIG_DEVICE")
        .allowlist_var("NV_MAX_DEVICES")
        .parse_callbacks(Box::new(bindgen::CargoCallbacks::new()))
        .generate()
        .map_err(|err| {
            format!("falha ao gerar bindings FFI dos headers NVKMS vendorizados: {err}")
        })?;

    let out_dir = PathBuf::from(env::var("OUT_DIR")?);
    bindings
        .write_to_file(out_dir.join("nvkms_bindings.rs"))
        .map_err(|err| format!("falha ao gravar nvkms_bindings.rs: {err}"))?;
    Ok(())
}

fn emit_rerun_for_headers(headers_dir: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let entries = fs::read_dir(headers_dir).map_err(|err| {
        format!(
            "falha ao listar headers NVKMS em {}: {err}",
            headers_dir.display()
        )
    })?;

    let mut paths: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|path| path.is_file())
        .collect();
    paths.sort();

    for path in paths {
        println!("cargo:rerun-if-changed={}", path.display());
    }
    Ok(())
}

fn read_header_version(version_file: &Path) -> Result<String, Box<dyn std::error::Error>> {
    let content = fs::read_to_string(version_file).map_err(|err| {
        format!(
            "falha ao ler {} para versao dos headers NVKMS: {err}",
            version_file.display()
        )
    })?;

    for line in content.lines() {
        let trimmed = line.trim();
        if let Some(value) = trimmed.strip_prefix("NVIDIA_VERSION=") {
            let version = value.trim();
            if version.is_empty() {
                return Err(format!("NVIDIA_VERSION vazio em {}", version_file.display()).into());
            }
            if version.len() >= 32 {
                return Err(format!(
                    "NVIDIA_VERSION '{}' excede NVKMS_NVIDIA_DRIVER_VERSION_STRING_LENGTH",
                    version
                )
                .into());
            }
            return Ok(version.to_owned());
        }
    }

    Err(format!(
        "chave NVIDIA_VERSION= nao encontrada em {}",
        version_file.display()
    )
    .into())
}
