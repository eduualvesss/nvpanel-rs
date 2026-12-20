//! Proxy D-Bus para consumir `org.nvpanel.Kde` no Session D-Bus do usuario.

use anyhow::{Context, Result};
use nvpanel_core::{
    ColorCalibration, ColorProfileTarget, ColorRangeKind, ColorSpaceKind, CustomModeRequest,
    DisplayOutputInfo, KdeDiagnostics, PendingDisplayChange,
};
use zbus::Connection;

#[zbus::proxy(
    interface = "org.nvpanel.Kde",
    default_service = "org.nvpanel.Kde",
    default_path = "/org/nvpanel/Kde"
)]
pub trait Kde {
    fn list_outputs(&self) -> zbus::Result<Vec<DisplayOutputInfo>>;
    fn get_diagnostics(&self) -> zbus::Result<KdeDiagnostics>;
    fn get_pending_change(&self) -> zbus::Result<PendingDisplayChange>;
    fn add_custom_mode(&self, req: &CustomModeRequest) -> zbus::Result<()>;
    fn remove_custom_mode(&self, output_name: &str, mode_index: u32) -> zbus::Result<()>;
    fn apply_mode(&self, output_name: &str, mode_id: &str) -> zbus::Result<PendingDisplayChange>;
    fn confirm_display_change(&self, token: &str) -> zbus::Result<()>;
    fn revert_display_change(&self) -> zbus::Result<()>;
    fn set_icc_profile(
        &self,
        output_name: &str,
        target: ColorProfileTarget,
        icc_path: &str,
    ) -> zbus::Result<()>;
    fn set_vibrance(&self, output_name: &str, value: i32) -> zbus::Result<()>;
    fn apply_color_calibration(
        &self,
        output_name: &str,
        target: ColorProfileTarget,
        calibration: &ColorCalibration,
    ) -> zbus::Result<String>;
    fn reapply_saved_color(&self) -> zbus::Result<u32>;
    fn set_color_output(
        &self,
        output_name: &str,
        color_space: ColorSpaceKind,
        color_range: ColorRangeKind,
    ) -> zbus::Result<()>;
    fn get_recent_logs(&self) -> zbus::Result<Vec<(u64, String, String)>>;
}

/// Conecta no Session D-Bus e retorna a conexao junto com o `KdeProxy`.
pub async fn connect_kde() -> Result<(Connection, KdeProxy<'static>)> {
    let connection = Connection::session()
        .await
        .context("falha ao conectar no Session D-Bus")?;
    let proxy = KdeProxy::new(&connection)
        .await
        .context("falha ao criar proxy para org.nvpanel.Kde")?;
    Ok((connection, proxy))
}
