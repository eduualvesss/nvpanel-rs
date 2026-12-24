//! Teste de integracao real com `dbus-daemon` privado efemero comprovando que
//! `KdeService` (`#[zbus::interface]`) executa na thread `zruntime` real do `zbus`
//! sem panicos ao acionar `RealKScreenRunner`, `DisplayRollbackManager`,
//! `IccStore` e `ColorStateStore`.

#![expect(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "integration test harness; production code denies these lints"
)]

use nvpanel_core::dbus::{KDE_BUS_NAME, KDE_OBJECT_PATH};
use nvpanel_core::{
    ColorCalibration, ColorProfileTarget, DisplayOutputInfo, KdeDiagnostics, PendingDisplayChange,
};
use nvpanel_kde::color::{ColorController, ColorError, VibranceBackend};
use nvpanel_kde::color_state::ColorStateStore;
use nvpanel_kde::dbus_service::{KdeService, KdeState};
use nvpanel_kde::icc::IccStore;
use nvpanel_kde::kscreen::{
    CommandOutput, KScreenBridge, KScreenFuture, KScreenRunner, RealKScreenRunner,
};
use nvpanel_kde::rollback::DisplayRollbackManager;
use std::collections::{BTreeMap, HashMap};
use std::fs::{self, Permissions};
use std::io::{BufRead, BufReader};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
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
    fn set_icc_profile(
        &self,
        output_name: &str,
        target: ColorProfileTarget,
        icc_path: &str,
    ) -> zbus::Result<()>;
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
         case \"$1\" in\n\
           output.*.mode.*)\n\
             mode=\"${{1##*.mode.}}\"\n\
             sed -i \"s/\\\"currentModeId\\\": \\\"[^\\\"]*\\\"/\\\"currentModeId\\\": \\\"$mode\\\"/\" '{}'\n\
             ;;\n\
         esac\n\
         exit 0\n",
        log_path.display(),
        json_path.display(),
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
    let runner = Arc::new(RealKScreenRunner::with_program(
        &fake_kscreen,
        runtime.clone(),
    ));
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

    // 4. ApplyMode ("1" -> "2") -> RevertDisplayChange (restaura "1")
    let pending_revert = proxy
        .apply_mode("DP-1", "2")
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
    assert!(generated_icc.contains("DP-1_sdr_") && generated_icc.ends_with(".icc"));

    let reset_res = proxy
        .apply_color_calibration(
            "DP-1",
            ColorProfileTarget::Sdr,
            &ColorCalibration::identity(),
        )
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

struct InMemoryKScreenRunner {
    json_payload: String,
    write_calls: Mutex<Vec<Vec<String>>>,
}

impl InMemoryKScreenRunner {
    fn new() -> Arc<Self> {
        let json_payload = r#"{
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
}"#
        .to_owned();
        Arc::new(Self {
            json_payload,
            write_calls: Mutex::new(Vec::new()),
        })
    }

    fn write_calls_len(&self) -> usize {
        self.write_calls.lock().unwrap().len()
    }

    fn clear_write_calls(&self) {
        self.write_calls.lock().unwrap().clear();
    }
}

impl KScreenRunner for InMemoryKScreenRunner {
    fn run<'a>(
        &'a self,
        args: &'a [String],
    ) -> KScreenFuture<'a, Result<CommandOutput, nvpanel_kde::kscreen::KScreenError>> {
        let is_query = args.len() == 1 && args[0] == "--json";
        if !is_query {
            self.write_calls.lock().unwrap().push(args.to_vec());
        }
        let stdout = if is_query {
            self.json_payload.clone()
        } else {
            String::new()
        };
        Box::pin(async move {
            Ok(CommandOutput {
                stdout,
                stderr: String::new(),
                success: true,
                exit_code: 0,
            })
        })
    }

    fn is_available(&self) -> bool {
        true
    }
}

struct SerializedCheckVibranceBackend {
    values: Mutex<HashMap<String, i32>>,
    in_flight: AtomicUsize,
    max_concurrent: AtomicUsize,
}

impl SerializedCheckVibranceBackend {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            values: Mutex::new(HashMap::new()),
            in_flight: AtomicUsize::new(0),
            max_concurrent: AtomicUsize::new(0),
        })
    }
}

impl VibranceBackend for SerializedCheckVibranceBackend {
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
        let active = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
        self.max_concurrent.fetch_max(active, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(5));
        self.values
            .lock()
            .unwrap()
            .insert(output_name.to_owned(), value);
        self.in_flight.fetch_sub(1, Ordering::SeqCst);
        Ok(())
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_color_burst_serializes_color_lock_and_rejects_adversarial_inputs() {
    let bus = PrivateDbusDaemon::start();
    let workdir = TempWorkDir::new("color_burst");

    let runner = InMemoryKScreenRunner::new();
    let bridge = Arc::new(KScreenBridge::new(
        Arc::clone(&runner) as Arc<dyn KScreenRunner>
    ));
    let runtime = tokio::runtime::Handle::current();
    let rollback = Arc::new(DisplayRollbackManager::new(
        Arc::clone(&bridge),
        Duration::from_secs(15),
        runtime.clone(),
    ));
    let vibrance = SerializedCheckVibranceBackend::new();
    let color = Arc::new(ColorController::new(
        Arc::clone(&vibrance) as Arc<dyn VibranceBackend>
    ));
    let color_store = Arc::new(ColorStateStore::new(workdir.path().join("kde-color.toml")));
    let icc_store = Arc::new(IccStore::new(workdir.path().join("icc")));

    let state = Arc::new(
        KdeState::new(
            bridge,
            rollback,
            color,
            Arc::clone(&color_store),
            icc_store,
            runtime,
        )
        .with_session_type("wayland"),
    );

    let _server_conn = zbus::connection::Builder::address(bus.address())
        .serve_at(KDE_OBJECT_PATH, KdeService::new(state))
        .name(KDE_BUS_NAME)
        .build()
        .await
        .expect("falha ao subir KdeService no bus privado");

    let client_conn = zbus::connection::Builder::address(bus.address())
        .build()
        .await
        .expect("falha ao conectar cliente KDE");
    let proxy = KdeClientProxy::new(&client_conn)
        .await
        .expect("falha ao criar proxy KDE");

    // 1. Rajada concorrente de 16 mutacoes de cor (SetVibrance, ApplyColorCalibration, SetIccProfile, ReapplySavedColor)
    let mut join_set = tokio::task::JoinSet::new();
    for i in 0..16 {
        let p = proxy.clone();
        join_set.spawn(async move {
            match i % 4 {
                0 => p.set_vibrance("DP-1", i * 20).await.map(|_| ()),
                1 => {
                    let cal = ColorCalibration {
                        brightness_milli: 10,
                        contrast_milli: 1050,
                        gamma_r_milli: 1100,
                        gamma_g_milli: 1050,
                        gamma_b_milli: 1000,
                    };
                    p.apply_color_calibration("DP-1", ColorProfileTarget::Sdr, &cal)
                        .await
                        .map(|_| ())
                }
                2 => p.set_icc_profile("DP-1", ColorProfileTarget::Sdr, "").await,
                _ => p.reapply_saved_color().await.map(|_| ()),
            }
        });
    }
    while let Some(res) = join_set.join_next().await {
        res.expect("task de cor nao deve entrar em panico")
            .expect("chamada concorrente de cor deve suceder");
    }

    assert_eq!(
        vibrance.max_concurrent.load(Ordering::SeqCst),
        1,
        "color_lock deve serializar estritamente todas as mutacoes de cor"
    );
    let persisted = color_store
        .load()
        .expect("ColorStateStore deve permanecer valido apos rajada concorrente");
    assert!(persisted.vibrance.contains_key("DP-1"));

    // 2. Entradas hostis de ICC e nomes de saida devem falhar sem nenhuma chamada de escrita
    let real_icc = workdir.path().join("valid.icc");
    let link_icc = workdir.path().join("link.icc");
    let dir_icc = workdir.path().join("dir.icc");
    fs::write(&real_icc, b"icc-payload").unwrap();
    std::os::unix::fs::symlink(&real_icc, &link_icc).unwrap();
    fs::create_dir_all(&dir_icc).unwrap();

    runner.clear_write_calls();
    let bad_icc_paths = [
        String::from("relative/cal.icc"),
        String::from("/safe/../escape.icc"),
        link_icc.to_string_lossy().into_owned(),
        dir_icc.to_string_lossy().into_owned(),
        workdir
            .path()
            .join("missing.icc")
            .to_string_lossy()
            .into_owned(),
        String::from("/tmp/not_icc.txt"),
        String::from("/tmp/bad\x1b.icc"),
    ];
    for bad_path in bad_icc_paths {
        assert!(
            proxy
                .set_icc_profile("DP-1", ColorProfileTarget::Sdr, &bad_path)
                .await
                .is_err(),
            "caminho ICC hostil deveria ser rejeitado: {bad_path:?}"
        );
    }

    for bad_output in ["../DP-1", "-DP-1", "DP 1", "DP\n1"] {
        assert!(
            proxy
                .set_icc_profile(bad_output, ColorProfileTarget::Sdr, "")
                .await
                .is_err(),
            "nome de saida hostil deveria ser rejeitado: {bad_output:?}"
        );
    }

    assert_eq!(
        runner.write_calls_len(),
        0,
        "nenhuma escrita no kscreen-doctor deve ocorrer para entradas hostis"
    );
}
