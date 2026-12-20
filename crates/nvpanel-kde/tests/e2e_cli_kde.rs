#![expect(
    clippy::panic,
    reason = "integration test harness; production code denies these lints"
)]

mod common;

use common::{build_kde_harness, resolve_workspace_bin, PrivateDbusBus, TempWorkDir};
use nvpanel_core::dbus::{KDE_BUS_NAME, KDE_OBJECT_PATH};
use nvpanel_kde::dbus_service::KdeService;
use std::fs;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use tokio::process::Command;
use zbus::export::futures_core::stream::Stream;
use zbus::object_server::SignalEmitter;

struct SanityService;

#[zbus::interface(name = "org.nvpanel.Sanity")]
impl SanityService {
    async fn echo(
        &self,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
        msg: String,
    ) -> zbus::fdo::Result<String> {
        Self::broadcast(&emitter, &msg)
            .await
            .map_err(|err| zbus::fdo::Error::Failed(err.to_string()))?;
        Ok(format!("echo:{msg}"))
    }

    #[zbus(signal)]
    async fn broadcast(emitter: &SignalEmitter<'_>, payload: &str) -> zbus::Result<()>;
}

#[zbus::proxy(
    interface = "org.nvpanel.Sanity",
    default_service = "org.nvpanel.Sanity",
    default_path = "/org/nvpanel/Sanity"
)]
trait SanityClient {
    fn echo(&self, msg: &str) -> zbus::Result<String>;
    #[zbus(signal)]
    fn broadcast(&self, payload: &str) -> zbus::Result<()>;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dbus_helper_sanity_method_and_broadcast_signal() {
    let bus = PrivateDbusBus::start("sanity");

    let _server = zbus::connection::Builder::address(bus.address())
        .serve_at("/org/nvpanel/Sanity", SanityService)
        .name("org.nvpanel.Sanity")
        .build()
        .await
        .expect("falha ao registrar servico de sanidade no bus privado");

    let subscriber = zbus::connection::Builder::address(bus.address())
        .build()
        .await
        .expect("falha ao conectar subscriber no bus privado");
    let sub_proxy = SanityClientProxy::new(&subscriber)
        .await
        .expect("falha ao criar proxy subscriber");
    let mut stream = sub_proxy
        .receive_broadcast()
        .await
        .expect("falha ao assinar sinal broadcast");

    let caller = zbus::connection::Builder::address(bus.address())
        .build()
        .await
        .expect("falha ao conectar caller no bus privado");
    let caller_proxy = SanityClientProxy::new(&caller)
        .await
        .expect("falha ao criar proxy caller");

    let reply = caller_proxy
        .echo("nvpanel-ok")
        .await
        .expect("chamada echo deve responder");
    assert_eq!(reply, "echo:nvpanel-ok");

    let signal = tokio::time::timeout(
        Duration::from_secs(2),
        std::future::poll_fn(|cx| std::pin::Pin::new(&mut stream).poll_next(cx)),
    )
    .await
    .expect("timeout aguardando sinal broadcast")
    .expect("stream de sinal encerrou inesperadamente");
    let args = signal.args().expect("falha ao decodificar args do sinal");
    assert_eq!(*args.payload(), "nvpanel-ok");
}

async fn run_cli(bus_address: &str, work_dir: &std::path::Path, args: &[&str]) -> String {
    let cli_bin = resolve_workspace_bin("nvpanel-cli");
    let xdg_cfg = work_dir.join("xdg-config");
    let xdg_data = work_dir.join("xdg-data");

    let output = Command::new(&cli_bin)
        .args(args)
        .env("DBUS_SESSION_BUS_ADDRESS", bus_address)
        .env("DBUS_SYSTEM_BUS_ADDRESS", "unix:path=/nonexistent")
        .env("XDG_CONFIG_HOME", &xdg_cfg)
        .env("XDG_DATA_HOME", &xdg_data)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .output()
        .await
        .unwrap_or_else(|err| panic!("falha ao executar {}: {err}", cli_bin.display()));

    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(
        output.status.success(),
        "nvpanel-cli {:?} falhou (status={:?})\nstdout:\n{stdout}\nstderr:\n{stderr}",
        args,
        output.status.code()
    );
    stdout
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn e2e_cli_kde_display_list_vibrance_calibrate_and_reset_icc() {
    let bus = PrivateDbusBus::start("cli-kde");
    let work_dir = TempWorkDir::new("cli-kde-state");
    let harness = build_kde_harness(work_dir.path(), tokio::runtime::Handle::current());

    let _server = zbus::connection::Builder::address(bus.address())
        .serve_at(KDE_OBJECT_PATH, KdeService::new(Arc::clone(&harness.state)))
        .name(KDE_BUS_NAME)
        .build()
        .await
        .expect("falha ao registrar KdeService no bus de sessao privado");

    // 1. display list
    let list_out = run_cli(bus.address(), work_dir.path(), &["display", "list"]).await;
    assert!(list_out.contains("DP-1"), "stdout inesperado: {list_out}");
    assert!(
        list_out.contains("HDMI-A-1"),
        "stdout inesperado: {list_out}"
    );
    assert!(list_out.contains("1920x1080@180.000 Hz [atual, preferido]"));
    assert!(list_out.contains("Digital Vibrance: 0"));

    // 2. display set-vibrance DP-1 250
    let vib_out = run_cli(
        bus.address(),
        work_dir.path(),
        &["display", "set-vibrance", "DP-1", "250"],
    )
    .await;
    assert!(
        vib_out.contains("Digital Vibrance da saida DP-1 ajustado para 250."),
        "stdout inesperado: {vib_out}"
    );
    assert_eq!(
        harness.vibrance.set_calls(),
        vec![(String::from("DP-1"), 250)]
    );
    let saved = harness
        .color_store
        .load()
        .expect("estado de cor salvo deve ser legivel");
    assert_eq!(saved.vibrance.get("DP-1"), Some(&250));

    // 3. display calibrate DP-1 --target sdr --gamma 1.2
    let cal_out = run_cli(
        bus.address(),
        work_dir.path(),
        &[
            "display",
            "calibrate",
            "DP-1",
            "--target",
            "sdr",
            "--gamma",
            "1.2",
        ],
    )
    .await;
    let icc_dir = work_dir.path().join("icc");
    let expected_icc = fs::read_dir(&icc_dir)
        .expect("diretorio icc deve existir")
        .flatten()
        .map(|e| e.path())
        .find(|p| {
            let n = p.file_name().unwrap_or_default().to_string_lossy();
            n.starts_with("DP-1_sdr_") && n.ends_with(".icc")
        })
        .expect("esperava arquivo versionado DP-1_sdr_<hash8>.icc");
    assert!(
        cal_out.contains(&expected_icc.display().to_string()),
        "esperava caminho ICC privado no stdout: {cal_out}"
    );
    assert!(expected_icc.is_file(), "arquivo ICC gerado deve existir");
    assert!(
        !expected_icc.starts_with("/tmp/nvpanel"),
        "ICC de producao nunca deve usar /tmp/nvpanel"
    );

    let icc_bytes = fs::read(&expected_icc).expect("falha ao ler arquivo ICC gerado");
    assert!(icc_bytes.len() > 128);
    assert_eq!(&icc_bytes[8..12], &0x0240_0000u32.to_be_bytes());
    assert_eq!(&icc_bytes[36..40], b"acsp");

    // Garante que nenhum arquivo temporario .tmp.* sobrou apos gravacao atomica
    let leftover_tmp: Vec<_> = fs::read_dir(work_dir.path().join("icc"))
        .expect("diretorio icc deve existir")
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().contains(".tmp."))
        .collect();
    assert!(
        leftover_tmp.is_empty(),
        "arquivos temporarios residuais encontrados: {leftover_tmp:?}"
    );

    // 4. display calibrate DP-1 --target sdr --reset
    let reset_out = run_cli(
        bus.address(),
        work_dir.path(),
        &["display", "calibrate", "DP-1", "--target", "sdr", "--reset"],
    )
    .await;
    assert!(
        reset_out.contains("Calibracao de cor SDR da saida DP-1 restaurada para sRGB."),
        "stdout inesperado: {reset_out}"
    );

    // 5. display reapply-color
    harness.vibrance.clear_set_calls();
    let reapply_out = run_cli(
        bus.address(),
        work_dir.path(),
        &["display", "reapply-color"],
    )
    .await;
    assert!(
        reapply_out.contains("Digital Vibrance salvo reaplicado em 1 saida(s) conectada(s)."),
        "stdout inesperado: {reapply_out}"
    );
    assert_eq!(
        harness.vibrance.set_calls(),
        vec![(String::from("DP-1"), 250)]
    );

    // 6. display diagnostics
    let diag_out = run_cli(bus.address(), work_dir.path(), &["display", "diagnostics"]).await;
    assert!(
        diag_out.contains("kscreen disponivel:   true"),
        "stdout: {diag_out}"
    );
    assert!(
        diag_out.contains("nvkms disponivel:     true"),
        "stdout: {diag_out}"
    );
    assert!(
        diag_out.contains("nvkms ABI status:     matched_580xx"),
        "stdout: {diag_out}"
    );
    assert!(
        diag_out.contains("nvkms driver versao:  580.196.11"),
        "stdout: {diag_out}"
    );
    assert!(
        diag_out.contains("Sessao (XDG):         wayland"),
        "stdout: {diag_out}"
    );

    // Verifica todas as invocacoes enviadas ao mock KScreenRunner
    let calls = harness.runner.calls();
    let icc_str = expected_icc.display().to_string();
    assert!(calls.contains(&vec![
        format!("output.DP-1.iccprofile.{icc_str}"),
        String::from("output.DP-1.colorProfileSource.ICC"),
    ]));
    assert!(calls.contains(&vec![
        String::from("output.DP-1.iccprofile."),
        String::from("output.DP-1.colorProfileSource.sRGB"),
    ]));
}
