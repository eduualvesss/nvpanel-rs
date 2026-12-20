//! E2E 02: Verificacao Polkit fail-closed em todos os 9 metodos mutaveis de
//! `org.nvpanel.Daemon`, validando contrato contra introspeccao ao vivo e
//! ausencia total de mutacao quando o `FakePolkitService` nega as chamadas.

use nvpanel_core::dbus::{DAEMON_BUS_NAME, DAEMON_INTERFACE, DAEMON_OBJECT_PATH};
use nvpanel_core::dbus_contract::{
    daemon_method_contracts, diff_contracts_against_introspection, parse_introspection_methods,
};
use nvpanel_core::{CoreMode, CoreTuning, FanCurveConfig, FanMode, FanTarget, GpuProfile};
use nvpanel_e2e::{
    connect_bus, introspect_xml, read_backend_state, spawn_test_daemon, start_fake_polkit,
    wait_for_daemon_ready, write_backend_config, BackendFaultConfig, DaemonE2eProxy,
    DaemonLaunchConfig, PrivateDbus, TempDir,
};
use std::collections::BTreeMap;
use std::time::Duration;

fn sample_profile(name: &str, power_mw: u32, core_mhz: i32) -> GpuProfile {
    GpuProfile {
        name: name.to_owned(),
        power_limit_mw: power_mw,
        mem_offset_mhz: 100,
        core: CoreTuning {
            mode: CoreMode::NvmlOffset,
            offset_mhz: core_mhz,
            locked_max_clock_mhz: 0,
            point_offsets_khz: BTreeMap::new(),
        },
        fan: FanTarget {
            mode: FanMode::Manual,
            speed_percent: 50,
        },
        fan_curve: FanCurveConfig::default(),
        ..GpuProfile::default()
    }
}

fn assert_access_denied(method: &str, res: Result<impl std::fmt::Debug, zbus::Error>) {
    let err = res.expect_err(&format!("metodo mutavel {method} deveria ter sido negado"));
    let msg = err.to_string();
    assert!(
        msg.contains("AccessDenied"),
        "metodo {method} retornou erro diferente de AccessDenied: {msg}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn polkit_denies_all_nine_mutable_methods_with_zero_mutation() {
    let workdir = TempDir::new("e2e02").unwrap();
    let bus = PrivateDbus::start_system_bus("e2e02").unwrap();
    let (_polkit_conn, polkit) = start_fake_polkit(bus.address(), true).await.unwrap();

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

    // Valida introspeccao ao vivo contra o contrato canonico.
    let xml = introspect_xml(&client, DAEMON_BUS_NAME, DAEMON_OBJECT_PATH)
        .await
        .unwrap();
    let expected = daemon_method_contracts();
    let actual = parse_introspection_methods(&xml, DAEMON_INTERFACE);
    let diffs = diff_contracts_against_introspection(&expected, &actual);
    assert!(diffs.is_empty(), "divergencia no contrato D-Bus: {diffs:?}");

    let expected_mutable: Vec<_> = expected.iter().filter(|m| m.is_mutable).collect();
    assert_eq!(expected_mutable.len(), 9);

    // Prepara um perfil salvo e um lease ativo enquanto Polkit permite.
    let seed = sample_profile("seed-profile", 115_000, 30);
    proxy.save_profile(&seed).await.unwrap();
    let seed_lease = proxy
        .acquire_lease("seed-profile", std::process::id())
        .await
        .unwrap();

    let state_before = read_backend_state(&dump_path).unwrap();
    let profiles_before = proxy.list_profiles().await.unwrap();
    let boot_before = proxy.get_boot_profile().await.unwrap();
    let leases_before = proxy.list_leases().await.unwrap();
    assert_eq!(profiles_before, vec![String::from("seed-profile")]);
    assert_eq!(leases_before.len(), 1);

    // A partir daqui, Polkit nega TODAS as chamadas.
    polkit.clear_calls();
    polkit.set_default_allow(false);

    let rogue = sample_profile("rogue-profile", 135_000, 120);
    let mut vf_map = BTreeMap::new();
    vf_map.insert(10u8, 15_000i32);

    assert_access_denied("ApplyProfile", proxy.apply_profile(&rogue).await);
    assert_access_denied("ApplyVfCurve", proxy.apply_vf_curve(vf_map).await);
    assert_access_denied(
        "ApplySavedProfile",
        proxy.apply_saved_profile("seed-profile").await,
    );
    assert_access_denied("ResetToStock", proxy.reset_to_stock().await);
    assert_access_denied("SaveProfile", proxy.save_profile(&rogue).await);
    assert_access_denied("DeleteProfile", proxy.delete_profile("seed-profile").await);
    assert_access_denied("SetBootProfile", proxy.set_boot_profile(&rogue).await);
    assert_access_denied(
        "AcquireLease",
        proxy
            .acquire_lease("seed-profile", std::process::id())
            .await,
    );
    assert_access_denied(
        "ReleaseLease",
        proxy.release_lease(&seed_lease.lease_id).await,
    );

    let calls = polkit.calls();
    assert_eq!(
        calls.len(),
        9,
        "esperava exatamente 9 consultas Polkit (uma por metodo mutavel), obteve {calls:?}"
    );
    assert!(calls.iter().all(|c| !c.allowed));
    for m in expected_mutable {
        assert!(
            calls.iter().any(|c| c.action_id == m.polkit_action),
            "acao Polkit esperada nao consultada para {}: {}",
            m.name,
            m.polkit_action
        );
    }

    // Zero mutacao em hardware simulado, perfis, boot profile ou leases.
    let state_after = read_backend_state(&dump_path).unwrap();
    assert_eq!(state_after.power_limit_mw, state_before.power_limit_mw);
    assert_eq!(state_after.core_offset_mhz, state_before.core_offset_mhz);
    assert_eq!(state_after.mem_offset_mhz, state_before.mem_offset_mhz);
    assert_eq!(state_after.fan_manual, state_before.fan_manual);
    assert_eq!(
        state_after.fan_speed_percent,
        state_before.fan_speed_percent
    );
    assert_eq!(state_after.ops_history, state_before.ops_history);

    assert_eq!(proxy.list_profiles().await.unwrap(), profiles_before);
    assert_eq!(proxy.get_boot_profile().await.unwrap(), boot_before);
    assert_eq!(proxy.list_leases().await.unwrap(), leases_before);
}
