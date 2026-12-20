//! E2E 07: Watchdog anti-bootloop e recuperacao via `nvpanel-daemon --reset`.
//! Aborta imediatamente se `EUID == 0` para proteger o host.

use nvpanel_e2e::{
    connect_bus, current_euid_is_root, resolve_debug_bin, spawn_test_daemon, start_fake_polkit,
    wait_for_daemon_ready, write_backend_config, BackendFaultConfig, DaemonE2eProxy,
    DaemonLaunchConfig, PrivateDbus, TempDir,
};
use std::fs;
use std::process::Command;
use std::time::Duration;

fn run_daemon_reset(lock_path: &std::path::Path, service_result: &str) {
    let bin = resolve_debug_bin("nvpanel-daemon").unwrap();
    let output = Command::new(bin)
        .arg("--reset")
        .env("NVPANEL_TEST_LOCK_PATH", lock_path)
        .env("NVPANEL_TEST_SKIP_HW_RESET", "1")
        .env("SERVICE_RESULT", service_result)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "nvpanel-daemon --reset falhou (SERVICE_RESULT={service_result}): stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn watchdog_preserves_lock_on_signal_enters_safe_mode_and_clears_on_success() {
    assert!(
        !current_euid_is_root(),
        "abortando teste de watchdog/reset: execucao como root (EUID == 0) e proibida"
    );

    let workdir = TempDir::new("e2e07").unwrap();
    let lock_path = workdir.path().join("applying.lock");
    let crashed_marker = lock_path.with_extension("lock.crashed");

    let lock_payload = "pid=99999\ntimestamp_unix=1700000000\n";
    fs::write(&lock_path, lock_payload).unwrap();
    assert!(lock_path.exists());

    // 1. SERVICE_RESULT=signal preserva `applying.lock`.
    run_daemon_reset(&lock_path, "signal");
    assert!(
        lock_path.exists(),
        "applying.lock deve ser preservado quando SERVICE_RESULT=signal"
    );
    assert_eq!(fs::read_to_string(&lock_path).unwrap(), lock_payload);

    // 2. Proximo start do daemon com o mesmo lock ativa modo seguro e arquiva `.lock.crashed`.
    let bus = PrivateDbus::start_system_bus("e2e07").unwrap();
    let (_polkit_conn, _polkit) = start_fake_polkit(bus.address(), true).await.unwrap();

    let cfg_path = workdir.path().join("fault_cfg.json");
    write_backend_config(&cfg_path, &BackendFaultConfig::default()).unwrap();

    let mut daemon = spawn_test_daemon(&DaemonLaunchConfig {
        bus_address: bus.address().to_owned(),
        backend_config_path: cfg_path,
        profiles_dir: workdir.path().join("profiles"),
        boot_profile_path: workdir.path().join("boot.toml"),
        lock_path: lock_path.clone(),
        safe_mode_force: None,
        stderr_log_path: Some(workdir.path().join("daemon.stderr.log")),
    })
    .unwrap();

    let client = connect_bus(bus.address()).await.unwrap();
    if let Err(err) = wait_for_daemon_ready(&client, Duration::from_secs(10)).await {
        let stderr = daemon.read_stderr();
        daemon.kill_and_wait();
        panic!("daemon nao ficou pronto: {err}\nstderr:\n{stderr}");
    }
    let proxy = DaemonE2eProxy::new(&client).await.unwrap();
    let diag = proxy.get_diagnostics().await.unwrap();
    assert!(
        diag.safe_mode_active,
        "daemon deve ativar safe_mode_active quando applying.lock existe no start"
    );
    assert!(
        diag.safe_mode_reason.contains("applying.lock"),
        "motivo do safe mode inesperado: {}",
        diag.safe_mode_reason
    );
    assert!(
        !lock_path.exists(),
        "applying.lock deve ter sido renomeado para .lock.crashed"
    );
    assert!(
        crashed_marker.is_file(),
        "marcador de crash {} nao foi criado",
        crashed_marker.display()
    );
    assert_eq!(fs::read_to_string(&crashed_marker).unwrap(), lock_payload);

    daemon.kill_and_wait();

    // 3. SERVICE_RESULT=success remove `applying.lock`.
    fs::write(&lock_path, lock_payload).unwrap();
    assert!(lock_path.exists());
    run_daemon_reset(&lock_path, "success");
    assert!(
        !lock_path.exists(),
        "applying.lock deve ser removido quando SERVICE_RESULT=success"
    );
}
