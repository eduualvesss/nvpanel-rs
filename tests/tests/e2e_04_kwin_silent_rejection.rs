//! E2E 04: Rejeicao silenciosa do KWin 6 (exit code 0 sem aplicar modo ou ICC).
//! Sobe `nvpanel-kde` real contra `FakeKScreenDoctor` no `PATH` e verifica que
//! `ApplyMode` e `ApplyColorCalibration` falham explicitamente.

use nvpanel_core::{ColorCalibration, ColorProfileTarget};
use nvpanel_e2e::{
    connect_bus, spawn_kde_daemon, wait_for_kde_ready, FakeKScreenDoctor, KdeE2eProxy,
    KdeLaunchConfig, PrivateDbus, TempDir,
};
use std::time::Duration;

const SAMPLE_KSCREEN_JSON: &str = r#"{
  "outputs": [
    {
      "id": 1,
      "name": "DP-1",
      "enabled": true,
      "connected": true,
      "currentModeId": "1",
      "preferredModes": ["1"],
      "scale": 1.0,
      "hdr": false,
      "modes": [
        { "id": "1", "size": { "width": 1920, "height": 1080 }, "refreshRate": 60.0 },
        { "id": "2", "size": { "width": 1920, "height": 1080 }, "refreshRate": 144.0 }
      ],
      "customModes": []
    }
  ]
}"#;

const SAMPLE_KSCREEN_TEXT_SRGB: &str = "\
Output: 1 DP-1
    enabled
    connected
    Modes:  1:1920x1080@60*!  2:1920x1080@144
    Color profile source: sRGB
";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn kwin_silent_rejection_fails_apply_mode_and_color_calibration() {
    let workdir = TempDir::new("e2e04").unwrap();
    let session_bus = PrivateDbus::start_session_bus("e2e04").unwrap();

    let fake_kscreen = FakeKScreenDoctor::create(
        workdir.path(),
        SAMPLE_KSCREEN_JSON,
        SAMPLE_KSCREEN_TEXT_SRGB,
    )
    .unwrap();

    let mut kde = spawn_kde_daemon(&KdeLaunchConfig {
        session_bus_address: session_bus.address().to_owned(),
        path_env: fake_kscreen.path_env(),
        xdg_config_home: workdir.path().join("xdg-config"),
        xdg_data_home: workdir.path().join("xdg-data"),
        stderr_log_path: Some(workdir.path().join("kde.stderr.log")),
    })
    .unwrap();

    let client = connect_bus(session_bus.address()).await.unwrap();
    if let Err(err) = wait_for_kde_ready(&client, Duration::from_secs(10)).await {
        let stderr = kde.read_stderr();
        kde.kill_and_wait();
        panic!("nvpanel-kde nao ficou pronto: {err}\nstderr:\n{stderr}");
    }
    let proxy = KdeE2eProxy::new(&client).await.unwrap();

    // Caso 1: `kscreen-doctor` retorna exit 0, mas `currentModeId` permanece "1".
    fake_kscreen.clear_calls().unwrap();
    let mode_err = proxy
        .apply_mode("DP-1", "2")
        .await
        .expect_err("ApplyMode deve falhar quando KWin mantem currentModeId antigo");
    let mode_msg = mode_err.to_string();
    assert!(
        mode_msg.contains('1') && mode_msg.contains('2'),
        "mensagem de erro de ApplyMode nao reportou divergencia de modo: {mode_msg}"
    );

    let pending = proxy.get_pending_change().await.unwrap();
    assert!(
        !pending.active,
        "ApplyMode rejeitado silenciosamente nao deve deixar mudanca pendente ativa"
    );
    let outputs = proxy.list_outputs().await.unwrap();
    assert_eq!(outputs.len(), 1);
    assert_eq!(outputs[0].current_mode_id, "1");
    let mode_calls = fake_kscreen.calls();
    assert!(mode_calls.iter().any(|c| c.contains("output.DP-1.mode.2")));

    // Caso 2: `kscreen-doctor` retorna exit 0, mas `-o` mantem `Color profile source: sRGB`.
    fake_kscreen.clear_calls().unwrap();
    let cal = ColorCalibration {
        brightness_milli: 20,
        contrast_milli: 1050,
        gamma_r_milli: 1100,
        gamma_g_milli: 1000,
        gamma_b_milli: 950,
    };
    let color_err = proxy
        .apply_color_calibration("DP-1", ColorProfileTarget::Sdr, &cal)
        .await
        .expect_err(
            "ApplyColorCalibration deve falhar quando KWin mantem Color profile source: sRGB",
        );
    let color_msg = color_err.to_string();
    assert!(
        color_msg.contains("sRGB") || color_msg.contains("ICC"),
        "mensagem de erro de calibracao inesperada: {color_msg}"
    );
    let color_calls = fake_kscreen.calls();
    assert!(
        color_calls
            .iter()
            .any(|c| c.contains("output.DP-1.iccprofile.") && c.contains("colorProfileSource.ICC")),
        "esperava chamada com iccprofile e colorProfileSource.ICC, obteve: {color_calls:?}"
    );
}
