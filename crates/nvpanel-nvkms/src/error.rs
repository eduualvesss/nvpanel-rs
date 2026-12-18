//! Tipos de erro do crate `nvpanel-nvkms`.

use std::io;
use std::path::PathBuf;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum NvkmsError {
    #[error("falha ao ler versao ativa do driver NVIDIA em '{path}': {source}")]
    VersionReadFailed { path: PathBuf, source: io::Error },

    #[error("nao foi possivel extrair a versao do modulo kernel NVIDIA: {0}")]
    VersionParseFailed(String),

    #[error("divergencia de ABI NVKMS: esperado {expected}, ativo {actual}")]
    AbiMismatch { expected: String, actual: String },

    #[error("falha ao abrir dispositivo NVKMS '{path}': {source}")]
    DeviceOpenFailed { path: PathBuf, source: io::Error },

    #[error("ioctl NVKMS cmd={cmd} falhou (errno={errno}): {message}")]
    IoctlFailed {
        cmd: u32,
        errno: i32,
        message: String,
    },

    #[error("NVKMS AllocDevice falhou para rmDeviceId={rm_device_id} (status={status}: {reason})")]
    AllocDeviceFailed {
        rm_device_id: u32,
        status: u32,
        reason: String,
    },

    #[error("nome de saida de video invalido: '{0}'")]
    InvalidOutputName(String),

    #[error("saida de video '{0}' nao encontrada no NVKMS")]
    OutputNotFound(String),

    #[error("atributo NVKMS '{attribute}' indisponivel ou somente leitura na saida '{output}'")]
    AttributeUnsupported { output: String, attribute: String },

    #[error("valor de Digital Vibrance {value} fora da faixa permitida ({min}..={max})")]
    VibranceOutOfRange { value: i32, min: i32, max: i32 },

    #[error("mutex interno do cliente NVKMS envenenado")]
    LockPoisoned,
}
