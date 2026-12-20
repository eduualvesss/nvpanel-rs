//! Pilar 3: validacao em subprocesso real do binario `nvpanel-daemon --reset`
//! para garantir remocao de `applying.lock` em `SERVICE_RESULT=success` e preservacao
//! em resultados anormais (`signal`, `oom-kill`, `exit-code`).

mod common;

use common::{resolve_workspace_bin, TempWorkDir};
use nvpanel_daemon::watchdog;
use std::fs;
use std::process::Command;

fn is_effective_root_status(status: &str) -> bool {
    for line in status.lines() {
        let Some(rest) = line.strip_prefix("Uid:") else {
            continue;
        };
        let mut uids = rest.split_whitespace();
        let Some(real_uid) = uids.next().and_then(|v| v.parse::<u32>().ok()) else {
            return true;
        };
        let Some(effective_uid) = uids.next().and_then(|v| v.parse::<u32>().ok()) else {
            return true;
        };
        return real_uid == 0 || effective_uid == 0;
    }
    true
}

#[test]
fn daemon_bin_reset_clears_lock_on_success_and_preserves_on_crash_service_result() {
    let status = fs::read_to_string("/proc/self/status")
        .expect("falha ao ler /proc/self/status para confirmar execucao nao-root");
    assert!(
        !is_effective_root_status(&status),
        "este teste NUNCA deve rodar como root (EUID/UID == 0)"
    );

    let daemon_bin = resolve_workspace_bin("nvpanel-daemon");
    let workdir = TempWorkDir::new("reset-subprocess");

    // 1. SERVICE_RESULT=success deve remover applying.lock
    {
        let lock_path = workdir.path().join("applying-success.lock");
        watchdog::acquire_apply_lock(&lock_path).expect("falha ao criar lock de teste");
        assert!(lock_path.is_file());

        let output = Command::new(&daemon_bin)
            .arg("--reset")
            .env("NVPANEL_TEST_LOCK_PATH", &lock_path)
            .env("NVPANEL_TEST_SKIP_HW_RESET", "1")
            .env("SERVICE_RESULT", "success")
            .output()
            .expect("falha ao executar nvpanel-daemon --reset");

        assert!(
            output.status.success(),
            "nvpanel-daemon --reset (success) falhou: status={:?} stderr={}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            !lock_path.exists(),
            "SERVICE_RESULT=success deve remover applying.lock"
        );
    }

    // 2. SERVICE_RESULT ausente (invocacao manual) tambem deve remover applying.lock
    {
        let lock_path = workdir.path().join("applying-manual.lock");
        watchdog::acquire_apply_lock(&lock_path).expect("falha ao criar lock de teste");
        assert!(lock_path.is_file());

        let output = Command::new(&daemon_bin)
            .arg("--reset")
            .env("NVPANEL_TEST_LOCK_PATH", &lock_path)
            .env("NVPANEL_TEST_SKIP_HW_RESET", "1")
            .env_remove("SERVICE_RESULT")
            .output()
            .expect("falha ao executar nvpanel-daemon --reset");

        assert!(
            output.status.success(),
            "nvpanel-daemon --reset (manual) falhou: status={:?} stderr={}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            !lock_path.exists(),
            "SERVICE_RESULT ausente deve remover applying.lock"
        );
    }

    // 3. Resultados anormais devem preservar applying.lock para acionar modo seguro
    for crash_result in ["signal", "oom-kill", "exit-code"] {
        let lock_path = workdir
            .path()
            .join(format!("applying-{crash_result}.lock"));
        watchdog::acquire_apply_lock(&lock_path).expect("falha ao criar lock de teste");
        assert!(lock_path.is_file());
        let original = fs::read_to_string(&lock_path).expect("falha ao ler lock original");

        let output = Command::new(&daemon_bin)
            .arg("--reset")
            .env("NVPANEL_TEST_LOCK_PATH", &lock_path)
            .env("NVPANEL_TEST_SKIP_HW_RESET", "1")
            .env("SERVICE_RESULT", crash_result)
            .output()
            .expect("falha ao executar nvpanel-daemon --reset");

        assert!(
            output.status.success(),
            "nvpanel-daemon --reset ({crash_result}) falhou: status={:?} stderr={}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            lock_path.is_file(),
            "SERVICE_RESULT={crash_result} deve preservar applying.lock"
        );
        assert_eq!(
            fs::read_to_string(&lock_path).expect("falha ao reler lock"),
            original,
            "conteudo de applying.lock deve permanecer intacto para SERVICE_RESULT={crash_result}"
        );
    }
}
