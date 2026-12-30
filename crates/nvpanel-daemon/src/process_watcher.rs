//! Watcher de processos opt-in de baixo overhead para `GpuProfile.auto_switch`.
//!
//! Monitora processos em execucao (via trait mockavel `ProcessScanner`, implementada
//! por `ProcFsScanner` sobre `/proc`) e adquire/libera leases internos exclusivamente
//! para perfis salvos no `ProfileStore` com `auto_switch == true` e `process_name`
//! nao vazio.
//!
//! Garantias de seguranca e desempenho:
//! - Fast-path: quando nao ha perfis `auto_switch` ativos nem leases detidos pelo
//!   watcher, nenhuma varredura de `/proc` e executada.
//! - Modo seguro: respeita `DaemonState::is_safe_mode_active()` e nunca adquire
//!   leases em modo seguro.
//! - Limites estritos de leitura em `/proc` (`MAX_SCANNED_PIDS`, `MAX_COMM_BYTES`,
//!   `MAX_CMDLINE_BYTES`) sem alocacoes ilimitadas nem busy-wait.
//! - Liberacao automatica de todos os leases `auto_switch` ao encerrar o processo
//!   monitorado, ao desativar/remover o perfil ou no shutdown do daemon.

use crate::dbus_service::DaemonState;
use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tracing::{debug, info, warn};

/// Intervalo padrao entre varreduras do watcher de processos.
pub const DEFAULT_PROCESS_POLL_INTERVAL: Duration = Duration::from_secs(2);
/// Limite maximo de PIDs coletados por varredura de `/proc`.
pub const MAX_SCANNED_PIDS: usize = 8_192;
/// Limite maximo de entradas inspecionadas em `/proc` por varredura.
const MAX_PROC_ENTRIES: usize = 32_768;
/// Limite maximo de bytes lidos de `/proc/<pid>/comm`.
const MAX_COMM_BYTES: u64 = 128;
/// Limite maximo de bytes lidos de `/proc/<pid>/cmdline`.
const MAX_CMDLINE_BYTES: u64 = 512;

/// Descricao leve de um processo de userspace em execucao.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunningProcess {
    pub pid: u32,
    pub comm: String,
    pub cmdline_exe: String,
}

/// Interface mockavel para enumerar processos ativos sem depender de `/proc` real.
pub trait ProcessScanner: Send + Sync {
    fn scan(&self) -> Vec<RunningProcess>;
}

/// Leitor limitado de `/proc` (ignora threads do kernel e zumbis com `cmdline` vazio).
#[derive(Debug, Clone)]
pub struct ProcFsScanner {
    proc_root: PathBuf,
}

impl Default for ProcFsScanner {
    fn default() -> Self {
        Self::new(PathBuf::from("/proc"))
    }
}

impl ProcFsScanner {
    pub fn new(proc_root: PathBuf) -> Self {
        Self { proc_root }
    }
}

impl ProcessScanner for ProcFsScanner {
    fn scan(&self) -> Vec<RunningProcess> {
        let entries = match fs::read_dir(&self.proc_root) {
            Ok(rd) => rd,
            Err(err) => {
                warn!(
                    path = %self.proc_root.display(),
                    "falha ao ler diretorio procfs no watcher auto_switch: {err}"
                );
                return Vec::new();
            }
        };

        let mut out = Vec::new();
        for entry in entries.take(MAX_PROC_ENTRIES).flatten() {
            if out.len() >= MAX_SCANNED_PIDS {
                break;
            }
            let file_name = entry.file_name();
            let Some(name_str) = file_name.to_str() else {
                continue;
            };
            let Ok(pid) = name_str.parse::<u32>() else {
                continue;
            };
            if pid == 0 {
                continue;
            }

            let pid_dir = entry.path();
            let cmdline_bytes = read_bounded_bytes(&pid_dir.join("cmdline"), MAX_CMDLINE_BYTES);
            // Threads de kernel e processos zumbis possuem `cmdline` vazio.
            if cmdline_bytes.is_empty() {
                continue;
            }
            let cmdline_exe = extract_cmdline_argv0_basename(&cmdline_bytes);
            let comm_bytes = read_bounded_bytes(&pid_dir.join("comm"), MAX_COMM_BYTES);
            let comm = String::from_utf8_lossy(&comm_bytes).trim().to_owned();

            if comm.is_empty() && cmdline_exe.is_empty() {
                continue;
            }

            out.push(RunningProcess {
                pid,
                comm,
                cmdline_exe,
            });
        }

        out
    }
}

fn read_bounded_bytes(path: &Path, limit: u64) -> Vec<u8> {
    let Ok(file) = File::open(path) else {
        return Vec::new();
    };
    let mut buf = Vec::new();
    let _ = file.take(limit).read_to_end(&mut buf);
    buf
}

fn extract_basename(raw: &str) -> &str {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "";
    }
    trimmed
        .rsplit(['/', '\\'])
        .next()
        .map(str::trim)
        .unwrap_or("")
}

fn extract_cmdline_argv0_basename(cmdline: &[u8]) -> String {
    let first_arg = cmdline.split(|&b| b == 0).next().unwrap_or(&[]);
    let as_str = String::from_utf8_lossy(first_arg);
    extract_basename(&as_str).to_owned()
}

/// Compara um processo em execucao contra `GpuProfile.process_name` por nome base
/// exato (ASCII case-insensitive), suportando executaveis nativos e `.exe` (Wine/Proton)
/// sem falsos positivos por substring.
pub fn process_matches_rule(proc: &RunningProcess, rule_process_name: &str) -> bool {
    let target = extract_basename(rule_process_name);
    if target.is_empty() {
        return false;
    }
    (!proc.comm.is_empty() && proc.comm.eq_ignore_ascii_case(target))
        || (!proc.cmdline_exe.is_empty() && proc.cmdline_exe.eq_ignore_ascii_case(target))
}

#[derive(Debug, Clone)]
struct ActiveAutoLease {
    lease_id: String,
    pid: u32,
}

/// Controlador de reconciliacao de leases `auto_switch` (testavel passo a passo via `poll_once`).
#[derive(Debug, Default)]
pub struct AutoSwitchController {
    active: BTreeMap<String, ActiveAutoLease>,
    failed_pids: BTreeMap<String, u32>,
}

impl AutoSwitchController {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn active_lease_count(&self) -> usize {
        self.active.len()
    }

    /// Executa uma rodada de reconciliacao: carrega regras `auto_switch`, varre processos
    /// (apenas quando ha regras ou leases ativos), libera leases expirados/obsoletos e
    /// adquire leases para processos recem-detectados.
    pub async fn poll_once(&mut self, state: &Arc<DaemonState>, scanner: &Arc<dyn ProcessScanner>) {
        if state.is_safe_mode_active() {
            return;
        }

        let state_for_rules = Arc::clone(state);
        let rules = match state
            .runtime_handle()
            .spawn_blocking(move || state_for_rules.list_auto_switch_rules())
            .await
        {
            Ok(r) => r,
            Err(err) => {
                warn!("falha ao listar regras auto_switch em spawn_blocking: {err}");
                return;
            }
        };

        // Fast-path: zero varredura de `/proc` quando nenhum perfil usa `auto_switch`.
        if rules.is_empty() && self.active.is_empty() {
            self.failed_pids.clear();
            return;
        }

        let scanner_clone = Arc::clone(scanner);
        let running = match state
            .runtime_handle()
            .spawn_blocking(move || scanner_clone.scan())
            .await
        {
            Ok(procs) => procs,
            Err(err) => {
                warn!("falha ao executar ProcessScanner em spawn_blocking: {err}");
                return;
            }
        };

        let rules_map: HashMap<&str, &str> = rules
            .iter()
            .map(|(name, proc_name)| (name.as_str(), proc_name.as_str()))
            .collect();

        // 1. Libera leases cujo perfil saiu das regras ou cujo PID encerrou / trocou de executavel.
        let active_snapshot: Vec<(String, ActiveAutoLease)> = self
            .active
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();

        for (profile_name, held) in active_snapshot {
            let still_valid = rules_map
                .get(profile_name.as_str())
                .is_some_and(|rule_proc| {
                    running
                        .iter()
                        .any(|p| p.pid == held.pid && process_matches_rule(p, rule_proc))
                });

            if !still_valid {
                match state.release_auto_switch_lease(&held.lease_id).await {
                    Ok(released) => {
                        if released {
                            info!(
                                profile = %profile_name,
                                pid = held.pid,
                                lease_id = %held.lease_id,
                                "auto_switch liberou lease apos encerramento do processo ou mudanca de perfil"
                            );
                        }
                        self.active.remove(&profile_name);
                    }
                    Err(err) => {
                        warn!(
                            profile = %profile_name,
                            lease_id = %held.lease_id,
                            "falha ao liberar lease auto_switch: {err}"
                        );
                    }
                }
            }
        }

        // 2. Limpa falhas antigas cujo perfil desapareceu ou cujo PID encerrou.
        self.failed_pids.retain(|profile_name, &mut failed_pid| {
            rules_map
                .get(profile_name.as_str())
                .is_some_and(|rule_proc| {
                    running
                        .iter()
                        .any(|p| p.pid == failed_pid && process_matches_rule(p, rule_proc))
                })
        });

        // 3. Adquire leases para perfis elegiveis com processo em execucao (ordem deterministica).
        for (profile_name, rule_proc) in &rules {
            if state.is_safe_mode_active() {
                break;
            }
            if self.active.contains_key(profile_name) {
                continue;
            }
            let matching_pid = running
                .iter()
                .filter(|p| process_matches_rule(p, rule_proc))
                .map(|p| p.pid)
                .min();

            let Some(pid) = matching_pid else {
                continue;
            };
            if self.failed_pids.get(profile_name) == Some(&pid) {
                continue;
            }

            match state.acquire_auto_switch_lease(profile_name, pid).await {
                Ok(lease) => {
                    info!(
                        profile = %profile_name,
                        pid,
                        lease_id = %lease.lease_id,
                        "auto_switch adquiriu lease automaticamente para processo detectado"
                    );
                    self.active.insert(
                        profile_name.clone(),
                        ActiveAutoLease {
                            lease_id: lease.lease_id,
                            pid,
                        },
                    );
                }
                Err(err) => {
                    warn!(
                        profile = %profile_name,
                        pid,
                        "auto_switch falhou ao adquirir lease (aguardando encerramento do PID para nova tentativa): {err}"
                    );
                    self.failed_pids.insert(profile_name.clone(), pid);
                }
            }
        }
    }

    /// Libera todos os leases `auto_switch` no encerramento do daemon.
    pub async fn shutdown(&mut self, state: &Arc<DaemonState>) {
        if !self.active.is_empty() {
            info!(
                count = self.active.len(),
                "liberando leases auto_switch ativos durante shutdown do daemon"
            );
            state.release_all_auto_switch_leases().await;
            self.active.clear();
        }
        self.failed_pids.clear();
    }
}

/// Inicia o watcher de processos em background usando `ProcFsScanner` (`/proc`).
pub fn spawn_process_watcher(
    state: Arc<DaemonState>,
    shutdown_rx: watch::Receiver<bool>,
) -> JoinHandle<()> {
    let scanner: Arc<dyn ProcessScanner> = Arc::new(ProcFsScanner::default());
    spawn_process_watcher_with_scanner(state, scanner, DEFAULT_PROCESS_POLL_INTERVAL, shutdown_rx)
}

/// Variante injetavel do watcher para testes deterministas com scanner e intervalo customizados.
pub fn spawn_process_watcher_with_scanner(
    state: Arc<DaemonState>,
    scanner: Arc<dyn ProcessScanner>,
    poll_interval: Duration,
    mut shutdown_rx: watch::Receiver<bool>,
) -> JoinHandle<()> {
    let runtime = state.runtime_handle();
    let effective_interval = poll_interval.max(Duration::from_millis(10));

    runtime.spawn(async move {
        let mut controller = AutoSwitchController::new();
        debug!(
            poll_ms = effective_interval.as_millis() as u64,
            "watcher auto_switch iniciado"
        );

        loop {
            if *shutdown_rx.borrow() {
                break;
            }

            controller.poll_once(&state, &scanner).await;

            tokio::select! {
                changed = shutdown_rx.changed() => {
                    if changed.is_err() || *shutdown_rx.borrow() {
                        break;
                    }
                }
                _ = tokio::time::sleep(effective_interval) => {}
            }
        }

        controller.shutdown(&state).await;
        debug!("watcher auto_switch finalizado");
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dbus_service::{DaemonStateConfig, AUTO_SWITCH_LEASE_OWNER};
    use crate::hw::backend::{FanSnapshot, GpuBackend, GpuLimits, HardwareSnapshot, HwError};
    use crate::hw::nvapi::VfCurveReading;
    use crate::hw::worker::HardwareWorkerHandle;
    use crate::polkit::{PolkitAuthorizer, PolkitFuture};
    use crate::profiles::ProfileStore;
    use crate::watchdog::WatchdogConfig;
    use nvpanel_core::{GpuProfile, GpuTelemetry};
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
    use std::sync::Mutex;

    struct AllowAllPolkit;
    impl PolkitAuthorizer for AllowAllPolkit {
        fn authorize<'a>(&'a self, _sender: &'a str, _action_id: &'a str) -> PolkitFuture<'a> {
            Box::pin(async { Ok(()) })
        }
    }

    struct MockGpuBackend {
        applied_power_mw: Arc<Mutex<u32>>,
        max_power_mw: u32,
    }

    impl MockGpuBackend {
        fn new(applied_power_mw: Arc<Mutex<u32>>, max_power_mw: u32) -> Self {
            Self {
                applied_power_mw,
                max_power_mw,
            }
        }
    }

    impl GpuBackend for MockGpuBackend {
        fn read_limits(&mut self) -> Result<GpuLimits, HwError> {
            Ok(GpuLimits {
                power_min_mw: 60_000,
                power_max_mw: self.max_power_mw,
                power_default_mw: 120_000,
                temp_min_c: 60,
                temp_max_c: 92,
                temp_default_c: 83,
                fan_count: 1,
                fan_min_speed_percent: 38,
                fan_max_speed_percent: 100,
                locked_clocks_supported: false,
            })
        }

        fn read_telemetry(
            &mut self,
            active_profile: &str,
            active_lease_count: u32,
        ) -> Result<GpuTelemetry, HwError> {
            Ok(GpuTelemetry {
                active_profile: active_profile.to_owned(),
                active_lease_count,
                power_limit_mw: *self.applied_power_mw.lock().unwrap(),
                power_default_mw: 120_000,
                power_min_mw: 60_000,
                power_max_mw: self.max_power_mw,
                ..GpuTelemetry::default()
            })
        }

        fn read_vf_curve(&mut self) -> Result<VfCurveReading, HwError> {
            Ok(VfCurveReading {
                points: Vec::new(),
                clock_domain_divisor: 2,
            })
        }

        fn snapshot(&mut self) -> Result<HardwareSnapshot, HwError> {
            Ok(HardwareSnapshot {
                power_limit_mw: *self.applied_power_mw.lock().unwrap(),
                temp_limit_c: 83,
                core_offset_mhz: 0,
                mem_offset_mhz: 0,
                fans: vec![FanSnapshot {
                    fan_index: 0,
                    manual: false,
                    speed_percent: 40,
                }],
            })
        }

        fn restore_snapshot(&mut self, snap: &HardwareSnapshot) -> Result<(), HwError> {
            *self.applied_power_mw.lock().unwrap() = snap.power_limit_mw;
            Ok(())
        }

        fn set_power_limit_mw(&mut self, mw: u32) -> Result<(), HwError> {
            if mw > self.max_power_mw {
                return Err(HwError::Nvml(format!("power limit {mw} > max")));
            }
            *self.applied_power_mw.lock().unwrap() = mw;
            Ok(())
        }

        fn set_core_offset_mhz(&mut self, _mhz: i32) -> Result<(), HwError> {
            Ok(())
        }

        fn set_mem_offset_mhz(&mut self, _mhz: i32) -> Result<(), HwError> {
            Ok(())
        }

        fn set_temp_limit_c(&mut self, _temp_c: u32) -> Result<(), HwError> {
            Ok(())
        }

        fn set_fan_manual(&mut self, _percent: u8) -> Result<(), HwError> {
            Ok(())
        }

        fn set_fan_auto(&mut self) -> Result<(), HwError> {
            Ok(())
        }

        fn reset_to_stock(&mut self) -> Result<(), HwError> {
            *self.applied_power_mw.lock().unwrap() = 120_000;
            Ok(())
        }
    }

    struct MockScanner {
        procs: Mutex<Vec<RunningProcess>>,
        scan_count: AtomicUsize,
    }

    impl MockScanner {
        fn new(initial: Vec<RunningProcess>) -> Self {
            Self {
                procs: Mutex::new(initial),
                scan_count: AtomicUsize::new(0),
            }
        }

        fn set(&self, next: Vec<RunningProcess>) {
            *self.procs.lock().unwrap() = next;
        }

        fn calls(&self) -> usize {
            self.scan_count.load(Ordering::SeqCst)
        }
    }

    impl ProcessScanner for MockScanner {
        fn scan(&self) -> Vec<RunningProcess> {
            self.scan_count.fetch_add(1, Ordering::SeqCst);
            self.procs.lock().unwrap().clone()
        }
    }

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(label: &str) -> Self {
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let dir = std::env::temp_dir().join(format!(
                "nvpanel_procwatch_{label}_{}_{}",
                std::process::id(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn build_test_state(
        root: &Path,
        safe_mode_active: bool,
        max_power_mw: u32,
    ) -> (Arc<DaemonState>, ProfileStore, Arc<Mutex<u32>>) {
        let applied_power = Arc::new(Mutex::new(120_000u32));
        let backend = MockGpuBackend::new(Arc::clone(&applied_power), max_power_mw);
        let worker = HardwareWorkerHandle::spawn(backend);
        let profiles = ProfileStore::new(root.join("profiles"), root.join("boot.toml"));
        let watchdog = WatchdogConfig {
            lock_path: root.join("applying.lock"),
            boot_profile_path: root.join("boot.toml"),
            stabilization_window: Duration::from_millis(50),
            ..WatchdogConfig::default()
        };

        let state = Arc::new(DaemonState::new(DaemonStateConfig {
            worker,
            base_profile: GpuProfile::stock_default(),
            profiles: profiles.clone(),
            watchdog,
            polkit: Arc::new(AllowAllPolkit),
            runtime: tokio::runtime::Handle::current(),
            safe_mode_active,
            safe_mode_reason: if safe_mode_active {
                String::from("teste safe mode")
            } else {
                String::new()
            },
            vf_clock_divisor: 2,
        }));

        (state, profiles, applied_power)
    }

    fn make_auto_profile(name: &str, proc_name: &str, power_mw: u32, enabled: bool) -> GpuProfile {
        let mut p = GpuProfile::stock_default();
        p.name = name.to_owned();
        p.power_limit_mw = power_mw;
        p.process_name = proc_name.to_owned();
        p.auto_switch = enabled;
        p
    }

    #[test]
    fn process_matches_rule_supports_native_and_wine_paths_without_substring_false_positives() {
        let native = RunningProcess {
            pid: 100,
            comm: String::from("cs2"),
            cmdline_exe: String::from("cs2"),
        };
        assert!(process_matches_rule(&native, "cs2"));
        assert!(process_matches_rule(&native, "CS2"));
        assert!(process_matches_rule(&native, "/usr/bin/cs2"));
        assert!(!process_matches_rule(&native, "cs"));
        assert!(!process_matches_rule(&native, ""));
        assert!(!process_matches_rule(&native, "   "));

        let proton = RunningProcess {
            pid: 200,
            comm: String::from("Cyberpunk2077.e"), // truncado em 15 chars no Linux comm
            cmdline_exe: String::from("Cyberpunk2077.exe"),
        };
        assert!(process_matches_rule(&proton, "Cyberpunk2077.exe"));
        assert!(process_matches_rule(
            &proton,
            r"Z:\Games\CP2077\bin\x64\Cyberpunk2077.exe"
        ));
        assert!(!process_matches_rule(&proton, "Cyberpunk2077"));
    }

    #[test]
    fn procfs_scanner_reads_bounded_fake_proc_and_skips_kernel_threads() {
        let tmp = TempDir::new("fake_proc");

        // PID 123: binario Linux nativo
        let p123 = tmp.0.join("123");
        fs::create_dir_all(&p123).unwrap();
        fs::write(p123.join("comm"), "cs2\n").unwrap();
        fs::write(p123.join("cmdline"), b"/opt/steam/cs2\0-vulkan\0").unwrap();

        // PID 456: jogo Proton/Wine com nome > 15 chars
        let p456 = tmp.0.join("456");
        fs::create_dir_all(&p456).unwrap();
        fs::write(p456.join("comm"), "Cyberpunk2077.e\n").unwrap();
        fs::write(
            p456.join("cmdline"),
            b"C:\\Games\\Cyberpunk2077.exe\0--skipStartScreen\0",
        )
        .unwrap();

        // PID 789: thread do kernel / zumbi (cmdline vazio -> deve ser ignorado)
        let p789 = tmp.0.join("789");
        fs::create_dir_all(&p789).unwrap();
        fs::write(p789.join("comm"), "kworker/0:1\n").unwrap();
        fs::write(p789.join("cmdline"), b"").unwrap();

        // Entrada nao numerica -> ignorada
        fs::create_dir_all(tmp.0.join("self")).unwrap();

        let scanner = ProcFsScanner::new(tmp.0.clone());
        let mut procs = scanner.scan();
        procs.sort_by_key(|p| p.pid);

        assert_eq!(procs.len(), 2);
        assert_eq!(procs[0].pid, 123);
        assert_eq!(procs[0].comm, "cs2");
        assert_eq!(procs[0].cmdline_exe, "cs2");
        assert_eq!(procs[1].pid, 456);
        assert_eq!(procs[1].cmdline_exe, "Cyberpunk2077.exe");
    }

    #[tokio::test]
    async fn auto_switch_acquires_on_launch_releases_on_exit_and_skips_scan_when_idle() {
        let tmp = TempDir::new("lifecycle");
        let (state, profiles, applied_power) = build_test_state(&tmp.0, false, 140_000);
        let mock_scanner = Arc::new(MockScanner::new(vec![]));
        let scanner: Arc<dyn ProcessScanner> = mock_scanner.clone();
        let mut ctrl = AutoSwitchController::new();

        // Fast-path: sem perfis `auto_switch`, nao chama scanner.
        ctrl.poll_once(&state, &scanner).await;
        assert_eq!(mock_scanner.calls(), 0);
        assert_eq!(*applied_power.lock().unwrap(), 120_000);

        // Salva perfil com `auto_switch = true` para `cs2` (135 W).
        profiles
            .save(&make_auto_profile("cs2-oc", "cs2", 135_000, true))
            .unwrap();

        // Processo ainda nao esta rodando: varre, mas nao adquire lease.
        ctrl.poll_once(&state, &scanner).await;
        assert_eq!(mock_scanner.calls(), 1);
        assert_eq!(ctrl.active_lease_count(), 0);
        assert_eq!(*applied_power.lock().unwrap(), 120_000);

        // Processo `cs2` inicia (PID 4242) -> adquire lease e aplica 135 W.
        mock_scanner.set(vec![RunningProcess {
            pid: 4242,
            comm: String::from("cs2"),
            cmdline_exe: String::from("cs2"),
        }]);
        ctrl.poll_once(&state, &scanner).await;
        assert_eq!(ctrl.active_lease_count(), 1);
        assert_eq!(*applied_power.lock().unwrap(), 135_000);
        let leases = state.list_leases().unwrap();
        assert_eq!(leases.len(), 1);
        assert_eq!(leases[0].profile_name, "cs2-oc");
        assert_eq!(leases[0].pid, 4242);
        assert_eq!(leases[0].owner_bus_name, AUTO_SWITCH_LEASE_OWNER);

        // Segunda rodada com mesmo PID e idempotente (nao duplica lease).
        ctrl.poll_once(&state, &scanner).await;
        assert_eq!(state.list_leases().unwrap().len(), 1);

        // Processo encerra -> libera lease e restaura stock (120 W).
        mock_scanner.set(vec![]);
        ctrl.poll_once(&state, &scanner).await;
        assert_eq!(ctrl.active_lease_count(), 0);
        assert!(state.list_leases().unwrap().is_empty());
        assert_eq!(*applied_power.lock().unwrap(), 120_000);
    }

    #[tokio::test]
    async fn auto_switch_respects_safe_mode_and_releases_on_profile_toggle_or_shutdown() {
        // 1. Em modo seguro, nunca adquire lease nem chama scanner.
        let tmp_safe = TempDir::new("safe_mode");
        let (safe_state, safe_profiles, safe_power) = build_test_state(&tmp_safe.0, true, 140_000);
        safe_profiles
            .save(&make_auto_profile("game-oc", "cs2", 138_000, true))
            .unwrap();
        let safe_scanner = Arc::new(MockScanner::new(vec![RunningProcess {
            pid: 9001,
            comm: String::from("cs2"),
            cmdline_exe: String::from("cs2"),
        }]));
        let scanner_dyn: Arc<dyn ProcessScanner> = safe_scanner.clone();
        let mut safe_ctrl = AutoSwitchController::new();
        safe_ctrl.poll_once(&safe_state, &scanner_dyn).await;
        assert_eq!(safe_scanner.calls(), 0);
        assert!(safe_state.list_leases().unwrap().is_empty());
        assert_eq!(*safe_power.lock().unwrap(), 120_000);

        // 2. Desativar `auto_switch` no perfil libera lease ativo; shutdown libera todos.
        let tmp_run = TempDir::new("toggle_shutdown");
        let (state, profiles, power) = build_test_state(&tmp_run.0, false, 140_000);
        profiles
            .save(&make_auto_profile("game-a", "game_a", 132_000, true))
            .unwrap();
        profiles
            .save(&make_auto_profile("game-b", "game_b", 138_000, true))
            .unwrap();

        let mock_scanner = Arc::new(MockScanner::new(vec![
            RunningProcess {
                pid: 1001,
                comm: String::from("game_a"),
                cmdline_exe: String::from("game_a"),
            },
            RunningProcess {
                pid: 1002,
                comm: String::from("game_b"),
                cmdline_exe: String::from("game_b"),
            },
        ]));
        let scanner: Arc<dyn ProcessScanner> = mock_scanner.clone();
        let (tx, rx) = watch::channel(false);
        let handle = spawn_process_watcher_with_scanner(
            Arc::clone(&state),
            scanner,
            Duration::from_millis(20),
            rx,
        );

        // Aguarda os 2 leases serem adquiridos.
        for _ in 0..50 {
            if state.list_leases().unwrap().len() == 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
        assert_eq!(state.list_leases().unwrap().len(), 2);
        assert_eq!(*power.lock().unwrap(), 138_000);

        // Desativa `auto_switch` em `game-b` -> lease de `game-b` e liberado e volta para `game-a` (132 W).
        profiles
            .save(&make_auto_profile("game-b", "game_b", 138_000, false))
            .unwrap();
        for _ in 0..50 {
            if state.list_leases().unwrap().len() == 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
        assert_eq!(state.list_leases().unwrap().len(), 1);
        assert_eq!(*power.lock().unwrap(), 132_000);

        // Envia shutdown -> watcher libera lease restante (`game-a`) e restaura stock (120 W).
        tx.send(true).unwrap();
        handle.await.unwrap();
        assert!(state.list_leases().unwrap().is_empty());
        assert_eq!(*power.lock().unwrap(), 120_000);
    }

    #[tokio::test]
    async fn auto_switch_avoids_retry_storm_for_invalid_vbios_profile_until_pid_restarts() {
        let tmp = TempDir::new("no_retry_storm");
        let (state, profiles, power) = build_test_state(&tmp.0, false, 140_000);
        // Perfil salvo excede power_max_mw da VBIOS (140 W): 200 W.
        profiles
            .save(&make_auto_profile("too-hot", "heavy_game", 200_000, true))
            .unwrap();

        let mock_scanner = Arc::new(MockScanner::new(vec![RunningProcess {
            pid: 5555,
            comm: String::from("heavy_game"),
            cmdline_exe: String::from("heavy_game"),
        }]));
        let scanner: Arc<dyn ProcessScanner> = mock_scanner.clone();
        let mut ctrl = AutoSwitchController::new();

        ctrl.poll_once(&state, &scanner).await;
        assert!(state.list_leases().unwrap().is_empty());
        assert_eq!(ctrl.failed_pids.get("too-hot"), Some(&5555));

        // Segunda rodada com mesmo PID nao tenta reaplicar (nem spamma logs/hardware).
        let logs_before = state.get_recent_logs().len();
        ctrl.poll_once(&state, &scanner).await;
        assert_eq!(state.get_recent_logs().len(), logs_before);

        // Usuario corrige o perfil para 130 W e reinicia o jogo (novo PID 6666) -> aplica com sucesso.
        profiles
            .save(&make_auto_profile("too-hot", "heavy_game", 130_000, true))
            .unwrap();
        mock_scanner.set(vec![RunningProcess {
            pid: 6666,
            comm: String::from("heavy_game"),
            cmdline_exe: String::from("heavy_game"),
        }]);
        ctrl.poll_once(&state, &scanner).await;
        assert_eq!(ctrl.active_lease_count(), 1);
        assert_eq!(*power.lock().unwrap(), 130_000);
    }
}
