//! Fluxo compartilhado de execucao com lease (`nvpanel-run` e `nvpanel-cli run`).

use crate::kde_proxy::connect_kde;
use crate::proxy::{connect_daemon, format_dbus_error};
use anyhow::{bail, Context, Result};
use nvpanel_core::GpuProfile;
use std::future::Future;
use std::os::unix::process::ExitStatusExt;
use std::process::Stdio;
use std::time::Duration;
use tokio::process::{Child, Command};
use tokio::signal::unix::{signal, SignalKind};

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

/// Executa o ciclo completo `acquire -> apply_vibrance -> spawn/wait -> restore_vibrance -> release`.
/// Garante que `apply_vibrance` nunca e chamado se `acquire` falhar e que tanto o
/// Digital Vibrance quanto o lease sejam sempre restaurados em erro ou encerramento por sinal.
pub async fn run_with_lease_and_vibrance_lifecycle<
    FAcquire,
    FutAcquire,
    FApplyVibrance,
    FutApplyVibrance,
    FSpawnWait,
    FutSpawnWait,
    FRestoreVibrance,
    FutRestoreVibrance,
    FRelease,
    FutRelease,
>(
    profile_name: &str,
    pid: u32,
    acquire: FAcquire,
    apply_vibrance: FApplyVibrance,
    spawn_and_wait: FSpawnWait,
    restore_vibrance: FRestoreVibrance,
    release: FRelease,
) -> Result<i32>
where
    FAcquire: FnOnce(&str, u32) -> FutAcquire,
    FutAcquire: Future<Output = Result<String>>,
    FApplyVibrance: FnOnce() -> FutApplyVibrance,
    FutApplyVibrance: Future<Output = Vec<(String, i32)>>,
    FSpawnWait: FnOnce() -> FutSpawnWait,
    FutSpawnWait: Future<Output = Result<i32>>,
    FRestoreVibrance: FnOnce(Vec<(String, i32)>) -> FutRestoreVibrance,
    FutRestoreVibrance: Future<Output = ()>,
    FRelease: FnOnce(String) -> FutRelease,
    FutRelease: Future<Output = Result<()>>,
{
    let lease_id = acquire(profile_name, pid).await?;
    let saved_vibrance = apply_vibrance().await;
    let exec_result = spawn_and_wait().await;

    if !saved_vibrance.is_empty() {
        restore_vibrance(saved_vibrance).await;
    }

    if let Err(release_err) = release(lease_id.clone()).await {
        eprintln!("nvpanel-run: aviso ao liberar lease '{lease_id}': {release_err}");
    }

    exec_result
}

const CHILD_KILL_WAIT_TIMEOUT: Duration = Duration::from_secs(3);

async fn wait_child_until_exit_or_signal<F>(
    child: &mut Child,
    program: &str,
    interrupt_signal: F,
) -> Result<i32>
where
    F: Future<Output = i32>,
{
    tokio::pin!(interrupt_signal);
    tokio::select! {
        wait_res = child.wait() => {
            let status = wait_res.with_context(|| {
                format!("falha ao aguardar encerramento do comando '{program}'")
            })?;
            let exit_code = status
                .code()
                .or_else(|| status.signal().map(|sig| 128 + sig))
                .unwrap_or(1);
            Ok(exit_code)
        }
        sig_code = &mut interrupt_signal => {
            let _ = child.start_kill();
            let _ = tokio::time::timeout(CHILD_KILL_WAIT_TIMEOUT, child.wait()).await;
            Ok(sig_code)
        }
    }
}

async fn wait_termination_signal() -> i32 {
    let sigint = signal(SignalKind::interrupt()).ok();
    let sigterm = signal(SignalKind::terminate()).ok();

    match (sigint, sigterm) {
        (Some(mut si), Some(mut st)) => {
            tokio::select! {
                _ = si.recv() => 130,
                _ = st.recv() => 143,
            }
        }
        (Some(mut si), None) => {
            let _ = si.recv().await;
            130
        }
        (None, Some(mut st)) => {
            let _ = st.recv().await;
            143
        }
        (None, None) => std::future::pending::<i32>().await,
    }
}

/// Constroi o comando final aplicando `gamescope` (quando habilitado no perfil)
/// e devolve `(executavel, args_finais)`.
pub fn build_command_invocation(
    args: &RunArgs,
    profile: Option<&GpuProfile>,
) -> Result<(String, Vec<String>)> {
    if let Some(prof) = profile {
        if prof.gamescope.enabled {
            let mut gs_args = prof.gamescope.build_args()?;
            gs_args.push(String::from("--"));
            gs_args.push(args.command.clone());
            gs_args.extend(args.command_args.iter().cloned());
            return Ok((String::from("gamescope"), gs_args));
        }
    }
    Ok((args.command.clone(), args.command_args.clone()))
}

/// Conecta no daemon, adquire lease do perfil salvo ANTES de iniciar o processo filho,
/// aplica `env_3d`, `gamescope` e `vibrance_override` quando configurados no perfil,
/// executa o comando herdando stdio, libera o lease e restaura o Digital Vibrance ao encerrar.
pub async fn execute_with_lease(args: &RunArgs) -> Result<i32> {
    let (_connection, proxy) = connect_daemon().await?;
    let caller_pid = std::process::id();

    let profile = match proxy.get_profile(&args.profile_name).await {
        Ok(prof) => Some(prof),
        Err(err) => {
            eprintln!(
                "nvpanel-run: aviso: {}",
                format_dbus_error(
                    "org.nvpanel.Daemon",
                    "systemctl status nvpanel-daemon.service",
                    &format!(
                        "falha ao consultar perfil '{}' antes de iniciar (seguindo sem env_3d/gamescope/vibrance_override)",
                        args.profile_name
                    ),
                    err,
                )
            );
            None
        }
    };
    let (program, program_args) = build_command_invocation(args, profile.as_ref())?;

    let vibrance_target = profile
        .as_ref()
        .filter(|p| p.has_vibrance_override)
        .map(|p| p.vibrance_override);

    run_with_lease_and_vibrance_lifecycle(
        &args.profile_name,
        caller_pid,
        |profile_name, pid| {
            let proxy = proxy.clone();
            let profile_name = profile_name.to_owned();
            async move {
                let info = proxy
                    .acquire_lease(&profile_name, pid)
                    .await
                    .map_err(|err| {
                        format_dbus_error(
                            "org.nvpanel.Daemon",
                            "systemctl status nvpanel-daemon.service",
                            &format!("falha ao adquirir lease para o perfil '{profile_name}'"),
                            err,
                        )
                    })?;
                Ok(info.lease_id)
            }
        },
        || async move {
            match vibrance_target {
                Some(target) => apply_vibrance_override(target).await,
                None => Vec::new(),
            }
        },
        || async {
            let mut cmd = Command::new(&program);
            cmd.args(&program_args)
                .stdin(Stdio::inherit())
                .stdout(Stdio::inherit())
                .stderr(Stdio::inherit());
            if let Some(ref prof) = profile {
                for (key, value) in &prof.env_3d {
                    cmd.env(key, value);
                }
            }
            let mut child = cmd
                .spawn()
                .with_context(|| format!("falha ao iniciar comando '{program}'"))?;

            wait_child_until_exit_or_signal(&mut child, &program, wait_termination_signal()).await
        },
        |saved_vibrance| async move {
            restore_vibrance_override(&saved_vibrance).await;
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

async fn apply_vibrance_override(target_vibrance: i32) -> Vec<(String, i32)> {
    let mut previous = Vec::new();
    let (_conn, kde) = match connect_kde().await {
        Ok(pair) => pair,
        Err(err) => {
            eprintln!(
                "nvpanel-run: aviso: org.nvpanel.Kde indisponivel; ignorando vibrance_override: {err:#}"
            );
            return previous;
        }
    };
    let outputs = match kde.list_outputs().await {
        Ok(list) => list,
        Err(err) => {
            eprintln!(
                "nvpanel-run: aviso: falha ao listar saidas para aplicar vibrance_override: {err}"
            );
            return previous;
        }
    };
    for out in outputs.into_iter().filter(|o| o.connected && o.enabled) {
        let old = out.vibrance;
        match kde.set_vibrance(&out.name, target_vibrance).await {
            Ok(()) => previous.push((out.name, old)),
            Err(err) => {
                eprintln!(
                    "nvpanel-run: aviso ao aplicar vibrance_override em {}: {err}",
                    out.name
                );
            }
        }
    }
    previous
}

async fn restore_vibrance_override(previous: &[(String, i32)]) {
    let (_conn, kde) = match connect_kde().await {
        Ok(pair) => pair,
        Err(err) => {
            eprintln!(
                "nvpanel-run: aviso: org.nvpanel.Kde indisponivel ao restaurar Digital Vibrance: {err:#}"
            );
            return;
        }
    };
    for (name, old_value) in previous {
        if let Err(err) = kde.set_vibrance(name, *old_value).await {
            eprintln!("nvpanel-run: aviso ao restaurar Digital Vibrance em {name}: {err}");
        }
    }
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

    #[test]
    fn build_command_invocation_wraps_gamescope_only_when_enabled() {
        let args = RunArgs {
            profile_name: String::from("fps"),
            command: String::from("vkcube"),
            command_args: s(&["--width", "800"]),
        };

        let (prog, pargs) = build_command_invocation(&args, None).unwrap();
        assert_eq!(prog, "vkcube");
        assert_eq!(pargs, s(&["--width", "800"]));

        let mut profile = GpuProfile::stock_default();
        let (prog, pargs) = build_command_invocation(&args, Some(&profile)).unwrap();
        assert_eq!(prog, "vkcube");
        assert_eq!(pargs, s(&["--width", "800"]));

        profile.gamescope = nvpanel_core::GamescopeConfig {
            enabled: true,
            width: 1280,
            height: 1024,
            output_width: 1920,
            output_height: 1080,
            refresh_hz: 180,
            stretch: true,
        };
        let (prog, pargs) = build_command_invocation(&args, Some(&profile)).unwrap();
        assert_eq!(prog, "gamescope");
        assert_eq!(
            pargs,
            s(&[
                "-w", "1280", "-h", "1024", "-W", "1920", "-H", "1080", "-S", "stretch", "-r",
                "180", "--", "vkcube", "--width", "800"
            ])
        );
    }

    #[tokio::test]
    async fn lease_and_vibrance_lifecycle_applies_vibrance_only_after_acquire_and_always_restores()
    {
        use std::sync::{Arc, Mutex};

        // 1. Fluxo normal: acquire -> apply_vibrance -> spawn -> restore_vibrance -> release
        let events = Arc::new(Mutex::new(Vec::<&'static str>::new()));
        let e1 = Arc::clone(&events);
        let e2 = Arc::clone(&events);
        let e3 = Arc::clone(&events);
        let e4 = Arc::clone(&events);
        let e5 = Arc::clone(&events);

        let code = run_with_lease_and_vibrance_lifecycle(
            "gaming",
            1234,
            |_, _| async move {
                e1.lock().unwrap().push("acquire");
                Ok(String::from("lease-v1"))
            },
            || async move {
                e2.lock().unwrap().push("apply_vibrance");
                vec![(String::from("DP-1"), 0)]
            },
            || async move {
                e3.lock().unwrap().push("spawn_wait");
                Ok(0)
            },
            |saved| async move {
                assert_eq!(saved, vec![(String::from("DP-1"), 0)]);
                e4.lock().unwrap().push("restore_vibrance");
            },
            |id| async move {
                assert_eq!(id, "lease-v1");
                e5.lock().unwrap().push("release");
                Ok(())
            },
        )
        .await
        .unwrap();
        assert_eq!(code, 0);
        assert_eq!(
            *events.lock().unwrap(),
            vec![
                "acquire",
                "apply_vibrance",
                "spawn_wait",
                "restore_vibrance",
                "release"
            ]
        );

        // 2. Falha no acquire: vibrance nunca e mutado nem restaurado
        let denied_events = Arc::new(Mutex::new(Vec::<&'static str>::new()));
        let d1 = Arc::clone(&denied_events);
        let d2 = Arc::clone(&denied_events);
        let d3 = Arc::clone(&denied_events);
        let d4 = Arc::clone(&denied_events);
        let d5 = Arc::clone(&denied_events);

        assert!(run_with_lease_and_vibrance_lifecycle(
            "denied",
            1234,
            |_, _| async move {
                d1.lock().unwrap().push("acquire_err");
                bail!("Polkit negado")
            },
            || async move {
                d2.lock().unwrap().push("apply_vibrance");
                vec![(String::from("DP-1"), 0)]
            },
            || async move {
                d3.lock().unwrap().push("spawn_wait");
                Ok(0)
            },
            |_| async move {
                d4.lock().unwrap().push("restore_vibrance");
            },
            |_| async move {
                d5.lock().unwrap().push("release");
                Ok(())
            },
        )
        .await
        .is_err());
        assert_eq!(*denied_events.lock().unwrap(), vec!["acquire_err"]);

        // 3. Falha no spawn: vibrance e restaurado e lease e liberado
        let spawn_err_events = Arc::new(Mutex::new(Vec::<&'static str>::new()));
        let s1 = Arc::clone(&spawn_err_events);
        let s2 = Arc::clone(&spawn_err_events);
        let s3 = Arc::clone(&spawn_err_events);
        let s4 = Arc::clone(&spawn_err_events);
        let s5 = Arc::clone(&spawn_err_events);

        assert!(run_with_lease_and_vibrance_lifecycle(
            "gaming",
            1234,
            |_, _| async move {
                s1.lock().unwrap().push("acquire");
                Ok(String::from("lease-v2"))
            },
            || async move {
                s2.lock().unwrap().push("apply_vibrance");
                vec![(String::from("DP-1"), 256)]
            },
            || async move {
                s3.lock().unwrap().push("spawn_err");
                bail!("comando inexistente")
            },
            |saved| async move {
                assert_eq!(saved, vec![(String::from("DP-1"), 256)]);
                s4.lock().unwrap().push("restore_vibrance");
            },
            |_| async move {
                s5.lock().unwrap().push("release");
                Ok(())
            },
        )
        .await
        .is_err());
        assert_eq!(
            *spawn_err_events.lock().unwrap(),
            vec![
                "acquire",
                "apply_vibrance",
                "spawn_err",
                "restore_vibrance",
                "release"
            ]
        );
    }

    #[tokio::test]
    async fn wait_child_until_exit_or_signal_kills_child_and_returns_signal_code() {
        let mut child = Command::new("sleep")
            .arg("30")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("sleep deve estar disponivel no ambiente POSIX");

        let (tx, rx) = tokio::sync::oneshot::channel::<i32>();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(30)).await;
            let _ = tx.send(143);
        });

        let code =
            wait_child_until_exit_or_signal(
                &mut child,
                "sleep",
                async move { rx.await.unwrap_or(143) },
            )
            .await
            .unwrap();
        assert_eq!(code, 143);
    }
}
