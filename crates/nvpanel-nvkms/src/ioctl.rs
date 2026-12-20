//! Camada de transporte ioctl sobre `/dev/nvidia-modeset` e guard RAII de `AllocDevice`/`FreeDevice`.

use crate::abi::{
    encode_build_version_string, read_active_driver_version, verify_driver_abi,
    NVIDIA_MODESET_DEVICE_PATH, NVKMS_HEADER_VERSION,
};
use crate::error::NvkmsError;
use crate::ffi;
use std::alloc::{alloc_zeroed, handle_alloc_error, Layout};
use std::fs::{File, OpenOptions};
use std::io;
use std::mem::size_of;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use tracing::debug;

/// Aloca uma struct FFI C diretamente no heap zerada, evitando estouro de stack
/// em structs grandes como `NvKmsQueryDpyDynamicDataParams` (~37 KiB) e garantindo
/// inicializacao de todos os bytes de padding antes de visualizar como `&mut [u8]`.
pub(crate) fn zeroed_box<T>() -> Box<T> {
    let layout = Layout::new::<T>();
    assert!(
        layout.size() > 0,
        "zeroed_box requer tipo com tamanho maior que zero"
    );

    // SAFETY: `layout` tem tamanho nao nulo e alinhamento valido; `alloc_zeroed`
    // inicializa todos os bytes com 0, que e valido para structs FFI C geradas pelo bindgen.
    unsafe {
        let ptr = alloc_zeroed(layout).cast::<T>();
        if ptr.is_null() {
            handle_alloc_error(layout);
        }
        Box::from_raw(ptr)
    }
}

/// Abstracao de transporte NVKMS que permite testes unitarios 100% deterministas
/// sem abrir nem mutar `/dev/nvidia-modeset`.
pub trait NvkmsTransport: Send + Sync {
    fn ioctl_raw(&self, cmd: u32, payload: &mut [u8]) -> Result<(), NvkmsError>;
}

/// Executa uma ioctl NVKMS tipada sobre qualquer `NvkmsTransport`.
///
/// O chamador deve construir `params` com todos os bytes inicializados (ex: `zeroed_box`).
pub(crate) fn ioctl_typed<T>(
    transport: &dyn NvkmsTransport,
    cmd: u32,
    params: &mut T,
) -> Result<(), NvkmsError> {
    let len = size_of::<T>();
    // SAFETY: `params` e uma referencia mutavel exclusiva valida e alinhada para
    // `size_of::<T>()` bytes totalmente inicializados (struct FFI C alocada via `zeroed_box`).
    let bytes = unsafe { std::slice::from_raw_parts_mut((params as *mut T).cast::<u8>(), len) };
    transport.ioctl_raw(cmd, bytes)
}

/// Dispositivo real `/dev/nvidia-modeset` (acessivel sem root quando `0666`).
pub struct RealNvkmsDevice {
    file: File,
}

impl RealNvkmsDevice {
    /// Verifica estritamente a ABI em `/proc/driver/nvidia/version` ANTES de abrir
    /// `/dev/nvidia-modeset`. Se houver divergencia de versao, o arquivo de device
    /// nunca e aberto.
    pub fn open() -> Result<Self, NvkmsError> {
        let active_version = read_active_driver_version()?;
        verify_driver_abi(&active_version)?;
        Self::open_path_after_abi_check(Path::new(NVIDIA_MODESET_DEVICE_PATH))
    }

    pub(crate) fn open_path_after_abi_check(device_path: &Path) -> Result<Self, NvkmsError> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(device_path)
            .map_err(|source| NvkmsError::DeviceOpenFailed {
                path: PathBuf::from(device_path),
                source,
            })?;
        Ok(Self { file })
    }
}

impl NvkmsTransport for RealNvkmsDevice {
    fn ioctl_raw(&self, cmd: u32, payload: &mut [u8]) -> Result<(), NvkmsError> {
        let payload_len = u32::try_from(payload.len()).map_err(|_| NvkmsError::IoctlFailed {
            cmd,
            errno: libc::EINVAL,
            message: String::from("payload excede u32::MAX"),
        })?;

        let mut wrapper = ffi::NvKmsIoctlParams {
            cmd,
            size: payload_len,
            address: payload.as_mut_ptr() as usize as u64,
        };

        loop {
            // SAFETY: `self.file` e um descritor valido de `/dev/nvidia-modeset`,
            // `NVPANEL_NVKMS_IOCTL_IOWR` corresponde a `_IOWR('m', 0, struct NvKmsIoctlParams)`,
            // e `wrapper.address` aponta para `payload` valido por toda a chamada.
            let rc = unsafe {
                libc::ioctl(
                    self.file.as_raw_fd(),
                    ffi::NVPANEL_NVKMS_IOCTL_IOWR as libc::Ioctl,
                    &mut wrapper,
                )
            };

            if rc == 0 {
                return Ok(());
            }

            let err = io::Error::last_os_error();
            let errno = err.raw_os_error().unwrap_or(0);
            if errno == libc::EINTR {
                continue;
            }

            return Err(NvkmsError::IoctlFailed {
                cmd,
                errno,
                message: err.to_string(),
            });
        }
    }
}

/// Guard RAII que garante a chamada `NVKMS_IOCTL_FREE_DEVICE` no `Drop` sempre que
/// `NVKMS_IOCTL_ALLOC_DEVICE` obteve sucesso.
pub(crate) struct DeviceGuard<'a> {
    transport: &'a dyn NvkmsTransport,
    device_handle: ffi::NvKmsDeviceHandle,
    disp_handles: Vec<ffi::NvKmsDispHandle>,
}

impl<'a> DeviceGuard<'a> {
    pub(crate) fn alloc(
        transport: &'a dyn NvkmsTransport,
        rm_device_id: u32,
    ) -> Result<Self, NvkmsError> {
        let mut params = zeroed_box::<ffi::NvKmsAllocDeviceParams>();
        params.request.versionString = encode_build_version_string();
        params.request.deviceId.rmDeviceId = rm_device_id;
        params.request.deviceId.migDevice = ffi::NO_MIG_DEVICE;
        params.request.sliMosaic = 0;
        params.request.tryInferSliMosaicFromExistingDevice = 1;
        params.request.no3d = 1;
        params.request.enableConsoleHotplugHandling = 0;

        let ioctl_res = ioctl_typed(transport, ffi::NVKMS_IOCTL_ALLOC_DEVICE, &mut *params);

        // Mesmo quando o modulo kernel retorna -EPERM para AllocDevice, ele copia
        // `params.reply` (incluindo `reply.status`) de volta para userspace.
        if params.reply.status == ffi::NVKMS_ALLOC_DEVICE_STATUS_VERSION_MISMATCH {
            return Err(NvkmsError::AbiMismatch {
                expected: NVKMS_HEADER_VERSION.to_owned(),
                actual: String::from("kernel_version_mismatch"),
            });
        }

        if let Err(err) = ioctl_res {
            if params.reply.status != ffi::NVKMS_ALLOC_DEVICE_STATUS_SUCCESS {
                return Err(NvkmsError::AllocDeviceFailed {
                    rm_device_id,
                    status: params.reply.status,
                    reason: alloc_status_reason(params.reply.status).to_owned(),
                });
            }
            return Err(err);
        }

        if params.reply.status != ffi::NVKMS_ALLOC_DEVICE_STATUS_SUCCESS {
            return Err(NvkmsError::AllocDeviceFailed {
                rm_device_id,
                status: params.reply.status,
                reason: alloc_status_reason(params.reply.status).to_owned(),
            });
        }

        let device_handle = params.reply.deviceHandle;
        if device_handle == 0 {
            return Err(NvkmsError::AllocDeviceFailed {
                rm_device_id,
                status: params.reply.status,
                reason: String::from("deviceHandle nulo retornado pelo NVKMS"),
            });
        }

        let max_disps = params.reply.dispHandles.len();
        let num_disps = usize::try_from(params.reply.numDisps)
            .unwrap_or(0)
            .min(max_disps);
        let disp_handles = params.reply.dispHandles[..num_disps]
            .iter()
            .copied()
            .filter(|&handle| handle != 0)
            .collect();

        Ok(Self {
            transport,
            device_handle,
            disp_handles,
        })
    }

    pub(crate) fn device_handle(&self) -> ffi::NvKmsDeviceHandle {
        self.device_handle
    }

    pub(crate) fn disp_handles(&self) -> &[ffi::NvKmsDispHandle] {
        &self.disp_handles
    }
}

impl Drop for DeviceGuard<'_> {
    fn drop(&mut self) {
        let mut params = zeroed_box::<ffi::NvKmsFreeDeviceParams>();
        params.request.deviceHandle = self.device_handle;
        if let Err(err) = ioctl_typed(self.transport, ffi::NVKMS_IOCTL_FREE_DEVICE, &mut *params) {
            debug!(
                device_handle = self.device_handle,
                "falha ao liberar device NVKMS no Drop: {err}"
            );
        }
    }
}

pub(crate) fn alloc_status_reason(status: ffi::NvKmsAllocDeviceStatus) -> &'static str {
    match status {
        ffi::NVKMS_ALLOC_DEVICE_STATUS_SUCCESS => "success",
        ffi::NVKMS_ALLOC_DEVICE_STATUS_VERSION_MISMATCH => "version_mismatch",
        ffi::NVKMS_ALLOC_DEVICE_STATUS_BAD_REQUEST => "bad_request",
        ffi::NVKMS_ALLOC_DEVICE_STATUS_FATAL_ERROR => "fatal_error",
        ffi::NVKMS_ALLOC_DEVICE_STATUS_NO_HARDWARE_AVAILABLE => "no_hardware_available",
        ffi::NVKMS_ALLOC_DEVICE_STATUS_CORE_CHANNEL_ALLOC_FAILED => "core_channel_alloc_failed",
        _ => "unknown_status",
    }
}
