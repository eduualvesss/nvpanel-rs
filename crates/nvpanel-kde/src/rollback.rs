//! Gerenciador de rollback automatico de video (padrao 15 segundos).
//! Garante que qualquer troca de modo nao confirmada reverta automaticamente
//! ao modo anterior para evitar tela preta permanente.

use crate::kscreen::{KScreenBridge, KScreenError};
use nvpanel_core::PendingDisplayChange;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use thiserror::Error;
use tokio::runtime::Handle;
use tokio::sync::oneshot;
use tracing::{error, info, warn};

pub const DEFAULT_ROLLBACK_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Error)]
pub enum RollbackError {
    #[error(
        "ja existe uma mudanca de display pendente na saida '{output_name}' (token '{token}')"
    )]
    ChangeAlreadyPending { token: String, output_name: String },
    #[error("nenhuma mudanca de display pendente para confirmar ou reverter")]
    NoPendingChange,
    #[error("token de confirmacao de display invalido")]
    InvalidToken,
    #[error("falha ao reverter modo de display: {0}")]
    RevertFailed(#[from] KScreenError),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevertPlan {
    pub output_name: String,
    pub previous_mode_id: String,
}

struct ActiveTransaction {
    info: PendingDisplayChange,
    plan: RevertPlan,
    cancel_tx: oneshot::Sender<()>,
}

pub struct DisplayRollbackManager {
    bridge: Arc<KScreenBridge>,
    timeout: Duration,
    runtime: Handle,
    state: Arc<Mutex<Option<ActiveTransaction>>>,
    seq: AtomicU64,
}

impl DisplayRollbackManager {
    pub fn new(bridge: Arc<KScreenBridge>, timeout: Duration, runtime: Handle) -> Self {
        Self {
            bridge,
            timeout,
            runtime,
            state: Arc::new(Mutex::new(None)),
            seq: AtomicU64::new(1),
        }
    }

    pub fn with_default_timeout(bridge: Arc<KScreenBridge>, runtime: Handle) -> Self {
        Self::new(bridge, DEFAULT_ROLLBACK_TIMEOUT, runtime)
    }

    pub fn timeout(&self) -> Duration {
        self.timeout
    }

    pub fn pending(&self) -> PendingDisplayChange {
        let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .as_ref()
            .map(|tx| tx.info.clone())
            .unwrap_or_else(PendingDisplayChange::none)
    }

    /// Arma uma nova transacao pendente de rollback. Rejeita explicitamente
    /// caso ja exista outra transacao ativa.
    pub fn arm(
        &self,
        plan: RevertPlan,
        summary: String,
    ) -> Result<PendingDisplayChange, RollbackError> {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = guard.as_ref() {
            return Err(RollbackError::ChangeAlreadyPending {
                token: existing.info.token.clone(),
                output_name: existing.info.output_name.clone(),
            });
        }

        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        let token = format!("disp-{:x}-{seq}", now.as_nanos());

        let timeout_ceil_secs = if self.timeout.subsec_nanos() > 0 {
            self.timeout.as_secs().saturating_add(1)
        } else {
            self.timeout.as_secs()
        };
        let expires_unix_secs = now.as_secs().saturating_add(timeout_ceil_secs);

        let info = PendingDisplayChange {
            active: true,
            token: token.clone(),
            output_name: plan.output_name.clone(),
            summary,
            expires_unix_secs,
        };

        let (cancel_tx, cancel_rx) = oneshot::channel();
        *guard = Some(ActiveTransaction {
            info: info.clone(),
            plan,
            cancel_tx,
        });
        drop(guard);

        let state = Arc::clone(&self.state);
        let bridge = Arc::clone(&self.bridge);
        let timeout = self.timeout;
        let expected_token = token;

        // Usa o `Handle` Tokio injetado para permitir armar o timer a partir da
        // thread `zruntime` do zbus (onde nao existe reactor Tokio ativo).
        self.runtime.spawn(async move {
            tokio::select! {
                _ = tokio::time::sleep(timeout) => {
                    let plan_to_revert = {
                        let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
                        let matches_active = st
                            .as_ref()
                            .map(|tx| tx.info.token == expected_token)
                            .unwrap_or(false);
                        if matches_active {
                            st.take().map(|tx| tx.plan)
                        } else {
                            None
                        }
                    };

                    if let Some(plan) = plan_to_revert {
                        warn!(
                            output = %plan.output_name,
                            previous_mode_id = %plan.previous_mode_id,
                            token = %expected_token,
                            "timeout de confirmacao de display atingido; revertendo automaticamente para modo anterior"
                        );
                        if let Err(err) = bridge
                            .apply_mode(&plan.output_name, &plan.previous_mode_id)
                            .await
                        {
                            error!(
                                output = %plan.output_name,
                                previous_mode_id = %plan.previous_mode_id,
                                "falha ao reverter display automaticamente apos timeout: {err}"
                            );
                        }
                    }
                }
                _ = cancel_rx => {
                    // Transacao confirmada ou revertida manualmente.
                }
            }
        });

        Ok(info)
    }

    /// Confirma a mudanca ativa validando o token exato e cancela o timer.
    pub fn confirm(&self, token: &str) -> Result<(), RollbackError> {
        let tx = {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let Some(active) = guard.as_ref() else {
                return Err(RollbackError::NoPendingChange);
            };
            if active.info.token != token {
                return Err(RollbackError::InvalidToken);
            }
            guard.take()
        };

        if let Some(tx) = tx {
            let _ = tx.cancel_tx.send(());
            info!(
                output = %tx.info.output_name,
                token = %tx.info.token,
                "mudanca de display confirmada; rollback cancelado"
            );
        }

        Ok(())
    }

    /// Cancela o timer, reverte imediatamente ao modo anterior e limpa o estado.
    pub async fn revert_now(&self) -> Result<(), RollbackError> {
        let tx = {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            guard.take().ok_or(RollbackError::NoPendingChange)?
        };

        let _ = tx.cancel_tx.send(());
        info!(
            output = %tx.plan.output_name,
            previous_mode_id = %tx.plan.previous_mode_id,
            token = %tx.info.token,
            "revertendo mudanca de display pendente imediatamente"
        );

        self.bridge
            .apply_mode(&tx.plan.output_name, &tx.plan.previous_mode_id)
            .await?;

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kscreen::tests::MockKScreenRunner;
    use crate::kscreen::KScreenRunner;

    #[tokio::test]
    async fn automatic_rollback_reverts_previous_mode_when_timer_expires() {
        let runner = MockKScreenRunner::new("{}");
        let bridge = Arc::new(KScreenBridge::new(
            Arc::clone(&runner) as Arc<dyn KScreenRunner>
        ));
        let manager =
            DisplayRollbackManager::new(bridge, Duration::from_millis(50), Handle::current());

        assert!(!manager.pending().active);

        let pending = manager
            .arm(
                RevertPlan {
                    output_name: String::from("DP-1"),
                    previous_mode_id: String::from("2"),
                },
                String::from("saida DP-1: modo 2 -> 1"),
            )
            .unwrap();
        assert!(pending.active);
        assert!(!pending.token.is_empty());
        assert!(manager.pending().active);

        tokio::time::sleep(Duration::from_millis(140)).await;

        assert!(!manager.pending().active);
        assert_eq!(
            runner.calls(),
            vec![vec![String::from("output.DP-1.mode.2")]]
        );
    }

    #[tokio::test]
    async fn confirm_cancels_timer_and_rejects_invalid_token_and_concurrent_changes() {
        let runner = MockKScreenRunner::new("{}");
        let bridge = Arc::new(KScreenBridge::new(
            Arc::clone(&runner) as Arc<dyn KScreenRunner>
        ));
        let manager =
            DisplayRollbackManager::new(bridge, Duration::from_millis(60), Handle::current());

        let pending = manager
            .arm(
                RevertPlan {
                    output_name: String::from("DP-1"),
                    previous_mode_id: String::from("2"),
                },
                String::from("saida DP-1: modo 2 -> 1"),
            )
            .unwrap();

        // Segunda mudanca simultanea deve ser rejeitada
        assert!(matches!(
            manager.arm(
                RevertPlan {
                    output_name: String::from("DP-1"),
                    previous_mode_id: String::from("1"),
                },
                String::from("segunda mudanca"),
            ),
            Err(RollbackError::ChangeAlreadyPending { .. })
        ));

        // Token invalido nao cancela nem limpa estado pendente
        assert!(matches!(
            manager.confirm("token-errado"),
            Err(RollbackError::InvalidToken)
        ));
        assert!(manager.pending().active);

        // Token exato confirma e cancela o timer
        manager.confirm(&pending.token).unwrap();
        assert!(!manager.pending().active);

        // Confirmar novamente sem pendencia retorna NoPendingChange
        assert!(matches!(
            manager.confirm(&pending.token),
            Err(RollbackError::NoPendingChange)
        ));

        // Apos o timeout original, nenhum rollback pode ter sido disparado
        tokio::time::sleep(Duration::from_millis(130)).await;
        assert!(runner.calls().is_empty());
    }

    #[tokio::test]
    async fn revert_now_reverts_immediately_and_prevents_duplicate_timer_revert() {
        let runner = MockKScreenRunner::new("{}");
        let bridge = Arc::new(KScreenBridge::new(
            Arc::clone(&runner) as Arc<dyn KScreenRunner>
        ));
        let manager =
            DisplayRollbackManager::new(bridge, Duration::from_millis(60), Handle::current());

        assert!(matches!(
            manager.revert_now().await,
            Err(RollbackError::NoPendingChange)
        ));

        let _pending = manager
            .arm(
                RevertPlan {
                    output_name: String::from("DP-1"),
                    previous_mode_id: String::from("2"),
                },
                String::from("saida DP-1: modo 2 -> 1"),
            )
            .unwrap();

        manager.revert_now().await.unwrap();
        assert!(!manager.pending().active);
        assert_eq!(
            runner.calls(),
            vec![vec![String::from("output.DP-1.mode.2")]]
        );

        // Esperar alem do timeout nao deve disparar segundo rollback
        tokio::time::sleep(Duration::from_millis(120)).await;
        assert_eq!(runner.calls().len(), 1);
    }

    #[test]
    fn arm_rollback_from_non_tokio_thread_reverts_automatically_without_panic() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("falha ao criar runtime Tokio de teste");
        let handle = rt.handle().clone();

        let runner = MockKScreenRunner::new("{}");
        let bridge = Arc::new(KScreenBridge::new(
            Arc::clone(&runner) as Arc<dyn KScreenRunner>
        ));
        let manager = Arc::new(DisplayRollbackManager::new(
            bridge,
            Duration::from_millis(50),
            handle,
        ));

        let manager_thread = Arc::clone(&manager);
        let runner_thread = Arc::clone(&runner);

        let join_result = std::thread::spawn(move || {
            assert!(
                Handle::try_current().is_err(),
                "thread de teste nao deve ter contexto Tokio ativo"
            );

            let pending = manager_thread
                .arm(
                    RevertPlan {
                        output_name: String::from("DP-1"),
                        previous_mode_id: String::from("2"),
                    },
                    String::from("saida DP-1: modo 2 -> 1"),
                )
                .expect("arm() deve funcionar sem contexto Tokio na thread chamadora");
            assert!(pending.active);

            std::thread::sleep(Duration::from_millis(150));

            assert!(!manager_thread.pending().active);
            assert_eq!(
                runner_thread.calls(),
                vec![vec![String::from("output.DP-1.mode.2")]]
            );
        })
        .join();

        assert!(
            join_result.is_ok(),
            "thread sem contexto Tokio entrou em panico ao agendar rollback"
        );
    }

    #[tokio::test]
    async fn default_timeout_is_15_seconds_and_expiry_timestamp_is_consistent() {
        assert_eq!(DEFAULT_ROLLBACK_TIMEOUT, Duration::from_secs(15));
        let runner = MockKScreenRunner::new("{}");
        let bridge = Arc::new(KScreenBridge::new(
            Arc::clone(&runner) as Arc<dyn KScreenRunner>
        ));
        let manager = DisplayRollbackManager::with_default_timeout(bridge, Handle::current());
        assert_eq!(manager.timeout(), Duration::from_secs(15));

        let before = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let pending = manager
            .arm(
                RevertPlan {
                    output_name: String::from("DP-1"),
                    previous_mode_id: String::from("2"),
                },
                String::from("saida DP-1: modo 2 -> 1"),
            )
            .unwrap();
        let after = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();

        assert!(pending.expires_unix_secs >= before + 15);
        assert!(pending.expires_unix_secs <= after + 16);

        manager.confirm(&pending.token).unwrap();
        assert!(!manager.pending().active);
    }

    #[tokio::test]
    async fn revert_now_error_propagates_and_clears_pending_for_next_change() {
        let runner = MockKScreenRunner::new("{}");
        *runner.fail_next_write.lock().unwrap() = true;
        let bridge = Arc::new(KScreenBridge::new(
            Arc::clone(&runner) as Arc<dyn KScreenRunner>
        ));
        let manager =
            DisplayRollbackManager::new(bridge, Duration::from_secs(15), Handle::current());

        let first = manager
            .arm(
                RevertPlan {
                    output_name: String::from("DP-1"),
                    previous_mode_id: String::from("2"),
                },
                String::from("primeira mudanca"),
            )
            .unwrap();
        assert!(first.active);

        let err = manager.revert_now().await.unwrap_err();
        assert!(matches!(err, RollbackError::RevertFailed(_)));
        assert!(!manager.pending().active);

        // Estado limpo permite armar nova mudanca imediatamente apos erro de reversao
        let second = manager
            .arm(
                RevertPlan {
                    output_name: String::from("DP-1"),
                    previous_mode_id: String::from("3"),
                },
                String::from("segunda mudanca"),
            )
            .unwrap();
        assert!(second.active);
        assert_ne!(first.token, second.token);
        manager.confirm(&second.token).unwrap();
    }

    #[tokio::test]
    async fn automatic_rollback_handles_revert_error_deterministically_via_channel() {
        use crate::kscreen::{CommandOutput, KScreenFuture};

        struct ChannelFailRunner {
            reverted_tx: Mutex<Option<oneshot::Sender<Vec<String>>>>,
        }

        impl KScreenRunner for ChannelFailRunner {
            fn run<'a>(
                &'a self,
                args: &'a [String],
            ) -> KScreenFuture<'a, Result<CommandOutput, KScreenError>> {
                let args_owned = args.to_vec();
                Box::pin(async move {
                    if let Some(tx) = self.reverted_tx.lock().unwrap().take() {
                        let _ = tx.send(args_owned);
                    }
                    Ok(CommandOutput {
                        stdout: String::new(),
                        stderr: String::from("falha simulada na reversao"),
                        success: false,
                        exit_code: 1,
                    })
                })
            }

            fn is_available(&self) -> bool {
                true
            }
        }

        let (reverted_tx, reverted_rx) = oneshot::channel();
        let runner = Arc::new(ChannelFailRunner {
            reverted_tx: Mutex::new(Some(reverted_tx)),
        });
        let bridge = Arc::new(KScreenBridge::new(runner as Arc<dyn KScreenRunner>));
        let manager =
            DisplayRollbackManager::new(bridge, Duration::from_millis(40), Handle::current());

        let pending = manager
            .arm(
                RevertPlan {
                    output_name: String::from("DP-1"),
                    previous_mode_id: String::from("2"),
                },
                String::from("saida DP-1: modo 2 -> 1"),
            )
            .unwrap();
        assert!(pending.active);

        let args = tokio::time::timeout(Duration::from_secs(2), reverted_rx)
            .await
            .expect("timer de rollback automatico deve disparar")
            .expect("canal deve receber argumentos da tentativa de reversao");
        assert_eq!(args, vec![String::from("output.DP-1.mode.2")]);
        assert!(!manager.pending().active);
    }
}
