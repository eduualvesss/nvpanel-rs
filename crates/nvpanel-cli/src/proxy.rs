//! Proxy D-Bus para consumir `org.nvpanel.Daemon` sem privilegios de root.

use anyhow::{Context, Result};
use nvpanel_core::{GpuProfile, GpuTelemetry, LeaseInfo, SystemDiagnostics, VfPoint};
use std::collections::BTreeMap;
use zbus::Connection;

#[zbus::proxy(
    interface = "org.nvpanel.Daemon",
    default_service = "org.nvpanel.Daemon",
    default_path = "/org/nvpanel/Daemon"
)]
pub trait Daemon {
    // Metodos somente leitura
    fn get_telemetry(&self) -> zbus::Result<GpuTelemetry>;
    fn get_diagnostics(&self) -> zbus::Result<SystemDiagnostics>;
    fn get_vf_curve(&self) -> zbus::Result<Vec<VfPoint>>;
    fn list_profiles(&self) -> zbus::Result<Vec<String>>;
    fn get_profile(&self, name: &str) -> zbus::Result<GpuProfile>;
    fn get_boot_profile(&self) -> zbus::Result<GpuProfile>;
    fn list_leases(&self) -> zbus::Result<Vec<LeaseInfo>>;
    fn get_recent_logs(&self) -> zbus::Result<Vec<(u64, String, String)>>;

    // Metodos mutaveis (protegidos por Polkit no daemon)
    #[zbus(allow_interactive_auth)]
    fn apply_profile(&self, profile: &GpuProfile) -> zbus::Result<()>;

    #[zbus(allow_interactive_auth)]
    fn apply_vf_curve(&self, point_offsets_khz: BTreeMap<u8, i32>) -> zbus::Result<()>;

    #[zbus(allow_interactive_auth)]
    fn apply_saved_profile(&self, name: &str) -> zbus::Result<()>;

    #[zbus(allow_interactive_auth)]
    fn reset_to_stock(&self) -> zbus::Result<()>;

    #[zbus(allow_interactive_auth)]
    fn save_profile(&self, profile: &GpuProfile) -> zbus::Result<()>;

    #[zbus(allow_interactive_auth)]
    fn delete_profile(&self, name: &str) -> zbus::Result<()>;

    #[zbus(allow_interactive_auth)]
    fn set_boot_profile(&self, profile: &GpuProfile) -> zbus::Result<()>;

    #[zbus(allow_interactive_auth)]
    fn acquire_lease(&self, profile_name: &str, pid: u32) -> zbus::Result<LeaseInfo>;

    #[zbus(allow_interactive_auth)]
    fn release_lease(&self, lease_id: &str) -> zbus::Result<()>;
}

/// Conecta no System D-Bus e retorna a conexao (que deve permanecer viva durante
/// a duracao de leases) junto com o `DaemonProxy`.
pub async fn connect_daemon() -> Result<(Connection, DaemonProxy<'static>)> {
    let connection = Connection::system()
        .await
        .context("falha ao conectar no System D-Bus")?;
    let proxy = DaemonProxy::new(&connection)
        .await
        .context("falha ao criar proxy para org.nvpanel.Daemon")?;
    Ok((connection, proxy))
}

/// Formata erros D-Bus adicionando dica acionavel de servico systemd quando o destino
/// nao esta registrado no barramento (`ServiceUnknown` / `NameHasNoOwner`).
pub fn format_dbus_error(
    service_label: &str,
    unit_hint: &str,
    action: &str,
    err: zbus::Error,
) -> anyhow::Error {
    let raw = err.to_string();
    if raw.contains("ServiceUnknown") || raw.contains("NameHasNoOwner") {
        anyhow::anyhow!(
            "{action}: servico {service_label} indisponivel (verifique `{unit_hint}`): {raw}"
        )
    } else {
        anyhow::Error::new(err).context(action.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_dbus_error_adds_systemd_hint_for_service_unknown() {
        let err = zbus::Error::FDO(Box::new(zbus::fdo::Error::ServiceUnknown(String::from(
            "The name org.nvpanel.Daemon was not provided by any .service files",
        ))));
        let formatted = format_dbus_error(
            "org.nvpanel.Daemon",
            "systemctl status nvpanel-daemon.service",
            "falha ao consultar GetTelemetry",
            err,
        );
        let msg = format!("{formatted:#}");
        assert!(msg.contains("org.nvpanel.Daemon"));
        assert!(msg.contains("systemctl status nvpanel-daemon.service"));
    }
}
