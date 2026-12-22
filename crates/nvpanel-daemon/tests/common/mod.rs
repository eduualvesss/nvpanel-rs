//! Helpers compartilhados para testes de integracao reais do `nvpanel-daemon`
//! com `dbus-daemon` privado efemero, diretorio temporario com limpeza em `Drop`,
//! resolucao portavel de binarios do workspace e backend mockado reutilizavel.

#![expect(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "integration test harness; production code denies these lints"
)]
#![allow(dead_code)]

use nvpanel_core::{
    CoreMode, CoreTuning, FanCurveConfig, FanMode, FanTarget, GpuProfile, GpuTelemetry, VfPoint,
};
use nvpanel_daemon::hw::backend::{FanSnapshot, GpuBackend, GpuLimits, HardwareSnapshot, HwError};
use nvpanel_daemon::hw::nvapi::VfCurveReading;
use nvpanel_daemon::polkit::{PolkitAuthorizer, PolkitFuture};
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Diretorio temporario em `std` com remocao automatica garantida no `Drop`.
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
            "nvpanel-daemon-it-{label}-{}-{seq}-{nanos}",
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

/// Barramento D-Bus privado efemero subido via `dbus-daemon --config-file`.
///
/// Ordem dos campos importa: `child` e encerrado antes de `_workdir` ser removido.
pub struct PrivateDbusBus {
    child: Child,
    _workdir: TempWorkDir,
    address: String,
}

impl PrivateDbusBus {
    pub fn start(label: &str) -> Self {
        let workdir = TempWorkDir::new(&format!("dbus-{label}"));
        let socket_dir = workdir.path().join("sock");
        fs::create_dir_all(&socket_dir).expect("falha ao criar diretorio de socket D-Bus");

        let conf_path = workdir.path().join("bus.conf");
        let conf_xml = format!(
            "<!DOCTYPE busconfig PUBLIC \"-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN\"\n \
             \"http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd\">\n\
             <busconfig>\n  \
               <type>session</type>\n  \
               <listen>unix:tmpdir={}</listen>\n  \
               <policy context=\"default\">\n    \
                 <allow own=\"*\"/>\n    \
                 <allow send_destination=\"*\"/>\n    \
                 <allow receive_sender=\"*\"/>\n    \
                 <allow send_type=\"signal\"/>\n    \
                 <allow receive_type=\"signal\"/>\n  \
               </policy>\n\
             </busconfig>\n",
            socket_dir.display()
        );
        fs::write(&conf_path, conf_xml).expect("falha ao gravar bus.conf do dbus-daemon privado");

        let mut child = Command::new("dbus-daemon")
            .arg("--config-file")
            .arg(&conf_path)
            .arg("--print-address")
            .arg("--nofork")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("dbus-daemon deve estar instalado para os testes de integracao");

        let stdout = child
            .stdout
            .take()
            .expect("stdout de dbus-daemon deve estar redirecionado");
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        let bytes = reader
            .read_line(&mut line)
            .expect("falha ao ler endereco do dbus-daemon privado");
        if bytes == 0 || line.trim().is_empty() {
            let mut stderr_buf = String::new();
            if let Some(mut stderr) = child.stderr.take() {
                let _ = stderr.read_to_string(&mut stderr_buf);
            }
            let _ = child.kill();
            let _ = child.wait();
            panic!(
                "dbus-daemon encerrou sem publicar endereco D-Bus (stderr: {})",
                stderr_buf.trim()
            );
        }

        Self {
            child,
            _workdir: workdir,
            address: line.trim().to_owned(),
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

/// Resolve um binario compilado do workspace suportando:
/// 1. `NVPANEL_BIN_DIR` (quando definido e nao vazio);
/// 2. layout padrao `target/<profile>/deps/<test-bin>`;
/// 3. layout `target/<profile>/build/<pkg>/<hash>/out/<test-bin>` (incluindo `CARGO_TARGET_DIR`).
pub fn resolve_workspace_bin(bin_name: &str) -> PathBuf {
    let profile_dir = if let Some(dir) = std::env::var_os("NVPANEL_BIN_DIR") {
        if !dir.is_empty() {
            let path = PathBuf::from(dir).join(bin_name);
            if !path.is_file() {
                panic!(
                    "binario '{}' nao encontrado em '{}'; execute cargo build --bins antes",
                    bin_name,
                    path.display()
                );
            }
            return path;
        }
        infer_profile_dir_from_current_exe()
    } else {
        infer_profile_dir_from_current_exe()
    };

    let path = profile_dir.join(bin_name);
    if !path.is_file() {
        panic!(
            "binario '{}' nao encontrado em '{}'; execute cargo build --bins antes",
            bin_name,
            path.display()
        );
    }
    path
}

fn infer_profile_dir_from_current_exe() -> PathBuf {
    let exe = std::env::current_exe().expect("falha ao obter caminho do executavel de teste");
    let exe_dir = exe
        .parent()
        .expect("executavel de teste deve possuir diretorio pai");

    if exe_dir.file_name() == Some(OsStr::new("deps")) {
        return exe_dir
            .parent()
            .expect("diretorio deps deve possuir diretorio de perfil pai")
            .to_path_buf();
    }

    if exe_dir.file_name() == Some(OsStr::new("out")) {
        if let Some(hash_dir) = exe_dir.parent() {
            if let Some(pkg_dir) = hash_dir.parent() {
                if let Some(build_dir) = pkg_dir.parent() {
                    if build_dir.file_name() == Some(OsStr::new("build")) {
                        if let Some(profile_dir) = build_dir.parent() {
                            return profile_dir.to_path_buf();
                        }
                    }
                }
            }
        }
    }

    for ancestor in exe_dir.ancestors() {
        if let Some(parent) = ancestor.parent() {
            if parent.file_name() == Some(OsStr::new("target")) {
                return ancestor.to_path_buf();
            }
        }
    }

    exe_dir.to_path_buf()
}

pub struct MockHwState {
    pub limits: GpuLimits,
    pub power_limit_mw: u32,
    pub temp_limit_c: u32,
    pub core_offset_mhz: i32,
    pub mem_offset_mhz: i32,
    pub fan_manual: bool,
    pub fan_speed_percent: u8,
    pub reset_calls: usize,
    pub apply_calls: usize,
    pub resume_note_fan_manual_calls: usize,
}

pub struct IntegrationMockBackend {
    state: Arc<Mutex<MockHwState>>,
}

impl IntegrationMockBackend {
    pub fn new() -> (Self, Arc<Mutex<MockHwState>>) {
        let state = Arc::new(Mutex::new(MockHwState {
            limits: GpuLimits {
                power_min_mw: 60_000,
                power_max_mw: 140_000,
                power_default_mw: 120_000,
                temp_min_c: 60,
                temp_max_c: 92,
                temp_default_c: 83,
                fan_count: 1,
                fan_min_speed_percent: 0,
                fan_max_speed_percent: 100,
                locked_clocks_supported: false,
            },
            power_limit_mw: 120_000,
            temp_limit_c: 83,
            core_offset_mhz: 0,
            mem_offset_mhz: 0,
            fan_manual: false,
            fan_speed_percent: 35,
            reset_calls: 0,
            apply_calls: 0,
            resume_note_fan_manual_calls: 0,
        }));
        (
            Self {
                state: Arc::clone(&state),
            },
            state,
        )
    }
}

impl GpuBackend for IntegrationMockBackend {
    fn read_telemetry(
        &mut self,
        active_profile: &str,
        active_lease_count: u32,
    ) -> Result<GpuTelemetry, HwError> {
        let st = self.state.lock().unwrap();
        Ok(GpuTelemetry {
            gpu_index: 0,
            name: String::from("Mock GTX 1060 Integration"),
            pci_bus_id: String::from("0000:03:00.0"),
            driver_version: String::from("580.196.11"),
            pstate: 0,
            temp_c: 55,
            power_draw_mw: 42_000,
            power_limit_mw: st.power_limit_mw,
            power_min_mw: st.limits.power_min_mw,
            power_max_mw: st.limits.power_max_mw,
            power_default_mw: st.limits.power_default_mw,
            core_clock_mhz: 1650,
            mem_clock_mhz: 4006,
            core_offset_mhz: st.core_offset_mhz,
            mem_offset_mhz: st.mem_offset_mhz,
            fan_speeds_percent: vec![st.fan_speed_percent],
            fan_control_policy: if st.fan_manual {
                FanMode::Manual
            } else {
                FanMode::Auto
            },
            fan_rpm: Vec::new(),
            temp_limit_c: st.temp_limit_c,
            default_temp_limit_c: st.limits.temp_default_c,
            temp_min_limit_c: st.limits.temp_min_c,
            temp_max_limit_c: st.limits.temp_max_c,
            vram_used_mb: 512,
            vram_total_mb: 6144,
            active_profile: active_profile.to_owned(),
            active_lease_count,
            ..Default::default()
        })
    }

    fn read_limits(&mut self) -> Result<GpuLimits, HwError> {
        Ok(self.state.lock().unwrap().limits)
    }

    fn read_vf_curve(&mut self) -> Result<VfCurveReading, HwError> {
        Ok(VfCurveReading {
            points: vec![VfPoint {
                index: 0,
                voltage_uv: 800_000,
                base_freq_khz: 1_500_000,
                effective_freq_khz: 1_500_000,
                offset_khz: 0,
            }],
            clock_domain_divisor: 2,
        })
    }

    fn snapshot(&mut self) -> Result<HardwareSnapshot, HwError> {
        let st = self.state.lock().unwrap();
        Ok(HardwareSnapshot {
            power_limit_mw: st.power_limit_mw,
            temp_limit_c: st.temp_limit_c,
            core_offset_mhz: st.core_offset_mhz,
            mem_offset_mhz: st.mem_offset_mhz,
            fans: vec![FanSnapshot {
                fan_index: 0,
                manual: st.fan_manual,
                speed_percent: st.fan_speed_percent,
            }],
        })
    }

    fn set_power_limit_mw(&mut self, mw: u32) -> Result<(), HwError> {
        let mut st = self.state.lock().unwrap();
        st.apply_calls += 1;
        st.power_limit_mw = mw;
        Ok(())
    }

    fn set_temp_limit_c(&mut self, temp_c: u32) -> Result<(), HwError> {
        self.state.lock().unwrap().temp_limit_c = temp_c;
        Ok(())
    }

    fn set_core_offset_mhz(&mut self, mhz: i32) -> Result<(), HwError> {
        self.state.lock().unwrap().core_offset_mhz = mhz;
        Ok(())
    }

    fn set_mem_offset_mhz(&mut self, mhz: i32) -> Result<(), HwError> {
        self.state.lock().unwrap().mem_offset_mhz = mhz;
        Ok(())
    }

    fn set_fan_manual(&mut self, speed_percent: u8) -> Result<(), HwError> {
        let mut st = self.state.lock().unwrap();
        st.resume_note_fan_manual_calls += 1;
        st.fan_manual = true;
        st.fan_speed_percent = speed_percent;
        Ok(())
    }

    fn set_fan_auto(&mut self) -> Result<(), HwError> {
        self.state.lock().unwrap().fan_manual = false;
        Ok(())
    }

    fn restore_snapshot(&mut self, snap: &HardwareSnapshot) -> Result<(), HwError> {
        let mut st = self.state.lock().unwrap();
        st.power_limit_mw = snap.power_limit_mw;
        if snap.temp_limit_c > 0 {
            st.temp_limit_c = snap.temp_limit_c;
        }
        st.core_offset_mhz = snap.core_offset_mhz;
        st.mem_offset_mhz = snap.mem_offset_mhz;
        if let Some(fan) = snap.fans.first() {
            st.fan_manual = fan.manual;
            st.fan_speed_percent = fan.speed_percent;
        }
        Ok(())
    }

    fn reset_to_stock(&mut self) -> Result<(), HwError> {
        let mut st = self.state.lock().unwrap();
        st.reset_calls += 1;
        st.power_limit_mw = st.limits.power_default_mw;
        st.temp_limit_c = st.limits.temp_default_c;
        st.core_offset_mhz = 0;
        st.mem_offset_mhz = 0;
        st.fan_manual = false;
        Ok(())
    }
}

pub struct AllowAllPolkit;

impl PolkitAuthorizer for AllowAllPolkit {
    fn authorize<'a>(&'a self, _sender_bus_name: &'a str, _action_id: &'a str) -> PolkitFuture<'a> {
        Box::pin(async { Ok(()) })
    }
}

pub fn make_profile(name: &str, power_mw: u32, core_mhz: i32, mem_mhz: i32) -> GpuProfile {
    GpuProfile {
        name: name.to_owned(),
        power_limit_mw: power_mw,
        mem_offset_mhz: mem_mhz,
        core: CoreTuning {
            mode: CoreMode::NvmlOffset,
            offset_mhz: core_mhz,
            locked_max_clock_mhz: 0,
            point_offsets_khz: BTreeMap::new(),
        },
        fan: FanTarget {
            mode: FanMode::Auto,
            speed_percent: 0,
        },
        fan_curve: FanCurveConfig::default(),
        ..Default::default()
    }
}

pub async fn wait_for_file_removed(path: &Path, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while path.exists() && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    !path.exists()
}
