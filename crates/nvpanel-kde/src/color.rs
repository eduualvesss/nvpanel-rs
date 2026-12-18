//! Abstracao de backend de cor / Digital Vibrance pronta para receber
//! `nvpanel-nvkms` na Fase 2B sem acoplamento direto em `nvpanel-kde`.

use nvpanel_core::{validate_output_name, validate_vibrance, CoreError};
use std::sync::Arc;
use thiserror::Error;

pub const STUB_ABI_STATUS: &str = "pending_phase_2b_headers";

#[derive(Debug, Error)]
pub enum ColorError {
    #[error(transparent)]
    Core(#[from] CoreError),
    #[error(
        "backend nativo de Digital Vibrance indisponivel (aguardando Fase 2B / nvpanel-nvkms)"
    )]
    BackendUnavailable,
    #[error("saida de video desconhecida no backend de cor: {0}")]
    UnknownOutput(String),
    #[error("falha no backend de cor: {0}")]
    BackendFailed(String),
}

pub trait VibranceBackend: Send + Sync {
    fn is_available(&self) -> bool;
    fn abi_status(&self) -> &str;
    fn driver_version(&self) -> &str;
    fn get_vibrance(&self, output_name: &str) -> Result<i32, ColorError>;
    fn set_vibrance(&self, output_name: &str, value: i32) -> Result<(), ColorError>;
}

/// Backend stub seguro da Fase 2A enquanto os ioctls de `/dev/nvidia-modeset`
/// com headers exatos do ramo `580xx` sao implementados na Fase 2B.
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

    pub fn set_vibrance(&self, output_name: &str, value: i32) -> Result<(), ColorError> {
        validate_output_name(output_name)?;
        validate_vibrance(value)?;
        self.backend.set_vibrance(output_name, value)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::collections::HashMap;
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
}
