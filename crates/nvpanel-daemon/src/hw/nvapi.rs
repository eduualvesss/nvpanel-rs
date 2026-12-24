//! Leitor e escritor NvAPI para a curva tensao/frequencia (V/F).
//!
//! Layouts FFI adaptados de `.ref/lact_nvapi.rs` (licenca MIT em `LICENSE-LACT`).
//! Escrita V/F validada empiricamente em hardware real (`VF_WRITE_VALIDATED = true`).

use nvpanel_core::VfPoint;
use std::cell::Cell;
use std::ffi::c_void;
use std::marker::PhantomData;
use std::mem::{self, transmute};
use std::ptr;
use thiserror::Error;

/// Trava global de seguranca de escrita na curva V/F.
///
/// Validada empiricamente em hardware real (CHECKPOINT HUMANO 1):
/// NVIDIA GeForce GTX 1060 6GB (GP106, Pascal), driver `580.196.11`,
/// `read_divisor=2x`, `write_divisor=2x` (`GPC2CLK`), `SetControl` `rc=0`,
/// restauracao byte-exata (`0 bytes diff`, `0 kHz drift` nos `80` pontos),
/// 2 iteracoes idempotentes com `RestoreGuard readback_exact=true`.
pub const VF_WRITE_VALIDATED: bool = true;

/// Escala um offset V/F nominal (`GPCCLK`, em kHz) pelo divisor do dominio
/// de clock reportado pela NvAPI (ex.: `2` para `GPC2CLK` em Pascal/GP106).
pub fn scale_vf_offset_for_write(nominal_khz: i32, clock_domain_divisor: u32) -> i32 {
    nominal_khz.saturating_mul(i32::try_from(clock_domain_divisor.max(1)).unwrap_or(1))
}

const NVAPI_LIBRARY_NAME: &str = "libnvidia-api.so.1";
const QUERY_INTERFACE_SYMBOL: &[u8] = b"nvapi_QueryInterface\0";
const NVAPI_MAX_PHYSICAL_GPUS: usize = 64;
const NVAPI_VF_POINTS_COUNT: usize = 255;

const QUERY_NVAPI_INITIALIZE: u32 = 0x0150_e828;
const QUERY_NVAPI_UNLOAD: u32 = 0xd22b_dd7e;
const QUERY_NVAPI_ENUM_PHYSICAL_GPUS: u32 = 0xe5ac_921f;
const QUERY_NVAPI_GPU_CLOCK_CLIENT_CLK_VF_POINTS_GET_INFO: u32 = 0x507b_4b59;
const QUERY_NVAPI_GPU_CLOCK_CLIENT_CLK_VF_POINTS_GET_STATUS: u32 = 0x2153_7ad4;
const QUERY_NVAPI_GPU_CLOCK_CLIENT_CLK_VF_POINTS_GET_CONTROL: u32 = 0x23f1_b133;
const QUERY_NVAPI_GPU_CLOCK_CLIENT_CLK_VF_POINTS_SET_CONTROL: u32 = 0x0733_e009;

/// Limites conservadores de offset por ponto na curva V/F (GPCCLK nominal em kHz),
/// reexportados da fonte unica de verdade em `nvpanel_core`.
pub use nvpanel_core::{VF_POINT_OFFSET_MAX_KHZ, VF_POINT_OFFSET_MIN_KHZ};

/// Limiar de fallback (3500 MHz em kHz) usado apenas quando nao ha clock maximo
/// nominal de referencia (ex.: NVML `max_clock_info(Clock::Graphics)`).
///
/// Em Maxwell/Pascal (`GPC2CLK` 2x), o topo da curva V/F fica tipicamente em
/// `3500..4200 MHz`, enquanto em Turing/Ampere/Ada/Blackwell (`GPCCLK` 1x) o
/// topo nominal permanece abaixo de `3500 MHz`. Quando a referencia NVML e
/// fornecida, a decisao usa a razao exata `raw_max / ref_max >= 1.60`, o que
/// permanece seguro inclusive para futuras GPUs 1x acima de 3500 MHz.
const FALLBACK_GPC2CLK_THRESHOLD_KHZ: u32 = 3_500_000;

/// Resultado da leitura da curva V/F ja normalizada para `GPCCLK` nominal (kHz).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VfCurveReading {
    /// Pontos V/F validos com `base_freq_khz`, `effective_freq_khz` e `offset_khz`
    /// normalizados para `GPCCLK` nominal (1x).
    pub points: Vec<VfPoint>,
    /// Fator de escala de dominio detectado (`2` para `GPC2CLK`, `1` para `GPCCLK`).
    pub clock_domain_divisor: u32,
}

/// Tipo de ponto V/F programavel (kind == 0).
pub const CLOCK_CLIENT_CLK_VF_POINT_TYPE_PROG: u32 = 0;

type NvApiStatus = i32;
type NvPhysicalGpuHandle = *mut c_void;
type QueryInterfaceFn = unsafe extern "C" fn(u32) -> *const ();
type InitializeFn = unsafe extern "C" fn() -> NvApiStatus;
type UnloadFn = unsafe extern "C" fn() -> NvApiStatus;
type EnumPhysicalGpusFn = unsafe extern "C" fn(
    &mut [NvPhysicalGpuHandle; NVAPI_MAX_PHYSICAL_GPUS],
    &mut u32,
) -> NvApiStatus;

#[derive(Debug, Error)]
pub enum NvApiError {
    #[error("falha ao carregar {library}: {source}")]
    LibraryLoad {
        library: &'static str,
        #[source]
        source: libloading::Error,
    },
    #[error("simbolo NvAPI ausente ({symbol}): {details}")]
    MissingSymbol {
        symbol: &'static str,
        details: String,
    },
    #[error("interface NvAPI indisponivel ({name}, id=0x{query_id:08x})")]
    MissingInterface { name: &'static str, query_id: u32 },
    #[error("erro NvAPI em {call}: status {status} (0x{status:08x})")]
    ApiStatus { call: &'static str, status: i32 },
    #[error("nenhuma GPU fisica NVIDIA encontrada via NvAPI")]
    NoGpusFound,
    #[error("indice de GPU fisica invalido: {index} (disponiveis: {available})")]
    InvalidGpuIndex { index: usize, available: usize },
    #[error("offset de ponto V/F fora da faixa segura ({min_khz}..={max_khz} kHz): idx={index} offset={offset_khz} kHz")]
    OffsetOutOfRange {
        index: u8,
        offset_khz: i32,
        min_khz: i32,
        max_khz: i32,
    },
    #[error(
        "falha ao aplicar offsets V/F ({apply_status}) e falha no rollback ({rollback_status})"
    )]
    RollbackFailed {
        apply_status: String,
        rollback_status: String,
    },
}

/// Handle RAII somente leitura para consultas NvAPI.
///
/// `NvApi` implementa `Send` para poder ser movido para a thread dedicada de
/// hardware, mas e explicitamente `!Sync` porque chamadas NvAPI nao sao
/// garantidamente thread-safe sob acesso concorrente compartilhado.
pub struct NvApi {
    gpu_handles: Vec<NvPhysicalGpuHandle>,
    query_interface_fn: QueryInterfaceFn,
    unload_fn: UnloadFn,
    _not_sync: PhantomData<Cell<()>>,
    // SAFETY: `_lib` deve ser obrigatoriamente o ultimo campo da struct para que
    // `Drop::drop` execute `NvAPI_Unload` enquanto `libnvidia-api.so.1` ainda esta
    // carregada no espaco de enderecamento do processo.
    _lib: libloading::Library,
}

// SAFETY: `NvApi` possui acesso exclusivo ao handle da biblioteca (`libloading::Library`)
// e aos ponteiros opacos retornados por `NvAPI_EnumPhysicalGPUs`. Nao ha estado
// thread-local vinculado a thread criadora que impeca transferir a posse entre threads,
// desde que o acesso permaneca serializado (invariante garantida por `!Sync` via
// `PhantomData<Cell<()>>`).
unsafe impl Send for NvApi {}

impl NvApi {
    /// Carrega `libnvidia-api.so.1`, inicializa a NvAPI e enumera as GPUs fisicas.
    pub fn new() -> Result<Self, NvApiError> {
        // SAFETY: Carregamento dinamico da biblioteca oficial do driver NVIDIA.
        let lib = unsafe { libloading::Library::new(NVAPI_LIBRARY_NAME) }.map_err(|source| {
            NvApiError::LibraryLoad {
                library: NVAPI_LIBRARY_NAME,
                source,
            }
        })?;

        // SAFETY: `nvapi_QueryInterface` tem assinatura C `void* (*)(uint32_t)`.
        // O ponteiro de funcao permanece valido enquanto `_lib` estiver viva.
        let query_interface_fn: QueryInterfaceFn = unsafe {
            *lib.get::<QueryInterfaceFn>(QUERY_INTERFACE_SYMBOL)
                .map_err(|err| NvApiError::MissingSymbol {
                    symbol: "nvapi_QueryInterface",
                    details: err.to_string(),
                })?
        };

        let init_ptr = resolve_interface(
            query_interface_fn,
            "NvAPI_Initialize",
            QUERY_NVAPI_INITIALIZE,
        )?;
        let unload_ptr = resolve_interface(query_interface_fn, "NvAPI_Unload", QUERY_NVAPI_UNLOAD)?;

        // SAFETY: IDs validados em `.ref/lact_nvapi.rs` correspondem as assinaturas C
        // `NvAPI_Status NvAPI_Initialize(void)` e `NvAPI_Status NvAPI_Unload(void)`.
        let initialize_fn: InitializeFn = unsafe { transmute(init_ptr) };
        // SAFETY: `QUERY_NVAPI_UNLOAD` corresponde a assinatura C `NvAPI_Status NvAPI_Unload(void)`.
        let unload_fn: UnloadFn = unsafe { transmute(unload_ptr) };

        // SAFETY: Chamada de inicializacao da biblioteca recem carregada.
        let init_status = unsafe { initialize_fn() };
        check_status("NvAPI_Initialize", init_status)?;

        // A partir daqui `NvAPI_Initialize` teve sucesso; encapsulamos em `Self`
        // imediatamente para garantir `NvAPI_Unload` via `Drop` caso a enumeracao falhe.
        let mut api = Self {
            gpu_handles: Vec::new(),
            query_interface_fn,
            unload_fn,
            _not_sync: PhantomData,
            _lib: lib,
        };

        let handles = api.enum_physical_gpus()?;
        if handles.is_empty() {
            return Err(NvApiError::NoGpusFound);
        }
        api.gpu_handles = handles;

        Ok(api)
    }

    /// Retorna a quantidade de GPUs fisicas enumeradas pela NvAPI.
    pub fn gpu_count(&self) -> usize {
        self.gpu_handles.len()
    }

    /// Le a curva V/F atual da GPU fisica `gpu_index` em modo estritamente somente leitura,
    /// normalizada para `GPCCLK` nominal (kHz) usando a heuristica de fallback de dominio.
    pub fn read_vf_curve(&self, gpu_index: usize) -> Result<VfCurveReading, NvApiError> {
        self.read_vf_curve_with_reference(gpu_index, None)
    }

    /// Le a curva V/F atual da GPU fisica `gpu_index` em modo estritamente somente leitura,
    /// usando `reference_max_clock_khz` (ex.: `max_clock_info(Clock::Graphics) * 1000` da NVML)
    /// para detectar com precisao se a NvAPI reporta `GPC2CLK` (divisor `2`) ou `GPCCLK` (`1`).
    ///
    /// Limitacao conhecida: assume correspondencia direta de indice entre NVML e
    /// `NvAPI_EnumPhysicalGPUs` (validado para configuracoes single-GPU; multi-GPU exigira
    /// correlacao explicita por PCI Bus ID quando o ID NvAPI correspondente for validado).
    pub fn read_vf_curve_with_reference(
        &self,
        gpu_index: usize,
        reference_max_clock_khz: Option<u32>,
    ) -> Result<VfCurveReading, NvApiError> {
        let handle = *self
            .gpu_handles
            .get(gpu_index)
            .ok_or(NvApiError::InvalidGpuIndex {
                index: gpu_index,
                available: self.gpu_handles.len(),
            })?;

        let info = self.clock_client_clk_vf_points_get_info(handle)?;
        let status = self.clock_client_clk_vf_points_get_status(handle, info.vf_points_mask)?;
        let control = self
            .clock_client_clk_vf_points_get_control(handle, info.vf_points_mask)
            .ok();

        Ok(extract_normalized_vf_curve_with_control(
            &info,
            &status,
            control.as_deref(),
            reference_max_clock_khz,
        ))
    }

    /// Le a struct `ClockClientClkVfPointsControlV1` (9248 bytes no heap) para a GPU `gpu_index`.
    pub fn read_vf_control(
        &self,
        gpu_index: usize,
    ) -> Result<
        (
            Box<ClockClientClkVfPointsInfoV1>,
            Box<ClockClientClkVfPointsControlV1>,
        ),
        NvApiError,
    > {
        let handle = *self
            .gpu_handles
            .get(gpu_index)
            .ok_or(NvApiError::InvalidGpuIndex {
                index: gpu_index,
                available: self.gpu_handles.len(),
            })?;
        let info = self.clock_client_clk_vf_points_get_info(handle)?;
        let control = self.clock_client_clk_vf_points_get_control(handle, info.vf_points_mask)?;
        Ok((info, control))
    }

    /// Aplica offsets por ponto V/F (em kHz nominais `GPCCLK`) com validacao de faixa,
    /// snapshot pre-escrita e rollback automatico em caso de erro em `SetControl`.
    /// O chamador deve verificar `VF_WRITE_VALIDATED` fora do teste empirico dedicado.
    pub fn apply_vf_point_offsets(
        &self,
        gpu_index: usize,
        point_offsets_khz: &std::collections::BTreeMap<u8, i32>,
        reference_max_clock_khz: Option<u32>,
    ) -> Result<(), NvApiError> {
        for (&idx, &offset_khz) in point_offsets_khz {
            if !(VF_POINT_OFFSET_MIN_KHZ..=VF_POINT_OFFSET_MAX_KHZ).contains(&offset_khz) {
                return Err(NvApiError::OffsetOutOfRange {
                    index: idx,
                    offset_khz,
                    min_khz: VF_POINT_OFFSET_MIN_KHZ,
                    max_khz: VF_POINT_OFFSET_MAX_KHZ,
                });
            }
        }

        let handle = *self
            .gpu_handles
            .get(gpu_index)
            .ok_or(NvApiError::InvalidGpuIndex {
                index: gpu_index,
                available: self.gpu_handles.len(),
            })?;
        let info = self.clock_client_clk_vf_points_get_info(handle)?;
        let status = self.clock_client_clk_vf_points_get_status(handle, info.vf_points_mask)?;
        let raw_points = extract_vf_points(&info, &status);
        let divisor = detect_clock_domain_divisor(&raw_points, reference_max_clock_khz);

        let snapshot = self.clock_client_clk_vf_points_get_control(handle, info.vf_points_mask)?;
        let mut next = snapshot.clone();

        for (&idx_u8, &nominal_khz) in point_offsets_khz {
            let idx = usize::from(idx_u8);
            if idx >= NVAPI_VF_POINTS_COUNT || !is_mask_bit_set(&info.vf_points_mask, idx) {
                continue;
            }
            if info.vf_points[idx].type_ != CLOCK_CLIENT_CLK_VF_POINT_TYPE_PROG {
                continue;
            }
            let scaled = scale_vf_offset_for_write(nominal_khz, divisor);
            next.vf_points[idx].type_ = CLOCK_CLIENT_CLK_VF_POINT_TYPE_PROG;
            next.vf_points[idx].data.prog = ClockClientClkVfPointControlProgV1 {
                freq_offset_khz: scaled,
            };
        }

        if let Err(err) = self.clock_client_clk_vf_points_set_control(handle, next.as_mut()) {
            let mut rollback = snapshot;
            if let Err(rollback_err) =
                self.clock_client_clk_vf_points_set_control(handle, rollback.as_mut())
            {
                return Err(NvApiError::RollbackFailed {
                    apply_status: err.to_string(),
                    rollback_status: rollback_err.to_string(),
                });
            }
            return Err(err);
        }
        Ok(())
    }

    /// Zera todos os offsets por ponto V/F programaveis da GPU.
    pub fn reset_vf_point_offsets(&self, gpu_index: usize) -> Result<(), NvApiError> {
        let handle = *self
            .gpu_handles
            .get(gpu_index)
            .ok_or(NvApiError::InvalidGpuIndex {
                index: gpu_index,
                available: self.gpu_handles.len(),
            })?;
        let info = self.clock_client_clk_vf_points_get_info(handle)?;
        let snapshot = self.clock_client_clk_vf_points_get_control(handle, info.vf_points_mask)?;
        let mut control = snapshot.clone();
        for idx in 0..NVAPI_VF_POINTS_COUNT {
            if is_mask_bit_set(&info.vf_points_mask, idx)
                && info.vf_points[idx].type_ == CLOCK_CLIENT_CLK_VF_POINT_TYPE_PROG
            {
                control.vf_points[idx].type_ = CLOCK_CLIENT_CLK_VF_POINT_TYPE_PROG;
                control.vf_points[idx].data.prog =
                    ClockClientClkVfPointControlProgV1 { freq_offset_khz: 0 };
            }
        }
        if let Err(err) = self.clock_client_clk_vf_points_set_control(handle, control.as_mut()) {
            let mut rollback = snapshot;
            if let Err(rollback_err) =
                self.clock_client_clk_vf_points_set_control(handle, rollback.as_mut())
            {
                return Err(NvApiError::RollbackFailed {
                    apply_status: err.to_string(),
                    rollback_status: rollback_err.to_string(),
                });
            }
            return Err(err);
        }
        Ok(())
    }

    fn enum_physical_gpus(&self) -> Result<Vec<NvPhysicalGpuHandle>, NvApiError> {
        let ptr = resolve_interface(
            self.query_interface_fn,
            "NvAPI_EnumPhysicalGPUs",
            QUERY_NVAPI_ENUM_PHYSICAL_GPUS,
        )?;
        // SAFETY: `QUERY_NVAPI_ENUM_PHYSICAL_GPUS` possui assinatura
        // `NvAPI_Status (*)(NvPhysicalGpuHandle[64], NvU32*)`.
        let enum_fn: EnumPhysicalGpusFn = unsafe { transmute(ptr) };

        let mut handles = [ptr::null_mut(); NVAPI_MAX_PHYSICAL_GPUS];
        let mut count = 0u32;

        // SAFETY: Buffers inicializados e com tamanho exato exigido pela NvAPI.
        let status = unsafe { enum_fn(&mut handles, &mut count) };
        check_status("NvAPI_EnumPhysicalGPUs", status)?;

        let count = (count as usize).min(NVAPI_MAX_PHYSICAL_GPUS);
        Ok(handles.into_iter().take(count).collect())
    }

    fn clock_client_clk_vf_points_get_info(
        &self,
        handle: NvPhysicalGpuHandle,
    ) -> Result<Box<ClockClientClkVfPointsInfoV1>, NvApiError> {
        let mut data = ClockClientClkVfPointsInfoV1::new_boxed();
        self.physical_gpu_query(
            handle,
            data.as_mut(),
            "NvAPI_GPU_ClockClientClkVfPointsGetInfo",
            QUERY_NVAPI_GPU_CLOCK_CLIENT_CLK_VF_POINTS_GET_INFO,
        )?;
        Ok(data)
    }

    fn clock_client_clk_vf_points_get_status(
        &self,
        handle: NvPhysicalGpuHandle,
        vf_points_mask: [u32; 8],
    ) -> Result<Box<ClockClientClkVfPointsStatusV3>, NvApiError> {
        let mut data = ClockClientClkVfPointsStatusV3::new_boxed(vf_points_mask);
        self.physical_gpu_query(
            handle,
            data.as_mut(),
            "NvAPI_GPU_ClockClientClkVfPointsGetStatus",
            QUERY_NVAPI_GPU_CLOCK_CLIENT_CLK_VF_POINTS_GET_STATUS,
        )?;
        Ok(data)
    }

    fn clock_client_clk_vf_points_get_control(
        &self,
        handle: NvPhysicalGpuHandle,
        vf_points_mask: [u32; 8],
    ) -> Result<Box<ClockClientClkVfPointsControlV1>, NvApiError> {
        let mut data = ClockClientClkVfPointsControlV1::new_boxed(vf_points_mask);
        self.physical_gpu_query(
            handle,
            data.as_mut(),
            "NvAPI_GPU_ClockClientClkVfPointsGetControl",
            QUERY_NVAPI_GPU_CLOCK_CLIENT_CLK_VF_POINTS_GET_CONTROL,
        )?;
        Ok(data)
    }

    fn clock_client_clk_vf_points_set_control(
        &self,
        handle: NvPhysicalGpuHandle,
        data: &mut ClockClientClkVfPointsControlV1,
    ) -> Result<(), NvApiError> {
        self.physical_gpu_query(
            handle,
            data,
            "NvAPI_GPU_ClockClientClkVfPointsSetControl",
            QUERY_NVAPI_GPU_CLOCK_CLIENT_CLK_VF_POINTS_SET_CONTROL,
        )
    }

    fn physical_gpu_query<T>(
        &self,
        handle: NvPhysicalGpuHandle,
        data: &mut T,
        name: &'static str,
        query_id: u32,
    ) -> Result<(), NvApiError> {
        let ptr = resolve_interface(self.query_interface_fn, name, query_id)?;
        // SAFETY: As consultas `GetInfo` e `GetStatus` seguem a convencao
        // `NvAPI_Status (*)(NvPhysicalGpuHandle, T*)` com campo `version` preenchido.
        let query_fn: unsafe extern "C" fn(NvPhysicalGpuHandle, *mut T) -> NvApiStatus =
            unsafe { transmute(ptr) };

        // SAFETY: `handle` foi obtido via `NvAPI_EnumPhysicalGPUs` e `data` aponta
        // para struct valida alocada na heap com tamanho/alinhamento C e `version` compativel.
        let status = unsafe { query_fn(handle, data) };
        check_status(name, status)
    }
}

impl Drop for NvApi {
    fn drop(&mut self) {
        // SAFETY: `Drop::drop` roda antes do drop dos campos da struct, portanto
        // `_lib` ainda esta carregada quando `unload_fn` e chamada.
        let status = unsafe { (self.unload_fn)() };
        if status != 0 {
            tracing::warn!("NvAPI_Unload retornou status {status} (0x{status:08x}) no Drop");
        }
    }
}

fn resolve_interface(
    query_interface_fn: QueryInterfaceFn,
    name: &'static str,
    query_id: u32,
) -> Result<*const (), NvApiError> {
    // SAFETY: `query_interface_fn` e um ponteiro valido de `nvapi_QueryInterface`.
    let ptr = unsafe { query_interface_fn(query_id) };
    if ptr.is_null() {
        return Err(NvApiError::MissingInterface { name, query_id });
    }
    Ok(ptr)
}

fn check_status(call: &'static str, status: NvApiStatus) -> Result<(), NvApiError> {
    if status == 0 {
        Ok(())
    } else {
        Err(NvApiError::ApiStatus { call, status })
    }
}

fn is_mask_bit_set(mask: &[u32; 8], idx: usize) -> bool {
    let word = idx / 32;
    let bit = idx % 32;
    mask.get(word).is_some_and(|w| (w & (1u32 << bit)) != 0)
}

/// Detecta o divisor de dominio da curva V/F (`2` para `GPC2CLK`, `1` para `GPCCLK`).
///
/// Estrategia:
/// 1. Quando `reference_max_clock_khz` (clock maximo nominal de graficos via NVML)
///    esta disponivel e > 0, compara o topo base da curva bruta contra a referencia:
///    se `raw_max_base_khz / reference_max_clock_khz >= 1.60`, conclui `GPC2CLK` (`2`);
///    caso contrario, `GPCCLK` (`1`). Isso evita falsos positivos em GPUs Turing/Ampere/Ada/Blackwell
///    e em geracoes futuras acima de 3500 MHz.
/// 2. Sem referencia externa, usa o fallback `raw_max_base_khz >= 3_500_000` kHz.
pub fn detect_clock_domain_divisor(
    raw_points: &[VfPoint],
    reference_max_clock_khz: Option<u32>,
) -> u32 {
    let raw_max_base_khz = raw_points
        .iter()
        .map(|p| p.base_freq_khz)
        .max()
        .unwrap_or(0);
    if raw_max_base_khz == 0 {
        return 1;
    }

    if let Some(ref_khz) = reference_max_clock_khz.filter(|&khz| khz > 0) {
        if u64::from(raw_max_base_khz) * 100 >= u64::from(ref_khz) * 160 {
            2
        } else {
            1
        }
    } else if raw_max_base_khz >= FALLBACK_GPC2CLK_THRESHOLD_KHZ {
        2
    } else {
        1
    }
}

fn normalize_vf_points(points: &mut [VfPoint], divisor: u32) {
    if divisor <= 1 {
        return;
    }

    let div = i64::from(divisor);
    for p in points.iter_mut() {
        let raw_diff = i64::from(p.effective_freq_khz) - i64::from(p.base_freq_khz);
        p.base_freq_khz /= divisor;
        p.effective_freq_khz /= divisor;
        p.offset_khz = (raw_diff / div).clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
    }
}

#[cfg(test)]
fn extract_normalized_vf_curve(
    info: &ClockClientClkVfPointsInfoV1,
    status: &ClockClientClkVfPointsStatusV3,
    reference_max_clock_khz: Option<u32>,
) -> VfCurveReading {
    extract_normalized_vf_curve_with_control(info, status, None, reference_max_clock_khz)
}

pub(crate) fn extract_normalized_vf_curve_with_control(
    info: &ClockClientClkVfPointsInfoV1,
    status: &ClockClientClkVfPointsStatusV3,
    control: Option<&ClockClientClkVfPointsControlV1>,
    reference_max_clock_khz: Option<u32>,
) -> VfCurveReading {
    let mut points = extract_vf_points(info, status);
    let clock_domain_divisor = detect_clock_domain_divisor(&points, reference_max_clock_khz);
    normalize_vf_points(&mut points, clock_domain_divisor);

    if let Some(ctrl) = control {
        let div = i64::from(clock_domain_divisor.max(1));
        for pt in &mut points {
            let idx = usize::from(pt.index);
            if idx >= NVAPI_VF_POINTS_COUNT
                || !is_mask_bit_set(&ctrl.vf_points_mask, idx)
                || info.vf_points[idx].type_ != CLOCK_CLIENT_CLK_VF_POINT_TYPE_PROG
            {
                continue;
            }
            // SAFETY: `info.vf_points[idx].type_ == CLOCK_CLIENT_CLK_VF_POINT_TYPE_PROG`,
            // portanto o campo ativo da union `data` e `prog`.
            let raw_ctrl_off = unsafe { ctrl.vf_points[idx].data.prog.freq_offset_khz };
            let ctrl_off_khz = (i64::from(raw_ctrl_off) / div)
                .clamp(i64::from(i32::MIN), i64::from(i32::MAX))
                as i32;
            if ctrl_off_khz != 0 && pt.offset_khz == 0 {
                pt.offset_khz = ctrl_off_khz;
                pt.base_freq_khz = (i64::from(pt.effective_freq_khz) - i64::from(ctrl_off_khz))
                    .clamp(0, i64::from(u32::MAX)) as u32;
            }
        }
    }

    VfCurveReading {
        points,
        clock_domain_divisor,
    }
}

fn extract_vf_points(
    info: &ClockClientClkVfPointsInfoV1,
    status: &ClockClientClkVfPointsStatusV3,
) -> Vec<VfPoint> {
    let mut points = Vec::new();
    let base_supported = status.b_vf_tuple_base_supported != 0;

    for idx in 0..NVAPI_VF_POINTS_COUNT {
        if !is_mask_bit_set(&info.vf_points_mask, idx) {
            continue;
        }

        let point_info = &info.vf_points[idx];
        if point_info.b_voltage_based != 1
            || point_info.type_ != CLOCK_CLIENT_CLK_VF_POINT_TYPE_PROG
        {
            continue;
        }

        let point_status = &status.vf_points[idx];
        let effective_freq_khz = if point_status.freq_khz != 0 {
            point_status.freq_khz
        } else {
            point_status.vf_tuple_offset.freq_khz
        };
        let voltage_uv = if point_status.voltage_uv != 0 {
            point_status.voltage_uv
        } else if base_supported {
            point_status.vf_tuple_base.voltage_uv
        } else {
            point_status.vf_tuple_offset.voltage_uv
        };
        let base_freq_khz = if base_supported && point_status.vf_tuple_base.freq_khz != 0 {
            point_status.vf_tuple_base.freq_khz
        } else {
            effective_freq_khz
        };
        let offset_khz = (i64::from(effective_freq_khz) - i64::from(base_freq_khz))
            .clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;

        points.push(VfPoint {
            index: idx as u8,
            voltage_uv,
            base_freq_khz,
            effective_freq_khz,
            offset_khz,
        });
    }

    points
}

#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct ClockClientClkVfPointsStatusV3 {
    pub version: u32,
    pub vf_points_mask: [u32; 8],
    pub b_vf_tuple_base_supported: u8,
    pub rsvd: [u8; 64],
    pub vf_points: [ClockClientClkVfPointStatusV3; NVAPI_VF_POINTS_COUNT],
}

impl ClockClientClkVfPointsStatusV3 {
    /// Aloca a struct de 88.844 bytes diretamente na heap, evitando uso de stack.
    pub fn new_boxed(vf_points_mask: [u32; 8]) -> Box<Self> {
        // SAFETY: Struct `#[repr(C)]` composta apenas por inteiros primitivos e arrays;
        // padrao de bytes zerados e totalmente valido.
        let mut boxed = unsafe { Box::<Self>::new_zeroed().assume_init() };
        boxed.version = make_version::<Self>(3);
        boxed.vf_points_mask = vf_points_mask;
        boxed
    }
}

#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct ClockClientClkVfPointStatusV3 {
    pub type_: u32,
    pub freq_khz: u32,
    pub voltage_uv: u32,
    pub vf_tuple_base: ClockClientClkVfPointTupleV1,
    pub vf_tuple_offset: ClockClientClkVfPointTupleV1,
    pub rsvd: [u8; 256],
}

#[repr(C)]
#[derive(Copy, Clone, Debug, Default)]
pub struct ClockClientClkVfPointTupleV1 {
    pub freq_khz: u32,
    pub voltage_uv: u32,
    pub rsvd: [u8; 32],
}

#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct ClockClientClkVfPointsInfoV1 {
    pub version: u32,
    pub vf_points_mask: [u32; 8],
    pub rsvd: [u8; 32],
    pub vf_points: [ClockClientClkVfPointInfoV1; NVAPI_VF_POINTS_COUNT],
}

impl ClockClientClkVfPointsInfoV1 {
    /// Aloca a struct de 6.188 bytes diretamente na heap, evitando uso de stack.
    pub fn new_boxed() -> Box<Self> {
        // SAFETY: Struct `#[repr(C)]` composta apenas por inteiros primitivos e arrays;
        // padrao de bytes zerados e totalmente valido.
        let mut boxed = unsafe { Box::<Self>::new_zeroed().assume_init() };
        boxed.version = make_version::<Self>(1);
        boxed
    }
}

#[repr(C)]
#[derive(Copy, Clone, Debug, Default)]
pub struct ClockClientClkVfPointInfoV1 {
    pub type_: u32,
    pub b_voltage_based: u8,
    pub rsvd: [u8; 16],
}

#[repr(C)]
#[derive(Copy, Clone)]
pub struct ClockClientClkVfPointsControlV1 {
    pub version: u32,
    pub vf_points_mask: [u32; 8],
    pub rsvd: [u8; 32],
    pub vf_points: [ClockClientClkVfPointControlV1; NVAPI_VF_POINTS_COUNT],
}

impl ClockClientClkVfPointsControlV1 {
    /// Aloca a struct de 9.248 bytes diretamente na heap, evitando uso de stack.
    pub fn new_boxed(vf_points_mask: [u32; 8]) -> Box<Self> {
        // SAFETY: Struct `#[repr(C)]` composta apenas por inteiros primitivos, arrays e
        // union de mesmo layout de bytes; padrao de bytes zerados e totalmente valido.
        let mut boxed = unsafe { Box::<Self>::new_zeroed().assume_init() };
        boxed.version = make_version::<Self>(1);
        boxed.vf_points_mask = vf_points_mask;
        boxed
    }
}

#[repr(C)]
#[derive(Copy, Clone)]
pub struct ClockClientClkVfPointControlV1 {
    pub type_: u32,
    pub rsvd: [u8; 16],
    pub data: ClockClientClkVfPointControlDataV1,
}

#[repr(C)]
#[derive(Copy, Clone)]
pub union ClockClientClkVfPointControlDataV1 {
    pub prog: ClockClientClkVfPointControlProgV1,
    pub rsvd: [u8; 16],
}

#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct ClockClientClkVfPointControlProgV1 {
    pub freq_offset_khz: i32,
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "size_of::<T>() e version sao validados contra u32::MAX/u16::MAX antes do cast"
)]
const fn make_version<T>(version: usize) -> u32 {
    assert!(mem::size_of::<T>() <= u32::MAX as usize);
    assert!(version <= u16::MAX as usize);
    (mem::size_of::<T>() | (version << 16)) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_send<T: Send>() {}

    #[test]
    fn ffi_struct_sizes_match_nvapi_abi() {
        assert_eq!(mem::size_of::<ClockClientClkVfPointsInfoV1>(), 6188);
        assert_eq!(mem::size_of::<ClockClientClkVfPointsStatusV3>(), 88844);
        assert_eq!(mem::size_of::<ClockClientClkVfPointsControlV1>(), 9248);
    }

    #[test]
    fn nvapi_safety_invariants() {
        assert_send::<NvApi>();
        const {
            assert!(VF_WRITE_VALIDATED);
        }
    }

    #[test]
    fn scale_vf_offset_for_write_handles_divisors_and_saturation() {
        assert_eq!(scale_vf_offset_for_write(13_000, 2), 26_000);
        assert_eq!(scale_vf_offset_for_write(-100_000, 2), -200_000);
        assert_eq!(scale_vf_offset_for_write(13_000, 1), 13_000);
        assert_eq!(scale_vf_offset_for_write(13_000, 0), 13_000);
        assert_eq!(scale_vf_offset_for_write(i32::MAX, 2), i32::MAX);
        assert_eq!(scale_vf_offset_for_write(i32::MIN, 2), i32::MIN);
    }

    #[test]
    fn boxed_constructors_set_expected_versions() {
        let info = ClockClientClkVfPointsInfoV1::new_boxed();
        assert_eq!(info.version, (6188 | (1 << 16)) as u32);

        let mask = [0b1010, 0, 0, 0, 0, 0, 0, 0];
        let status = ClockClientClkVfPointsStatusV3::new_boxed(mask);
        assert_eq!(status.version, (88844 | (3 << 16)) as u32);
        assert_eq!(status.vf_points_mask, mask);
    }

    #[test]
    fn extract_vf_points_filters_mask_voltage_based_and_kind() {
        let mut info = ClockClientClkVfPointsInfoV1::new_boxed();
        // Ativa indices 0, 1, 2 e 35 na mascara
        info.vf_points_mask[0] = (1 << 0) | (1 << 1) | (1 << 2);
        info.vf_points_mask[1] = 1 << 3; // indice 35

        // idx 0: valido (voltage_based=1, type=0)
        info.vf_points[0].b_voltage_based = 1;
        info.vf_points[0].type_ = CLOCK_CLIENT_CLK_VF_POINT_TYPE_PROG;

        // idx 1: ignorado (b_voltage_based=0)
        info.vf_points[1].b_voltage_based = 0;
        info.vf_points[1].type_ = CLOCK_CLIENT_CLK_VF_POINT_TYPE_PROG;

        // idx 2: ignorado (type_ != 0)
        info.vf_points[2].b_voltage_based = 1;
        info.vf_points[2].type_ = 1;

        // idx 3: ignorado (fora da mascara, embora campos validos)
        info.vf_points[3].b_voltage_based = 1;
        info.vf_points[3].type_ = CLOCK_CLIENT_CLK_VF_POINT_TYPE_PROG;

        // idx 35: valido (segunda palavra da mascara)
        info.vf_points[35].b_voltage_based = 1;
        info.vf_points[35].type_ = CLOCK_CLIENT_CLK_VF_POINT_TYPE_PROG;

        let mut status = ClockClientClkVfPointsStatusV3::new_boxed(info.vf_points_mask);
        status.b_vf_tuple_base_supported = 1;

        status.vf_points[0].voltage_uv = 800_000;
        status.vf_points[0].freq_khz = 1_650_000;
        status.vf_points[0].vf_tuple_base.freq_khz = 1_600_000;

        status.vf_points[35].voltage_uv = 1_000_000;
        status.vf_points[35].freq_khz = 1_850_000;
        status.vf_points[35].vf_tuple_base.freq_khz = 1_900_000;

        let points = extract_vf_points(&info, &status);
        assert_eq!(points.len(), 2);

        assert_eq!(
            points[0],
            VfPoint {
                index: 0,
                voltage_uv: 800_000,
                base_freq_khz: 1_600_000,
                effective_freq_khz: 1_650_000,
                offset_khz: 50_000,
            }
        );
        assert_eq!(
            points[1],
            VfPoint {
                index: 35,
                voltage_uv: 1_000_000,
                base_freq_khz: 1_900_000,
                effective_freq_khz: 1_850_000,
                offset_khz: -50_000,
            }
        );
    }

    #[test]
    fn normalizes_pascal_gpc2clk_with_divisor_2() {
        let mut info = ClockClientClkVfPointsInfoV1::new_boxed();
        info.vf_points_mask[0] = (1 << 0) | (1 << 15);
        info.vf_points_mask[2] = 1 << 15; // indice 79

        for idx in [0usize, 15, 79] {
            info.vf_points[idx].b_voltage_based = 1;
            info.vf_points[idx].type_ = CLOCK_CLIENT_CLK_VF_POINT_TYPE_PROG;
        }

        let mut status = ClockClientClkVfPointsStatusV3::new_boxed(info.vf_points_mask);
        status.b_vf_tuple_base_supported = 1;

        // GTX 1060 GP106 empirico: 278..3822 MHz (GPC2CLK) -> 139..1911 MHz (GPCCLK)
        status.vf_points[0].voltage_uv = 450_000;
        status.vf_points[0].freq_khz = 278_000;
        status.vf_points[0].vf_tuple_base.freq_khz = 278_000;

        // idx 15 validado contra nvidia-smi: 1746 MHz / 2 == 873 MHz
        status.vf_points[15].voltage_uv = 625_000;
        status.vf_points[15].freq_khz = 1_746_000;
        status.vf_points[15].vf_tuple_base.freq_khz = 1_746_000;

        // Topo com offset +100 MHz em GPC2CLK (+50 MHz nominal em GPCCLK)
        status.vf_points[79].voltage_uv = 1_243_750;
        status.vf_points[79].freq_khz = 3_922_000;
        status.vf_points[79].vf_tuple_base.freq_khz = 3_822_000;

        let with_ref = extract_normalized_vf_curve(&info, &status, Some(1_911_000));
        assert_eq!(with_ref.clock_domain_divisor, 2);
        assert_eq!(with_ref.points.len(), 3);
        assert_eq!(with_ref.points[0].base_freq_khz, 139_000);
        assert_eq!(with_ref.points[0].effective_freq_khz, 139_000);
        assert_eq!(with_ref.points[1].base_freq_khz, 873_000);
        assert_eq!(with_ref.points[1].effective_freq_khz, 873_000);
        assert_eq!(with_ref.points[2].base_freq_khz, 1_911_000);
        assert_eq!(with_ref.points[2].effective_freq_khz, 1_961_000);
        assert_eq!(with_ref.points[2].offset_khz, 50_000);

        // Sem referencia NVML, fallback >= 3500 MHz tambem detecta divisor 2
        let without_ref = extract_normalized_vf_curve(&info, &status, None);
        assert_eq!(without_ref, with_ref);
    }

    #[test]
    fn preserves_post_pascal_gpcclk_with_divisor_1() {
        let mut info = ClockClientClkVfPointsInfoV1::new_boxed();
        info.vf_points_mask[0] = (1 << 0) | (1 << 1);
        for idx in [0usize, 1] {
            info.vf_points[idx].b_voltage_based = 1;
            info.vf_points[idx].type_ = CLOCK_CLIENT_CLK_VF_POINT_TYPE_PROG;
        }

        // Ada Lovelace tipica: 210..3105 MHz ja em GPCCLK (1x)
        let mut status = ClockClientClkVfPointsStatusV3::new_boxed(info.vf_points_mask);
        status.b_vf_tuple_base_supported = 1;
        status.vf_points[0].voltage_uv = 700_000;
        status.vf_points[0].freq_khz = 210_000;
        status.vf_points[0].vf_tuple_base.freq_khz = 210_000;
        status.vf_points[1].voltage_uv = 1_075_000;
        status.vf_points[1].freq_khz = 3_150_000;
        status.vf_points[1].vf_tuple_base.freq_khz = 3_105_000;

        let ada_with_ref = extract_normalized_vf_curve(&info, &status, Some(3_105_000));
        assert_eq!(ada_with_ref.clock_domain_divisor, 1);
        assert_eq!(ada_with_ref.points[0].effective_freq_khz, 210_000);
        assert_eq!(ada_with_ref.points[1].base_freq_khz, 3_105_000);
        assert_eq!(ada_with_ref.points[1].effective_freq_khz, 3_150_000);
        assert_eq!(ada_with_ref.points[1].offset_khz, 45_000);

        let ada_without_ref = extract_normalized_vf_curve(&info, &status, None);
        assert_eq!(ada_without_ref, ada_with_ref);

        // GPU futura 1x acima de 3500 MHz nao e dividida erroneamente quando ha referencia NVML
        status.vf_points[1].freq_khz = 4_200_000;
        status.vf_points[1].vf_tuple_base.freq_khz = 4_200_000;
        let future_1x = extract_normalized_vf_curve(&info, &status, Some(4_200_000));
        assert_eq!(future_1x.clock_domain_divisor, 1);
        assert_eq!(future_1x.points[1].effective_freq_khz, 4_200_000);
    }

    #[test]
    fn normalize_vf_points_computes_offset_from_raw_diff_before_division() {
        let mut pts = vec![VfPoint {
            index: 0,
            voltage_uv: 800_000,
            base_freq_khz: 1_001,
            effective_freq_khz: 1_004,
            offset_khz: 3,
        }];
        normalize_vf_points(&mut pts, 2);
        // (1004 - 1001) / 2 == 1 (evita erro de +1 kHz de 502 - 500 == 2)
        assert_eq!(pts[0].base_freq_khz, 500);
        assert_eq!(pts[0].effective_freq_khz, 502);
        assert_eq!(pts[0].offset_khz, 1);
    }

    #[test]
    fn extract_vf_curve_reconstructs_offset_and_base_from_control_when_status_shifts_tuple_base() {
        let mut info = ClockClientClkVfPointsInfoV1::new_boxed();
        info.vf_points_mask[0] = (1 << 0) | (1 << 1);
        for idx in [0usize, 1] {
            info.vf_points[idx].b_voltage_based = 1;
            info.vf_points[idx].type_ = CLOCK_CLIENT_CLK_VF_POINT_TYPE_PROG;
        }

        let mut status = ClockClientClkVfPointsStatusV3::new_boxed(info.vf_points_mask);
        status.b_vf_tuple_base_supported = 1;
        // idx 0 sem offset
        status.vf_points[0].voltage_uv = 900_000;
        status.vf_points[0].freq_khz = 3_366_000;
        status.vf_points[0].vf_tuple_base.freq_khz = 3_366_000;
        // idx 1 teve -38 MHz (-76 MHz GPC2CLK) aplicado via SetControl: driver 580
        // deslocou vf_tuple_base para igualar freq_khz (3720 MHz GPC2CLK = 1860 MHz nominal).
        status.vf_points[1].voltage_uv = 1_100_000;
        status.vf_points[1].freq_khz = 3_720_000;
        status.vf_points[1].vf_tuple_base.freq_khz = 3_720_000;

        let mut control = ClockClientClkVfPointsControlV1::new_boxed(info.vf_points_mask);
        control.vf_points[1].type_ = CLOCK_CLIENT_CLK_VF_POINT_TYPE_PROG;
        control.vf_points[1].data.prog = ClockClientClkVfPointControlProgV1 {
            freq_offset_khz: -76_000,
        };

        let reading = extract_normalized_vf_curve_with_control(
            &info,
            &status,
            Some(&control),
            Some(1_911_000),
        );
        assert_eq!(reading.clock_domain_divisor, 2);
        assert_eq!(reading.points[1].effective_freq_khz, 1_860_000);
        assert_eq!(reading.points[1].offset_khz, -38_000);
        assert_eq!(reading.points[1].base_freq_khz, 1_898_000);
    }

    #[test]
    #[ignore = "sonda somente leitura contra libnvidia-api.so.1 real (executar manualmente com --ignored)"]
    fn real_hardware_nvapi_vf_readonly_smoke_test() {
        const {
            assert!(VF_WRITE_VALIDATED);
        }

        let reference_max_clock_khz = nvml_wrapper::Nvml::init().ok().and_then(|nvml| {
            nvml.device_by_index(0)
                .ok()
                .and_then(|dev| {
                    dev.max_clock_info(nvml_wrapper::enum_wrappers::device::Clock::Graphics)
                        .ok()
                })
                .and_then(|mhz| mhz.checked_mul(1000))
        });

        let api = NvApi::new().expect("falha ao inicializar NvAPI em modo somente leitura");
        assert!(
            api.gpu_count() >= 1,
            "nenhuma GPU fisica retornada pela NvAPI"
        );

        let reading = api
            .read_vf_curve_with_reference(0, reference_max_clock_khz)
            .expect("falha ao ler curva V/F via NvAPI");

        println!(
            "NVAPI READONLY SMOKE: gpus={} ref_max_khz={reference_max_clock_khz:?} divisor={}x pontos={}",
            api.gpu_count(),
            reading.clock_domain_divisor,
            reading.points.len()
        );
        if let (Some(first), Some(last)) = (reading.points.first(), reading.points.last()) {
            println!(
                "NVAPI RANGE: idx {} ({:.2} mV, {} kHz) .. idx {} ({:.2} mV, {} kHz)",
                first.index,
                f64::from(first.voltage_uv) / 1000.0,
                first.base_freq_khz,
                last.index,
                f64::from(last.voltage_uv) / 1000.0,
                last.base_freq_khz
            );
        }

        assert!(
            matches!(reading.clock_domain_divisor, 1 | 2),
            "divisor inesperado: {}",
            reading.clock_domain_divisor
        );
        assert!(!reading.points.is_empty(), "curva V/F vazia");

        let mut prev_idx: Option<u8> = None;
        for point in &reading.points {
            if let Some(prev) = prev_idx {
                assert!(point.index > prev, "indices V/F fora de ordem crescente");
            }
            prev_idx = Some(point.index);
            assert!(point.voltage_uv > 0, "tensao nula no ponto {}", point.index);
            assert!(
                point.base_freq_khz > 0,
                "frequencia base nula no ponto {}",
                point.index
            );
            assert!(
                point.effective_freq_khz > 0,
                "frequencia efetiva nula no ponto {}",
                point.index
            );
        }
    }

    fn read_effective_uid_from_proc_status() -> u32 {
        let status =
            std::fs::read_to_string("/proc/self/status").expect("falha ao ler /proc/self/status");
        let uid_line = status
            .lines()
            .find(|line| line.starts_with("Uid:"))
            .expect("linha Uid: ausente em /proc/self/status");
        uid_line
            .split_whitespace()
            .nth(2)
            .expect("campo EUID ausente em /proc/self/status")
            .parse::<u32>()
            .expect("campo EUID invalido em /proc/self/status")
    }

    fn assert_daemon_stopped_for_probe() {
        let svc_status = std::process::Command::new("systemctl")
            .args(["is-active", "--quiet", "nvpanel-daemon.service"])
            .status()
            .expect("falha ao executar systemctl is-active nvpanel-daemon.service");
        assert!(
            !svc_status.success(),
            "nvpanel-daemon.service esta ativo; pare o daemon antes de executar o probe V/F"
        );

        if let Ok(output) = std::process::Command::new("pgrep")
            .args(["-x", "nvpanel-daemon"])
            .output()
        {
            assert!(
                !output.status.success(),
                "processo nvpanel-daemon encontrado em execucao: {}",
                String::from_utf8_lossy(&output.stdout).trim()
            );
        }
    }

    fn control_as_bytes(ctrl: &ClockClientClkVfPointsControlV1) -> &[u8] {
        // SAFETY: `ClockClientClkVfPointsControlV1` e `#[repr(C)]`, totalmente
        // inicializada a partir do retorno de `GetControl` ou `new_boxed` (zeroed);
        // leitura apenas de bytes para comparacao de snapshot byte a byte.
        unsafe {
            std::slice::from_raw_parts(
                (ctrl as *const ClockClientClkVfPointsControlV1).cast::<u8>(),
                mem::size_of::<ClockClientClkVfPointsControlV1>(),
            )
        }
    }

    fn find_diff_byte_indices(expected: &[u8], actual: &[u8]) -> Vec<usize> {
        expected
            .iter()
            .zip(actual.iter())
            .enumerate()
            .filter_map(|(idx, (a, b))| (a != b).then_some(idx))
            .collect()
    }

    fn discover_one_bin_nominal_khz(points: &[VfPoint]) -> (Vec<u32>, u32) {
        let mut steps: Vec<u32> = points
            .windows(2)
            .filter_map(|w| {
                let d = w[1].base_freq_khz.saturating_sub(w[0].base_freq_khz);
                (d > 0).then_some(d)
            })
            .collect();
        steps.sort_unstable();
        steps.dedup();
        let min_step = *steps
            .first()
            .expect("curva V/F nao possui passos positivos entre pontos adjacentes");
        let cluster_cap = min_step.saturating_add(min_step / 8);
        let one_bin = steps
            .iter()
            .copied()
            .filter(|&s| s <= cluster_cap)
            .max()
            .unwrap_or(min_step);
        (steps, one_bin)
    }

    fn is_within_pct(actual: i64, expected: i64, pct: i64) -> bool {
        if expected <= 0 {
            return false;
        }
        let tol = (expected * pct) / 100;
        (actual - expected).abs() <= tol
    }

    #[test]
    #[ignore = "teste empirico controlado de escrita V/F com restauracao imediata (executar manualmente como root com daemon parado)"]
    fn real_hardware_nvapi_vf_write_safe_smoke_test() {
        const {
            assert!(VF_WRITE_VALIDATED);
        }

        // (a) Pre-checks obrigatorios: EUID == 0 e daemon parado.
        let euid = read_effective_uid_from_proc_status();
        assert_eq!(euid, 0, "probe exige EUID == 0 (root), obtido {euid}");
        assert_daemon_stopped_for_probe();
        println!("VF WRITE SMOKE [a]: EUID=0 e nvpanel-daemon parado confirmado.");

        let reference_max_clock_khz = nvml_wrapper::Nvml::init().ok().and_then(|nvml| {
            nvml.device_by_index(0)
                .ok()
                .and_then(|dev| {
                    dev.max_clock_info(nvml_wrapper::enum_wrappers::device::Clock::Graphics)
                        .ok()
                })
                .and_then(|mhz| mhz.checked_mul(1000))
        });

        let api = NvApi::new().expect("falha ao inicializar NvAPI");
        let handle = api.gpu_handles[0];

        // (b) Snapshot bruto (bytes) antes de qualquer mutacao.
        let (info, original_ctrl) = api
            .read_vf_control(0)
            .expect("falha ao ler VfPointsGetControl");
        let original_ctrl_bytes = control_as_bytes(&original_ctrl).to_vec();
        let original_status = api
            .clock_client_clk_vf_points_get_status(handle, info.vf_points_mask)
            .expect("falha ao ler VfPointsGetStatus inicial");
        let reading_before =
            extract_normalized_vf_curve(&info, &original_status, reference_max_clock_khz);
        let read_divisor = reading_before.clock_domain_divisor;
        assert!(
            matches!(read_divisor, 1 | 2),
            "divisor de leitura inesperado: {read_divisor}"
        );
        println!(
            "VF WRITE SMOKE [b]: snapshot capturado ({} bytes, pontos={}, ref_max_khz={reference_max_clock_khz:?}, read_divisor={read_divisor}x)",
            original_ctrl_bytes.len(),
            reading_before.points.len()
        );

        // (c) Descoberta dinamica de 1 bin real da curva (sem hardcode de +15 MHz).
        let (unique_steps, one_bin_nominal_khz) =
            discover_one_bin_nominal_khz(&reading_before.points);
        let max_base_khz = reading_before
            .points
            .iter()
            .map(|p| p.base_freq_khz)
            .max()
            .expect("curva V/F vazia");
        let two_bins_khz = one_bin_nominal_khz.saturating_mul(2);

        let target_pos = reading_before
            .points
            .windows(2)
            .position(|w| {
                (750_000..=950_000).contains(&w[0].voltage_uv)
                    && w[1].base_freq_khz.saturating_sub(w[0].base_freq_khz) >= two_bins_khz
            })
            .or_else(|| {
                reading_before.points.windows(2).position(|w| {
                    (650_000..=1_050_000).contains(&w[0].voltage_uv)
                        && w[1].base_freq_khz.saturating_sub(w[0].base_freq_khz)
                            >= one_bin_nominal_khz
                        && w[0].base_freq_khz.saturating_add(two_bins_khz) <= max_base_khz
                })
            })
            .expect("nenhum ponto intermediario seguro com folga suficiente encontrado");

        let target_point = reading_before.points[target_pos];
        let target_idx = target_point.index;
        let orig_raw_status_freq_khz = original_status.vf_points[usize::from(target_idx)].freq_khz;
        // SAFETY: `target_idx` e um ponto programavel valido (`type_ == PROG`), ativando `data.prog`.
        let orig_raw_offset = unsafe {
            original_ctrl.vf_points[usize::from(target_idx)]
                .data
                .prog
                .freq_offset_khz
        };
        let delta_sent_khz = i32::try_from(one_bin_nominal_khz)
            .expect("one_bin_nominal_khz excede i32")
            .saturating_mul(read_divisor as i32);
        println!(
            "VF WRITE SMOKE [c]: passos_positivos_khz={unique_steps:?} one_bin_nominal_khz={one_bin_nominal_khz} target_idx={target_idx} voltage_mv={:.2} base_khz={} orig_raw_offset_khz={orig_raw_offset} orig_raw_status_freq_khz={orig_raw_status_freq_khz} delta_sent_khz={delta_sent_khz}",
            f64::from(target_point.voltage_uv) / 1000.0,
            target_point.base_freq_khz
        );

        // Guard RAII para restauracao e readback byte a byte mesmo em erro/panico.
        struct RestoreGuard<'a> {
            api: &'a NvApi,
            handle: NvPhysicalGpuHandle,
            mask: [u32; 8],
            snapshot: Box<ClockClientClkVfPointsControlV1>,
            snapshot_bytes: Vec<u8>,
        }
        impl Drop for RestoreGuard<'_> {
            fn drop(&mut self) {
                let restore_res = self
                    .api
                    .clock_client_clk_vf_points_set_control(self.handle, self.snapshot.as_mut());
                let readback_ok = match self
                    .api
                    .clock_client_clk_vf_points_get_control(self.handle, self.mask)
                {
                    Ok(after) => {
                        let diffs =
                            find_diff_byte_indices(&self.snapshot_bytes, control_as_bytes(&after));
                        if diffs.is_empty() {
                            true
                        } else {
                            eprintln!(
                                "VF WRITE SMOKE GUARD MISMATCH: {} byte(s) divergentes: {:?}",
                                diffs.len(),
                                &diffs[..diffs.len().min(16)]
                            );
                            false
                        }
                    }
                    Err(err) => {
                        eprintln!("VF WRITE SMOKE GUARD GETCONTROL ERR: {err}");
                        false
                    }
                };
                println!(
                    "VF WRITE SMOKE GUARD RESTORE: set_control={restore_res:?} readback_exact={readback_ok}"
                );
                if !std::thread::panicking() {
                    assert!(
                        restore_res.is_ok() && readback_ok,
                        "guard falhou ao restaurar snapshot exato da curva V/F"
                    );
                }
            }
        }
        let _guard = RestoreGuard {
            api: &api,
            handle,
            mask: info.vf_points_mask,
            snapshot: original_ctrl.clone(),
            snapshot_bytes: original_ctrl_bytes.clone(),
        };

        // (d) + (e) + (f): 2 iteracoes completas para provar divisor e idempotencia.
        #[derive(Debug, PartialEq, Eq)]
        struct IterResult {
            after_raw_offset_khz: i32,
            raw_status_delta_khz: i64,
            nominal_status_delta_khz: i64,
            write_divisor: u32,
        }

        let mut results = Vec::with_capacity(2);
        for iter in 1..=2u32 {
            // 1) SetControl no-op == NVAPI_OK (0)
            let mut noop = original_ctrl.clone();
            api.clock_client_clk_vf_points_set_control(handle, noop.as_mut())
                .expect("SetControl no-op falhou");
            println!("VF WRITE SMOKE [iter {iter}]: SetControl no-op OK (rc=0)");

            // 2) SetControl delta de 1 bin (escalado por read_divisor para distinguir 1x vs 2x)
            let mut test_ctrl = original_ctrl.clone();
            test_ctrl.vf_points[usize::from(target_idx)].type_ =
                CLOCK_CLIENT_CLK_VF_POINT_TYPE_PROG;
            test_ctrl.vf_points[usize::from(target_idx)].data.prog =
                ClockClientClkVfPointControlProgV1 {
                    freq_offset_khz: orig_raw_offset.saturating_add(delta_sent_khz),
                };
            api.clock_client_clk_vf_points_set_control(handle, test_ctrl.as_mut())
                .expect("SetControl delta falhou");
            println!(
                "VF WRITE SMOKE [iter {iter}]: SetControl delta={delta_sent_khz:+} kHz OK (rc=0)"
            );

            // 3) Readback GetControl
            let after_ctrl = api
                .clock_client_clk_vf_points_get_control(handle, info.vf_points_mask)
                .expect("GetControl pos-escrita falhou");
            // SAFETY: `target_idx` e um ponto programavel valido (`type_ == PROG`), ativando `data.prog`.
            let after_raw_offset_khz = unsafe {
                after_ctrl.vf_points[usize::from(target_idx)]
                    .data
                    .prog
                    .freq_offset_khz
            };
            assert_eq!(
                after_raw_offset_khz,
                orig_raw_offset.saturating_add(delta_sent_khz),
                "GetControl pos-escrita divergiu na iteracao {iter}"
            );

            // 4) Readback GetStatus para determinar a unidade efetiva aceita na escrita
            let after_status = api
                .clock_client_clk_vf_points_get_status(handle, info.vf_points_mask)
                .expect("GetStatus pos-escrita falhou");
            let after_reading =
                extract_normalized_vf_curve(&info, &after_status, reference_max_clock_khz);
            let after_point = after_reading
                .points
                .iter()
                .find(|p| p.index == target_idx)
                .expect("target_idx ausente no readback pos-escrita");
            let after_raw_status_freq_khz =
                after_status.vf_points[usize::from(target_idx)].freq_khz;
            let raw_status_delta_khz =
                i64::from(after_raw_status_freq_khz) - i64::from(orig_raw_status_freq_khz);
            let nominal_status_delta_khz = i64::from(after_point.effective_freq_khz)
                - i64::from(target_point.effective_freq_khz);

            let one_bin_i64 = i64::from(one_bin_nominal_khz);
            let write_divisor = if is_within_pct(nominal_status_delta_khz, one_bin_i64, 25) {
                read_divisor
            } else if read_divisor == 2
                && is_within_pct(nominal_status_delta_khz, one_bin_i64 * 2, 25)
            {
                1
            } else {
                panic!(
                    "unidade de escrita V/F indeterminada na iteracao {iter}: read_divisor={read_divisor}x one_bin_nominal_khz={one_bin_nominal_khz} delta_sent_khz={delta_sent_khz} raw_status_delta_khz={raw_status_delta_khz} nominal_status_delta_khz={nominal_status_delta_khz} orig_eff={} after_eff={}",
                    target_point.effective_freq_khz, after_point.effective_freq_khz
                );
            };
            println!(
                "VF WRITE SMOKE [iter {iter}]: after_raw_offset_khz={after_raw_offset_khz} raw_status_delta_khz={raw_status_delta_khz:+} nominal_status_delta_khz={nominal_status_delta_khz:+} inferred_write_divisor={write_divisor}x"
            );

            // 5) Restaurar snapshot original e validar 0 kHz de drift byte a byte
            let mut restore_ctrl = original_ctrl.clone();
            api.clock_client_clk_vf_points_set_control(handle, restore_ctrl.as_mut())
                .expect("SetControl de restauracao falhou");

            let restored_ctrl = api
                .clock_client_clk_vf_points_get_control(handle, info.vf_points_mask)
                .expect("GetControl pos-restauracao falhou");
            let diff_indices =
                find_diff_byte_indices(&original_ctrl_bytes, control_as_bytes(&restored_ctrl));
            assert!(
                diff_indices.is_empty(),
                "GetControl pos-restauracao divergiu do snapshot na iteracao {iter} ({} byte(s), primeiros indices: {:?})",
                diff_indices.len(),
                &diff_indices[..diff_indices.len().min(16)]
            );

            let restored_status = api
                .clock_client_clk_vf_points_get_status(handle, info.vf_points_mask)
                .expect("GetStatus pos-restauracao falhou");
            let restored_reading =
                extract_normalized_vf_curve(&info, &restored_status, reference_max_clock_khz);
            assert_eq!(
                restored_reading.points, reading_before.points,
                "drift detectado em GetStatus pos-restauracao na iteracao {iter}"
            );
            println!(
                "VF WRITE SMOKE [iter {iter}]: restauracao byte a byte OK (0 bytes diff, 0 kHz drift em {} pontos)",
                restored_reading.points.len()
            );

            results.push(IterResult {
                after_raw_offset_khz,
                raw_status_delta_khz,
                nominal_status_delta_khz,
                write_divisor,
            });
        }

        assert_eq!(
            results[0], results[1],
            "execucoes nao idempotentes: iter1={:?} iter2={:?}",
            results[0], results[1]
        );

        println!(
            "VF WRITE SMOKE PASS: read_divisor={}x write_divisor={}x one_bin_nominal_khz={} target_idx={} delta_sent_khz={} raw_status_delta_khz={} nominal_status_delta_khz={} idempotent=true drift_khz=0",
            read_divisor,
            results[0].write_divisor,
            one_bin_nominal_khz,
            target_idx,
            delta_sent_khz,
            results[0].raw_status_delta_khz,
            results[0].nominal_status_delta_khz
        );
    }
}
