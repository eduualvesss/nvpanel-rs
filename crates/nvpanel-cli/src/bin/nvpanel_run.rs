//! Wrapper de execucao por jogo/aplicacao com lease automatico via D-Bus.
//!
//! Uso: `nvpanel-run --profile <name> -- <cmd> [args...]`

use nvpanel_cli::runner::{execute_with_lease, parse_run_args};

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();

    if matches!(
        args.first().map(String::as_str),
        Some("--help") | Some("-h")
    ) {
        println!("Uso: nvpanel-run --profile <name> -- <cmd> [args...]");
        return;
    }

    let parsed = match parse_run_args(&args) {
        Ok(parsed) => parsed,
        Err(err) => {
            eprintln!("nvpanel-run: {err}");
            eprintln!("Uso: nvpanel-run --profile <name> -- <cmd> [args...]");
            std::process::exit(2);
        }
    };

    match execute_with_lease(&parsed).await {
        Ok(code) => std::process::exit(code),
        Err(err) => {
            eprintln!("nvpanel-run: {err:#}");
            std::process::exit(1);
        }
    }
}
