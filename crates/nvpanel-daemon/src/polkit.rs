//! Autorizacao Polkit fail-closed para metodos mutaveis do `nvpanel-daemon`.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use thiserror::Error;
use tracing::{debug, warn};
use zbus::{Connection, Variant};

pub const ACTION_APPLY_PROFILE: &str = "org.nvpanel.daemon.apply-profile";
pub const ACTION_MANAGE_PROFILES: &str = "org.nvpanel.daemon.manage-profiles";
pub const ACTION_ACQUIRE_LEASE: &str = "org.nvpanel.daemon.acquire-lease";

const POLKIT_FLAG_ALLOW_USER_INTERACTION: u32 = 0x1;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum PolkitError {
    #[error("autorizacao Polkit negada para acao '{action_id}' (remetente '{sender}')")]
    Denied { action_id: String, sender: String },
    #[error("falha ao consultar autoridade Polkit (fail-closed): {0}")]
    AuthorityUnavailable(String),
    #[error("remetente D-Bus invalido ou ausente")]
    InvalidSender,
}

pub type PolkitFuture<'a> = Pin<Box<dyn Future<Output = Result<(), PolkitError>> + Send + 'a>>;

/// Interface assincrona de verificacao Polkit (injetavel para testes unitarios).
pub trait PolkitAuthorizer: Send + Sync {
    fn authorize<'a>(&'a self, sender_bus_name: &'a str, action_id: &'a str) -> PolkitFuture<'a>;
}

#[zbus::proxy(
    interface = "org.freedesktop.PolicyKit1.Authority",
    default_service = "org.freedesktop.PolicyKit1",
    default_path = "/org/freedesktop/PolicyKit1/Authority"
)]
trait PolkitAuthority {
    fn check_authorization(
        &self,
        subject: (&str, HashMap<&str, Variant<'_>>),
        action_id: &str,
        details: HashMap<&str, &str>,
        flags: u32,
        cancellation_id: &str,
    ) -> zbus::Result<(bool, bool, HashMap<String, String>)>;
}

/// Autorizador Polkit real consultando `org.freedesktop.PolicyKit1.Authority`
/// no System D-Bus em modo fail-closed.
#[derive(Clone)]
pub struct RealPolkitAuthorizer {
    connection: Connection,
}

impl RealPolkitAuthorizer {
    pub fn new(connection: Connection) -> Self {
        Self { connection }
    }
}

impl PolkitAuthorizer for RealPolkitAuthorizer {
    fn authorize<'a>(&'a self, sender_bus_name: &'a str, action_id: &'a str) -> PolkitFuture<'a> {
        Box::pin(async move {
            if sender_bus_name.trim().is_empty() {
                return Err(PolkitError::InvalidSender);
            }

            let proxy = PolkitAuthorityProxy::new(&self.connection)
                .await
                .map_err(|err| {
                    warn!("erro ao criar proxy Polkit para {action_id}: {err}");
                    PolkitError::AuthorityUnavailable(err.to_string())
                })?;

            let mut subject_details: HashMap<&str, Variant<'_>> = HashMap::new();
            subject_details.insert("name", Variant::new(sender_bus_name));

            let details: HashMap<&str, &str> = HashMap::new();

            let (is_authorized, is_challenge, _out_details) = proxy
                .check_authorization(
                    ("system-bus-name", subject_details),
                    action_id,
                    details,
                    POLKIT_FLAG_ALLOW_USER_INTERACTION,
                    "",
                )
                .await
                .map_err(|err| {
                    warn!(
                        "falha de comunicacao com polkitd para acao '{}' (remetente '{}'): {err}",
                        action_id, sender_bus_name
                    );
                    PolkitError::AuthorityUnavailable(err.to_string())
                })?;

            if is_authorized {
                debug!(
                    "Polkit autorizou acao '{}' para remetente '{}'",
                    action_id, sender_bus_name
                );
                Ok(())
            } else {
                warn!(
                    "Polkit negou acao '{}' para remetente '{}' (is_challenge={})",
                    action_id, sender_bus_name, is_challenge
                );
                Err(PolkitError::Denied {
                    action_id: action_id.to_owned(),
                    sender: sender_bus_name.to_owned(),
                })
            }
        })
    }
}
