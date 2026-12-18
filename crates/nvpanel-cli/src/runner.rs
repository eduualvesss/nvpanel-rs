//! Fluxo compartilhado de execucao com lease (`nvpanel-run` e `nvpanel-cli run`).

use crate::proxy::connect_daemon;
use anyhow::{bail, Context, Result};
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

/// Conecta no daemon, adquire lease do perfil salvo, executa o processo filho
/// herdando stdio, libera o lease ao encerrar e retorna o codigo de saida exato
/// do processo filho.
pub async fn execute_with_lease(args: &RunArgs) -> Result<i32> {
    let (_connection, proxy) = connect_daemon().await?;

    let mut child = Command::new(&args.command)
        .args(&args.command_args)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .spawn()
        .with_context(|| format!("falha ao iniciar comando '{}'", args.command))?;

    let child_pid = child.id().unwrap_or_else(std::process::id);

    let lease = match proxy.acquire_lease(&args.profile_name, child_pid).await {
        Ok(info) => info,
        Err(err) => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            return Err(anyhow::Error::new(err)).with_context(|| {
                format!(
                    "falha ao adquirir lease para o perfil '{}'",
                    args.profile_name
                )
            });
        }
    };

    let wait_result = child.wait().await;

    if let Err(release_err) = proxy.release_lease(&lease.lease_id).await {
        eprintln!(
            "nvpanel-run: aviso ao liberar lease '{}': {release_err}",
            lease.lease_id
        );
    }

    let status = wait_result.with_context(|| {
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
}
