#![expect(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "integration test harness; production code denies these lints"
)]
#![allow(dead_code)]

use nvpanel_kde::color::{ColorController, ColorError, VibranceBackend};
use nvpanel_kde::color_state::ColorStateStore;
use nvpanel_kde::dbus_service::KdeState;
use nvpanel_kde::icc::IccStore;
use nvpanel_kde::kscreen::{
    CommandOutput, KScreenBridge, KScreenError, KScreenFuture, KScreenRunner,
};
use nvpanel_kde::rollback::DisplayRollbackManager;
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::runtime::Handle;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

pub struct TempWorkDir {
    path: PathBuf,
}

impl TempWorkDir {
    pub fn new(label: &str) -> Self {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "nvpanel-kde-e2e-{label}-{}-{seq}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("falha ao criar diretorio temporario de teste");
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempWorkDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

pub struct PrivateDbusBus {
    child: Child,
    address: String,
    _work_dir: TempWorkDir,
}

impl PrivateDbusBus {
    pub fn start(label: &str) -> Self {
        let work_dir = TempWorkDir::new(label);
        let tmp_dir = work_dir.path().join("sock");
        fs::create_dir_all(&tmp_dir).expect("falha ao criar diretorio de socket D-Bus");

        let conf_path = work_dir.path().join("bus.conf");
        let conf = format!(
            r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:tmpdir={tmpdir}</listen>
  <policy context="default">
    <allow own="*"/>
    <allow send_destination="*"/>
    <allow receive_sender="*"/>
    <allow send_type="signal"/>
    <allow receive_type="signal"/>
  </policy>
</busconfig>
"#,
            tmpdir = tmp_dir.display()
        );
        fs::write(&conf_path, conf).expect("falha ao gravar bus.conf do dbus-daemon privado");

        let mut child = Command::new("dbus-daemon")
            .arg(format!("--config-file={}", conf_path.display()))
            .args(["--print-address", "--nofork"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("dbus-daemon deve estar disponivel em /usr/bin/dbus-daemon");

        let stdout = child
            .stdout
            .take()
            .expect("stdout do dbus-daemon deve estar redirecionada");
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        let bytes = reader
            .read_line(&mut line)
            .expect("falha ao ler endereco publicado pelo dbus-daemon privado");
        assert!(
            bytes > 0 && !line.trim().is_empty(),
            "dbus-daemon encerrou sem publicar endereco D-Bus"
        );

        Self {
            child,
            address: line.trim().to_owned(),
            _work_dir: work_dir,
        }
    }

    pub fn address(&self) -> &str {
        &self.address
    }
}

impl Drop for PrivateDbusBus {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub fn resolve_workspace_bin(bin_name: &str) -> PathBuf {
    if let Ok(env_dir) = std::env::var("NVPANEL_BIN_DIR") {
        if !env_dir.is_empty() {
            let candidate = PathBuf::from(env_dir).join(bin_name);
            if !candidate.is_file() {
                panic!(
                    "binario '{}' nao encontrado em '{}'; execute cargo build --bins antes",
                    bin_name,
                    candidate.display()
                );
            }
            return candidate;
        }
    }

    let current_exe =
        std::env::current_exe().expect("nao foi possivel determinar current_exe() do teste");
    let exe_dir = current_exe
        .parent()
        .expect("current_exe() nao possui diretorio pai");

    let profile_dir = if exe_dir.file_name().and_then(|s| s.to_str()) == Some("deps") {
        exe_dir
            .parent()
            .expect("diretorio deps nao possui pai <target>/<profile>")
            .to_path_buf()
    } else if exe_dir.file_name().and_then(|s| s.to_str()) == Some("out") {
        // Suporta tanto .../target/<profile>/build/<pkg>/<hash>/out
        // quanto .../target/<profile>/build/<pkg>-<hash>/out.
        let mut cursor = exe_dir.parent();
        let mut found = None;
        for _ in 0..4 {
            let Some(dir) = cursor else { break };
            if dir.file_name().and_then(|s| s.to_str()) == Some("build") {
                found = dir.parent().map(Path::to_path_buf);
                break;
            }
            cursor = dir.parent();
        }
        found.unwrap_or_else(|| exe_dir.to_path_buf())
    } else {
        exe_dir.to_path_buf()
    };

    let candidate = profile_dir.join(bin_name);
    if !candidate.is_file() {
        panic!(
            "binario '{}' nao encontrado em '{}'; execute cargo build --bins antes",
            bin_name,
            candidate.display()
        );
    }
    candidate
}

pub struct MockKScreenRunner {
    available: bool,
    json_stdout: Mutex<String>,
    recorded_calls: Mutex<Vec<Vec<String>>>,
}

impl MockKScreenRunner {
    pub fn new(json_stdout: impl Into<String>) -> Arc<Self> {
        Arc::new(Self {
            available: true,
            json_stdout: Mutex::new(json_stdout.into()),
            recorded_calls: Mutex::new(Vec::new()),
        })
    }

    pub fn calls(&self) -> Vec<Vec<String>> {
        self.recorded_calls.lock().unwrap().clone()
    }
}

impl KScreenRunner for MockKScreenRunner {
    fn run<'a>(
        &'a self,
        args: &'a [String],
    ) -> KScreenFuture<'a, Result<CommandOutput, KScreenError>> {
        let args_owned = args.to_vec();
        Box::pin(async move {
            self.recorded_calls.lock().unwrap().push(args_owned.clone());
            if args_owned.len() == 1 && args_owned[0] == "--json" {
                let stdout = self.json_stdout.lock().unwrap().clone();
                return Ok(CommandOutput {
                    stdout,
                    stderr: String::new(),
                    success: true,
                    exit_code: 0,
                });
            }
            Ok(CommandOutput {
                stdout: String::new(),
                stderr: String::new(),
                success: true,
                exit_code: 0,
            })
        })
    }

    fn is_available(&self) -> bool {
        self.available
    }
}

pub struct MockVibranceBackend {
    values: Mutex<HashMap<String, i32>>,
    set_calls: Mutex<Vec<(String, i32)>>,
}

impl MockVibranceBackend {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            values: Mutex::new(HashMap::new()),
            set_calls: Mutex::new(Vec::new()),
        })
    }

    pub fn set_calls(&self) -> Vec<(String, i32)> {
        self.set_calls.lock().unwrap().clone()
    }

    pub fn clear_set_calls(&self) {
        self.set_calls.lock().unwrap().clear();
    }
}

impl VibranceBackend for MockVibranceBackend {
    fn is_available(&self) -> bool {
        true
    }

    fn abi_status(&self) -> &str {
        "matched_580xx"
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

pub fn sample_outputs_json() -> String {
    String::from(
        r#"{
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
    },
    {
      "id": 2,
      "name": "HDMI-A-1",
      "enabled": false,
      "connected": false,
      "currentModeId": "",
      "preferredModes": [],
      "scale": 1.0,
      "hdr": false,
      "iccProfilePath": "",
      "modes": []
    }
  ]
}"#,
    )
}

pub struct KdeTestHarness {
    pub bridge: Arc<KScreenBridge>,
    pub runner: Arc<MockKScreenRunner>,
    pub vibrance: Arc<MockVibranceBackend>,
    pub color: Arc<ColorController>,
    pub color_store: Arc<ColorStateStore>,
    pub icc_store: Arc<IccStore>,
    pub state: Arc<KdeState>,
}

pub fn build_kde_harness(work_dir: &Path, runtime: Handle) -> KdeTestHarness {
    let runner = MockKScreenRunner::new(sample_outputs_json());
    let bridge = Arc::new(KScreenBridge::new(
        Arc::clone(&runner) as Arc<dyn KScreenRunner>
    ));
    let rollback = Arc::new(DisplayRollbackManager::new(
        Arc::clone(&bridge),
        Duration::from_secs(15),
        runtime.clone(),
    ));
    let vibrance = MockVibranceBackend::new();
    let color = Arc::new(ColorController::new(
        Arc::clone(&vibrance) as Arc<dyn VibranceBackend>
    ));
    let color_store = Arc::new(ColorStateStore::new(work_dir.join("kde-color.toml")));
    let icc_store = Arc::new(IccStore::new(work_dir.join("icc")));
    let state = Arc::new(
        KdeState::new(
            Arc::clone(&bridge),
            rollback,
            Arc::clone(&color),
            Arc::clone(&color_store),
            Arc::clone(&icc_store),
            runtime,
        )
        .with_session_type("wayland"),
    );

    KdeTestHarness {
        bridge,
        runner,
        vibrance,
        color,
        color_store,
        icc_store,
        state,
    }
}
