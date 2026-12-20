//! E2E 01: Rollback atomico em falhas injetadas no passo 2 (`fail_core_offset`)
//! e passo 3 (`fail_mem_offset`) de `ApplyProfile`, mais falha dupla ativando
//! `safe_mode_active == true` em `GetDiagnostics`.

use nvpanel_core::{CoreMode, CoreTuning, FanCurveConfig, FanMode, FanTarget, GpuProfile};
use nvpanel_e2e::{
    connect_bus, read_backend_state, spawn_test_daemon, start_fake_polkit, wait_for_daemon_ready,
    write_backend_config, BackendFaultConfig, DaemonE2eProxy, DaemonLaunchConfig, PrivateDbus,
    TempDir,
};
use std::collections::BTreeMap;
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn atomic_rollback_on_step2_step3_and_safe_mode_on_double_failure() {
    let workdir = TempDir::new("e2e01").unwrap();
    let bus = PrivateDbus::start_system_bus("e2e01").unwrap();
    let (_polkit_conn, _polkit) = start_fake_polkit(bus.address(), true).await.unwrap();

    let cfg_path = workdir.path().join("fault_cfg.json");
    let dump_path = workdir.path().join("backend_state.json");
    let mut fault_cfg = BackendFaultConfig {
        state_dump_path: Some(dump_path.to_string_lossy().into_owned()),
        ..BackendFaultConfig::default()
    };
    write_backend_config(&cfg_path, &fault_cfg).unwrap();

    let mut daemon = spawn_test_daemon(&DaemonLaunchConfig {
        bus_address: bus.address().to_owned(),
        backend_config_path: cfg_path.clone(),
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

    // Estabelece estado base conhecido (diferente de stock) antes das falhas.
    let baseline = make_profile("baseline", 110_000, 25, 100, 45);
    proxy.apply_profile(&baseline).await.unwrap();

    let tel_base = proxy.get_telemetry().await.unwrap();
    assert_eq!(tel_base.power_limit_mw, 110_000);
    assert_eq!(tel_base.core_offset_mhz, 25);
    assert_eq!(tel_base.mem_offset_mhz, 100);
    assert_eq!(tel_base.fan_control_policy, FanMode::Manual);
    assert_eq!(tel_base.fan_speeds_percent, vec![45]);

    // 1. Falha injetada no passo 2 (`fail_core_offset`) -> rollback exato ao baseline.
    fault_cfg.fail_core_offset = true;
    write_backend_config(&cfg_path, &fault_cfg).unwrap();

    let candidate_step2 = make_profile("bad-step2", 130_000, 120, 400, 70);
    let err_step2 = proxy
        .apply_profile(&candidate_step2)
        .await
        .expect_err("ApplyProfile deveria falhar com fail_core_offset");
    assert!(
        err_step2.to_string().contains("set_core_offset_mhz"),
        "erro inesperado no passo 2: {err_step2}"
    );

    let tel_after_s2 = proxy.get_telemetry().await.unwrap();
    let dump_after_s2 = read_backend_state(&dump_path).unwrap();
    assert_eq!(tel_after_s2.power_limit_mw, 110_000);
    assert_eq!(tel_after_s2.core_offset_mhz, 25);
    assert_eq!(tel_after_s2.mem_offset_mhz, 100);
    assert_eq!(tel_after_s2.fan_control_policy, FanMode::Manual);
    assert_eq!(tel_after_s2.fan_speeds_percent, vec![45]);
    assert_eq!(dump_after_s2.power_limit_mw, 110_000);
    assert_eq!(dump_after_s2.core_offset_mhz, 25);
    assert_eq!(dump_after_s2.mem_offset_mhz, 100);
    assert!(dump_after_s2.fan_manual);
    assert_eq!(dump_after_s2.fan_speed_percent, 45);
    assert!(dump_after_s2
        .ops_history
        .iter()
        .any(|op| op == "set_core_offset_mhz(120):ERR"));
    assert!(dump_after_s2
        .ops_history
        .iter()
        .any(|op| op == "restore_snapshot:OK"));
    assert!(!proxy.get_diagnostics().await.unwrap().safe_mode_active);

    // 2. Falha injetada no passo 3 (`fail_mem_offset`) -> rollback exato ao baseline.
    fault_cfg.fail_core_offset = false;
    fault_cfg.fail_mem_offset = true;
    write_backend_config(&cfg_path, &fault_cfg).unwrap();

    let candidate_step3 = make_profile("bad-step3", 132_000, 80, 450, 75);
    let err_step3 = proxy
        .apply_profile(&candidate_step3)
        .await
        .expect_err("ApplyProfile deveria falhar com fail_mem_offset");
    assert!(
        err_step3.to_string().contains("set_mem_offset_mhz"),
        "erro inesperado no passo 3: {err_step3}"
    );

    let tel_after_s3 = proxy.get_telemetry().await.unwrap();
    let dump_after_s3 = read_backend_state(&dump_path).unwrap();
    assert_eq!(tel_after_s3.power_limit_mw, 110_000);
    assert_eq!(tel_after_s3.core_offset_mhz, 25);
    assert_eq!(tel_after_s3.mem_offset_mhz, 100);
    assert_eq!(tel_after_s3.fan_control_policy, FanMode::Manual);
    assert_eq!(tel_after_s3.fan_speeds_percent, vec![45]);
    assert_eq!(dump_after_s3.power_limit_mw, 110_000);
    assert_eq!(dump_after_s3.core_offset_mhz, 25);
    assert_eq!(dump_after_s3.mem_offset_mhz, 100);
    assert!(dump_after_s3.fan_manual);
    assert_eq!(dump_after_s3.fan_speed_percent, 45);
    assert!(dump_after_s3
        .ops_history
        .iter()
        .any(|op| op == "set_mem_offset_mhz(450):ERR"));
    assert!(!proxy.get_diagnostics().await.unwrap().safe_mode_active);

    // 3. Falha dupla (`fail_mem_offset` + `fail_restore_snapshot`) -> ativa safe mode.
    fault_cfg.fail_restore_snapshot = true;
    write_backend_config(&cfg_path, &fault_cfg).unwrap();

    let candidate_double = make_profile("bad-double", 135_000, 95, 500, 80);
    let err_double = proxy
        .apply_profile(&candidate_double)
        .await
        .expect_err("ApplyProfile deveria falhar na falha dupla");
    assert!(
        err_double.to_string().contains("restore_snapshot")
            || err_double
                .to_string()
                .to_ascii_lowercase()
                .contains("rollback"),
        "erro inesperado na falha dupla: {err_double}"
    );

    let diag = proxy.get_diagnostics().await.unwrap();
    assert!(
        diag.safe_mode_active,
        "GetDiagnostics deveria reportar safe_mode_active == true apos falha dupla"
    );
    assert!(!diag.safe_mode_reason.is_empty());

    let dump_double = read_backend_state(&dump_path).unwrap();
    assert!(dump_double
        .ops_history
        .iter()
        .any(|op| op == "restore_snapshot:ERR"));
}
