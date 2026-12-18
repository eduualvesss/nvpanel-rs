//! Ponto de entrada da interface desktop `nvpanel-ui` (nunca root).

use iced::Size;
use nvpanel_ui::app::NvPanelApp;
use nvpanel_ui::ensure_not_root;
use std::process::ExitCode;
use tracing_subscriber::EnvFilter;

fn main() -> ExitCode {
    init_tracing();

    if let Err(msg) = ensure_not_root() {
        eprintln!("Erro: {msg}");
        return ExitCode::FAILURE;
    }

    let result = iced::application(NvPanelApp::title, NvPanelApp::update, NvPanelApp::view)
        .subscription(NvPanelApp::subscription)
        .theme(NvPanelApp::theme)
        .window_size(Size::new(1120.0, 740.0))
        .run_with(NvPanelApp::new);

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("Erro ao iniciar nvpanel-ui: {err}");
            ExitCode::FAILURE
        }
    }
}

fn init_tracing() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();
}
