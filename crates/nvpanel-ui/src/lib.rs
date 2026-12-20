//! Interface grafica desktop desprivilegiada (`iced 0.13`) do `nvpanel-rs`.
//! Comunica-se exclusivamente via D-Bus com `org.nvpanel.Daemon` e `org.nvpanel.Kde`.

pub mod app;
pub mod ipc;
pub mod theme;
pub mod views;

use std::fs;

/// Verifica no conteudo de `/proc/self/status` em modo fail-closed se o UID real ou
/// efetivo e `0` (root), ou se a linha `Uid:` estiver ausente ou ilegivel.
pub fn is_effective_root_status(status: &str) -> bool {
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

/// Garante que `nvpanel-ui` nunca execute com privilegios de root.
pub fn ensure_not_root() -> Result<(), String> {
    let status = fs::read_to_string("/proc/self/status")
        .map_err(|err| format!("falha ao ler /proc/self/status para verificacao de UID: {err}"))?;
    if is_effective_root_status(&status) {
        return Err(String::from(
            "nvpanel-ui nao pode ser executado como root (UID/EUID 0). Execute como usuario comum.",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod root_guard_tests {
    use super::is_effective_root_status;

    #[test]
    fn detects_real_and_effective_root_uids() {
        let full_root = "Name:\tnvpanel-ui\nState:\tR (running)\nUid:\t0\t0\t0\t0\nGid:\t0\t0\t0\t0\n";
        assert!(is_effective_root_status(full_root));

        let setuid_root = "Name:\tnvpanel-ui\nUid:\t1000\t0\t0\t0\nGid:\t1000\t1000\t1000\t1000\n";
        assert!(is_effective_root_status(setuid_root));

        let real_root_only = "Name:\tnvpanel-ui\nUid:\t0\t1000\t1000\t1000\n";
        assert!(is_effective_root_status(real_root_only));

        let normal_user =
            "Name:\tnvpanel-ui\nState:\tS (sleeping)\nUid:\t1000\t1000\t1000\t1000\nGid:\t1000\t1000\t1000\t1000\n";
        assert!(!is_effective_root_status(normal_user));
    }

    #[test]
    fn handles_empty_malformed_and_saved_only_uid_status() {
        // Fail-closed quando ausente, vazio ou malformado
        assert!(is_effective_root_status(""));
        assert!(is_effective_root_status("Name:\tnvpanel-ui\nState:\tS (sleeping)\n"));
        assert!(is_effective_root_status("Uid:\n"));
        assert!(is_effective_root_status("Uid:\t   \t\n"));
        assert!(is_effective_root_status("Uid:\tnot_a_number\talso_bad\n"));
        assert!(is_effective_root_status("Uid:\t00\t1000\t1000\t1000\n"));
        assert!(is_effective_root_status("Uid:\t1000\n"));
        assert!(is_effective_root_status("X-Uid:\t0\t0\t0\t0\n"));
        // Saved UID ou FS UID igual a 0 nao dispara falso positivo quando real e efetivo sao 1000
        assert!(!is_effective_root_status("Uid:\t1000\t1000\t0\t0\n"));
        // Prefixo diferente nao deve ser confundido com linha Uid: quando ha linha Uid: valida
        assert!(!is_effective_root_status("X-Uid:\t0\t0\t0\t0\nUid:\t1000\t1000\t1000\t1000\n"));
    }
}
