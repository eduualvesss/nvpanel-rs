//! Fluxo compartilhado de execucao com lease (`nvpanel-run` e `nvpanel-cli run`).

use crate::proxy::{connect_daemon, format_dbus_error};
use anyhow::{bail, Context, Result};
use std::future::Future;
use std::os::unix::process::ExitStatusExt;
use std::process::Stdio;
use tokio::process::Command;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunArgs {
    pub profile_name: String,
    pub command: String,
    pub command_args: Vec<String>,
}

/// Interpreta argumentos no formato `--profile <name> -- <cmd> [args...]`.
pub fn parse_run_args(args: &[String]) -> Result<RunArgs> {
    let mut profile_name: Option<String> = None;
    let mut i = 0;

    while i < args.len() {
        match args[i].as_str() {
            "--profile" | "-p" => {
                let value = args
                    .get(i + 1)
                    .context("faltou informar o nome do perfil apos --profile")?;
                if value == "--" || value.is_empty() {
                    bail!("nome de perfil invalido apos --profile");
                }
                profile_name = Some(value.clone());
                i += 2;
            }
            "--" => {
                i += 1;
                break;
            }
            other => bail!("argumento desconhecido antes de '--': {other}"),
        }
    }

    let profile_name = profile_name
        .context("uso esperado: --profile <name> -- <cmd> [args...] (faltou --profile)")?;

    let command = args
        .get(i)
        .context("uso esperado: --profile <name> -- <cmd> [args...] (faltou o comando apos '--')")?
        .clone();
    let command_args = args[i + 1..].to_vec();

    Ok(RunArgs {
        profile_name,
        command,
        command_args,
    })
}

/// Executa o ciclo deterministico `acquire -> spawn -> wait -> release`, garantindo que
/// nenhum processo filho seja iniciado se a aquisicao de lease falhar e que o lease seja
/// liberado imediatamente caso o `spawn` falhe.
pub async fn run_with_lease_lifecycle<
    FAcquire,
    FutAcquire,
    FSpawnWait,
    FutSpawnWait,
    FRelease,
    FutRelease,
>(
    profile_name: &str,
    pid: u32,
    acquire: FAcquire,
    spawn_and_wait: FSpawnWait,
    release: FRelease,
) -> Result<i32>
where
    FAcquire: FnOnce(&str, u32) -> FutAcquire,
    FutAcquire: Future<Output = Result<String>>,
    FSpawnWait: FnOnce() -> FutSpawnWait,
    FutSpawnWait: Future<Output = Result<i32>>,
    FRelease: FnOnce(String) -> FutRelease,
    FutRelease: Future<Output = Result<()>>,
{
    let lease_id = acquire(profile_name, pid).await?;
    let exec_result = spawn_and_wait().await;

    if let Err(release_err) = release(lease_id.clone()).await {
        eprintln!("nvpanel-run: aviso ao liberar lease '{lease_id}': {release_err}");
    }

    exec_result
}

/// Conecta no daemon, adquire lease do perfil salvo ANTES de iniciar o processo filho,
/// executa o comando herdando stdio, libera o lease ao encerrar (ou em falha de spawn)
/// e retorna o codigo de saida exato do processo filho.
pub async fn execute_with_lease(args: &RunArgs) -> Result<i32> {
    let (_connection, proxy) = connect_daemon().await?;
    let caller_pid = std::process::id();

    run_with_lease_lifecycle(
        &args.profile_name,
        caller_pid,
        |profile, pid| {
            let proxy = proxy.clone();
            let profile = profile.to_owned();
            async move {
                let info = proxy.acquire_lease(&profile, pid).await.map_err(|err| {
                    format_dbus_error(
                        "org.nvpanel.Daemon",
                        "systemctl status nvpanel-daemon.service",
                        &format!("falha ao adquirir lease para o perfil '{profile}'"),
                        err,
                    )
                })?;
                Ok(info.lease_id)
            }
        },
        || async {
            let mut child = Command::new(&args.command)
                .args(&args.command_args)
                .stdin(Stdio::inherit())
                .stdout(Stdio::inherit())
                .stderr(Stdio::inherit())
                .spawn()
                .with_context(|| format!("falha ao iniciar comando '{}'", args.command))?;

            let status = child.wait().await.with_context(|| {
                format!(
                    "falha ao aguardar encerramento do comando '{}'",
                    args.command
                )
            })?;

            let exit_code = status
                .code()
                .or_else(|| status.signal().map(|sig| 128 + sig))
                .unwrap_or(1);
            Ok(exit_code)
        },
        |lease_id| {
            let proxy = proxy.clone();
            async move {
                proxy.release_lease(&lease_id).await.map_err(|err| {
                    format_dbus_error(
                        "org.nvpanel.Daemon",
                        "systemctl status nvpanel-daemon.service",
                        &format!("falha ao liberar lease '{lease_id}'"),
                        err,
                    )
                })
            }
        },
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(items: &[&str]) -> Vec<String> {
        items.iter().map(|v| (*v).to_owned()).collect()
    }

    #[test]
    fn parse_run_args_accepts_profile_and_command() {
        let parsed = parse_run_args(&s(&[
            "--profile",
            "gaming",
            "--",
            "vkcube",
            "--width",
            "800",
        ]))
        .unwrap();
        assert_eq!(parsed.profile_name, "gaming");
        assert_eq!(parsed.command, "vkcube");
        assert_eq!(parsed.command_args, s(&["--width", "800"]));
    }

    #[test]
    fn parse_run_args_rejects_missing_profile_or_command() {
        assert!(parse_run_args(&s(&["--", "vkcube"])).is_err());
        assert!(parse_run_args(&s(&["--profile", "gaming", "--"])).is_err());
        assert!(parse_run_args(&s(&["--profile", "gaming"])).is_err());
        assert!(parse_run_args(&s(&["--unknown", "x", "--", "vkcube"])).is_err());
    }

    #[tokio::test]
    async fn lease_lifecycle_acquires_before_spawn_and_releases_on_success_or_spawn_error() {
        use std::sync::{Arc, Mutex};

        // 1. Fluxo de sucesso: acquire -> spawn -> wait -> release
        let events = Arc::new(Mutex::new(Vec::<&'static str>::new()));
        let e1 = Arc::clone(&events);
        let e2 = Arc::clone(&events);
        let e3 = Arc::clone(&events);

        let code = run_with_lease_lifecycle(
            "gaming",
            1234,
            |_, _| async move {
                e1.lock().unwrap().push("acquire");
                Ok(String::from("lease-1"))
            },
            || async move {
                e2.lock().unwrap().push("spawn");
                e2.lock().unwrap().push("wait");
                Ok(42)
            },
            |id| async move {
                assert_eq!(id, "lease-1");
                e3.lock().unwrap().push("release");
                Ok(())
            },
        )
        .await
        .unwrap();
        assert_eq!(code, 42);
        assert_eq!(
            *events.lock().unwrap(),
            vec!["acquire", "spawn", "wait", "release"]
        );

        // 2. Erro no spawn: acquire -> spawn_err -> release imediato
        let events_err = Arc::new(Mutex::new(Vec::<&'static str>::new()));
        let f1 = Arc::clone(&events_err);
        let f2 = Arc::clone(&events_err);
        let f3 = Arc::clone(&events_err);

        let err = run_with_lease_lifecycle(
            "gaming",
            1234,
            |_, _| async move {
                f1.lock().unwrap().push("acquire");
                Ok(String::from("lease-2"))
            },
            || async move {
                f2.lock().unwrap().push("spawn_err");
                bail!("binario inexistente")
            },
            |id| async move {
                assert_eq!(id, "lease-2");
                f3.lock().unwrap().push("release");
                Ok(())
            },
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("binario inexistente"));
        assert_eq!(
            *events_err.lock().unwrap(),
            vec!["acquire", "spawn_err", "release"]
        );

        // 3. Erro no acquire: spawn nunca e executado
        let events_denied = Arc::new(Mutex::new(Vec::<&'static str>::new()));
        let g1 = Arc::clone(&events_denied);
        let g2 = Arc::clone(&events_denied);
        let g3 = Arc::clone(&events_denied);

        assert!(run_with_lease_lifecycle(
            "missing",
            1234,
            |_, _| async move {
                g1.lock().unwrap().push("acquire_err");
                bail!("perfil nao encontrado")
            },
            || async move {
                g2.lock().unwrap().push("spawn");
                Ok(0)
            },
            |_| async move {
                g3.lock().unwrap().push("release");
                Ok(())
            },
        )
        .await
        .is_err());
        assert_eq!(*events_denied.lock().unwrap(), vec!["acquire_err"]);
    }
}
