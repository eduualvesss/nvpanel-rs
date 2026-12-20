//! Testes de integracao por subprocesso dos binarios `nvpanel-cli` e `nvpanel-run`.
//!
//! Nao escrevem em hardware real, nao acessam `~/.config`/`~/.local` e usam
//! barramentos D-Bus privados efemeros via `PrivateDbusBus`.

mod common;

use common::{resolve_workspace_bin, PrivateDbusBus};
use std::process::Command;

fn assert_no_forbidden_chars(text: &str, label: &str) {
    assert!(
        !text.contains('\u{2013}') && !text.contains('\u{2014}'),
        "travessao proibido encontrado em '{label}':\n{text}"
    );
    for ch in text.chars() {
        let is_emoji = matches!(
            ch as u32,
            0x1F300..=0x1FAFF | 0x2600..=0x27BF | 0xFE0F
        );
        assert!(
            !is_emoji,
            "emoji proibido ({ch:?}) encontrado em '{label}':\n{text}"
        );
    }
}

#[test]
fn cli_bin_help_cvt_recovery_guide_and_invalid_args() {
    let bin = resolve_workspace_bin("nvpanel-cli");

    // --help
    let help = Command::new(&bin)
        .arg("--help")
        .output()
        .expect("falha ao executar nvpanel-cli --help");
    assert_eq!(help.status.code(), Some(0));
    let help_out = String::from_utf8_lossy(&help.stdout);
    let help_err = String::from_utf8_lossy(&help.stderr);
    assert!(help_out.contains("nvpanel-cli status"));
    assert!(help_out.contains("nvpanel-cli cvt"));
    assert!(help_out.contains("nvpanel-cli recovery-guide"));
    assert!(help_err.is_empty());
    assert_no_forbidden_chars(&help_out, "nvpanel-cli --help stdout");
    assert_no_forbidden_chars(&help_err, "nvpanel-cli --help stderr");

    // cvt 1920 1080 180 (reduced padrao)
    let cvt_rb = Command::new(&bin)
        .args(["cvt", "1920", "1080", "180"])
        .output()
        .expect("falha ao executar nvpanel-cli cvt reduced");
    assert_eq!(cvt_rb.status.code(), Some(0));
    let cvt_rb_out = String::from_utf8_lossy(&cvt_rb.stdout);
    let cvt_rb_err = String::from_utf8_lossy(&cvt_rb.stderr);
    assert!(cvt_rb_out.contains("CVT-RB (reduced)"));
    assert!(cvt_rb_out.contains("1920x1080 @ 180.000 Hz"));
    assert!(cvt_rb_out.contains("Pixel Clock:"));
    assert!(cvt_rb_out.contains("Bandwidth RGB 8b:"));
    assert!(cvt_rb_err.is_empty());
    assert_no_forbidden_chars(&cvt_rb_out, "nvpanel-cli cvt reduced stdout");

    // cvt 1920 1080 180 --timing full
    let cvt_full = Command::new(&bin)
        .args(["cvt", "1920", "1080", "180", "--timing", "full"])
        .output()
        .expect("falha ao executar nvpanel-cli cvt full");
    assert_eq!(cvt_full.status.code(), Some(0));
    let cvt_full_out = String::from_utf8_lossy(&cvt_full.stdout);
    assert!(cvt_full_out.contains("CVT 1.2 (full)"));
    assert!(cvt_full_out.contains("1920x1080 @ 180.000 Hz"));
    assert_no_forbidden_chars(&cvt_full_out, "nvpanel-cli cvt full stdout");

    // recovery-guide
    let guide = Command::new(&bin)
        .arg("recovery-guide")
        .output()
        .expect("falha ao executar nvpanel-cli recovery-guide");
    assert_eq!(guide.status.code(), Some(0));
    let guide_out = String::from_utf8_lossy(&guide.stdout);
    assert!(guide_out.contains("nvpanel.safe=1"));
    assert!(!guide_out.trim().is_empty());
    assert_no_forbidden_chars(&guide_out, "nvpanel-cli recovery-guide stdout");

    // Subcomando desconhecido -> exit != 0 e mensagem em stderr
    let bad_cmd = Command::new(&bin)
        .arg("subcomando-inexistente")
        .output()
        .expect("falha ao executar nvpanel-cli com subcomando invalido");
    assert_ne!(bad_cmd.status.code(), Some(0));
    let bad_cmd_err = String::from_utf8_lossy(&bad_cmd.stderr);
    assert!(bad_cmd_err.contains("subcomando desconhecido"));
    assert_no_forbidden_chars(&bad_cmd_err, "nvpanel-cli bad subcommand stderr");

    // cvt com argumentos invalidos -> exit != 0 e mensagem em stderr
    let bad_cvt = Command::new(&bin)
        .args(["cvt", "1920", "1080"])
        .output()
        .expect("falha ao executar nvpanel-cli cvt com args insuficientes");
    assert_ne!(bad_cvt.status.code(), Some(0));
    let bad_cvt_err = String::from_utf8_lossy(&bad_cvt.stderr);
    assert!(bad_cvt_err.contains("uso: nvpanel-cli cvt"));
    assert_no_forbidden_chars(&bad_cvt_err, "nvpanel-cli bad cvt stderr");

    // recovery-guide com argumento extra invalido -> exit != 0
    let bad_guide = Command::new(&bin)
        .args(["recovery-guide", "--invalid"])
        .output()
        .expect("falha ao executar nvpanel-cli recovery-guide invalido");
    assert_ne!(bad_guide.status.code(), Some(0));
    let bad_guide_err = String::from_utf8_lossy(&bad_guide.stderr);
    assert!(bad_guide_err.contains("argumento desconhecido"));
    assert_no_forbidden_chars(&bad_guide_err, "nvpanel-cli bad recovery-guide stderr");
}

#[test]
fn cli_bin_service_unknown_prints_systemd_hint() {
    let bin = resolve_workspace_bin("nvpanel-cli");
    let sys_bus = PrivateDbusBus::start("cli-empty-sys");
    let sess_bus = PrivateDbusBus::start("cli-empty-sess");

    // org.nvpanel.Daemon ausente no system bus privado
    let status = Command::new(&bin)
        .arg("status")
        .env("DBUS_SYSTEM_BUS_ADDRESS", sys_bus.address())
        .env("DBUS_SESSION_BUS_ADDRESS", sess_bus.address())
        .output()
        .expect("falha ao executar nvpanel-cli status em bus vazio");
    assert_ne!(status.status.code(), Some(0));
    let status_err = String::from_utf8_lossy(&status.stderr);
    assert!(
        status_err.contains("systemctl status nvpanel-daemon.service"),
        "dica do daemon ausente no stderr:\n{status_err}"
    );
    assert!(
        status_err.contains("org.nvpanel.Daemon"),
        "nome do servico daemon ausente no stderr:\n{status_err}"
    );
    assert_no_forbidden_chars(&status_err, "nvpanel-cli status stderr");

    // org.nvpanel.Kde ausente no session bus privado
    let display = Command::new(&bin)
        .args(["display", "list"])
        .env("DBUS_SYSTEM_BUS_ADDRESS", sys_bus.address())
        .env("DBUS_SESSION_BUS_ADDRESS", sess_bus.address())
        .output()
        .expect("falha ao executar nvpanel-cli display list em bus vazio");
    assert_ne!(display.status.code(), Some(0));
    let display_err = String::from_utf8_lossy(&display.stderr);
    assert!(
        display_err.contains("systemctl --user status nvpanel-kde.service"),
        "dica do agente KDE ausente no stderr:\n{display_err}"
    );
    assert!(
        display_err.contains("org.nvpanel.Kde"),
        "nome do servico KDE ausente no stderr:\n{display_err}"
    );
    assert_no_forbidden_chars(&display_err, "nvpanel-cli display list stderr");
}

#[test]
fn run_bin_help_and_invalid_args() {
    let bin = resolve_workspace_bin("nvpanel-run");

    // --help e -h -> exit 0 em stdout
    for flag in ["--help", "-h"] {
        let help = Command::new(&bin)
            .arg(flag)
            .output()
            .expect("falha ao executar nvpanel-run --help");
        assert_eq!(help.status.code(), Some(0), "flag {flag} deve retornar 0");
        let help_out = String::from_utf8_lossy(&help.stdout);
        let help_err = String::from_utf8_lossy(&help.stderr);
        assert!(help_out.contains("Uso: nvpanel-run --profile <name> -- <cmd> [args...]"));
        assert!(help_err.is_empty());
        assert_no_forbidden_chars(&help_out, "nvpanel-run help stdout");
    }

    // Sem --profile -> exit 2
    let no_profile = Command::new(&bin)
        .args(["--", "true"])
        .output()
        .expect("falha ao executar nvpanel-run sem --profile");
    assert_eq!(no_profile.status.code(), Some(2));
    let err = String::from_utf8_lossy(&no_profile.stderr);
    assert!(err.contains("Uso: nvpanel-run --profile"));
    assert_no_forbidden_chars(&err, "nvpanel-run sem --profile stderr");

    // Sem -- -> exit 2
    let no_sep = Command::new(&bin)
        .args(["--profile", "gaming"])
        .output()
        .expect("falha ao executar nvpanel-run sem '--'");
    assert_eq!(no_sep.status.code(), Some(2));
    let err = String::from_utf8_lossy(&no_sep.stderr);
    assert!(err.contains("Uso: nvpanel-run --profile"));
    assert_no_forbidden_chars(&err, "nvpanel-run sem '--' stderr");

    // Sem comando apos '--' -> exit 2
    let no_cmd = Command::new(&bin)
        .args(["--profile", "gaming", "--"])
        .output()
        .expect("falha ao executar nvpanel-run sem comando");
    assert_eq!(no_cmd.status.code(), Some(2));
    let err = String::from_utf8_lossy(&no_cmd.stderr);
    assert!(err.contains("Uso: nvpanel-run --profile"));
    assert_no_forbidden_chars(&err, "nvpanel-run sem comando stderr");
}
