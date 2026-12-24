//! Cliente de alto nivel do `nvpanel-nvkms` para descoberta de saidas DRM/KScreen
//! e controle de Digital Vibrance com sessao RAII segura para concorrencia.

use crate::abi::{
    discover_rm_device_ids, read_active_driver_version, validate_output_name, verify_driver_abi,
    DIGITAL_VIBRANCE_MAX, DIGITAL_VIBRANCE_MIN, NVIDIA_MODESET_DEVICE_PATH, NVKMS_HEADER_VERSION,
};
use crate::error::NvkmsError;
use crate::ffi;
use crate::ioctl::{ioctl_typed, zeroed_box, DeviceGuard, NvkmsTransport, RealNvkmsDevice};
use std::collections::HashMap;
use std::ffi::CStr;
use std::path::Path;
use std::sync::Mutex;
use tracing::debug;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NvkmsAbiState {
    Ok,
    AbiMismatch,
    DeviceUnavailable,
    AllocFailed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NvkmsCapabilities {
    pub header_version: &'static str,
    pub vibrance_min: i32,
    pub vibrance_max: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NvkmsProbeResult {
    pub expected_version: String,
    pub active_version: String,
    pub state: NvkmsAbiState,
    pub status_message: String,
    pub display_count: usize,
}

impl NvkmsProbeResult {
    pub fn is_ok(&self) -> bool {
        self.state == NvkmsAbiState::Ok
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorRange {
    Full,
    Limited,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorSpace {
    Rgb,
    YCbCr422,
    YCbCr444,
    YCbCr420,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NvkmsDisplayInfo {
    pub output_name: String,
    pub nvkms_name: String,
    pub rm_device_id: u32,
    pub disp_handle: u32,
    pub dpy_id: u32,
    pub connected: bool,
    pub vibrance: Option<i32>,
    pub vibrance_min: i32,
    pub vibrance_max: i32,
    pub color_range: Option<ColorRange>,
    pub color_space: Option<ColorSpace>,
}

/// Cliente concorrente-seguro sobre `/dev/nvidia-modeset`.
///
/// Cada operacao adquire o mutex interno, aloca a sessao de dispositivo via
/// `DeviceGuard` (`AllocDevice`) e executa `FreeDevice` automaticamente no `Drop`,
/// evitando manter handles corrompidos abertos apos erros.
pub struct NvkmsClient {
    transport: Mutex<Box<dyn NvkmsTransport>>,
    rm_device_ids: Vec<u32>,
}

impl NvkmsClient {
    pub fn capabilities() -> NvkmsCapabilities {
        NvkmsCapabilities {
            header_version: NVKMS_HEADER_VERSION,
            vibrance_min: DIGITAL_VIBRANCE_MIN,
            vibrance_max: DIGITAL_VIBRANCE_MAX,
        }
    }

    /// Sonda de forma nao destrutiva (somente leitura) a ABI do driver ativo,
    /// disponibilidade de `/dev/nvidia-modeset` e `AllocDevice`/`QueryDisp`/`FreeDevice`,
    /// retornando o `NvkmsClient` pronto em passagem unica quando a sonda tem sucesso.
    pub fn probe_and_open() -> (NvkmsProbeResult, Option<Self>) {
        let expected_version = NVKMS_HEADER_VERSION.to_owned();

        let active_version = match read_active_driver_version() {
            Ok(ver) => ver,
            Err(err) => {
                return (
                    NvkmsProbeResult {
                        expected_version,
                        active_version: String::new(),
                        state: NvkmsAbiState::DeviceUnavailable,
                        status_message: format!("device_unavailable: {err}"),
                        display_count: 0,
                    },
                    None,
                );
            }
        };

        if let Err(NvkmsError::AbiMismatch { expected, actual }) =
            verify_driver_abi(&active_version)
        {
            return (
                NvkmsProbeResult {
                    expected_version: expected.clone(),
                    active_version: actual.clone(),
                    state: NvkmsAbiState::AbiMismatch,
                    status_message: format!("abi_mismatch: expected {expected}, found {actual}"),
                    display_count: 0,
                },
                None,
            );
        }

        let device =
            match RealNvkmsDevice::open_path_after_abi_check(Path::new(NVIDIA_MODESET_DEVICE_PATH))
            {
                Ok(dev) => dev,
                Err(err) => {
                    return (
                        NvkmsProbeResult {
                            expected_version,
                            active_version,
                            state: NvkmsAbiState::DeviceUnavailable,
                            status_message: format!("device_unavailable: {err}"),
                            display_count: 0,
                        },
                        None,
                    );
                }
            };

        let client = Self::with_transport(Box::new(device), discover_rm_device_ids());
        match client.list_displays() {
            Ok(displays) => (
                NvkmsProbeResult {
                    expected_version,
                    active_version,
                    state: NvkmsAbiState::Ok,
                    status_message: String::from("ok"),
                    display_count: displays.len(),
                },
                Some(client),
            ),
            Err(NvkmsError::AbiMismatch { expected, actual }) => (
                NvkmsProbeResult {
                    expected_version: expected.clone(),
                    active_version,
                    state: NvkmsAbiState::AbiMismatch,
                    status_message: format!("abi_mismatch: expected {expected}, found {actual}"),
                    display_count: 0,
                },
                None,
            ),
            Err(err) => (
                NvkmsProbeResult {
                    expected_version,
                    active_version,
                    state: NvkmsAbiState::AllocFailed,
                    status_message: format!("alloc_failed: {err}"),
                    display_count: 0,
                },
                None,
            ),
        }
    }

    /// Sonda de forma nao destrutiva (somente leitura) a ABI do driver ativo,
    /// disponibilidade de `/dev/nvidia-modeset` e `AllocDevice`/`QueryDisp`/`FreeDevice`.
    pub fn probe() -> NvkmsProbeResult {
        Self::probe_and_open().0
    }

    /// Abre o cliente real sobre `/dev/nvidia-modeset` apos verificacao estrita da ABI
    /// e validacao inicial somente leitura de `AllocDevice -> QueryDisp -> FreeDevice`.
    pub fn open() -> Result<Self, NvkmsError> {
        let device = RealNvkmsDevice::open()?;
        let client = Self::with_transport(Box::new(device), discover_rm_device_ids());
        let _ = client.list_displays()?;
        Ok(client)
    }

    /// Construtor para injecao de transporte customizado (ex: `MockNvkmsTransport` em testes).
    pub fn with_transport(transport: Box<dyn NvkmsTransport>, rm_device_ids: Vec<u32>) -> Self {
        let ids = if rm_device_ids.is_empty() {
            vec![0]
        } else {
            rm_device_ids
        };
        Self {
            transport: Mutex::new(transport),
            rm_device_ids: ids,
        }
    }

    /// Enumera todas as saidas NVKMS mapeadas para nomes DRM/KScreen (`DP-1`, `HDMI-A-1`, etc.)
    /// em modo estritamente somente leitura.
    pub fn list_displays(&self) -> Result<Vec<NvkmsDisplayInfo>, NvkmsError> {
        let guard = self
            .transport
            .lock()
            .map_err(|_| NvkmsError::LockPoisoned)?;
        let transport: &dyn NvkmsTransport = guard.as_ref();

        let mut all_displays = Vec::new();
        let mut drm_type_counters: HashMap<&'static str, u32> = HashMap::new();
        let mut any_device_ok = false;
        let mut last_error: Option<NvkmsError> = None;

        for &rm_device_id in &self.rm_device_ids {
            match DeviceGuard::alloc(transport, rm_device_id) {
                Ok(dev) => {
                    any_device_ok = true;
                    let displays = enumerate_device_displays(
                        transport,
                        &dev,
                        rm_device_id,
                        &mut drm_type_counters,
                    )?;
                    all_displays.extend(displays);
                }
                Err(err @ NvkmsError::AbiMismatch { .. }) => return Err(err),
                Err(err) => {
                    debug!(rm_device_id, "AllocDevice ignorado durante listagem: {err}");
                    last_error = Some(err);
                }
            }
        }

        if !any_device_ok {
            if let Some(err) = last_error {
                return Err(err);
            }
        }

        Ok(all_displays)
    }

    /// Le o valor atual de Digital Vibrance de uma saida (`DP-1`, `HDMI-A-1`, etc.).
    pub fn get_digital_vibrance(&self, output_name: &str) -> Result<i32, NvkmsError> {
        validate_output_name(output_name)?;

        let displays = self.list_displays()?;
        let display = displays
            .into_iter()
            .find(|d| d.output_name == output_name)
            .ok_or_else(|| NvkmsError::OutputNotFound(output_name.to_owned()))?;

        display
            .vibrance
            .ok_or_else(|| NvkmsError::AttributeUnsupported {
                output: output_name.to_owned(),
                attribute: String::from("DIGITAL_VIBRANCE"),
            })
    }

    /// Aplica Digital Vibrance na saida especificada, validando `-1024..=1023` antes de
    /// qualquer ioctl e respeitando tambem a faixa retornada por `GetDpyAttributeValidValues`.
    pub fn set_digital_vibrance(&self, output_name: &str, value: i32) -> Result<(), NvkmsError> {
        validate_output_name(output_name)?;
        if !(DIGITAL_VIBRANCE_MIN..=DIGITAL_VIBRANCE_MAX).contains(&value) {
            return Err(NvkmsError::VibranceOutOfRange {
                value,
                min: DIGITAL_VIBRANCE_MIN,
                max: DIGITAL_VIBRANCE_MAX,
            });
        }

        let guard = self
            .transport
            .lock()
            .map_err(|_| NvkmsError::LockPoisoned)?;
        let transport: &dyn NvkmsTransport = guard.as_ref();

        let mut drm_type_counters: HashMap<&'static str, u32> = HashMap::new();
        let mut any_device_ok = false;
        let mut last_error: Option<NvkmsError> = None;

        for &rm_device_id in &self.rm_device_ids {
            let dev = match DeviceGuard::alloc(transport, rm_device_id) {
                Ok(dev) => {
                    any_device_ok = true;
                    dev
                }
                Err(err @ NvkmsError::AbiMismatch { .. }) => return Err(err),
                Err(err) => {
                    last_error = Some(err);
                    continue;
                }
            };

            let displays =
                enumerate_device_displays(transport, &dev, rm_device_id, &mut drm_type_counters)?;
            if let Some(target) = displays.into_iter().find(|d| d.output_name == output_name) {
                let valid = query_dpy_attribute_valid_values(
                    transport,
                    dev.device_handle(),
                    target.disp_handle,
                    target.dpy_id,
                    ffi::NV_KMS_DPY_ATTRIBUTE_DIGITAL_VIBRANCE,
                )?;

                if valid.writable == 0 || valid.type_ != ffi::NV_KMS_ATTRIBUTE_TYPE_RANGE {
                    return Err(NvkmsError::AttributeUnsupported {
                        output: output_name.to_owned(),
                        attribute: String::from("DIGITAL_VIBRANCE"),
                    });
                }

                // SAFETY: `valid.type_ == NV_KMS_ATTRIBUTE_TYPE_RANGE` ativa a variante `u.range`.
                let range = unsafe { valid.u.range };
                let val64 = i64::from(value);
                if val64 < range.min || val64 > range.max {
                    return Err(NvkmsError::VibranceOutOfRange {
                        value,
                        min: i32::try_from(range.min).unwrap_or(DIGITAL_VIBRANCE_MIN),
                        max: i32::try_from(range.max).unwrap_or(DIGITAL_VIBRANCE_MAX),
                    });
                }

                let mut set_params = zeroed_box::<ffi::NvKmsSetDpyAttributeParams>();
                set_params.request.deviceHandle = dev.device_handle();
                set_params.request.dispHandle = target.disp_handle;
                set_params.request.dpyId = ffi::NVDpyId {
                    opaqueDpyId: target.dpy_id,
                };
                set_params.request.attribute = ffi::NV_KMS_DPY_ATTRIBUTE_DIGITAL_VIBRANCE;
                set_params.request.value = i64::from(value);

                ioctl_typed(
                    transport,
                    ffi::NVKMS_IOCTL_SET_DPY_ATTRIBUTE,
                    &mut *set_params,
                )?;
                return Ok(());
            }
        }

        if !any_device_ok {
            if let Some(err) = last_error {
                return Err(err);
            }
        }

        Err(NvkmsError::OutputNotFound(output_name.to_owned()))
    }

    /// Aplica o espaco de cor (`RGB`, `YCbCr422`, `YCbCr444`) na saida via
    /// `NV_KMS_DPY_ATTRIBUTE_REQUESTED_COLOR_SPACE`.
    pub fn set_color_space(
        &self,
        output_name: &str,
        color_space: ColorSpace,
    ) -> Result<(), NvkmsError> {
        let raw_value = match color_space {
            ColorSpace::Rgb => i64::from(ffi::NV_KMS_DPY_ATTRIBUTE_REQUESTED_COLOR_SPACE_RGB),
            ColorSpace::YCbCr422 => {
                i64::from(ffi::NV_KMS_DPY_ATTRIBUTE_REQUESTED_COLOR_SPACE_YCbCr422)
            }
            ColorSpace::YCbCr444 => {
                i64::from(ffi::NV_KMS_DPY_ATTRIBUTE_REQUESTED_COLOR_SPACE_YCbCr444)
            }
            ColorSpace::YCbCr420 => {
                return Err(NvkmsError::AttributeUnsupported {
                    output: output_name.to_owned(),
                    attribute: String::from("REQUESTED_COLOR_SPACE(YCbCr420)"),
                });
            }
        };
        self.set_intbits_or_enum_dpy_attribute(
            output_name,
            ffi::NV_KMS_DPY_ATTRIBUTE_REQUESTED_COLOR_SPACE,
            raw_value,
            "REQUESTED_COLOR_SPACE",
        )
    }

    /// Aplica o intervalo dinamico de cor (`Full` ou `Limited`) na saida via
    /// `NV_KMS_DPY_ATTRIBUTE_REQUESTED_COLOR_RANGE`.
    pub fn set_color_range(
        &self,
        output_name: &str,
        color_range: ColorRange,
    ) -> Result<(), NvkmsError> {
        let raw_value = match color_range {
            ColorRange::Full => i64::from(ffi::NV_KMS_DPY_ATTRIBUTE_COLOR_RANGE_FULL),
            ColorRange::Limited => i64::from(ffi::NV_KMS_DPY_ATTRIBUTE_COLOR_RANGE_LIMITED),
        };
        self.set_intbits_or_enum_dpy_attribute(
            output_name,
            ffi::NV_KMS_DPY_ATTRIBUTE_REQUESTED_COLOR_RANGE,
            raw_value,
            "REQUESTED_COLOR_RANGE",
        )
    }

    fn set_intbits_or_enum_dpy_attribute(
        &self,
        output_name: &str,
        attribute: ffi::NvKmsDpyAttribute,
        value: i64,
        attribute_label: &'static str,
    ) -> Result<(), NvkmsError> {
        validate_output_name(output_name)?;

        let guard = self
            .transport
            .lock()
            .map_err(|_| NvkmsError::LockPoisoned)?;
        let transport: &dyn NvkmsTransport = guard.as_ref();

        let mut drm_type_counters: HashMap<&'static str, u32> = HashMap::new();
        let mut any_device_ok = false;
        let mut last_error: Option<NvkmsError> = None;

        for &rm_device_id in &self.rm_device_ids {
            let dev = match DeviceGuard::alloc(transport, rm_device_id) {
                Ok(dev) => {
                    any_device_ok = true;
                    dev
                }
                Err(err @ NvkmsError::AbiMismatch { .. }) => return Err(err),
                Err(err) => {
                    last_error = Some(err);
                    continue;
                }
            };

            let displays =
                enumerate_device_displays(transport, &dev, rm_device_id, &mut drm_type_counters)?;
            if let Some(target) = displays.into_iter().find(|d| d.output_name == output_name) {
                let valid = query_dpy_attribute_valid_values(
                    transport,
                    dev.device_handle(),
                    target.disp_handle,
                    target.dpy_id,
                    attribute,
                )?;
                if valid.writable == 0 {
                    return Err(NvkmsError::AttributeUnsupported {
                        output: output_name.to_owned(),
                        attribute: attribute_label.to_owned(),
                    });
                }
                if valid.type_ == ffi::NV_KMS_ATTRIBUTE_TYPE_INTBITS {
                    // SAFETY: `valid.type_ == NV_KMS_ATTRIBUTE_TYPE_INTBITS` ativa `u.bits`.
                    let bits = unsafe { valid.u.bits.ints };
                    let bit_idx = u32::try_from(value).ok();
                    let supported = bit_idx
                        .filter(|&idx| idx < 32)
                        .is_some_and(|idx| (bits & (1u32 << idx)) != 0);
                    if !supported {
                        return Err(NvkmsError::AttributeUnsupported {
                            output: output_name.to_owned(),
                            attribute: format!("{attribute_label}({value})"),
                        });
                    }
                } else if valid.type_ == ffi::NV_KMS_ATTRIBUTE_TYPE_RANGE {
                    // SAFETY: `valid.type_ == NV_KMS_ATTRIBUTE_TYPE_RANGE` ativa `u.range`.
                    let range = unsafe { valid.u.range };
                    if value < range.min || value > range.max {
                        return Err(NvkmsError::AttributeUnsupported {
                            output: output_name.to_owned(),
                            attribute: format!("{attribute_label}({value})"),
                        });
                    }
                }

                let mut set_params = zeroed_box::<ffi::NvKmsSetDpyAttributeParams>();
                set_params.request.deviceHandle = dev.device_handle();
                set_params.request.dispHandle = target.disp_handle;
                set_params.request.dpyId = ffi::NVDpyId {
                    opaqueDpyId: target.dpy_id,
                };
                set_params.request.attribute = attribute;
                set_params.request.value = value;

                ioctl_typed(
                    transport,
                    ffi::NVKMS_IOCTL_SET_DPY_ATTRIBUTE,
                    &mut *set_params,
                )?;
                return Ok(());
            }
        }

        if !any_device_ok {
            if let Some(err) = last_error {
                return Err(err);
            }
        }

        Err(NvkmsError::OutputNotFound(output_name.to_owned()))
    }
}

#[derive(Debug, Clone)]
struct ConnectorStaticInfo {
    connector_type: ffi::NvKmsConnectorType,
    type_index: u32,
    physical_index: u32,
    dynamic_dpy_ids: Vec<u32>,
}

#[derive(Debug, Clone)]
struct DpyStaticInfo {
    dpy_id: u32,
    connector_handle: u32,
    mobile_internal: bool,
    dp_address: String,
    is_dp_mst: bool,
}

fn enumerate_device_displays(
    transport: &dyn NvkmsTransport,
    dev: &DeviceGuard<'_>,
    rm_device_id: u32,
    drm_type_counters: &mut HashMap<&'static str, u32>,
) -> Result<Vec<NvkmsDisplayInfo>, NvkmsError> {
    let mut results: Vec<NvkmsDisplayInfo> = Vec::new();
    // Espelha `nv_drm_get_connector` em `nvidia-drm-connector.c`: conectores fisicos
    // compartilhados (ex: DP++ com protocolo DP + TMDS, ou DVI-I com VGA + TMDS)
    // possuem o mesmo `(physicalIndex, type, mobileInternal, dpAddress)` na mesma GPU
    // e geram um unico nome DRM (`DP-1`, `DVI-I-1`, etc.). Os contadores `drm_type_counters`
    // sao compartilhados entre GPUs para evitar colisao de `output_name` em multi-GPU.
    let mut physical_dedup: HashMap<(u32, ffi::NvKmsConnectorType, bool, String), String> =
        HashMap::new();

    for &disp_handle in dev.disp_handles() {
        let mut disp_params = zeroed_box::<ffi::NvKmsQueryDispParams>();
        disp_params.request.deviceHandle = dev.device_handle();
        disp_params.request.dispHandle = disp_handle;
        ioctl_typed(transport, ffi::NVKMS_IOCTL_QUERY_DISP, &mut *disp_params)?;

        let num_connectors = usize::try_from(disp_params.reply.numConnectors)
            .unwrap_or(0)
            .min(disp_params.reply.connectorHandles.len());

        let mut connectors: HashMap<u32, ConnectorStaticInfo> = HashMap::new();
        for &connector_handle in &disp_params.reply.connectorHandles[..num_connectors] {
            if connector_handle == 0 {
                continue;
            }

            let mut conn_static = zeroed_box::<ffi::NvKmsQueryConnectorStaticDataParams>();
            conn_static.request.deviceHandle = dev.device_handle();
            conn_static.request.dispHandle = disp_handle;
            conn_static.request.connectorHandle = connector_handle;
            ioctl_typed(
                transport,
                ffi::NVKMS_IOCTL_QUERY_CONNECTOR_STATIC_DATA,
                &mut *conn_static,
            )?;

            let mut conn_dynamic = zeroed_box::<ffi::NvKmsQueryConnectorDynamicDataParams>();
            conn_dynamic.request.deviceHandle = dev.device_handle();
            conn_dynamic.request.dispHandle = disp_handle;
            conn_dynamic.request.connectorHandle = connector_handle;
            let dynamic_dpy_ids = match ioctl_typed(
                transport,
                ffi::NVKMS_IOCTL_QUERY_CONNECTOR_DYNAMIC_DATA,
                &mut *conn_dynamic,
            ) {
                Ok(()) => iter_dpy_id_list(conn_dynamic.reply.dynamicDpyIdList.opaqueDpyIdList),
                Err(err) => {
                    debug!(
                        connector_handle,
                        "QueryConnectorDynamicData indisponivel: {err}"
                    );
                    Vec::new()
                }
            };

            connectors.insert(
                connector_handle,
                ConnectorStaticInfo {
                    connector_type: conn_static.reply.type_,
                    type_index: conn_static.reply.typeIndex,
                    physical_index: conn_static.reply.physicalIndex,
                    dynamic_dpy_ids,
                },
            );
        }

        // Espelha `nv_drm_enumerate_encoders_and_connectors`:
        // itera `validDpys` em ordem crescente de bits e, para cada static dpy,
        // inclui os dynamic MST dpys do conector ordenados por `dpAddress`.
        let mut ordered_dpys: Vec<DpyStaticInfo> = Vec::new();
        for static_dpy_id in iter_dpy_id_list(disp_params.reply.validDpys.opaqueDpyIdList) {
            let static_info = match query_dpy_static_data(
                transport,
                dev.device_handle(),
                disp_handle,
                static_dpy_id,
            ) {
                Ok(info) => info,
                Err(err) => {
                    debug!(
                        rm_device_id,
                        disp_handle,
                        static_dpy_id,
                        "QueryDpyStaticData falhou para dpy individual; ignorando: {err}"
                    );
                    continue;
                }
            };
            let connector_handle = static_info.connector_handle;
            ordered_dpys.push(static_info);

            if let Some(conn) = connectors.get(&connector_handle) {
                let mut mst_dpys = Vec::new();
                for &dyn_dpy_id in &conn.dynamic_dpy_ids {
                    if let Ok(dyn_info) = query_dpy_static_data(
                        transport,
                        dev.device_handle(),
                        disp_handle,
                        dyn_dpy_id,
                    ) {
                        if dyn_info.is_dp_mst {
                            mst_dpys.push(dyn_info);
                        }
                    }
                }
                mst_dpys.sort_by(|a, b| a.dp_address.cmp(&b.dp_address));
                ordered_dpys.extend(mst_dpys);
            }
        }

        for dpy in ordered_dpys {
            let Some(conn) = connectors.get(&dpy.connector_handle) else {
                continue;
            };

            let drm_prefix = connector_type_to_drm_prefix(conn.connector_type, dpy.mobile_internal);
            let output_name = if conn.physical_index != u32::MAX {
                let key = (
                    conn.physical_index,
                    conn.connector_type,
                    dpy.mobile_internal,
                    dpy.dp_address.clone(),
                );
                if let Some(existing) = physical_dedup.get(&key) {
                    existing.clone()
                } else {
                    let next_idx = drm_type_counters.entry(drm_prefix).or_insert(0);
                    *next_idx += 1;
                    let name = format!("{drm_prefix}-{next_idx}");
                    physical_dedup.insert(key, name.clone());
                    name
                }
            } else {
                let next_idx = drm_type_counters.entry(drm_prefix).or_insert(0);
                *next_idx += 1;
                format!("{drm_prefix}-{next_idx}")
            };

            let nvkms_name = format!(
                "{}-{}",
                nvkms_connector_type_name(conn.connector_type),
                conn.type_index
            );

            let mut dyn_params = zeroed_box::<ffi::NvKmsQueryDpyDynamicDataParams>();
            dyn_params.request.deviceHandle = dev.device_handle();
            dyn_params.request.dispHandle = disp_handle;
            dyn_params.request.dpyId = ffi::NVDpyId {
                opaqueDpyId: dpy.dpy_id,
            };
            if let Err(err) = ioctl_typed(
                transport,
                ffi::NVKMS_IOCTL_QUERY_DPY_DYNAMIC_DATA,
                &mut *dyn_params,
            ) {
                debug!(
                    rm_device_id,
                    disp_handle,
                    dpy_id = dpy.dpy_id,
                    output = %output_name,
                    "QueryDpyDynamicData falhou para dpy individual; ignorando: {err}"
                );
                continue;
            }
            let connected = dyn_params.reply.connected != 0;

            let (vibrance_min, vibrance_max) = match query_dpy_attribute_valid_values(
                transport,
                dev.device_handle(),
                disp_handle,
                dpy.dpy_id,
                ffi::NV_KMS_DPY_ATTRIBUTE_DIGITAL_VIBRANCE,
            ) {
                Ok(common) if common.type_ == ffi::NV_KMS_ATTRIBUTE_TYPE_RANGE => {
                    // SAFETY: `common.type_ == NV_KMS_ATTRIBUTE_TYPE_RANGE` ativa `u.range`.
                    let range = unsafe { common.u.range };
                    (
                        i32::try_from(range.min).unwrap_or(DIGITAL_VIBRANCE_MIN),
                        i32::try_from(range.max).unwrap_or(DIGITAL_VIBRANCE_MAX),
                    )
                }
                _ => (DIGITAL_VIBRANCE_MIN, DIGITAL_VIBRANCE_MAX),
            };

            let vibrance = match query_dpy_attribute_value(
                transport,
                dev.device_handle(),
                disp_handle,
                dpy.dpy_id,
                ffi::NV_KMS_DPY_ATTRIBUTE_DIGITAL_VIBRANCE,
            ) {
                Ok(v) => i32::try_from(v).ok(),
                Err(err) => {
                    debug!(
                        output = %output_name,
                        dpy_id = dpy.dpy_id,
                        "GetDpyAttribute(DIGITAL_VIBRANCE) indisponivel: {err}"
                    );
                    None
                }
            };

            let color_range = match query_dpy_attribute_value(
                transport,
                dev.device_handle(),
                disp_handle,
                dpy.dpy_id,
                ffi::NV_KMS_DPY_ATTRIBUTE_CURRENT_COLOR_RANGE,
            ) {
                Ok(v) => parse_color_range(v),
                Err(err) => {
                    debug!(
                        output = %output_name,
                        dpy_id = dpy.dpy_id,
                        "GetDpyAttribute(CURRENT_COLOR_RANGE) indisponivel: {err}"
                    );
                    None
                }
            };

            let color_space = match query_dpy_attribute_value(
                transport,
                dev.device_handle(),
                disp_handle,
                dpy.dpy_id,
                ffi::NV_KMS_DPY_ATTRIBUTE_CURRENT_COLOR_SPACE,
            ) {
                Ok(v) => parse_color_space(v),
                Err(err) => {
                    debug!(
                        output = %output_name,
                        dpy_id = dpy.dpy_id,
                        "GetDpyAttribute(CURRENT_COLOR_SPACE) indisponivel: {err}"
                    );
                    None
                }
            };

            let info = NvkmsDisplayInfo {
                output_name: output_name.clone(),
                nvkms_name,
                rm_device_id,
                disp_handle,
                dpy_id: dpy.dpy_id,
                connected,
                vibrance,
                vibrance_min,
                vibrance_max,
                color_range,
                color_space,
            };

            // Caso DVI-I possua dois dpyIds para o mesmo conector fisico, prioriza o conectado/ativo.
            if let Some(existing) = results
                .iter_mut()
                .find(|item| item.output_name == output_name)
            {
                if (!existing.connected && info.connected)
                    || (existing.vibrance.is_none() && info.vibrance.is_some())
                {
                    *existing = info;
                }
            } else {
                results.push(info);
            }
        }
    }

    Ok(results)
}

fn query_dpy_static_data(
    transport: &dyn NvkmsTransport,
    device_handle: ffi::NvKmsDeviceHandle,
    disp_handle: ffi::NvKmsDispHandle,
    dpy_id: u32,
) -> Result<DpyStaticInfo, NvkmsError> {
    let mut params = zeroed_box::<ffi::NvKmsQueryDpyStaticDataParams>();
    params.request.deviceHandle = device_handle;
    params.request.dispHandle = disp_handle;
    params.request.dpyId = ffi::NVDpyId {
        opaqueDpyId: dpy_id,
    };
    ioctl_typed(
        transport,
        ffi::NVKMS_IOCTL_QUERY_DPY_STATIC_DATA,
        &mut *params,
    )?;

    Ok(DpyStaticInfo {
        dpy_id,
        connector_handle: params.reply.connectorHandle,
        mobile_internal: params.reply.mobileInternal != 0,
        dp_address: c_char_array_to_string(&params.reply.dpAddress),
        is_dp_mst: params.reply.isDpMST != 0,
    })
}

fn query_dpy_attribute_value(
    transport: &dyn NvkmsTransport,
    device_handle: ffi::NvKmsDeviceHandle,
    disp_handle: ffi::NvKmsDispHandle,
    dpy_id: u32,
    attribute: ffi::NvKmsDpyAttribute,
) -> Result<i64, NvkmsError> {
    let mut params = zeroed_box::<ffi::NvKmsGetDpyAttributeParams>();
    params.request.deviceHandle = device_handle;
    params.request.dispHandle = disp_handle;
    params.request.dpyId = ffi::NVDpyId {
        opaqueDpyId: dpy_id,
    };
    params.request.attribute = attribute;
    ioctl_typed(transport, ffi::NVKMS_IOCTL_GET_DPY_ATTRIBUTE, &mut *params)?;
    Ok(params.reply.value)
}

fn query_dpy_attribute_valid_values(
    transport: &dyn NvkmsTransport,
    device_handle: ffi::NvKmsDeviceHandle,
    disp_handle: ffi::NvKmsDispHandle,
    dpy_id: u32,
    attribute: ffi::NvKmsDpyAttribute,
) -> Result<ffi::NvKmsAttributeValidValuesCommonReply, NvkmsError> {
    let mut params = zeroed_box::<ffi::NvKmsGetDpyAttributeValidValuesParams>();
    params.request.deviceHandle = device_handle;
    params.request.dispHandle = disp_handle;
    params.request.dpyId = ffi::NVDpyId {
        opaqueDpyId: dpy_id,
    };
    params.request.attribute = attribute;
    ioctl_typed(
        transport,
        ffi::NVKMS_IOCTL_GET_DPY_ATTRIBUTE_VALID_VALUES,
        &mut *params,
    )?;
    Ok(params.reply.common)
}

pub fn connector_type_to_drm_prefix(
    connector_type: ffi::NvKmsConnectorType,
    mobile_internal: bool,
) -> &'static str {
    match connector_type {
        ffi::NVKMS_CONNECTOR_TYPE_DP => {
            if mobile_internal {
                "eDP"
            } else {
                "DP"
            }
        }
        ffi::NVKMS_CONNECTOR_TYPE_DP_SERIALIZER => "DP",
        ffi::NVKMS_CONNECTOR_TYPE_HDMI => "HDMI-A",
        ffi::NVKMS_CONNECTOR_TYPE_DVI_D => "DVI-D",
        ffi::NVKMS_CONNECTOR_TYPE_DVI_I => "DVI-I",
        ffi::NVKMS_CONNECTOR_TYPE_VGA => "VGA",
        ffi::NVKMS_CONNECTOR_TYPE_LVDS => "LVDS",
        ffi::NVKMS_CONNECTOR_TYPE_DSI => "DSI",
        _ => "Unknown",
    }
}

fn nvkms_connector_type_name(connector_type: ffi::NvKmsConnectorType) -> &'static str {
    match connector_type {
        ffi::NVKMS_CONNECTOR_TYPE_DP => "DP",
        ffi::NVKMS_CONNECTOR_TYPE_VGA => "VGA",
        ffi::NVKMS_CONNECTOR_TYPE_DVI_I => "DVI-I",
        ffi::NVKMS_CONNECTOR_TYPE_DVI_D => "DVI-D",
        ffi::NVKMS_CONNECTOR_TYPE_ADC => "ADC",
        ffi::NVKMS_CONNECTOR_TYPE_LVDS => "LVDS",
        ffi::NVKMS_CONNECTOR_TYPE_HDMI => "HDMI",
        ffi::NVKMS_CONNECTOR_TYPE_USBC => "USB-C",
        ffi::NVKMS_CONNECTOR_TYPE_DSI => "DSI",
        ffi::NVKMS_CONNECTOR_TYPE_DP_SERIALIZER => "DP-SERIALIZER",
        _ => "Unknown",
    }
}

fn iter_dpy_id_list(bitmask: u32) -> Vec<u32> {
    let mut ids = Vec::new();
    for bit in 0..32u32 {
        let candidate = 1u32 << bit;
        if (bitmask & candidate) != 0 {
            ids.push(candidate);
        }
    }
    ids
}

fn c_char_array_to_string(buf: &[std::ffi::c_char]) -> String {
    if buf.contains(&0) {
        // SAFETY: `buf` contem ao menos um byte nulo antes do fim do slice.
        let cstr = unsafe { CStr::from_ptr(buf.as_ptr()) };
        cstr.to_string_lossy().into_owned()
    } else {
        let bytes: Vec<u8> = buf.iter().map(|&c| c as u8).collect();
        String::from_utf8_lossy(&bytes).into_owned()
    }
}

fn parse_color_range(value: i64) -> Option<ColorRange> {
    match u32::try_from(value).ok()? {
        ffi::NV_KMS_DPY_ATTRIBUTE_COLOR_RANGE_FULL => Some(ColorRange::Full),
        ffi::NV_KMS_DPY_ATTRIBUTE_COLOR_RANGE_LIMITED => Some(ColorRange::Limited),
        _ => None,
    }
}

fn parse_color_space(value: i64) -> Option<ColorSpace> {
    match u32::try_from(value).ok()? {
        ffi::NV_KMS_DPY_ATTRIBUTE_CURRENT_COLOR_SPACE_RGB => Some(ColorSpace::Rgb),
        ffi::NV_KMS_DPY_ATTRIBUTE_CURRENT_COLOR_SPACE_YCbCr422 => Some(ColorSpace::YCbCr422),
        ffi::NV_KMS_DPY_ATTRIBUTE_CURRENT_COLOR_SPACE_YCbCr444 => Some(ColorSpace::YCbCr444),
        ffi::NV_KMS_DPY_ATTRIBUTE_CURRENT_COLOR_SPACE_YCbCr420 => Some(ColorSpace::YCbCr420),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::size_of;
    use std::sync::{Arc, Mutex as StdMutex};

    #[derive(Debug, Default)]
    struct MockState {
        calls: Vec<u32>,
        alloc_version_seen: Option<String>,
        free_calls: usize,
        vibrance_by_dpy: HashMap<u32, i64>,
        vibrance_range: (i64, i64),
        vibrance_attr_type: ffi::NvKmsAttributeType,
        fail_static_dpy: Option<u32>,
        fail_dynamic_dpy: Option<u32>,
        fail_set_dpy_attribute: bool,
    }

    struct MockNvkmsTransport {
        state: Arc<StdMutex<MockState>>,
    }

    impl MockNvkmsTransport {
        fn new() -> (Self, Arc<StdMutex<MockState>>) {
            let mut vibrance_by_dpy = HashMap::new();
            vibrance_by_dpy.insert(0x0000_0100, 128);
            let state = Arc::new(StdMutex::new(MockState {
                calls: Vec::new(),
                alloc_version_seen: None,
                free_calls: 0,
                vibrance_by_dpy,
                vibrance_range: (-1024, 1023),
                vibrance_attr_type: ffi::NV_KMS_ATTRIBUTE_TYPE_RANGE,
                fail_static_dpy: None,
                fail_dynamic_dpy: None,
                fail_set_dpy_attribute: false,
            }));
            (
                Self {
                    state: Arc::clone(&state),
                },
                state,
            )
        }
    }

    fn as_mut_struct<T>(payload: &mut [u8]) -> &mut T {
        assert_eq!(payload.len(), size_of::<T>());
        assert_eq!(payload.as_ptr() as usize % std::mem::align_of::<T>(), 0);
        // SAFETY: nos testes o payload vem diretamente de `ioctl_typed::<T>` com tamanho
        // e alinhamento verificados acima para `T`.
        unsafe { &mut *payload.as_mut_ptr().cast::<T>() }
    }

    impl NvkmsTransport for MockNvkmsTransport {
        fn ioctl_raw(&self, cmd: u32, payload: &mut [u8]) -> Result<(), NvkmsError> {
            let mut state = self.state.lock().unwrap();
            state.calls.push(cmd);

            match cmd {
                ffi::NVKMS_IOCTL_ALLOC_DEVICE => {
                    let params = as_mut_struct::<ffi::NvKmsAllocDeviceParams>(payload);
                    let version = c_char_array_to_string(&params.request.versionString);
                    state.alloc_version_seen = Some(version.clone());
                    assert_eq!(version, NVKMS_HEADER_VERSION);
                    assert_eq!(params.request.tryInferSliMosaicFromExistingDevice, 1);
                    assert_eq!(params.request.no3d, 1);
                    assert_eq!(params.request.enableConsoleHotplugHandling, 0);

                    params.reply.status = ffi::NVKMS_ALLOC_DEVICE_STATUS_SUCCESS;
                    params.reply.deviceHandle = 1;
                    params.reply.numDisps = 1;
                    params.reply.dispHandles[0] = 10;
                    Ok(())
                }
                ffi::NVKMS_IOCTL_FREE_DEVICE => {
                    let params = as_mut_struct::<ffi::NvKmsFreeDeviceParams>(payload);
                    assert_eq!(params.request.deviceHandle, 1);
                    state.free_calls += 1;
                    Ok(())
                }
                ffi::NVKMS_IOCTL_QUERY_DISP => {
                    let params = as_mut_struct::<ffi::NvKmsQueryDispParams>(payload);
                    assert_eq!(params.request.deviceHandle, 1);
                    assert_eq!(params.request.dispHandle, 10);
                    // DP-1 (0x100) e HDMI-A-1 (0x200)
                    params.reply.validDpys.opaqueDpyIdList = 0x0000_0100 | 0x0000_0200;
                    params.reply.numConnectors = 2;
                    params.reply.connectorHandles[0] = 100;
                    params.reply.connectorHandles[1] = 200;
                    Ok(())
                }
                ffi::NVKMS_IOCTL_QUERY_CONNECTOR_STATIC_DATA => {
                    let params = as_mut_struct::<ffi::NvKmsQueryConnectorStaticDataParams>(payload);
                    match params.request.connectorHandle {
                        100 => {
                            params.reply.dpyId.opaqueDpyId = 0x0000_0100;
                            params.reply.isDP = 1;
                            params.reply.type_ = ffi::NVKMS_CONNECTOR_TYPE_DP;
                            params.reply.typeIndex = 0;
                            params.reply.physicalIndex = 0;
                        }
                        200 => {
                            params.reply.dpyId.opaqueDpyId = 0x0000_0200;
                            params.reply.isDP = 0;
                            params.reply.type_ = ffi::NVKMS_CONNECTOR_TYPE_HDMI;
                            params.reply.typeIndex = 0;
                            params.reply.physicalIndex = 1;
                        }
                        other => panic!("connectorHandle inesperado: {other}"),
                    }
                    Ok(())
                }
                ffi::NVKMS_IOCTL_QUERY_CONNECTOR_DYNAMIC_DATA => {
                    let params =
                        as_mut_struct::<ffi::NvKmsQueryConnectorDynamicDataParams>(payload);
                    params.reply.detectComplete = 1;
                    params.reply.dynamicDpyIdList.opaqueDpyIdList = 0;
                    Ok(())
                }
                ffi::NVKMS_IOCTL_QUERY_DPY_STATIC_DATA => {
                    let params = as_mut_struct::<ffi::NvKmsQueryDpyStaticDataParams>(payload);
                    if state.fail_static_dpy == Some(params.request.dpyId.opaqueDpyId) {
                        return Err(NvkmsError::IoctlFailed {
                            cmd,
                            errno: libc::EINVAL,
                            message: String::from("falha simulada em QueryDpyStaticData"),
                        });
                    }
                    match params.request.dpyId.opaqueDpyId {
                        0x0000_0100 => {
                            params.reply.connectorHandle = 100;
                            params.reply.mobileInternal = 0;
                            params.reply.isDpMST = 0;
                        }
                        0x0000_0200 => {
                            params.reply.connectorHandle = 200;
                            params.reply.mobileInternal = 0;
                            params.reply.isDpMST = 0;
                        }
                        other => panic!("dpyId inesperado: {other:#x}"),
                    }
                    Ok(())
                }
                ffi::NVKMS_IOCTL_QUERY_DPY_DYNAMIC_DATA => {
                    let params = as_mut_struct::<ffi::NvKmsQueryDpyDynamicDataParams>(payload);
                    if state.fail_dynamic_dpy == Some(params.request.dpyId.opaqueDpyId) {
                        return Err(NvkmsError::IoctlFailed {
                            cmd,
                            errno: libc::EIO,
                            message: String::from("falha simulada em QueryDpyDynamicData"),
                        });
                    }
                    params.reply.connected =
                        u8::from(params.request.dpyId.opaqueDpyId == 0x0000_0100);
                    Ok(())
                }
                ffi::NVKMS_IOCTL_GET_DPY_ATTRIBUTE_VALID_VALUES => {
                    let params =
                        as_mut_struct::<ffi::NvKmsGetDpyAttributeValidValuesParams>(payload);
                    if params.request.dpyId.opaqueDpyId != 0x0000_0100 {
                        return Err(NvkmsError::IoctlFailed {
                            cmd,
                            errno: libc::EPERM,
                            message: String::from("dpy inativo"),
                        });
                    }
                    params.reply.common.readable = 1;
                    params.reply.common.writable = 1;
                    params.reply.common.type_ = state.vibrance_attr_type;
                    if state.vibrance_attr_type == ffi::NV_KMS_ATTRIBUTE_TYPE_RANGE {
                        params.reply.common.u.range.min = state.vibrance_range.0;
                        params.reply.common.u.range.max = state.vibrance_range.1;
                    }
                    Ok(())
                }
                ffi::NVKMS_IOCTL_GET_DPY_ATTRIBUTE => {
                    let params = as_mut_struct::<ffi::NvKmsGetDpyAttributeParams>(payload);
                    if params.request.dpyId.opaqueDpyId != 0x0000_0100 {
                        return Err(NvkmsError::IoctlFailed {
                            cmd,
                            errno: libc::EPERM,
                            message: String::from("dpy inativo"),
                        });
                    }
                    match params.request.attribute {
                        ffi::NV_KMS_DPY_ATTRIBUTE_DIGITAL_VIBRANCE => {
                            params.reply.value =
                                *state.vibrance_by_dpy.get(&0x0000_0100).unwrap_or(&0);
                            Ok(())
                        }
                        ffi::NV_KMS_DPY_ATTRIBUTE_CURRENT_COLOR_RANGE => {
                            params.reply.value =
                                i64::from(ffi::NV_KMS_DPY_ATTRIBUTE_COLOR_RANGE_FULL);
                            Ok(())
                        }
                        ffi::NV_KMS_DPY_ATTRIBUTE_CURRENT_COLOR_SPACE => {
                            params.reply.value =
                                i64::from(ffi::NV_KMS_DPY_ATTRIBUTE_CURRENT_COLOR_SPACE_RGB);
                            Ok(())
                        }
                        _ => Err(NvkmsError::IoctlFailed {
                            cmd,
                            errno: libc::EPERM,
                            message: String::from("atributo nao suportado"),
                        }),
                    }
                }
                ffi::NVKMS_IOCTL_SET_DPY_ATTRIBUTE => {
                    let params = as_mut_struct::<ffi::NvKmsSetDpyAttributeParams>(payload);
                    assert_eq!(
                        params.request.attribute,
                        ffi::NV_KMS_DPY_ATTRIBUTE_DIGITAL_VIBRANCE
                    );
                    if state.fail_set_dpy_attribute {
                        return Err(NvkmsError::IoctlFailed {
                            cmd,
                            errno: libc::EPERM,
                            message: String::from("falha simulada no SetDpyAttribute"),
                        });
                    }
                    state
                        .vibrance_by_dpy
                        .insert(params.request.dpyId.opaqueDpyId, params.request.value);
                    Ok(())
                }
                other => panic!("cmd ioctl nao tratado no mock: {other}"),
            }
        }
    }

    #[test]
    fn mock_transport_runs_full_flow_and_always_calls_free_device_on_drop() {
        let (mock, state) = MockNvkmsTransport::new();
        let client = NvkmsClient::with_transport(Box::new(mock), vec![0]);

        let displays = client.list_displays().unwrap();
        assert_eq!(displays.len(), 2);

        assert_eq!(displays[0].output_name, "DP-1");
        assert_eq!(displays[0].nvkms_name, "DP-0");
        assert!(displays[0].connected);
        assert_eq!(displays[0].vibrance, Some(128));
        assert_eq!(displays[0].vibrance_min, -1024);
        assert_eq!(displays[0].vibrance_max, 1023);
        assert_eq!(displays[0].color_range, Some(ColorRange::Full));
        assert_eq!(displays[0].color_space, Some(ColorSpace::Rgb));

        assert_eq!(displays[1].output_name, "HDMI-A-1");
        assert_eq!(displays[1].nvkms_name, "HDMI-0");
        assert!(!displays[1].connected);
        assert_eq!(displays[1].vibrance, None);

        assert_eq!(client.get_digital_vibrance("DP-1").unwrap(), 128);
        assert!(matches!(
            client.get_digital_vibrance("HDMI-A-1"),
            Err(NvkmsError::AttributeUnsupported { .. })
        ));

        client.set_digital_vibrance("DP-1", 512).unwrap();
        assert_eq!(client.get_digital_vibrance("DP-1").unwrap(), 512);

        let snapshot = state.lock().unwrap();
        assert_eq!(
            snapshot.alloc_version_seen.as_deref(),
            Some(NVKMS_HEADER_VERSION)
        );
        // 4 operacoes (list_displays + 2x get_digital_vibrance + set_digital_vibrance) + 1 get final = 5 alloc/free
        assert_eq!(snapshot.free_calls, 5);
        assert!(snapshot.calls.contains(&ffi::NVKMS_IOCTL_ALLOC_DEVICE));
        assert!(snapshot.calls.contains(&ffi::NVKMS_IOCTL_QUERY_DISP));
        assert!(snapshot
            .calls
            .contains(&ffi::NVKMS_IOCTL_QUERY_CONNECTOR_STATIC_DATA));
        assert!(snapshot
            .calls
            .contains(&ffi::NVKMS_IOCTL_QUERY_CONNECTOR_DYNAMIC_DATA));
        assert!(snapshot
            .calls
            .contains(&ffi::NVKMS_IOCTL_QUERY_DPY_STATIC_DATA));
        assert!(snapshot
            .calls
            .contains(&ffi::NVKMS_IOCTL_QUERY_DPY_DYNAMIC_DATA));
        assert!(snapshot
            .calls
            .contains(&ffi::NVKMS_IOCTL_GET_DPY_ATTRIBUTE_VALID_VALUES));
        assert!(snapshot.calls.contains(&ffi::NVKMS_IOCTL_GET_DPY_ATTRIBUTE));
        assert!(snapshot.calls.contains(&ffi::NVKMS_IOCTL_SET_DPY_ATTRIBUTE));
        assert!(snapshot.calls.contains(&ffi::NVKMS_IOCTL_FREE_DEVICE));
        assert_eq!(
            *snapshot.calls.last().unwrap(),
            ffi::NVKMS_IOCTL_FREE_DEVICE
        );
    }

    #[test]
    fn set_digital_vibrance_rejects_out_of_range_before_any_ioctl() {
        let (mock, state) = MockNvkmsTransport::new();
        let client = NvkmsClient::with_transport(Box::new(mock), vec![0]);

        assert!(matches!(
            client.set_digital_vibrance("DP-1", -1025),
            Err(NvkmsError::VibranceOutOfRange {
                value: -1025,
                min: -1024,
                max: 1023
            })
        ));
        assert!(matches!(
            client.set_digital_vibrance("DP-1", 1024),
            Err(NvkmsError::VibranceOutOfRange {
                value: 1024,
                min: -1024,
                max: 1023
            })
        ));
        assert!(
            state.lock().unwrap().calls.is_empty(),
            "nenhuma ioctl deve ser emitida quando o valor ja viola -1024..=1023"
        );
    }

    #[test]
    fn set_digital_vibrance_respects_kernel_valid_values_and_frees_device_on_error() {
        let (mock, state) = MockNvkmsTransport::new();
        state.lock().unwrap().vibrance_range = (-512, 511);
        let client = NvkmsClient::with_transport(Box::new(mock), vec![0]);

        assert!(matches!(
            client.set_digital_vibrance("DP-1", 700),
            Err(NvkmsError::VibranceOutOfRange {
                value: 700,
                min: -512,
                max: 511
            })
        ));

        let snapshot = state.lock().unwrap();
        assert!(!snapshot.calls.contains(&ffi::NVKMS_IOCTL_SET_DPY_ATTRIBUTE));
        assert_eq!(snapshot.free_calls, 1);
    }

    #[test]
    fn device_guard_calls_free_device_even_when_set_dpy_attribute_fails() {
        let (mock, state) = MockNvkmsTransport::new();
        state.lock().unwrap().fail_set_dpy_attribute = true;
        let client = NvkmsClient::with_transport(Box::new(mock), vec![0]);

        assert!(matches!(
            client.set_digital_vibrance("DP-1", 100),
            Err(NvkmsError::IoctlFailed {
                cmd: ffi::NVKMS_IOCTL_SET_DPY_ATTRIBUTE,
                ..
            })
        ));

        let snapshot = state.lock().unwrap();
        assert_eq!(snapshot.free_calls, 1);
        assert_eq!(
            *snapshot.calls.last().unwrap(),
            ffi::NVKMS_IOCTL_FREE_DEVICE
        );
    }

    #[test]
    fn connector_type_mapping_matches_drm_conventions() {
        assert_eq!(
            connector_type_to_drm_prefix(ffi::NVKMS_CONNECTOR_TYPE_DP, false),
            "DP"
        );
        assert_eq!(
            connector_type_to_drm_prefix(ffi::NVKMS_CONNECTOR_TYPE_DP, true),
            "eDP"
        );
        assert_eq!(
            connector_type_to_drm_prefix(ffi::NVKMS_CONNECTOR_TYPE_HDMI, false),
            "HDMI-A"
        );
        assert_eq!(
            connector_type_to_drm_prefix(ffi::NVKMS_CONNECTOR_TYPE_DVI_D, false),
            "DVI-D"
        );
        assert_eq!(
            connector_type_to_drm_prefix(ffi::NVKMS_CONNECTOR_TYPE_DVI_I, false),
            "DVI-I"
        );
        assert_eq!(
            connector_type_to_drm_prefix(ffi::NVKMS_CONNECTOR_TYPE_VGA, false),
            "VGA"
        );
        assert_eq!(
            connector_type_to_drm_prefix(ffi::NVKMS_CONNECTOR_TYPE_LVDS, false),
            "LVDS"
        );
        assert_eq!(
            connector_type_to_drm_prefix(ffi::NVKMS_CONNECTOR_TYPE_DSI, false),
            "DSI"
        );
    }

    #[test]
    fn alloc_device_version_mismatch_with_eperm_maps_to_abi_mismatch_without_free() {
        struct VersionMismatchTransport {
            calls: Arc<StdMutex<Vec<u32>>>,
        }

        impl NvkmsTransport for VersionMismatchTransport {
            fn ioctl_raw(&self, cmd: u32, payload: &mut [u8]) -> Result<(), NvkmsError> {
                self.calls.lock().unwrap().push(cmd);
                if cmd == ffi::NVKMS_IOCTL_ALLOC_DEVICE {
                    let params = as_mut_struct::<ffi::NvKmsAllocDeviceParams>(payload);
                    params.reply.status = ffi::NVKMS_ALLOC_DEVICE_STATUS_VERSION_MISMATCH;
                    return Err(NvkmsError::IoctlFailed {
                        cmd,
                        errno: libc::EPERM,
                        message: String::from("Operation not permitted"),
                    });
                }
                panic!("cmd inesperado apos falha em AllocDevice: {cmd}");
            }
        }

        let calls = Arc::new(StdMutex::new(Vec::new()));
        let transport = VersionMismatchTransport {
            calls: Arc::clone(&calls),
        };
        let client = NvkmsClient::with_transport(Box::new(transport), vec![0]);

        assert!(matches!(
            client.list_displays(),
            Err(NvkmsError::AbiMismatch { .. })
        ));
        assert_eq!(*calls.lock().unwrap(), vec![ffi::NVKMS_IOCTL_ALLOC_DEVICE]);
    }

    #[test]
    fn dp_dual_mode_shared_physical_index_deduplicates_like_nvidia_drm() {
        struct DualModeMock;

        impl NvkmsTransport for DualModeMock {
            fn ioctl_raw(&self, cmd: u32, payload: &mut [u8]) -> Result<(), NvkmsError> {
                match cmd {
                    ffi::NVKMS_IOCTL_ALLOC_DEVICE => {
                        let params = as_mut_struct::<ffi::NvKmsAllocDeviceParams>(payload);
                        params.reply.status = ffi::NVKMS_ALLOC_DEVICE_STATUS_SUCCESS;
                        params.reply.deviceHandle = 1;
                        params.reply.numDisps = 1;
                        params.reply.dispHandles[0] = 10;
                        Ok(())
                    }
                    ffi::NVKMS_IOCTL_FREE_DEVICE => Ok(()),
                    ffi::NVKMS_IOCTL_QUERY_DISP => {
                        let params = as_mut_struct::<ffi::NvKmsQueryDispParams>(payload);
                        // Porta fisica 0 (DP++): dpy 0x100 (DP) + dpy 0x200 (TMDS)
                        // Porta fisica 1 (DP):   dpy 0x400 (DP conectado)
                        // Porta fisica 2 (eDP):  dpy 0x800 (mobileInternal=1)
                        params.reply.validDpys.opaqueDpyIdList = 0x100 | 0x200 | 0x400 | 0x800;
                        params.reply.numConnectors = 4;
                        params.reply.connectorHandles[0] = 1;
                        params.reply.connectorHandles[1] = 2;
                        params.reply.connectorHandles[2] = 3;
                        params.reply.connectorHandles[3] = 4;
                        Ok(())
                    }
                    ffi::NVKMS_IOCTL_QUERY_CONNECTOR_STATIC_DATA => {
                        let params =
                            as_mut_struct::<ffi::NvKmsQueryConnectorStaticDataParams>(payload);
                        params.reply.type_ = ffi::NVKMS_CONNECTOR_TYPE_DP;
                        match params.request.connectorHandle {
                            1 => {
                                params.reply.dpyId.opaqueDpyId = 0x100;
                                params.reply.typeIndex = 0;
                                params.reply.physicalIndex = 0;
                            }
                            2 => {
                                params.reply.dpyId.opaqueDpyId = 0x200;
                                params.reply.typeIndex = 1;
                                params.reply.physicalIndex = 0; // mesmo conector fisico DP++
                            }
                            3 => {
                                params.reply.dpyId.opaqueDpyId = 0x400;
                                params.reply.typeIndex = 2;
                                params.reply.physicalIndex = 1;
                            }
                            4 => {
                                params.reply.dpyId.opaqueDpyId = 0x800;
                                params.reply.typeIndex = 3;
                                params.reply.physicalIndex = 2;
                            }
                            other => panic!("connectorHandle inesperado: {other}"),
                        }
                        Ok(())
                    }
                    ffi::NVKMS_IOCTL_QUERY_CONNECTOR_DYNAMIC_DATA => {
                        let params =
                            as_mut_struct::<ffi::NvKmsQueryConnectorDynamicDataParams>(payload);
                        params.reply.detectComplete = 1;
                        Ok(())
                    }
                    ffi::NVKMS_IOCTL_QUERY_DPY_STATIC_DATA => {
                        let params = as_mut_struct::<ffi::NvKmsQueryDpyStaticDataParams>(payload);
                        match params.request.dpyId.opaqueDpyId {
                            0x100 => params.reply.connectorHandle = 1,
                            0x200 => params.reply.connectorHandle = 2,
                            0x400 => params.reply.connectorHandle = 3,
                            0x800 => {
                                params.reply.connectorHandle = 4;
                                params.reply.mobileInternal = 1;
                            }
                            other => panic!("dpyId inesperado: {other:#x}"),
                        }
                        Ok(())
                    }
                    ffi::NVKMS_IOCTL_QUERY_DPY_DYNAMIC_DATA => {
                        let params = as_mut_struct::<ffi::NvKmsQueryDpyDynamicDataParams>(payload);
                        // Na porta DP-1, o dpy TMDS (0x200) esta conectado (adaptador passivo);
                        // na porta DP-2, 0x400 esta conectado.
                        params.reply.connected =
                            u8::from(matches!(params.request.dpyId.opaqueDpyId, 0x200 | 0x400));
                        Ok(())
                    }
                    ffi::NVKMS_IOCTL_GET_DPY_ATTRIBUTE_VALID_VALUES => {
                        let params =
                            as_mut_struct::<ffi::NvKmsGetDpyAttributeValidValuesParams>(payload);
                        params.reply.common.readable = 1;
                        params.reply.common.writable = 1;
                        params.reply.common.type_ = ffi::NV_KMS_ATTRIBUTE_TYPE_RANGE;
                        params.reply.common.u.range.min = -1024;
                        params.reply.common.u.range.max = 1023;
                        Ok(())
                    }
                    ffi::NVKMS_IOCTL_GET_DPY_ATTRIBUTE => {
                        let params = as_mut_struct::<ffi::NvKmsGetDpyAttributeParams>(payload);
                        if params.request.attribute == ffi::NV_KMS_DPY_ATTRIBUTE_DIGITAL_VIBRANCE {
                            match params.request.dpyId.opaqueDpyId {
                                0x200 => {
                                    params.reply.value = 250;
                                    Ok(())
                                }
                                0x400 => {
                                    params.reply.value = -100;
                                    Ok(())
                                }
                                _ => Err(NvkmsError::IoctlFailed {
                                    cmd,
                                    errno: libc::EPERM,
                                    message: String::from("inativo"),
                                }),
                            }
                        } else {
                            Err(NvkmsError::IoctlFailed {
                                cmd,
                                errno: libc::EPERM,
                                message: String::from("nao suportado"),
                            })
                        }
                    }
                    other => panic!("cmd inesperado: {other}"),
                }
            }
        }

        let client = NvkmsClient::with_transport(Box::new(DualModeMock), vec![0]);
        let displays = client.list_displays().unwrap();
        let names: Vec<&str> = displays.iter().map(|d| d.output_name.as_str()).collect();
        assert_eq!(names, vec!["DP-1", "DP-2", "eDP-1"]);
        // DP-1 deve ter selecionado o dpy ativo (0x200) com vibrance 250
        assert_eq!(displays[0].dpy_id, 0x200);
        assert!(displays[0].connected);
        assert_eq!(displays[0].vibrance, Some(250));
        // DP-2 mapeia para 0x400
        assert_eq!(displays[1].dpy_id, 0x400);
        assert_eq!(displays[1].vibrance, Some(-100));
    }

    #[test]
    fn enumerate_skips_failing_individual_dpy_without_aborting_valid_outputs() {
        let (mock, state) = MockNvkmsTransport::new();
        state.lock().unwrap().fail_static_dpy = Some(0x0000_0200);
        let client = NvkmsClient::with_transport(Box::new(mock), vec![0]);

        let displays = client.list_displays().unwrap();
        assert_eq!(displays.len(), 1);
        assert_eq!(displays[0].output_name, "DP-1");

        // Tambem cobre falha parcial em QueryDpyDynamicData
        let (mock2, state2) = MockNvkmsTransport::new();
        state2.lock().unwrap().fail_dynamic_dpy = Some(0x0000_0200);
        let client2 = NvkmsClient::with_transport(Box::new(mock2), vec![0]);
        let displays2 = client2.list_displays().unwrap();
        assert_eq!(displays2.len(), 1);
        assert_eq!(displays2[0].output_name, "DP-1");
    }

    #[test]
    fn multi_gpu_enumeration_shares_drm_counters_without_output_name_collision() {
        struct MultiGpuMock {
            vibrance_by_gpu: Arc<StdMutex<HashMap<u32, i64>>>,
        }

        impl NvkmsTransport for MultiGpuMock {
            fn ioctl_raw(&self, cmd: u32, payload: &mut [u8]) -> Result<(), NvkmsError> {
                match cmd {
                    ffi::NVKMS_IOCTL_ALLOC_DEVICE => {
                        let params = as_mut_struct::<ffi::NvKmsAllocDeviceParams>(payload);
                        let gpu_id = params.request.deviceId.rmDeviceId;
                        params.reply.status = ffi::NVKMS_ALLOC_DEVICE_STATUS_SUCCESS;
                        params.reply.deviceHandle = gpu_id + 1;
                        params.reply.numDisps = 1;
                        params.reply.dispHandles[0] = (gpu_id + 1) * 10;
                        Ok(())
                    }
                    ffi::NVKMS_IOCTL_FREE_DEVICE => Ok(()),
                    ffi::NVKMS_IOCTL_QUERY_DISP => {
                        let params = as_mut_struct::<ffi::NvKmsQueryDispParams>(payload);
                        params.reply.validDpys.opaqueDpyIdList = 0x100;
                        params.reply.numConnectors = 1;
                        params.reply.connectorHandles[0] = 100;
                        Ok(())
                    }
                    ffi::NVKMS_IOCTL_QUERY_CONNECTOR_STATIC_DATA => {
                        let params =
                            as_mut_struct::<ffi::NvKmsQueryConnectorStaticDataParams>(payload);
                        params.reply.dpyId.opaqueDpyId = 0x100;
                        params.reply.type_ = ffi::NVKMS_CONNECTOR_TYPE_DP;
                        params.reply.typeIndex = 0;
                        params.reply.physicalIndex = 0;
                        Ok(())
                    }
                    ffi::NVKMS_IOCTL_QUERY_CONNECTOR_DYNAMIC_DATA => {
                        let params =
                            as_mut_struct::<ffi::NvKmsQueryConnectorDynamicDataParams>(payload);
                        params.reply.detectComplete = 1;
                        Ok(())
                    }
                    ffi::NVKMS_IOCTL_QUERY_DPY_STATIC_DATA => {
                        let params = as_mut_struct::<ffi::NvKmsQueryDpyStaticDataParams>(payload);
                        params.reply.connectorHandle = 100;
                        Ok(())
                    }
                    ffi::NVKMS_IOCTL_QUERY_DPY_DYNAMIC_DATA => {
                        let params = as_mut_struct::<ffi::NvKmsQueryDpyDynamicDataParams>(payload);
                        params.reply.connected = 1;
                        Ok(())
                    }
                    ffi::NVKMS_IOCTL_GET_DPY_ATTRIBUTE_VALID_VALUES => {
                        let params =
                            as_mut_struct::<ffi::NvKmsGetDpyAttributeValidValuesParams>(payload);
                        params.reply.common.readable = 1;
                        params.reply.common.writable = 1;
                        params.reply.common.type_ = ffi::NV_KMS_ATTRIBUTE_TYPE_RANGE;
                        params.reply.common.u.range.min = -1024;
                        params.reply.common.u.range.max = 1023;
                        Ok(())
                    }
                    ffi::NVKMS_IOCTL_GET_DPY_ATTRIBUTE => {
                        let params = as_mut_struct::<ffi::NvKmsGetDpyAttributeParams>(payload);
                        let gpu_id = params.request.deviceHandle - 1;
                        if params.request.attribute == ffi::NV_KMS_DPY_ATTRIBUTE_DIGITAL_VIBRANCE {
                            params.reply.value = *self
                                .vibrance_by_gpu
                                .lock()
                                .unwrap()
                                .get(&gpu_id)
                                .unwrap_or(&0);
                            Ok(())
                        } else {
                            Err(NvkmsError::IoctlFailed {
                                cmd,
                                errno: libc::EPERM,
                                message: String::from("nao suportado"),
                            })
                        }
                    }
                    ffi::NVKMS_IOCTL_SET_DPY_ATTRIBUTE => {
                        let params = as_mut_struct::<ffi::NvKmsSetDpyAttributeParams>(payload);
                        let gpu_id = params.request.deviceHandle - 1;
                        self.vibrance_by_gpu
                            .lock()
                            .unwrap()
                            .insert(gpu_id, params.request.value);
                        Ok(())
                    }
                    other => panic!("cmd inesperado no multi-gpu mock: {other}"),
                }
            }
        }

        let store = Arc::new(StdMutex::new(HashMap::from([(0u32, 10i64), (1u32, 20i64)])));
        let mock = MultiGpuMock {
            vibrance_by_gpu: Arc::clone(&store),
        };
        let client = NvkmsClient::with_transport(Box::new(mock), vec![0, 1]);

        let displays = client.list_displays().unwrap();
        assert_eq!(displays.len(), 2);
        assert_eq!(displays[0].output_name, "DP-1");
        assert_eq!(displays[0].rm_device_id, 0);
        assert_eq!(displays[1].output_name, "DP-2");
        assert_eq!(displays[1].rm_device_id, 1);

        // Escrita em DP-2 deve atingir exclusivamente a GPU 1
        client.set_digital_vibrance("DP-2", 333).unwrap();
        assert_eq!(store.lock().unwrap().get(&0), Some(&10));
        assert_eq!(store.lock().unwrap().get(&1), Some(&333));
    }

    #[test]
    fn set_digital_vibrance_rejects_non_range_attribute_type_before_write() {
        let (mock, state) = MockNvkmsTransport::new();
        state.lock().unwrap().vibrance_attr_type = ffi::NV_KMS_ATTRIBUTE_TYPE_BOOLEAN;
        let client = NvkmsClient::with_transport(Box::new(mock), vec![0]);

        assert!(matches!(
            client.set_digital_vibrance("DP-1", 100),
            Err(NvkmsError::AttributeUnsupported { .. })
        ));
        let snapshot = state.lock().unwrap();
        assert!(!snapshot.calls.contains(&ffi::NVKMS_IOCTL_SET_DPY_ATTRIBUTE));
        assert_eq!(snapshot.free_calls, 1);
    }

    #[test]
    #[ignore = "sonda somente leitura contra /dev/nvidia-modeset real (executar manualmente com --ignored)"]
    fn real_hardware_readonly_probe_smoke_test() {
        let probe = NvkmsClient::probe();
        println!("PROBE: {probe:?}");
        assert!(probe.is_ok(), "probe real falhou: {probe:?}");
        let client = NvkmsClient::open().expect("open real falhou");
        let displays = client.list_displays().expect("list_displays real falhou");
        for d in &displays {
            println!("DISPLAY: {d:?}");
        }
        assert!(!displays.is_empty(), "nenhuma saida encontrada no NVKMS");
    }

    #[test]
    fn dvi_i_shared_physical_index_deduplicates_and_prefers_connected_dpy() {
        struct DviIMock;

        impl NvkmsTransport for DviIMock {
            fn ioctl_raw(&self, cmd: u32, payload: &mut [u8]) -> Result<(), NvkmsError> {
                match cmd {
                    ffi::NVKMS_IOCTL_ALLOC_DEVICE => {
                        let params = as_mut_struct::<ffi::NvKmsAllocDeviceParams>(payload);
                        params.reply.status = ffi::NVKMS_ALLOC_DEVICE_STATUS_SUCCESS;
                        params.reply.deviceHandle = 1;
                        params.reply.numDisps = 1;
                        params.reply.dispHandles[0] = 10;
                        Ok(())
                    }
                    ffi::NVKMS_IOCTL_FREE_DEVICE => Ok(()),
                    ffi::NVKMS_IOCTL_QUERY_DISP => {
                        let params = as_mut_struct::<ffi::NvKmsQueryDispParams>(payload);
                        // Conector DVI-I fisico 0 com dois dpys: 0x100 (VGA desconectado) e 0x200 (TMDS conectado)
                        params.reply.validDpys.opaqueDpyIdList = 0x100 | 0x200;
                        params.reply.numConnectors = 2;
                        params.reply.connectorHandles[0] = 1;
                        params.reply.connectorHandles[1] = 2;
                        Ok(())
                    }
                    ffi::NVKMS_IOCTL_QUERY_CONNECTOR_STATIC_DATA => {
                        let params =
                            as_mut_struct::<ffi::NvKmsQueryConnectorStaticDataParams>(payload);
                        params.reply.type_ = ffi::NVKMS_CONNECTOR_TYPE_DVI_I;
                        params.reply.physicalIndex = 0;
                        match params.request.connectorHandle {
                            1 => {
                                params.reply.dpyId.opaqueDpyId = 0x100;
                                params.reply.typeIndex = 0;
                            }
                            2 => {
                                params.reply.dpyId.opaqueDpyId = 0x200;
                                params.reply.typeIndex = 1;
                            }
                            other => panic!("connectorHandle inesperado: {other}"),
                        }
                        Ok(())
                    }
                    ffi::NVKMS_IOCTL_QUERY_CONNECTOR_DYNAMIC_DATA => {
                        let params =
                            as_mut_struct::<ffi::NvKmsQueryConnectorDynamicDataParams>(payload);
                        params.reply.detectComplete = 1;
                        Ok(())
                    }
                    ffi::NVKMS_IOCTL_QUERY_DPY_STATIC_DATA => {
                        let params = as_mut_struct::<ffi::NvKmsQueryDpyStaticDataParams>(payload);
                        params.reply.connectorHandle = match params.request.dpyId.opaqueDpyId {
                            0x100 => 1,
                            0x200 => 2,
                            other => panic!("dpyId inesperado: {other:#x}"),
                        };
                        Ok(())
                    }
                    ffi::NVKMS_IOCTL_QUERY_DPY_DYNAMIC_DATA => {
                        let params = as_mut_struct::<ffi::NvKmsQueryDpyDynamicDataParams>(payload);
                        params.reply.connected =
                            u8::from(params.request.dpyId.opaqueDpyId == 0x200);
                        Ok(())
                    }
                    ffi::NVKMS_IOCTL_GET_DPY_ATTRIBUTE_VALID_VALUES => {
                        let params =
                            as_mut_struct::<ffi::NvKmsGetDpyAttributeValidValuesParams>(payload);
                        params.reply.common.readable = 1;
                        params.reply.common.writable = 1;
                        params.reply.common.type_ = ffi::NV_KMS_ATTRIBUTE_TYPE_RANGE;
                        params.reply.common.u.range.min = -1024;
                        params.reply.common.u.range.max = 1023;
                        Ok(())
                    }
                    ffi::NVKMS_IOCTL_GET_DPY_ATTRIBUTE => {
                        let params = as_mut_struct::<ffi::NvKmsGetDpyAttributeParams>(payload);
                        if params.request.attribute == ffi::NV_KMS_DPY_ATTRIBUTE_DIGITAL_VIBRANCE
                            && params.request.dpyId.opaqueDpyId == 0x200
                        {
                            params.reply.value = 180;
                            Ok(())
                        } else {
                            Err(NvkmsError::IoctlFailed {
                                cmd,
                                errno: libc::EPERM,
                                message: String::from("inativo"),
                            })
                        }
                    }
                    other => panic!("cmd inesperado no DVI-I mock: {other}"),
                }
            }
        }

        let client = NvkmsClient::with_transport(Box::new(DviIMock), vec![0]);
        let displays = client.list_displays().unwrap();
        assert_eq!(displays.len(), 1);
        assert_eq!(displays[0].output_name, "DVI-I-1");
        assert_eq!(displays[0].dpy_id, 0x200);
        assert!(displays[0].connected);
        assert_eq!(displays[0].vibrance, Some(180));
    }

    #[test]
    fn device_guard_frees_device_on_query_disp_failure() {
        struct FailQueryDispMock {
            calls: Arc<StdMutex<Vec<u32>>>,
            free_calls: Arc<StdMutex<usize>>,
        }

        impl NvkmsTransport for FailQueryDispMock {
            fn ioctl_raw(&self, cmd: u32, payload: &mut [u8]) -> Result<(), NvkmsError> {
                self.calls.lock().unwrap().push(cmd);
                match cmd {
                    ffi::NVKMS_IOCTL_ALLOC_DEVICE => {
                        let params = as_mut_struct::<ffi::NvKmsAllocDeviceParams>(payload);
                        params.reply.status = ffi::NVKMS_ALLOC_DEVICE_STATUS_SUCCESS;
                        params.reply.deviceHandle = 7;
                        params.reply.numDisps = 1;
                        params.reply.dispHandles[0] = 70;
                        Ok(())
                    }
                    ffi::NVKMS_IOCTL_QUERY_DISP => Err(NvkmsError::IoctlFailed {
                        cmd,
                        errno: libc::EIO,
                        message: String::from("query disp falhou"),
                    }),
                    ffi::NVKMS_IOCTL_FREE_DEVICE => {
                        let params = as_mut_struct::<ffi::NvKmsFreeDeviceParams>(payload);
                        assert_eq!(params.request.deviceHandle, 7);
                        *self.free_calls.lock().unwrap() += 1;
                        Ok(())
                    }
                    other => panic!("cmd inesperado: {other}"),
                }
            }
        }

        let calls = Arc::new(StdMutex::new(Vec::new()));
        let free_calls = Arc::new(StdMutex::new(0));
        let client = NvkmsClient::with_transport(
            Box::new(FailQueryDispMock {
                calls: Arc::clone(&calls),
                free_calls: Arc::clone(&free_calls),
            }),
            vec![0],
        );

        assert!(matches!(
            client.list_displays(),
            Err(NvkmsError::IoctlFailed {
                cmd: ffi::NVKMS_IOCTL_QUERY_DISP,
                ..
            })
        ));
        assert_eq!(*free_calls.lock().unwrap(), 1);
        assert_eq!(
            *calls.lock().unwrap().last().unwrap(),
            ffi::NVKMS_IOCTL_FREE_DEVICE
        );
    }

    #[test]
    fn set_digital_vibrance_rejects_non_writable_attribute_before_write() {
        struct ReadOnlyAttrMock {
            calls: Arc<StdMutex<Vec<u32>>>,
            free_calls: Arc<StdMutex<usize>>,
        }

        impl NvkmsTransport for ReadOnlyAttrMock {
            fn ioctl_raw(&self, cmd: u32, payload: &mut [u8]) -> Result<(), NvkmsError> {
                self.calls.lock().unwrap().push(cmd);
                match cmd {
                    ffi::NVKMS_IOCTL_ALLOC_DEVICE => {
                        let params = as_mut_struct::<ffi::NvKmsAllocDeviceParams>(payload);
                        params.reply.status = ffi::NVKMS_ALLOC_DEVICE_STATUS_SUCCESS;
                        params.reply.deviceHandle = 1;
                        params.reply.numDisps = 1;
                        params.reply.dispHandles[0] = 10;
                        Ok(())
                    }
                    ffi::NVKMS_IOCTL_FREE_DEVICE => {
                        *self.free_calls.lock().unwrap() += 1;
                        Ok(())
                    }
                    ffi::NVKMS_IOCTL_QUERY_DISP => {
                        let params = as_mut_struct::<ffi::NvKmsQueryDispParams>(payload);
                        params.reply.validDpys.opaqueDpyIdList = 0x100;
                        params.reply.numConnectors = 1;
                        params.reply.connectorHandles[0] = 100;
                        Ok(())
                    }
                    ffi::NVKMS_IOCTL_QUERY_CONNECTOR_STATIC_DATA => {
                        let params =
                            as_mut_struct::<ffi::NvKmsQueryConnectorStaticDataParams>(payload);
                        params.reply.dpyId.opaqueDpyId = 0x100;
                        params.reply.type_ = ffi::NVKMS_CONNECTOR_TYPE_DP;
                        params.reply.physicalIndex = 0;
                        Ok(())
                    }
                    ffi::NVKMS_IOCTL_QUERY_CONNECTOR_DYNAMIC_DATA => {
                        let params =
                            as_mut_struct::<ffi::NvKmsQueryConnectorDynamicDataParams>(payload);
                        params.reply.detectComplete = 1;
                        Ok(())
                    }
                    ffi::NVKMS_IOCTL_QUERY_DPY_STATIC_DATA => {
                        let params = as_mut_struct::<ffi::NvKmsQueryDpyStaticDataParams>(payload);
                        params.reply.connectorHandle = 100;
                        Ok(())
                    }
                    ffi::NVKMS_IOCTL_QUERY_DPY_DYNAMIC_DATA => {
                        let params = as_mut_struct::<ffi::NvKmsQueryDpyDynamicDataParams>(payload);
                        params.reply.connected = 1;
                        Ok(())
                    }
                    ffi::NVKMS_IOCTL_GET_DPY_ATTRIBUTE_VALID_VALUES => {
                        let params =
                            as_mut_struct::<ffi::NvKmsGetDpyAttributeValidValuesParams>(payload);
                        params.reply.common.readable = 1;
                        params.reply.common.writable = 0;
                        params.reply.common.type_ = ffi::NV_KMS_ATTRIBUTE_TYPE_RANGE;
                        params.reply.common.u.range.min = -1024;
                        params.reply.common.u.range.max = 1023;
                        Ok(())
                    }
                    ffi::NVKMS_IOCTL_GET_DPY_ATTRIBUTE => Err(NvkmsError::IoctlFailed {
                        cmd,
                        errno: libc::EPERM,
                        message: String::from("ignorado"),
                    }),
                    other => panic!("cmd inesperado: {other}"),
                }
            }
        }

        let calls = Arc::new(StdMutex::new(Vec::new()));
        let free_calls = Arc::new(StdMutex::new(0));
        let client = NvkmsClient::with_transport(
            Box::new(ReadOnlyAttrMock {
                calls: Arc::clone(&calls),
                free_calls: Arc::clone(&free_calls),
            }),
            vec![0],
        );

        assert!(matches!(
            client.set_digital_vibrance("DP-1", 100),
            Err(NvkmsError::AttributeUnsupported { .. })
        ));
        assert!(!calls
            .lock()
            .unwrap()
            .contains(&ffi::NVKMS_IOCTL_SET_DPY_ATTRIBUTE));
        assert_eq!(*free_calls.lock().unwrap(), 1);
    }

    #[test]
    fn capabilities_exposes_compiled_header_version_and_vibrance_range() {
        let caps = NvkmsClient::capabilities();
        assert_eq!(caps.header_version, NVKMS_HEADER_VERSION);
        assert_eq!(caps.header_version, "580.196.11");
        assert_eq!(caps.vibrance_min, DIGITAL_VIBRANCE_MIN);
        assert_eq!(caps.vibrance_max, DIGITAL_VIBRANCE_MAX);
        assert!(caps.vibrance_min < 0 && caps.vibrance_max > 0);
    }

    #[test]
    fn set_color_space_and_range_validate_writable_intbits_range_and_write() {
        struct ColorAttrMock {
            writable: u8,
            attr_type: ffi::NvKmsAttributeType,
            intbits: u32,
            range: (i64, i64),
            last_set: Arc<StdMutex<Option<(ffi::NvKmsDpyAttribute, i64)>>>,
        }

        impl NvkmsTransport for ColorAttrMock {
            fn ioctl_raw(&self, cmd: u32, payload: &mut [u8]) -> Result<(), NvkmsError> {
                match cmd {
                    ffi::NVKMS_IOCTL_ALLOC_DEVICE => {
                        let p = as_mut_struct::<ffi::NvKmsAllocDeviceParams>(payload);
                        p.reply.status = ffi::NVKMS_ALLOC_DEVICE_STATUS_SUCCESS;
                        p.reply.deviceHandle = 1;
                        p.reply.numDisps = 1;
                        p.reply.dispHandles[0] = 10;
                        Ok(())
                    }
                    ffi::NVKMS_IOCTL_FREE_DEVICE => Ok(()),
                    ffi::NVKMS_IOCTL_QUERY_DISP => {
                        let p = as_mut_struct::<ffi::NvKmsQueryDispParams>(payload);
                        p.reply.validDpys.opaqueDpyIdList = 0x100;
                        p.reply.numConnectors = 1;
                        p.reply.connectorHandles[0] = 100;
                        Ok(())
                    }
                    ffi::NVKMS_IOCTL_QUERY_CONNECTOR_STATIC_DATA => {
                        let p = as_mut_struct::<ffi::NvKmsQueryConnectorStaticDataParams>(payload);
                        p.reply.dpyId.opaqueDpyId = 0x100;
                        p.reply.isDP = 1;
                        p.reply.type_ = ffi::NVKMS_CONNECTOR_TYPE_DP;
                        p.reply.typeIndex = 0;
                        Ok(())
                    }
                    ffi::NVKMS_IOCTL_QUERY_CONNECTOR_DYNAMIC_DATA => {
                        let p = as_mut_struct::<ffi::NvKmsQueryConnectorDynamicDataParams>(payload);
                        p.reply.detectComplete = 1;
                        Ok(())
                    }
                    ffi::NVKMS_IOCTL_QUERY_DPY_STATIC_DATA => {
                        let p = as_mut_struct::<ffi::NvKmsQueryDpyStaticDataParams>(payload);
                        p.reply.connectorHandle = 100;
                        Ok(())
                    }
                    ffi::NVKMS_IOCTL_QUERY_DPY_DYNAMIC_DATA => {
                        let p = as_mut_struct::<ffi::NvKmsQueryDpyDynamicDataParams>(payload);
                        p.reply.connected = 1;
                        Ok(())
                    }
                    ffi::NVKMS_IOCTL_GET_DPY_ATTRIBUTE_VALID_VALUES => {
                        let p =
                            as_mut_struct::<ffi::NvKmsGetDpyAttributeValidValuesParams>(payload);
                        p.reply.common.readable = 1;
                        p.reply.common.writable = self.writable;
                        p.reply.common.type_ = self.attr_type;
                        if self.attr_type == ffi::NV_KMS_ATTRIBUTE_TYPE_INTBITS {
                            p.reply.common.u.bits.ints = self.intbits;
                        } else if self.attr_type == ffi::NV_KMS_ATTRIBUTE_TYPE_RANGE {
                            p.reply.common.u.range.min = self.range.0;
                            p.reply.common.u.range.max = self.range.1;
                        }
                        Ok(())
                    }
                    ffi::NVKMS_IOCTL_GET_DPY_ATTRIBUTE => Err(NvkmsError::IoctlFailed {
                        cmd,
                        errno: libc::EPERM,
                        message: String::from("ignorado"),
                    }),
                    ffi::NVKMS_IOCTL_SET_DPY_ATTRIBUTE => {
                        let p = as_mut_struct::<ffi::NvKmsSetDpyAttributeParams>(payload);
                        *self.last_set.lock().unwrap() =
                            Some((p.request.attribute, p.request.value));
                        Ok(())
                    }
                    other => panic!("cmd inesperado: {other}"),
                }
            }
        }

        // 1. writable == 0 rejeitado
        let last = Arc::new(StdMutex::new(None));
        let client = NvkmsClient::with_transport(
            Box::new(ColorAttrMock {
                writable: 0,
                attr_type: ffi::NV_KMS_ATTRIBUTE_TYPE_INTBITS,
                intbits: 0b111,
                range: (0, 2),
                last_set: Arc::clone(&last),
            }),
            vec![0],
        );
        assert!(matches!(
            client.set_color_space("DP-1", ColorSpace::Rgb),
            Err(NvkmsError::AttributeUnsupported { .. })
        ));
        assert!(last.lock().unwrap().is_none());

        // 2. INTBITS sem bit para YCbCr444 rejeitado; bit RGB aceito
        let last = Arc::new(StdMutex::new(None));
        let rgb_only_bit = 1u32 << ffi::NV_KMS_DPY_ATTRIBUTE_REQUESTED_COLOR_SPACE_RGB;
        let client = NvkmsClient::with_transport(
            Box::new(ColorAttrMock {
                writable: 1,
                attr_type: ffi::NV_KMS_ATTRIBUTE_TYPE_INTBITS,
                intbits: rgb_only_bit,
                range: (0, 0),
                last_set: Arc::clone(&last),
            }),
            vec![0],
        );
        assert!(matches!(
            client.set_color_space("DP-1", ColorSpace::YCbCr444),
            Err(NvkmsError::AttributeUnsupported { .. })
        ));
        assert!(last.lock().unwrap().is_none());

        client.set_color_space("DP-1", ColorSpace::Rgb).unwrap();
        assert_eq!(
            *last.lock().unwrap(),
            Some((
                ffi::NV_KMS_DPY_ATTRIBUTE_REQUESTED_COLOR_SPACE,
                i64::from(ffi::NV_KMS_DPY_ATTRIBUTE_REQUESTED_COLOR_SPACE_RGB),
            ))
        );

        // 3. YCbCr420 rejeitado explicitamente
        assert!(matches!(
            client.set_color_space("DP-1", ColorSpace::YCbCr420),
            Err(NvkmsError::AttributeUnsupported { .. })
        ));

        // 4. RANGE fora da faixa rejeitado; valor valido aceito para color_range
        let last = Arc::new(StdMutex::new(None));
        let client = NvkmsClient::with_transport(
            Box::new(ColorAttrMock {
                writable: 1,
                attr_type: ffi::NV_KMS_ATTRIBUTE_TYPE_RANGE,
                intbits: 0,
                range: (0, 0),
                last_set: Arc::clone(&last),
            }),
            vec![0],
        );
        assert!(matches!(
            client.set_color_range("DP-1", ColorRange::Limited),
            Err(NvkmsError::AttributeUnsupported { .. })
        ));
        assert!(last.lock().unwrap().is_none());

        client.set_color_range("DP-1", ColorRange::Full).unwrap();
        assert_eq!(
            *last.lock().unwrap(),
            Some((
                ffi::NV_KMS_DPY_ATTRIBUTE_REQUESTED_COLOR_RANGE,
                i64::from(ffi::NV_KMS_DPY_ATTRIBUTE_COLOR_RANGE_FULL),
            ))
        );
    }
}
