//! Abstracao de backend de cor / Digital Vibrance e integracao real com
//! `nvpanel-nvkms` (`/dev/nvidia-modeset`, sem root) com fallback seguro de ABI.

use nvpanel_core::{
    validate_output_name, validate_vibrance, ColorRangeKind, ColorSpaceKind, CoreError,
};
use nvpanel_nvkms::{ColorRange, ColorSpace, NvkmsClient, NvkmsError, NvkmsProbeResult};
use std::collections::BTreeMap;
use std::sync::Arc;
use thiserror::Error;
use tracing::warn;

pub const STUB_ABI_STATUS: &str = "pending_phase_2b_headers";

#[derive(Debug, Error)]
pub enum ColorError {
    #[error(transparent)]
    Core(#[from] CoreError),
    #[error("backend nativo de Digital Vibrance (nvpanel-nvkms) indisponivel")]
    BackendUnavailable,
    #[error("saida de video desconhecida no backend de cor: {0}")]
    UnknownOutput(String),
    #[error("falha no backend de cor: {0}")]
    BackendFailed(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DisplayColorReading {
    pub vibrance: i32,
    pub color_space: ColorSpaceKind,
    pub color_range: ColorRangeKind,
}

pub trait VibranceBackend: Send + Sync {
    fn is_available(&self) -> bool;
    fn abi_status(&self) -> &str;
    fn driver_version(&self) -> &str;
    fn get_vibrance(&self, output_name: &str) -> Result<i32, ColorError>;
    fn get_all_vibrances(&self) -> Result<BTreeMap<String, i32>, ColorError>;
    fn get_all_display_colors(&self) -> Result<BTreeMap<String, DisplayColorReading>, ColorError> {
        Ok(self
            .get_all_vibrances()?
            .into_iter()
            .map(|(k, v)| {
                (
                    k,
                    DisplayColorReading {
                        vibrance: v,
                        color_space: ColorSpaceKind::Unknown,
                        color_range: ColorRangeKind::Unknown,
                    },
                )
            })
            .collect())
    }
    fn set_vibrance(&self, output_name: &str, value: i32) -> Result<(), ColorError>;
    fn set_color_output(
        &self,
        _output_name: &str,
        _color_space: ColorSpaceKind,
        _color_range: ColorRangeKind,
    ) -> Result<(), ColorError> {
        Err(ColorError::BackendUnavailable)
    }
}

/// Backend nativo de Digital Vibrance baseado em `nvpanel-nvkms` sobre
/// `/dev/nvidia-modeset` (sem root) com degradacao segura caso a ABI divirja
/// ou o dispositivo esteja indisponivel.
pub struct RealNvkmsBackend {
    client: Option<NvkmsClient>,
    abi_status: String,
    driver_version: String,
}

impl RealNvkmsBackend {
    /// Sonda a ABI do driver e abre `/dev/nvidia-modeset` em passagem unica sem panico.
    pub fn probe_or_fallback() -> Self {
        let (probe, client) = NvkmsClient::probe_and_open();
        Self {
            client,
            abi_status: probe.status_message,
            driver_version: probe.active_version,
        }
    }

    /// Constroi explicitamente um backend degradado a partir de uma sonda com falha
    /// (ex: divergencia de ABI ou dispositivo ausente).
    pub fn from_probe_failure(probe: NvkmsProbeResult) -> Self {
        Self {
            client: None,
            abi_status: probe.status_message,
            driver_version: probe.active_version,
        }
    }

    /// Constroi um backend ativo a partir de um `NvkmsClient` ja validado.
    pub fn from_client(client: NvkmsClient, driver_version: impl Into<String>) -> Self {
        Self {
            client: Some(client),
            abi_status: String::from("ok"),
            driver_version: driver_version.into(),
        }
    }
}

impl VibranceBackend for RealNvkmsBackend {
    fn is_available(&self) -> bool {
        self.client.is_some()
    }

    fn abi_status(&self) -> &str {
        &self.abi_status
    }

    fn driver_version(&self) -> &str {
        &self.driver_version
    }

    fn get_vibrance(&self, output_name: &str) -> Result<i32, ColorError> {
        validate_output_name(output_name)?;
        let Some(client) = &self.client else {
            return Ok(0);
        };

        match client.get_digital_vibrance(output_name) {
            Ok(value) => Ok(value),
            Err(NvkmsError::OutputNotFound(_)) => {
                warn!(
                    output = %output_name,
                    "saida de video nao encontrada no NVKMS; retornando vibrance 0"
                );
                Ok(0)
            }
            Err(NvkmsError::AttributeUnsupported { .. }) => {
                warn!(
                    output = %output_name,
                    "atributo Digital Vibrance indisponivel nesta saida NVKMS; retornando 0"
                );
                Ok(0)
            }
            Err(NvkmsError::AbiMismatch { .. }) => Err(ColorError::BackendUnavailable),
            Err(err) => Err(ColorError::BackendFailed(err.to_string())),
        }
    }

    fn get_all_vibrances(&self) -> Result<BTreeMap<String, i32>, ColorError> {
        let Some(client) = &self.client else {
            return Ok(BTreeMap::new());
        };

        let displays = client.list_displays().map_err(|err| match err {
            NvkmsError::AbiMismatch { .. } => ColorError::BackendUnavailable,
            other => ColorError::BackendFailed(other.to_string()),
        })?;

        let mut map = BTreeMap::new();
        for disp in displays {
            if let Some(value) = disp.vibrance {
                map.insert(disp.output_name, value);
            }
        }
        Ok(map)
    }

    fn get_all_display_colors(&self) -> Result<BTreeMap<String, DisplayColorReading>, ColorError> {
        let Some(client) = &self.client else {
            return Ok(BTreeMap::new());
        };
        let displays = client.list_displays().map_err(|err| match err {
            NvkmsError::AbiMismatch { .. } => ColorError::BackendUnavailable,
            other => ColorError::BackendFailed(other.to_string()),
        })?;
        let mut map = BTreeMap::new();
        for disp in displays {
            let color_space = match disp.color_space {
                Some(ColorSpace::Rgb) => ColorSpaceKind::Rgb,
                Some(ColorSpace::YCbCr422) => ColorSpaceKind::YCbCr422,
                Some(ColorSpace::YCbCr444) => ColorSpaceKind::YCbCr444,
                Some(ColorSpace::YCbCr420) => ColorSpaceKind::YCbCr420,
                None => ColorSpaceKind::Unknown,
            };
            let color_range = match disp.color_range {
                Some(ColorRange::Full) => ColorRangeKind::Full,
                Some(ColorRange::Limited) => ColorRangeKind::Limited,
                None => ColorRangeKind::Unknown,
            };
            map.insert(
                disp.output_name,
                DisplayColorReading {
                    vibrance: disp.vibrance.unwrap_or(0),
                    color_space,
                    color_range,
                },
            );
        }
        Ok(map)
    }

    fn set_color_output(
        &self,
        output_name: &str,
        color_space: ColorSpaceKind,
        color_range: ColorRangeKind,
    ) -> Result<(), ColorError> {
        validate_output_name(output_name)?;
        let Some(client) = &self.client else {
            return Err(ColorError::BackendUnavailable);
        };

        if color_space != ColorSpaceKind::Unknown {
            let cs = match color_space {
                ColorSpaceKind::Rgb => ColorSpace::Rgb,
                ColorSpaceKind::YCbCr422 => ColorSpace::YCbCr422,
                ColorSpaceKind::YCbCr444 => ColorSpace::YCbCr444,
                ColorSpaceKind::YCbCr420 => ColorSpace::YCbCr420,
                ColorSpaceKind::Unknown => unreachable!(),
            };
            client
                .set_color_space(output_name, cs)
                .map_err(|err| match err {
                    NvkmsError::OutputNotFound(out) => ColorError::UnknownOutput(out),
                    NvkmsError::AbiMismatch { .. } => ColorError::BackendUnavailable,
                    other => ColorError::BackendFailed(other.to_string()),
                })?;
        }

        if color_range != ColorRangeKind::Unknown {
            let cr = match color_range {
                ColorRangeKind::Full => ColorRange::Full,
                ColorRangeKind::Limited => ColorRange::Limited,
                ColorRangeKind::Unknown => unreachable!(),
            };
            client
                .set_color_range(output_name, cr)
                .map_err(|err| match err {
                    NvkmsError::OutputNotFound(out) => ColorError::UnknownOutput(out),
                    NvkmsError::AbiMismatch { .. } => ColorError::BackendUnavailable,
                    other => ColorError::BackendFailed(other.to_string()),
                })?;
        }

        Ok(())
    }

    fn set_vibrance(&self, output_name: &str, value: i32) -> Result<(), ColorError> {
        validate_output_name(output_name)?;
        validate_vibrance(value)?;
        let Some(client) = &self.client else {
            return Err(ColorError::BackendUnavailable);
        };

        client
            .set_digital_vibrance(output_name, value)
            .map_err(|err| match err {
                NvkmsError::OutputNotFound(out) => ColorError::UnknownOutput(out),
                NvkmsError::VibranceOutOfRange { value, .. } => {
                    ColorError::Core(CoreError::InvalidVibrance(value))
                }
                NvkmsError::AbiMismatch { .. } => ColorError::BackendUnavailable,
                other => ColorError::BackendFailed(other.to_string()),
            })
    }
}

/// Backend stub seguro preservado para testes existentes.
#[derive(Debug, Default)]
pub struct StubNvkmsBackend;

impl StubNvkmsBackend {
    pub fn new() -> Self {
        Self
    }
}

impl VibranceBackend for StubNvkmsBackend {
    fn is_available(&self) -> bool {
        false
    }

    fn abi_status(&self) -> &str {
        STUB_ABI_STATUS
    }

    fn driver_version(&self) -> &str {
        ""
    }

    fn get_vibrance(&self, output_name: &str) -> Result<i32, ColorError> {
        validate_output_name(output_name)?;
        Ok(0)
    }

    fn get_all_vibrances(&self) -> Result<BTreeMap<String, i32>, ColorError> {
        Ok(BTreeMap::new())
    }

    fn set_vibrance(&self, output_name: &str, value: i32) -> Result<(), ColorError> {
        validate_output_name(output_name)?;
        validate_vibrance(value)?;
        Err(ColorError::BackendUnavailable)
    }
}

/// Controlador de cor que impoe invariantes de dominio (nome da saida e faixa
/// `-1024..=1023`) antes de delegar para qualquer implementacao de `VibranceBackend`.
pub struct ColorController {
    backend: Arc<dyn VibranceBackend>,
}

impl ColorController {
    pub fn new(backend: Arc<dyn VibranceBackend>) -> Self {
        Self { backend }
    }

    pub fn is_available(&self) -> bool {
        self.backend.is_available()
    }

    pub fn abi_status(&self) -> &str {
        self.backend.abi_status()
    }

    pub fn driver_version(&self) -> &str {
        self.backend.driver_version()
    }

    pub fn get_vibrance(&self, output_name: &str) -> Result<i32, ColorError> {
        validate_output_name(output_name)?;
        self.backend.get_vibrance(output_name)
    }

    pub fn get_all_vibrances(&self) -> Result<BTreeMap<String, i32>, ColorError> {
        self.backend.get_all_vibrances()
    }

    pub fn get_all_display_colors(
        &self,
    ) -> Result<BTreeMap<String, DisplayColorReading>, ColorError> {
        self.backend.get_all_display_colors()
    }

    pub fn set_color_output(
        &self,
        output_name: &str,
        color_space: ColorSpaceKind,
        color_range: ColorRangeKind,
    ) -> Result<(), ColorError> {
        validate_output_name(output_name)?;
        self.backend
            .set_color_output(output_name, color_space, color_range)
    }

    pub fn set_vibrance(&self, output_name: &str, value: i32) -> Result<(), ColorError> {
        validate_output_name(output_name)?;
        validate_vibrance(value)?;
        self.backend.set_vibrance(output_name, value)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use nvpanel_nvkms::{ffi, NvkmsAbiState, NvkmsTransport, NVKMS_HEADER_VERSION};
    use std::collections::HashMap;
    use std::mem::size_of;
    use std::sync::Mutex;

    pub(crate) struct MockVibranceBackend {
        pub(crate) available: bool,
        pub(crate) abi_status: String,
        pub(crate) driver_version: String,
        pub(crate) values: Mutex<HashMap<String, i32>>,
        pub(crate) set_calls: Mutex<Vec<(String, i32)>>,
    }

    impl MockVibranceBackend {
        pub(crate) fn available(driver_version: &str) -> Arc<Self> {
            Arc::new(Self {
                available: true,
                abi_status: String::from("matched_580xx"),
                driver_version: driver_version.to_owned(),
                values: Mutex::new(HashMap::new()),
                set_calls: Mutex::new(Vec::new()),
            })
        }
    }

    impl VibranceBackend for MockVibranceBackend {
        fn is_available(&self) -> bool {
            self.available
        }

        fn abi_status(&self) -> &str {
            &self.abi_status
        }

        fn driver_version(&self) -> &str {
            &self.driver_version
        }

        fn get_vibrance(&self, output_name: &str) -> Result<i32, ColorError> {
            Ok(*self.values.lock().unwrap().get(output_name).unwrap_or(&0))
        }

        fn get_all_vibrances(&self) -> Result<BTreeMap<String, i32>, ColorError> {
            Ok(self
                .values
                .lock()
                .unwrap()
                .iter()
                .map(|(k, &v)| (k.clone(), v))
                .collect())
        }

    fn set_vibrance(&self, output_name: &str, value: i32) -> Result<(), ColorError> {
            self.set_calls
                .lock()
                .unwrap()
                .push((output_name.to_owned(), value));
            self.values
                .lock()
                .unwrap()
                .insert(output_name.to_owned(), value);
            Ok(())
        }
    }

    struct SingleOutputMockTransport {
        vibrance: Mutex<i64>,
    }

    impl SingleOutputMockTransport {
        fn new(initial: i64) -> Self {
            Self {
                vibrance: Mutex::new(initial),
            }
        }
    }

    fn cast_payload<T>(payload: &mut [u8]) -> &mut T {
        assert_eq!(payload.len(), size_of::<T>());
        // SAFETY: nos testes o payload corresponde exatamente ao tipo `T` vindo de `ioctl_typed`.
        unsafe { &mut *payload.as_mut_ptr().cast::<T>() }
    }

    impl NvkmsTransport for SingleOutputMockTransport {
        fn ioctl_raw(&self, cmd: u32, payload: &mut [u8]) -> Result<(), NvkmsError> {
            match cmd {
                ffi::NVKMS_IOCTL_ALLOC_DEVICE => {
                    let params = cast_payload::<ffi::NvKmsAllocDeviceParams>(payload);
                    params.reply.status = ffi::NVKMS_ALLOC_DEVICE_STATUS_SUCCESS;
                    params.reply.deviceHandle = 1;
                    params.reply.numDisps = 1;
                    params.reply.dispHandles[0] = 10;
                    Ok(())
                }
                ffi::NVKMS_IOCTL_FREE_DEVICE => Ok(()),
                ffi::NVKMS_IOCTL_QUERY_DISP => {
                    let params = cast_payload::<ffi::NvKmsQueryDispParams>(payload);
                    params.reply.validDpys.opaqueDpyIdList = 0x100;
                    params.reply.numConnectors = 1;
                    params.reply.connectorHandles[0] = 100;
                    Ok(())
                }
                ffi::NVKMS_IOCTL_QUERY_CONNECTOR_STATIC_DATA => {
                    let params = cast_payload::<ffi::NvKmsQueryConnectorStaticDataParams>(payload);
                    params.reply.dpyId.opaqueDpyId = 0x100;
                    params.reply.type_ = ffi::NVKMS_CONNECTOR_TYPE_DP;
                    params.reply.typeIndex = 0;
                    params.reply.physicalIndex = 0;
                    Ok(())
                }
                ffi::NVKMS_IOCTL_QUERY_CONNECTOR_DYNAMIC_DATA => {
                    let params = cast_payload::<ffi::NvKmsQueryConnectorDynamicDataParams>(payload);
                    params.reply.detectComplete = 1;
                    Ok(())
                }
                ffi::NVKMS_IOCTL_QUERY_DPY_STATIC_DATA => {
                    let params = cast_payload::<ffi::NvKmsQueryDpyStaticDataParams>(payload);
                    params.reply.connectorHandle = 100;
                    Ok(())
                }
                ffi::NVKMS_IOCTL_QUERY_DPY_DYNAMIC_DATA => {
                    let params = cast_payload::<ffi::NvKmsQueryDpyDynamicDataParams>(payload);
                    params.reply.connected = 1;
                    Ok(())
                }
                ffi::NVKMS_IOCTL_GET_DPY_ATTRIBUTE_VALID_VALUES => {
                    let params =
                        cast_payload::<ffi::NvKmsGetDpyAttributeValidValuesParams>(payload);
                    params.reply.common.readable = 1;
                    params.reply.common.writable = 1;
                    params.reply.common.type_ = ffi::NV_KMS_ATTRIBUTE_TYPE_RANGE;
                    params.reply.common.u.range.min = -1024;
                    params.reply.common.u.range.max = 1023;
                    Ok(())
                }
                ffi::NVKMS_IOCTL_GET_DPY_ATTRIBUTE => {
                    let params = cast_payload::<ffi::NvKmsGetDpyAttributeParams>(payload);
                    if params.request.attribute == ffi::NV_KMS_DPY_ATTRIBUTE_DIGITAL_VIBRANCE {
                        params.reply.value = *self.vibrance.lock().unwrap();
                        Ok(())
                    } else {
                        Err(NvkmsError::IoctlFailed {
                            cmd,
                            errno: 1,
                            message: String::from("unsupported"),
                        })
                    }
                }
                ffi::NVKMS_IOCTL_SET_DPY_ATTRIBUTE => {
                    let params = cast_payload::<ffi::NvKmsSetDpyAttributeParams>(payload);
                    *self.vibrance.lock().unwrap() = params.request.value;
                    Ok(())
                }
                other => panic!("cmd inesperado no mock: {other}"),
            }
        }
    }

    #[test]
    fn real_nvkms_backend_degrades_safely_on_abi_mismatch() {
        let probe = NvkmsProbeResult {
            expected_version: NVKMS_HEADER_VERSION.to_owned(),
            active_version: String::from("590.10.01"),
            state: NvkmsAbiState::AbiMismatch,
            status_message: format!(
                "abi_mismatch: expected {NVKMS_HEADER_VERSION}, found 590.10.01"
            ),
            display_count: 0,
        };

        let backend = RealNvkmsBackend::from_probe_failure(probe);
        assert!(!backend.is_available());
        assert_eq!(
            backend.abi_status(),
            format!("abi_mismatch: expected {NVKMS_HEADER_VERSION}, found 590.10.01")
        );
        assert_eq!(backend.driver_version(), "590.10.01");
        assert_eq!(backend.get_vibrance("DP-1").unwrap(), 0);
        assert!(matches!(
            backend.set_vibrance("DP-1", 100),
            Err(ColorError::BackendUnavailable)
        ));
        assert!(matches!(
            backend.set_vibrance("DP-1", 2000),
            Err(ColorError::Core(CoreError::InvalidVibrance(2000)))
        ));
    }

    #[test]
    fn real_nvkms_backend_degrades_safely_when_device_unavailable() {
        let probe = NvkmsProbeResult {
            expected_version: NVKMS_HEADER_VERSION.to_owned(),
            active_version: String::new(),
            state: NvkmsAbiState::DeviceUnavailable,
            status_message: String::from("device_unavailable: /dev/nvidia-modeset ausente"),
            display_count: 0,
        };

        let backend = RealNvkmsBackend::from_probe_failure(probe);
        assert!(!backend.is_available());
        assert!(backend.abi_status().starts_with("device_unavailable:"));
        assert_eq!(backend.driver_version(), "");
        assert_eq!(backend.get_vibrance("DP-1").unwrap(), 0);
        assert!(matches!(
            backend.set_vibrance("DP-1", 0),
            Err(ColorError::BackendUnavailable)
        ));
    }

    #[test]
    fn real_nvkms_backend_with_mock_client_reads_writes_and_falls_back_on_unknown_output() {
        let client = NvkmsClient::with_transport(Box::new(SingleOutputMockTransport::new(64)), vec![0]);
        let backend = RealNvkmsBackend::from_client(client, NVKMS_HEADER_VERSION);

        assert!(backend.is_available());
        assert_eq!(backend.abi_status(), "ok");
        assert_eq!(backend.driver_version(), NVKMS_HEADER_VERSION);

        assert_eq!(backend.get_vibrance("DP-1").unwrap(), 64);
        // Saida ausente no NVKMS retorna 0 sem quebrar `list_outputs`.
        assert_eq!(backend.get_vibrance("HDMI-A-9").unwrap(), 0);

        backend.set_vibrance("DP-1", 320).unwrap();
        assert_eq!(backend.get_vibrance("DP-1").unwrap(), 320);

        assert!(matches!(
            backend.set_vibrance("HDMI-A-9", 100),
            Err(ColorError::UnknownOutput(out)) if out == "HDMI-A-9"
        ));
    }

    #[test]
    fn stub_nvkms_backend_reports_unavailable_and_enforces_range() {
        let stub = StubNvkmsBackend::new();
        assert!(!stub.is_available());
        assert_eq!(stub.abi_status(), "pending_phase_2b_headers");
        assert_eq!(stub.driver_version(), "");
        assert_eq!(stub.get_vibrance("DP-1").unwrap(), 0);

        assert!(matches!(
            stub.set_vibrance("DP-1", 0),
            Err(ColorError::BackendUnavailable)
        ));
        assert!(matches!(
            stub.set_vibrance("DP-1", 1023),
            Err(ColorError::BackendUnavailable)
        ));
        assert!(matches!(
            stub.set_vibrance("DP-1", -1024),
            Err(ColorError::BackendUnavailable)
        ));

        assert!(matches!(
            stub.set_vibrance("DP-1", 1024),
            Err(ColorError::Core(CoreError::InvalidVibrance(1024)))
        ));
        assert!(matches!(
            stub.set_vibrance("DP-1", -1025),
            Err(ColorError::Core(CoreError::InvalidVibrance(-1025)))
        ));
    }

    #[test]
    fn color_controller_validates_bounds_before_delegating_to_backend() {
        let mock = MockVibranceBackend::available("580.196.11");
        let controller = ColorController::new(Arc::clone(&mock) as Arc<dyn VibranceBackend>);

        assert!(matches!(
            controller.set_vibrance("DP-1", -1025),
            Err(ColorError::Core(CoreError::InvalidVibrance(-1025)))
        ));
        assert!(matches!(
            controller.set_vibrance("DP-1", 1024),
            Err(ColorError::Core(CoreError::InvalidVibrance(1024)))
        ));
        assert!(matches!(
            controller.set_vibrance("DP 1", 100),
            Err(ColorError::Core(CoreError::InvalidOutputName(_)))
        ));
        assert!(mock.set_calls.lock().unwrap().is_empty());

        controller.set_vibrance("DP-1", -1024).unwrap();
        assert_eq!(controller.get_vibrance("DP-1").unwrap(), -1024);

        controller.set_vibrance("DP-1", 1023).unwrap();
        assert_eq!(controller.get_vibrance("DP-1").unwrap(), 1023);

        assert_eq!(
            *mock.set_calls.lock().unwrap(),
            vec![(String::from("DP-1"), -1024), (String::from("DP-1"), 1023)]
        );
    }

    #[test]
    fn real_nvkms_backend_propagates_ioctl_and_abi_errors_and_batches_get_all_vibrances() {
        struct ErrorTransport {
            abi_mismatch: bool,
        }

        impl NvkmsTransport for ErrorTransport {
            fn ioctl_raw(&self, cmd: u32, payload: &mut [u8]) -> Result<(), NvkmsError> {
                if self.abi_mismatch && cmd == ffi::NVKMS_IOCTL_ALLOC_DEVICE {
                    let params = cast_payload::<ffi::NvKmsAllocDeviceParams>(payload);
                    params.reply.status = ffi::NVKMS_ALLOC_DEVICE_STATUS_VERSION_MISMATCH;
                    return Err(NvkmsError::IoctlFailed {
                        cmd,
                        errno: libc::EPERM,
                        message: String::from("version mismatch"),
                    });
                }
                Err(NvkmsError::IoctlFailed {
                    cmd,
                    errno: libc::EIO,
                    message: String::from("io error"),
                })
            }
        }

        let io_client = NvkmsClient::with_transport(
            Box::new(ErrorTransport {
                abi_mismatch: false,
            }),
            vec![0],
        );
        let io_backend = RealNvkmsBackend::from_client(io_client, NVKMS_HEADER_VERSION);
        assert!(matches!(
            io_backend.get_vibrance("DP-1"),
            Err(ColorError::BackendFailed(_))
        ));
        assert!(matches!(
            io_backend.get_all_vibrances(),
            Err(ColorError::BackendFailed(_))
        ));

        let abi_client = NvkmsClient::with_transport(
            Box::new(ErrorTransport { abi_mismatch: true }),
            vec![0],
        );
        let abi_backend = RealNvkmsBackend::from_client(abi_client, NVKMS_HEADER_VERSION);
        assert!(matches!(
            abi_backend.get_vibrance("DP-1"),
            Err(ColorError::BackendUnavailable)
        ));

        // get_all_vibrances retorna todos os valores em chamada unica
        let client =
            NvkmsClient::with_transport(Box::new(SingleOutputMockTransport::new(192)), vec![0]);
        let ok_backend = RealNvkmsBackend::from_client(client, NVKMS_HEADER_VERSION);
        let all = ok_backend.get_all_vibrances().unwrap();
        assert_eq!(all.get("DP-1"), Some(&192));
    }
}
