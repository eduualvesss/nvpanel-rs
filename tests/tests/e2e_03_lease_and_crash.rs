//! E2E 03: Ciclo real de `nvpanel-run --profile <p> -- <proc>` contra
//! `nvpanel-daemon` (test-backend) em barramento privado:
//! - SIGKILL no processo filho -> lease liberado e perfil base restaurado.
//! - SIGKILL no proprio `nvpanel-run` -> `NameOwnerChanged` libera lease e restaura base.

use nvpanel_core::{CoreMode, CoreTuning, FanCurveConfig, FanMode, FanTarget, GpuProfile};
use nvpanel_e2e::{
    connect_bus, read_backend_state, resolve_debug_bin, send_sigkill, spawn_test_daemon,
    start_fake_polkit, wait_for_daemon_ready, wait_until, wait_until_sync, write_backend_config,
    BackendFaultConfig, DaemonE2eProxy, DaemonLaunchConfig, ManagedChild, PrivateDbus, TempDir,
};
use std::collections::BTreeMap;
use std::fs;
use std::process::{Command, Stdio};
use std::time::Duration;

fn make_profile(name: &str, power_mw: u32, core_mhz: i32, mem_mhz: i32, fan_pct: u8) -> GpuProfile {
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
            mode: FanMode::Manual,
            speed_percent: fan_pct,
        },
        fan_curve: FanCurveConfig::default(),
        ..GpuProfile::default()
    }
}

fn spawn_nvpanel_run(
    bus_address: &str,
    profile_name: &str,
    pidfile: &std::path::Path,
) -> ManagedChild {
    let bin = resolve_debug_bin("nvpanel-run").unwrap();
    let script = format!("echo $$ > '{}'; exec sleep 60", pidfile.display());
    let child = Command::new(bin)
        .args(["--profile", profile_name, "--", "sh", "-c", &script])
        .env("DBUS_SYSTEM_BUS_ADDRESS", bus_address)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    ManagedChild::new(child, None)
}

fn read_pidfile(path: &std::path::Path) -> Option<u32> {
    fs::read_to_string(path)
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nvpanel_run_restores_base_on_child_sigkill_and_runner_sigkill() {
    let workdir = TempDir::new("e2e03").unwrap();
    let bus = PrivateDbus::start_system_bus("e2e03").unwrap();
    let (_polkit_conn, _polkit) = start_fake_polkit(bus.address(), true).await.unwrap();

    let cfg_path = workdir.path().join("fault_cfg.json");
    let dump_path = workdir.path().join("backend_state.json");
    write_backend_config(
        &cfg_path,
        &BackendFaultConfig {
            state_dump_path: Some(dump_path.to_string_lossy().into_owned()),
            ..BackendFaultConfig::default()
        },
    )
    .unwrap();

    let mut daemon = spawn_test_daemon(&DaemonLaunchConfig {
        bus_address: bus.address().to_owned(),
        backend_config_path: cfg_path,
        profiles_dir: workdir.path().join("profiles"),
        boot_profile_path: workdir.path().join("boot.toml"),
        lock_path: workdir.path().join("applying.lock"),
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

    let base = make_profile("base-prof", 100_000, 10, 50, 40);
    let game = make_profile("game-prof", 130_000, 90, 300, 75);
    proxy.apply_profile(&base).await.unwrap();
    proxy.save_profile(&game).await.unwrap();

    // --- Subteste A: SIGKILL no processo filho ---
    let pidfile_a = workdir.path().join("child_a.pid");
    let mut runner_a = spawn_nvpanel_run(bus.address(), "game-prof", &pidfile_a);

    wait_until(Duration::from_secs(10), Duration::from_millis(25), || {
        let proxy = proxy.clone();
        let pidfile = pidfile_a.clone();
        async move {
            let Some(_pid) = read_pidfile(&pidfile) else {
                return false;
            };
            let Ok(leases) = proxy.list_leases().await else {
                return false;
            };
            let Ok(tel) = proxy.get_telemetry().await else {
                return false;
            };
            leases.len() == 1
                && leases[0].profile_name == "game-prof"
                && tel.active_profile == "game-prof"
                && tel.power_limit_mw == 130_000
                && tel.core_offset_mhz == 90
        }
    })
    .await
    .unwrap();

    let child_pid_a = read_pidfile(&pidfile_a).unwrap();
    send_sigkill(child_pid_a).unwrap();

    let status_a = wait_until_sync(Duration::from_secs(10), Duration::from_millis(25), || {
        runner_a.try_wait().ok().flatten().is_some()
    });
    assert!(
        status_a.is_ok(),
        "nvpanel-run nao encerrou apos SIGKILL no filho"
    );

    wait_until(Duration::from_secs(10), Duration::from_millis(25), || {
        let proxy = proxy.clone();
        async move {
            let Ok(leases) = proxy.list_leases().await else {
                return false;
            };
            let Ok(tel) = proxy.get_telemetry().await else {
                return false;
            };
            leases.is_empty()
                && tel.active_profile == "base-prof"
                && tel.power_limit_mw == 100_000
                && tel.core_offset_mhz == 10
                && tel.mem_offset_mhz == 50
                && tel.fan_speeds_percent == vec![40]
        }
    })
    .await
    .unwrap();

    let dump_a = read_backend_state(&dump_path).unwrap();
    assert_eq!(dump_a.power_limit_mw, 100_000);
    assert_eq!(dump_a.core_offset_mhz, 10);
    assert_eq!(dump_a.mem_offset_mhz, 50);
    assert_eq!(dump_a.fan_speed_percent, 40);

    // --- Subteste B: SIGKILL no proprio `nvpanel-run` ---
    let pidfile_b = workdir.path().join("child_b.pid");
    let mut runner_b = spawn_nvpanel_run(bus.address(), "game-prof", &pidfile_b);

    wait_until(Duration::from_secs(10), Duration::from_millis(25), || {
        let proxy = proxy.clone();
        let pidfile = pidfile_b.clone();
        async move {
            let Some(_pid) = read_pidfile(&pidfile) else {
                return false;
            };
            let Ok(leases) = proxy.list_leases().await else {
                return false;
            };
            let Ok(tel) = proxy.get_telemetry().await else {
                return false;
            };
            leases.len() == 1
                && leases[0].profile_name == "game-prof"
                && tel.active_profile == "game-prof"
                && tel.power_limit_mw == 130_000
        }
    })
    .await
    .unwrap();

    let grandchild_pid_b = read_pidfile(&pidfile_b);
    runner_b.kill_and_wait();

    // NameOwnerChanged no daemon deve liberar o lease e restaurar o perfil base.
    wait_until(Duration::from_secs(10), Duration::from_millis(25), || {
        let proxy = proxy.clone();
        async move {
            let Ok(leases) = proxy.list_leases().await else {
                return false;
            };
            let Ok(tel) = proxy.get_telemetry().await else {
                return false;
            };
            leases.is_empty()
                && tel.active_profile == "base-prof"
                && tel.power_limit_mw == 100_000
                && tel.core_offset_mhz == 10
                && tel.mem_offset_mhz == 50
                && tel.fan_speeds_percent == vec![40]
        }
    })
    .await
    .unwrap();

    // Limpa o processo filho orfao de `sleep 60` para nao deixar lixo no host.
    if let Some(pid) = grandchild_pid_b {
        let _ = send_sigkill(pid);
    }

    let dump_b = read_backend_state(&dump_path).unwrap();
    assert_eq!(dump_b.power_limit_mw, 100_000);
    assert_eq!(dump_b.core_offset_mhz, 10);
    assert_eq!(dump_b.mem_offset_mhz, 50);
    assert_eq!(dump_b.fan_speed_percent, 40);
}
