//! Bindings FFI e cliente seguro de controle de cor/Digital Vibrance sobre
//! `/dev/nvidia-modeset` (driver NVIDIA `580.196.11`, headers MIT vendorizados).

pub mod abi;
pub mod client;
pub mod error;
pub mod ioctl;

// Lints necessarios exclusivamente para codigo FFI gerado pelo `bindgen` a partir dos
// headers C vendorizados da NVIDIA (`nvkms_bindings.rs`): preserva nomes C originais,
// constantes/campos nao usados diretamente e evita ruido em structs/unions geradas.
// Os lints `deny` do workspace (`unwrap_used`, `expect_used`, `panic`, `todo`,
// `unimplemented`) pertencem a grupos fora de `clippy::all` e seguem ativos.
#[allow(
    non_camel_case_types,
    non_snake_case,
    non_upper_case_globals,
    dead_code,
    clippy::all
)]
pub mod ffi {
    include!(concat!(env!("OUT_DIR"), "/nvkms_bindings.rs"));
}

pub use abi::{
    discover_rm_device_ids, encode_build_version_string, parse_nvidia_version_file,
    read_active_driver_version, verify_driver_abi, DIGITAL_VIBRANCE_MAX, DIGITAL_VIBRANCE_MIN,
    NVKMS_HEADER_VERSION,
};
pub use client::{
    connector_type_to_drm_prefix, ColorRange, ColorSpace, NvkmsAbiState, NvkmsCapabilities,
    NvkmsClient, NvkmsDisplayInfo, NvkmsProbeResult,
};
pub use error::NvkmsError;
pub use ioctl::{NvkmsTransport, RealNvkmsDevice};

#[cfg(test)]
mod ffi_layout_tests {
    use super::ffi;
    use std::mem::{align_of, size_of};

    #[test]
    fn ffi_ioctl_params_layout_and_constants_match_linux_abi() {
        assert_eq!(size_of::<ffi::NvKmsIoctlParams>(), 16);
        assert_eq!(align_of::<ffi::NvKmsIoctlParams>(), 8);
        assert_eq!(ffi::NVKMS_IOCTL_MAGIC, b'm');
        assert_eq!(ffi::NVKMS_IOCTL_CMD, 0);

        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        assert_eq!(ffi::NVPANEL_NVKMS_IOCTL_IOWR, 0xC010_6D00);
    }

    #[test]
    fn ffi_core_nvkms_structs_have_valid_nonzero_layout() {
        assert!(size_of::<ffi::NvKmsAllocDeviceParams>() > 0);
        assert!(size_of::<ffi::NvKmsFreeDeviceParams>() > 0);
        assert!(size_of::<ffi::NvKmsQueryDispParams>() > 0);
        assert!(size_of::<ffi::NvKmsQueryConnectorStaticDataParams>() > 0);
        assert!(size_of::<ffi::NvKmsQueryConnectorDynamicDataParams>() > 0);
        assert!(size_of::<ffi::NvKmsQueryDpyStaticDataParams>() > 0);
        assert!(size_of::<ffi::NvKmsQueryDpyDynamicDataParams>() > 0);
        assert!(size_of::<ffi::NvKmsGetDpyAttributeParams>() > 0);
        assert!(size_of::<ffi::NvKmsSetDpyAttributeParams>() > 0);
        assert!(size_of::<ffi::NvKmsGetDpyAttributeValidValuesParams>() > 0);

        assert!(align_of::<ffi::NvKmsAllocDeviceParams>() >= 4);
        assert_eq!(align_of::<ffi::NvKmsGetDpyAttributeParams>(), 8);
        assert_eq!(align_of::<ffi::NvKmsSetDpyAttributeParams>(), 8);
        assert_eq!(align_of::<ffi::NvKmsGetDpyAttributeValidValuesParams>(), 8);

        assert_eq!(ffi::NVKMS_NVIDIA_DRIVER_VERSION_STRING_LENGTH, 32);
        assert_eq!(ffi::NV_KMS_DPY_ATTRIBUTE_DIGITAL_VIBRANCE, 10);
    }
}
