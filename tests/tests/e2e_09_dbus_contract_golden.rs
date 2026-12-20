//! E2E 09: Certificacao golden de contrato D-Bus ao vivo.
//! Faz introspeccao real de `org.nvpanel.Daemon` e `org.nvpanel.Kde` nos barramentos
//! privados e compara 100% dos nomes e assinaturas de entrada/saida contra
//! `nvpanel_core::dbus_contract`.

use nvpanel_core::dbus::{
    DAEMON_BUS_NAME, DAEMON_INTERFACE, DAEMON_OBJECT_PATH, KDE_BUS_NAME, KDE_INTERFACE,
    KDE_OBJECT_PATH,
};
use nvpanel_core::dbus_contract::{
    daemon_method_contracts, diff_contracts_against_introspection, kde_method_contracts,
    parse_introspection_methods,
};
use nvpanel_e2e::{
    connect_bus, introspect_xml, spawn_kde_daemon, spawn_test_daemon, start_fake_polkit,
    wait_for_daemon_ready, wait_for_kde_ready, write_backend_config, BackendFaultConfig,
    DaemonLaunchConfig, FakeKScreenDoctor, KdeLaunchConfig, PrivateDbus, TempDir,
};
use std::time::Duration;

const MINIMAL_JSON: &str = r#"{ "outputs": [] }"#;
const MINIMAL_TEXT: &str = "";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn live_dbus_introspection_matches_canonical_contracts() {
    let workdir = TempDir::new("e2e09").unwrap();

    // 1. Daemon real (test-backend) em system bus privado.
    let sys_bus = PrivateDbus::start_system_bus("e2e09-sys").unwrap();
    let (_polkit_conn, _polkit) = start_fake_polkit(sys_bus.address(), true).await.unwrap();
    let cfg_path = workdir.path().join("fault_cfg.json");
    write_backend_config(&cfg_path, &BackendFaultConfig::default()).unwrap();

    let mut daemon = spawn_test_daemon(&DaemonLaunchConfig {
        bus_address: sys_bus.address().to_owned(),
        backend_config_path: cfg_path,
        profiles_dir: workdir.path().join("profiles"),
        boot_profile_path: workdir.path().join("boot.toml"),
        lock_path: workdir.path().join("applying.lock"),
        safe_mode_force: None,
        stderr_log_path: Some(workdir.path().join("daemon.stderr.log")),
    })
    .unwrap();

    let sys_client = connect_bus(sys_bus.address()).await.unwrap();
    if let Err(err) = wait_for_daemon_ready(&sys_client, Duration::from_secs(10)).await {
        let stderr = daemon.read_stderr();
        daemon.kill_and_wait();
        panic!("nvpanel-daemon nao ficou pronto: {err}\nstderr:\n{stderr}");
    }

    let daemon_xml = introspect_xml(&sys_client, DAEMON_BUS_NAME, DAEMON_OBJECT_PATH)
        .await
        .unwrap();
    let daemon_expected = daemon_method_contracts();
    let daemon_actual = parse_introspection_methods(&daemon_xml, DAEMON_INTERFACE);
    let daemon_diffs = diff_contracts_against_introspection(&daemon_expected, &daemon_actual);
    assert!(
        daemon_diffs.is_empty(),
        "divergencia no contrato org.nvpanel.Daemon: {daemon_diffs:?}"
    );
    for method in &daemon_actual {
        for sig in method
            .arg_signatures
            .iter()
            .chain(method.return_signatures.iter())
        {
            assert!(
                !sig.contains('v'),
                "assinatura com variant proibida em org.nvpanel.Daemon.{}: {sig}",
                method.name
            );
        }
    }

    // 2. Agente KDE real em session bus privado.
    let sess_bus = PrivateDbus::start_session_bus("e2e09-sess").unwrap();
    let fake_kscreen =
        FakeKScreenDoctor::create(workdir.path(), MINIMAL_JSON, MINIMAL_TEXT).unwrap();

    let mut kde = spawn_kde_daemon(&KdeLaunchConfig {
        session_bus_address: sess_bus.address().to_owned(),
        path_env: fake_kscreen.path_env(),
        xdg_config_home: workdir.path().join("xdg-config"),
        xdg_data_home: workdir.path().join("xdg-data"),
        stderr_log_path: Some(workdir.path().join("kde.stderr.log")),
    })
    .unwrap();

    let sess_client = connect_bus(sess_bus.address()).await.unwrap();
    if let Err(err) = wait_for_kde_ready(&sess_client, Duration::from_secs(10)).await {
        let stderr = kde.read_stderr();
        kde.kill_and_wait();
        panic!("nvpanel-kde nao ficou pronto: {err}\nstderr:\n{stderr}");
    }

    let kde_xml = introspect_xml(&sess_client, KDE_BUS_NAME, KDE_OBJECT_PATH)
        .await
        .unwrap();
    let kde_expected = kde_method_contracts();
    let kde_actual = parse_introspection_methods(&kde_xml, KDE_INTERFACE);
    let kde_diffs = diff_contracts_against_introspection(&kde_expected, &kde_actual);
    assert!(
        kde_diffs.is_empty(),
        "divergencia no contrato org.nvpanel.Kde: {kde_diffs:?}"
    );
    for method in &kde_actual {
        for sig in method
            .arg_signatures
            .iter()
            .chain(method.return_signatures.iter())
        {
            assert!(
                !sig.contains('v'),
                "assinatura com variant proibida em org.nvpanel.Kde.{}: {sig}",
                method.name
            );
        }
    }
}
