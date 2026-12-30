//! E2E 10: Turing/Ampere/Ada hardware preset coverage (`FaultInjectingBackend`):
//! - 3-fan Ada RTX 4070 preset (`locked_clocks_supported == true`, `vf_clock_divisor == 1`)
//! - Multi-fan `FanMode::Curve` application and telemetry fail-safe across all 3 fans
//! - Locked max clock application, atomic rollback on injected failure, and stock reset
//! - 1x GPCCLK V/F curve quantization (`15_000 kHz` step)

use nvpanel_core::{
    CoreMode, CoreTuning, FanCurveConfig, FanCurvePoint, FanMode, FanTarget, GpuProfile,
};
use nvpanel_e2e::{
    connect_bus, read_backend_state, spawn_test_daemon, start_fake_polkit, wait_for_daemon_ready,
    wait_until, write_backend_config, BackendFaultConfig, DaemonE2eProxy, DaemonLaunchConfig,
    PrivateDbus, TempDir,
};
use std::collections::BTreeMap;
use std::time::Duration;

fn ada_curve_config() -> FanCurveConfig {
    FanCurveConfig {
        points: vec![
            FanCurvePoint {
                temp_c: 35,
                speed_percent: 30,
            },
            FanCurvePoint {
                temp_c: 60,
                speed_percent: 60,
            },
            FanCurvePoint {
                temp_c: 80,
                speed_percent: 90,
            },
        ],
        hysteresis_c: 2,
        poll_interval_ms: 500,
    }
}

fn make_ada_profile(
    name: &str,
    power_mw: u32,
    core_mhz: i32,
    mem_mhz: i32,
    locked_max_clock_mhz: u32,
    fan_mode: FanMode,
    fan_pct: u8,
) -> GpuProfile {
    GpuProfile {
        name: name.to_owned(),
        power_limit_mw: power_mw,
        mem_offset_mhz: mem_mhz,
        core: CoreTuning {
            mode: CoreMode::NvmlOffset,
            offset_mhz: core_mhz,
            locked_max_clock_mhz,
            point_offsets_khz: BTreeMap::new(),
        },
        fan: FanTarget {
            mode: fan_mode,
            speed_percent: fan_pct,
        },
        fan_curve: ada_curve_config(),
        ..GpuProfile::default()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ada_rtx4070_multifan_curve_locked_clocks_and_atomic_rollback() {
    let workdir = TempDir::new("e2e10_ada").unwrap();
    let bus = PrivateDbus::start_system_bus("e2e10_ada").unwrap();
    let (_polkit_conn, _polkit) = start_fake_polkit(bus.address(), true).await.unwrap();

    let cfg_path = workdir.path().join("fault_cfg.json");
    let dump_path = workdir.path().join("backend_state.json");
    let mut fault_cfg = BackendFaultConfig {
        preset: Some(String::from("ada_rtx4070")),
        temp_c: Some(60),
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

    // 1. Diagnostics & telemetry reflect Ada RTX 4070 capabilities (3 fans, locked clocks, 1x V/F).
    let diag = proxy.get_diagnostics().await.unwrap();
    assert!(diag.locked_clocks_supported);
    assert_eq!(diag.vf_clock_domain_divisor, 1);
    assert!(!diag.safe_mode_active);

    let tel_init = proxy.get_telemetry().await.unwrap();
    assert!(tel_init.name.contains("RTX 4070"));
    assert_eq!(tel_init.fan_speeds_percent.len(), 3);
    assert_eq!(tel_init.fan_rpm.len(), 3);
    assert_eq!(tel_init.power_default_mw, 200_000);

    // 2. Apply multi-fan curve + locked max clock (2400 MHz) at 60 C -> 60% across all 3 fans.
    let baseline = make_ada_profile("ada-base", 190_000, 75, 400, 2400, FanMode::Curve, 0);
    proxy.apply_profile(&baseline).await.unwrap();

    let tel_curve = proxy.get_telemetry().await.unwrap();
    assert_eq!(tel_curve.fan_control_policy, FanMode::Curve);
    assert_eq!(tel_curve.fan_speeds_percent, vec![60, 60, 60]);
    assert_eq!(tel_curve.power_limit_mw, 190_000);
    assert_eq!(tel_curve.core_offset_mhz, 75);
    assert_eq!(tel_curve.mem_offset_mhz, 400);

    let dump_base = read_backend_state(&dump_path).unwrap();
    assert_eq!(dump_base.fan_count, 3);
    assert_eq!(dump_base.fan_speeds_percent, vec![60, 60, 60]);
    assert!(dump_base.locked_clocks_supported);
    assert_eq!(dump_base.locked_max_clock_mhz, 2400);
    assert_eq!(dump_base.vf_clock_divisor, 1);

    // 3. Inject failure in step 3 (mem_offset) after mutating locked_max_clock_mhz -> atomic rollback
    //    must restore prior locked_max_clock_mhz (2400) and all 3 fan speeds (60%).
    fault_cfg.fail_mem_offset = true;
    write_backend_config(&cfg_path, &fault_cfg).unwrap();

    let bad_mem = make_ada_profile("ada-bad-mem", 210_000, 120, 800, 2550, FanMode::Manual, 85);
    let err_mem = proxy
        .apply_profile(&bad_mem)
        .await
        .expect_err("ApplyProfile should fail when fail_mem_offset is true");
    assert!(err_mem.to_string().contains("set_mem_offset_mhz"));

    let dump_after_mem_rb = read_backend_state(&dump_path).unwrap();
    assert_eq!(dump_after_mem_rb.power_limit_mw, 190_000);
    assert_eq!(dump_after_mem_rb.core_offset_mhz, 75);
    assert_eq!(dump_after_mem_rb.mem_offset_mhz, 400);
    assert_eq!(dump_after_mem_rb.locked_max_clock_mhz, 2400);
    assert_eq!(dump_after_mem_rb.fan_speeds_percent, vec![60, 60, 60]);
    assert!(!proxy.get_diagnostics().await.unwrap().safe_mode_active);

    // 4. Inject failure directly in set_locked_max_clock_mhz -> atomic rollback restores power/core
    //    and leaves locked_max_clock_mhz untouched at 2400 without triggering safe mode.
    fault_cfg.fail_mem_offset = false;
    fault_cfg.fail_locked_clocks = true;
    write_backend_config(&cfg_path, &fault_cfg).unwrap();

    let bad_lock = make_ada_profile("ada-bad-lock", 215_000, 150, 500, 2600, FanMode::Manual, 75);
    let err_lock = proxy
        .apply_profile(&bad_lock)
        .await
        .expect_err("ApplyProfile should fail when fail_locked_clocks is true");
    assert!(err_lock.to_string().contains("set_locked_max_clock_mhz"));

    let dump_after_lock_rb = read_backend_state(&dump_path).unwrap();
    assert_eq!(dump_after_lock_rb.power_limit_mw, 190_000);
    assert_eq!(dump_after_lock_rb.core_offset_mhz, 75);
    assert_eq!(dump_after_lock_rb.locked_max_clock_mhz, 2400);
    assert!(!proxy.get_diagnostics().await.unwrap().safe_mode_active);

    // 5. Clear faults and inject telemetry failure while multi-fan curve is active -> fail-safe
    //    must drive all 3 fans to 100%.
    fault_cfg.fail_locked_clocks = false;
    fault_cfg.fail_telemetry = true;
    write_backend_config(&cfg_path, &fault_cfg).unwrap();

    let dump_path_wait = dump_path.clone();
    wait_until(Duration::from_secs(8), Duration::from_millis(100), || {
        let p = dump_path_wait.clone();
        async move {
            read_backend_state(&p)
                .map(|d| d.fan_speeds_percent == vec![100, 100, 100])
                .unwrap_or(false)
        }
    })
    .await
    .expect(
        "multi-fan fail-safe should drive all 3 fans to 100% after consecutive telemetry errors",
    );

    // 6. Restore telemetry, test 1x V/F curve write (15 MHz step), and verify reset_to_stock clears locked clocks.
    fault_cfg.fail_telemetry = false;
    write_backend_config(&cfg_path, &fault_cfg).unwrap();

    let mut vf_offsets = BTreeMap::new();
    for idx in 50u8..80u8 {
        vf_offsets.insert(idx, 15_000);
    }
    proxy.apply_vf_curve(vf_offsets).await.unwrap();
    let vf_after = proxy.get_vf_curve().await.unwrap();
    assert_eq!(vf_after.len(), 80);
    assert_eq!(vf_after[50].offset_khz, 15_000);

    proxy.reset_to_stock().await.unwrap();
    let dump_stock = read_backend_state(&dump_path).unwrap();
    assert_eq!(dump_stock.locked_max_clock_mhz, 0);
    assert_eq!(dump_stock.power_limit_mw, 200_000);
    assert!(!dump_stock.fan_manual);
    assert!(dump_stock.vf_offsets_khz.is_empty());
}
