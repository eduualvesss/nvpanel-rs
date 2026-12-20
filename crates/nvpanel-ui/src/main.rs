//! Ponto de entrada da interface desktop `nvpanel-ui` (nunca root).

use iced::Size;
use nvpanel_ui::app::NvPanelApp;
use nvpanel_ui::ensure_not_root;
use nvpanel_ui::theme;
use std::process::ExitCode;
use tracing_subscriber::EnvFilter;

fn main() -> ExitCode {
    init_tracing();

    if let Err(msg) = ensure_not_root() {
        eprintln!("Erro: {msg}");
        return ExitCode::FAILURE;
    }

    let font_buffers = theme::load_system_fonts();
    let mut app = iced::application(NvPanelApp::title, NvPanelApp::update, NvPanelApp::view)
        .subscription(NvPanelApp::subscription)
        .theme(NvPanelApp::theme)
        .default_font(theme::font_ui())
        .window_size(Size::new(1240.0, 800.0));

    for bytes in font_buffers {
        app = app.font(bytes);
    }

    let result = app.run_with(NvPanelApp::new);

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
