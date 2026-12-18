//! Teste de integracao real com `dbus-daemon` privado efemero comprovando que
//! `KdeService` (`#[zbus::interface]`) executa na thread `zruntime` real do `zbus`
//! sem panicos ao acionar `RealKScreenRunner`, `DisplayRollbackManager`,
//! `IccStore` e `ColorStateStore`.

use nvpanel_core::dbus::{KDE_BUS_NAME, KDE_OBJECT_PATH};
use nvpanel_core::{
    ColorCalibration, ColorProfileTarget, DisplayOutputInfo, KdeDiagnostics, PendingDisplayChange,
};
use nvpanel_kde::color::{ColorController, ColorError, VibranceBackend};
use nvpanel_kde::color_state::ColorStateStore;
use nvpanel_kde::dbus_service::{KdeService, KdeState};
use nvpanel_kde::icc::IccStore;
use nvpanel_kde::kscreen::{KScreenBridge, KScreenRunner, RealKScreenRunner};
use nvpanel_kde::rollback::DisplayRollbackManager;
use std::collections::{BTreeMap, HashMap};
use std::fs::{self, Permissions};
use std::io::{BufRead, BufReader};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

struct PrivateDbusDaemon {
    child: Child,
    address: String,
}

impl PrivateDbusDaemon {
    fn start() -> Self {
        let mut child = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--nopidfile", "--print-address"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("dbus-daemon deve estar instalado no PATH para os testes de integracao");

        let stdout = child
            .stdout
            .take()
            .expect("stdout de dbus-daemon deve estar redirecionado");
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        let bytes = reader
            .read_line(&mut line)
            .expect("falha ao ler endereco do dbus-daemon efemero");
        assert!(
            bytes > 0 && !line.trim().is_empty(),
            "dbus-daemon encerrou sem publicar endereco D-Bus"
        );

        Self {
            child,
            address: line.trim().to_owned(),
        }
    }

    fn address(&self) -> &str {
        &self.address
    }
}

impl Drop for PrivateDbusDaemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct TempWorkDir {
    path: PathBuf,
}

impl TempWorkDir {
    fn new(label: &str) -> Self {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "nvpanel-kde-it-{label}-{}-{seq}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("falha ao criar diretorio temporario de teste");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempWorkDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

struct MockVibranceBackend {
    values: Mutex<HashMap<String, i32>>,
    set_calls: Mutex<Vec<(String, i32)>>,
}

impl MockVibranceBackend {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            values: Mutex::new(HashMap::new()),
            set_calls: Mutex::new(Vec::new()),
        })
    }
}

impl VibranceBackend for MockVibranceBackend {
    fn is_available(&self) -> bool {
        true
    }

    fn abi_status(&self) -> &str {
        "ok"
    }

    fn driver_version(&self) -> &str {
        "580.196.11"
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

#[zbus::proxy(
    interface = "org.nvpanel.Kde",
    default_service = "org.nvpanel.Kde",
    default_path = "/org/nvpanel/Kde"
)]
trait KdeClient {
    fn get_diagnostics(&self) -> zbus::Result<KdeDiagnostics>;
    fn list_outputs(&self) -> zbus::Result<Vec<DisplayOutputInfo>>;
    fn get_pending_change(&self) -> zbus::Result<PendingDisplayChange>;
    fn apply_mode(&self, output_name: &str, mode_id: &str) -> zbus::Result<PendingDisplayChange>;
    fn confirm_display_change(&self, token: &str) -> zbus::Result<()>;
    fn revert_display_change(&self) -> zbus::Result<()>;
    fn set_vibrance(&self, output_name: &str, value: i32) -> zbus::Result<()>;
    fn apply_color_calibration(
        &self,
        output_name: &str,
        target: ColorProfileTarget,
        calibration: &ColorCalibration,
    ) -> zbus::Result<String>;
    fn reapply_saved_color(&self) -> zbus::Result<u32>;
}

fn create_fake_kscreen_script(dir: &Path) -> (PathBuf, PathBuf) {
    let json_path = dir.join("outputs.json");
    let log_path = dir.join("invocations.log");
    let script_path = dir.join("fake-kscreen-doctor.sh");

    let sample_json = r#"{
  "outputs": [
    {
      "id": 1,
      "name": "DP-1",
      "enabled": true,
      "connected": true,
      "currentModeId": "2",
      "preferredModes": ["2"],
      "scale": 1.0,
      "hdr": false,
      "iccProfilePath": "",
      "modes": [
        { "id": "1", "name": "1920x1080@60", "refreshRate": 60.0, "size": { "width": 1920, "height": 1080 } },
        { "id": "2", "name": "1920x1080@180", "refreshRate": 180.0, "size": { "width": 1920, "height": 1080 } }
      ]
    }
  ]
}"#;
    fs::write(&json_path, sample_json).expect("falha ao gravar outputs.json fake");

    let script = format!(
        "#!/bin/sh\n\
         IFS='|'\n\
         printf '%s\\n' \"$*\" >> '{}'\n\
         if [ \"$#\" -eq 1 ] && [ \"$1\" = \"--json\" ]; then\n\
           cat '{}'\n\
         fi\n\
         exit 0\n",
        log_path.display(),
        json_path.display()
    );
    fs::write(&script_path, script).expect("falha ao gravar script fake-kscreen-doctor.sh");
    fs::set_permissions(&script_path, Permissions::from_mode(0o755))
        .expect("falha ao definir permissao executavel no script fake");

    (script_path, log_path)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn kde_service_executes_all_methods_on_real_zbus_zruntime_without_panic() {
    let bus = PrivateDbusDaemon::start();
    let workdir = TempWorkDir::new("zruntime");
    let (fake_kscreen, log_path) = create_fake_kscreen_script(workdir.path());

    let runtime = tokio::runtime::Handle::current();
    let runner = Arc::new(RealKScreenRunner::with_program(&fake_kscreen, runtime.clone()));
    let bridge = Arc::new(KScreenBridge::new(runner as Arc<dyn KScreenRunner>));
    let rollback = Arc::new(DisplayRollbackManager::new(
        Arc::clone(&bridge),
        Duration::from_secs(15),
        runtime.clone(),
    ));
    let vibrance = MockVibranceBackend::new();
    let color = Arc::new(ColorController::new(
        Arc::clone(&vibrance) as Arc<dyn VibranceBackend>
    ));
    let color_store = Arc::new(ColorStateStore::new(workdir.path().join("kde-color.toml")));
    let icc_store = Arc::new(IccStore::new(workdir.path().join("icc")));

    let state = Arc::new(
        KdeState::new(bridge, rollback, color, color_store, icc_store, runtime)
            .with_session_type("wayland"),
    );

    let _server_conn = zbus::connection::Builder::address(bus.address())
        .serve_at(KDE_OBJECT_PATH, KdeService::new(Arc::clone(&state)))
        .name(KDE_BUS_NAME)
        .build()
        .await
        .expect("falha ao conectar servidor KdeService no bus privado");

    let client_conn = zbus::connection::Builder::address(bus.address())
        .build()
        .await
        .expect("falha ao conectar cliente D-Bus no bus privado");
    let proxy = KdeClientProxy::new(&client_conn)
        .await
        .expect("falha ao criar proxy org.nvpanel.Kde");

    // 1. GetDiagnostics
    let diag = proxy
        .get_diagnostics()
        .await
        .expect("GetDiagnostics deve responder sem erro");
    assert!(diag.kscreen_available);
    assert!(diag.nvkms_available);
    assert_eq!(diag.nvkms_abi_status, "ok");
    assert_eq!(diag.nvkms_driver_version, "580.196.11");
    assert_eq!(diag.session_type, "wayland");

    // 2. ListOutputs
    let outputs = proxy
        .list_outputs()
        .await
        .expect("ListOutputs deve executar RealKScreenRunner sem panico");
    assert_eq!(outputs.len(), 1);
    assert_eq!(outputs[0].name, "DP-1");
    assert_eq!(outputs[0].current_mode_id, "2");

    // 3. ApplyMode -> GetPendingChange -> ConfirmDisplayChange
    let pending = proxy
        .apply_mode("DP-1", "1")
        .await
        .expect("ApplyMode deve armar rollback sem panico na thread zruntime");
    assert!(pending.active);
    assert_eq!(pending.output_name, "DP-1");
    assert!(!pending.token.is_empty());

    let queried_pending = proxy
        .get_pending_change()
        .await
        .expect("GetPendingChange deve responder");
    assert!(queried_pending.active);
    assert_eq!(queried_pending.token, pending.token);

    proxy
        .confirm_display_change(&pending.token)
        .await
        .expect("ConfirmDisplayChange deve confirmar pendencia");
    assert!(
        !proxy
            .get_pending_change()
            .await
            .expect("GetPendingChange pos-confirmacao deve responder")
            .active
    );

    // 4. ApplyMode -> RevertDisplayChange
    let pending_revert = proxy
        .apply_mode("DP-1", "1")
        .await
        .expect("segunda ApplyMode deve armar novo rollback");
    assert!(pending_revert.active);
    proxy
        .revert_display_change()
        .await
        .expect("RevertDisplayChange deve reverter modo via RealKScreenRunner");
    assert!(
        !proxy
            .get_pending_change()
            .await
            .expect("GetPendingChange pos-reversao deve responder")
            .active
    );

    // 5. ApplyColorCalibration (customizado + reset identidade SDR)
    let custom_cal = ColorCalibration {
        brightness_milli: 40,
        contrast_milli: 1080,
        gamma_r_milli: 1150,
        gamma_g_milli: 1000,
        gamma_b_milli: 950,
    };
    let generated_icc = proxy
        .apply_color_calibration("DP-1", ColorProfileTarget::Sdr, &custom_cal)
        .await
        .expect("ApplyColorCalibration customizado deve gerar e aplicar .icc");
    assert!(Path::new(&generated_icc).is_file());
    assert!(generated_icc.ends_with("DP-1_sdr.icc"));

    let reset_res = proxy
        .apply_color_calibration("DP-1", ColorProfileTarget::Sdr, &ColorCalibration::identity())
        .await
        .expect("ApplyColorCalibration identidade deve limpar iccprofile e restaurar sRGB");
    assert!(reset_res.is_empty());

    // 6. SetVibrance + ReapplySavedColor
    proxy
        .set_vibrance("DP-1", 250)
        .await
        .expect("SetVibrance deve persistir valor no ColorStateStore");
    vibrance.set_calls.lock().unwrap().clear();

    let reapplied = proxy
        .reapply_saved_color()
        .await
        .expect("ReapplySavedColor deve reaplicar vibrance nas saidas conectadas");
    assert_eq!(reapplied, 1);
    assert_eq!(
        *vibrance.set_calls.lock().unwrap(),
        vec![(String::from("DP-1"), 250)]
    );

    // Confirma que o wrapper fake registrou o reset ICC com ambos os argumentos
    let log_content = fs::read_to_string(&log_path).expect("log do wrapper fake deve existir");
    let lines: Vec<&str> = log_content.lines().collect();
    assert!(
        lines.contains(&"output.DP-1.iccprofile.|output.DP-1.colorProfileSource.sRGB"),
        "esperava invocacao de reset SDR com 2 argumentos no log, obtido: {lines:?}"
    );
    assert!(
        lines.contains(&"output.DP-1.mode.2"),
        "esperava reversao para modo anterior 2 no log, obtido: {lines:?}"
    );
}
