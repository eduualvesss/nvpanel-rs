mod common;

use common::{build_kde_harness, PrivateDbusBus, TempWorkDir};
use nvpanel_core::dbus::{KDE_BUS_NAME, KDE_OBJECT_PATH};
use nvpanel_kde::color_state::DebouncedReapplier;
use nvpanel_kde::dbus_service::KdeService;
use nvpanel_kde::watchers::spawn_login1_sleep_watcher_with_address;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;
use zbus::object_server::SignalEmitter;

struct MockLogin1Manager;

#[zbus::interface(name = "org.freedesktop.login1.Manager")]
impl MockLogin1Manager {
    #[zbus(signal)]
    async fn prepare_for_sleep(emitter: &SignalEmitter<'_>, start: bool) -> zbus::Result<()>;
}

#[zbus::proxy(
    interface = "org.nvpanel.Kde",
    default_service = "org.nvpanel.Kde",
    default_path = "/org/nvpanel/Kde"
)]
trait KdeClient {
    fn set_vibrance(&self, output_name: &str, value: i32) -> zbus::Result<()>;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn kde_login1_wire_prepare_for_sleep_triggers_debounced_color_reapply() {
    let system_bus = PrivateDbusBus::start("wire-login1-sys");
    let session_bus = PrivateDbusBus::start("wire-login1-sess");
    assert_ne!(system_bus.address(), session_bus.address());

    let work_dir = TempWorkDir::new("wire-login1-state");
    let runtime = tokio::runtime::Handle::current();
    let harness = build_kde_harness(work_dir.path(), runtime.clone());

    let _kde_conn = zbus::connection::Builder::address(session_bus.address())
        .serve_at(KDE_OBJECT_PATH, KdeService::new(Arc::clone(&harness.state)))
        .name(KDE_BUS_NAME)
        .build()
        .await
        .expect("falha ao registrar KdeService no session_bus privado");

    let login1_conn = zbus::connection::Builder::address(system_bus.address())
        .serve_at("/org/freedesktop/login1", MockLogin1Manager)
        .name("org.freedesktop.login1")
        .build()
        .await
        .expect("falha ao registrar mock org.freedesktop.login1.Manager no system_bus privado");

    // Configura vibrance inicial via D-Bus no session_bus (persiste em ColorStateStore).
    let client_conn = zbus::connection::Builder::address(session_bus.address())
        .build()
        .await
        .expect("falha ao conectar cliente D-Bus no session_bus privado");
    let kde_proxy = KdeClientProxy::new(&client_conn)
        .await
        .expect("falha ao criar proxy org.nvpanel.Kde");
    kde_proxy
        .set_vibrance("DP-1", 333)
        .await
        .expect("SetVibrance inicial deve funcionar");
    harness.vibrance.clear_set_calls();

    // Liga o watcher login1 apontando exclusivamente para o system_bus privado.
    let reapplier = Arc::new(DebouncedReapplier::for_kde(
        runtime.clone(),
        Duration::from_millis(120),
        Arc::clone(&harness.color_store),
        Arc::clone(&harness.bridge),
        Arc::clone(&harness.color),
    ));
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let watcher_handle = spawn_login1_sleep_watcher_with_address(
        runtime,
        Arc::clone(&reapplier),
        shutdown_rx,
        Some(system_bus.address().to_owned()),
    );

    // Aguarda o watcher conectar ao system_bus privado e registrar o match rule do sinal.
    let dbus_proxy = zbus::fdo::DBusProxy::new(&login1_conn)
        .await
        .expect("falha ao criar DBusProxy no system_bus privado");
    let connect_deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    loop {
        let names = dbus_proxy
            .list_names()
            .await
            .expect("ListNames no system_bus privado deve responder");
        let unique_clients = names.iter().filter(|n| n.starts_with(':')).count();
        if unique_clients >= 2 {
            break;
        }
        assert!(
            tokio::time::Instant::now() < connect_deadline,
            "watcher login1 nao conectou ao system_bus privado a tempo (clientes={unique_clients})"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    tokio::time::sleep(Duration::from_millis(150)).await;

    let iface_ref = login1_conn
        .object_server()
        .interface::<_, MockLogin1Manager>("/org/freedesktop/login1")
        .await
        .expect("interface MockLogin1Manager deve estar registrada");
    let emitter = iface_ref.signal_emitter();

    // 1. PrepareForSleep(true) nao deve disparar reaplicacao de cor.
    MockLogin1Manager::prepare_for_sleep(emitter, true)
        .await
        .expect("falha ao emitir PrepareForSleep(true)");
    tokio::time::sleep(Duration::from_millis(260)).await;
    assert!(
        harness.vibrance.set_calls().is_empty(),
        "PrepareForSleep(true) nao deveria reaplicar vibrance, obtido: {:?}",
        harness.vibrance.set_calls()
    );

    // 2. Rajada de PrepareForSleep(false) deve ser coalescida pelo debounce de 120ms.
    for _ in 0..4 {
        MockLogin1Manager::prepare_for_sleep(emitter, false)
            .await
            .expect("falha ao emitir PrepareForSleep(false)");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    let apply_deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    loop {
        if !harness.vibrance.set_calls().is_empty() {
            break;
        }
        assert!(
            tokio::time::Instant::now() < apply_deadline,
            "watcher login1 nao disparou reaplicacao apos PrepareForSleep(false)"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // Aguarda mais que o debounce para confirmar que nao houve multiplas reaplicacoes.
    tokio::time::sleep(Duration::from_millis(260)).await;
    assert_eq!(
        harness.vibrance.set_calls(),
        vec![(String::from("DP-1"), 333)],
        "rajada de PrepareForSleep(false) deve gerar exatamente uma reaplicacao debounced"
    );

    // 3. Encerramento limpo via shutdown_tx.
    shutdown_tx.send(true).expect("falha ao sinalizar shutdown");
    tokio::time::timeout(Duration::from_secs(2), watcher_handle)
        .await
        .expect("watcher login1 deve encerrar dentro do timeout")
        .expect("task do watcher nao deve entrar em panico");
    reapplier.cancel();
}
