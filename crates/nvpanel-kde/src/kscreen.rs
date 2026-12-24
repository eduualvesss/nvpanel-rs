//! Ponte assincrona para `kscreen-doctor` (KDE Plasma 6 / Wayland).
//! Executa argumentos diretamente via `execve` (sem shell) e valida todas
//! as entradas antes de acionar o compositor.

use nvpanel_core::{
    validate_output_name, ColorProfileTarget, CoreError, CustomModeRequest, DisplayModeInfo,
    DisplayOutputInfo,
};
use serde::Deserialize;
use std::ffi::OsString;
use std::future::Future;
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;
use thiserror::Error;
use tokio::process::Command;
use tokio::runtime::Handle;
use tracing::warn;

pub const DEFAULT_KSCREEN_TIMEOUT: Duration = Duration::from_secs(10);

pub type KScreenFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
pub type RegularFileChecker = Arc<dyn Fn(&Path) -> bool + Send + Sync>;

#[derive(Debug, Error)]
pub enum KScreenError {
    #[error(transparent)]
    Core(#[from] CoreError),
    #[error("mode_id invalido: '{0}'")]
    InvalidModeId(String),
    #[error("caminho de perfil ICC invalido ou inseguro: '{0}'")]
    InvalidIccPath(String),
    #[error("extensao de perfil ICC invalida (esperado .icc ou .icm): '{0}'")]
    InvalidIccExtension(String),
    #[error("arquivo de perfil ICC nao encontrado ou nao e arquivo regular: '{0}'")]
    IccFileNotFound(String),
    #[error("falha ao executar kscreen-doctor: {0}")]
    SpawnFailed(String),
    #[error("tempo limite ({timeout_ms}ms) excedido ao executar {program}")]
    Timeout { program: String, timeout_ms: u64 },
    #[error("kscreen-doctor retornou codigo {exit_code}: {stderr}")]
    CommandFailed { exit_code: i32, stderr: String },
    #[error("falha ao interpretar JSON de kscreen-doctor: {0}")]
    JsonParse(String),
    #[error("falha ao verificar aplicacao de perfil ICC no KWin: {0}")]
    IccVerificationFailed(String),
    #[error("KWin rejeitou ou nao aplicou o modo solicitado: {0}")]
    ModeVerificationFailed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandOutput {
    pub stdout: String,
    pub stderr: String,
    pub success: bool,
    pub exit_code: i32,
}

/// Executor abstrato do binario `kscreen-doctor` para permitir mocks
/// deterministicos nos testes sem tocar no monitor real.
pub trait KScreenRunner: Send + Sync {
    fn run<'a>(
        &'a self,
        args: &'a [String],
    ) -> KScreenFuture<'a, Result<CommandOutput, KScreenError>>;

    fn is_available(&self) -> bool;
}

#[derive(Debug, Clone)]
pub struct RealKScreenRunner {
    program: OsString,
    runtime: Handle,
    timeout: Duration,
}

impl RealKScreenRunner {
    pub fn new(runtime: Handle) -> Self {
        Self::with_program("kscreen-doctor", runtime)
    }

    /// Cria um executor apontando para um binario customizado (ex.: wrapper fake
    /// em testes de integracao sem tocar no `kscreen-doctor` real).
    pub fn with_program(program: impl Into<OsString>, runtime: Handle) -> Self {
        Self::with_program_and_timeout(program, runtime, DEFAULT_KSCREEN_TIMEOUT)
    }

    pub fn with_program_and_timeout(
        program: impl Into<OsString>,
        runtime: Handle,
        timeout: Duration,
    ) -> Self {
        Self {
            program: program.into(),
            runtime,
            timeout: timeout.max(Duration::from_millis(1)),
        }
    }

    /// Captura o `Handle` do runtime Tokio atual (somente testes).
    #[cfg(test)]
    pub fn from_current() -> Self {
        Self::new(Handle::current())
    }

    async fn exec_command(
        &self,
        program: impl Into<OsString>,
        args: Vec<String>,
    ) -> Result<CommandOutput, KScreenError> {
        let program = program.into();
        let program_label = program.to_string_lossy().into_owned();
        let timeout = self.timeout;
        // Despacha no runtime Tokio explicito para funcionar tambem quando chamado
        // a partir da thread `zruntime` do zbus (sem reactor Tokio ativo).
        // Invoca o binario diretamente via execve, sem shell intermediario, e impoe
        // timeout com `kill_on_drop(true)` para nunca travar `apply_lock`/rollback.
        let output = self
            .runtime
            .spawn(async move {
                let mut cmd = Command::new(&program);
                cmd.args(&args).kill_on_drop(true);
                tokio::time::timeout(timeout, cmd.output()).await
            })
            .await
            .map_err(|err| {
                KScreenError::SpawnFailed(format!(
                    "task de execucao de {program_label} falhou: {err}"
                ))
            })?
            .map_err(|_| KScreenError::Timeout {
                program: program_label,
                timeout_ms: u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX),
            })?
            .map_err(|err| KScreenError::SpawnFailed(err.to_string()))?;

        Ok(CommandOutput {
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
            success: output.status.success(),
            exit_code: output.status.code().unwrap_or(-1),
        })
    }
}

impl KScreenRunner for RealKScreenRunner {
    fn run<'a>(
        &'a self,
        args: &'a [String],
    ) -> KScreenFuture<'a, Result<CommandOutput, KScreenError>> {
        let program = self.program.clone();
        let args_owned = args.to_vec();
        Box::pin(async move { self.exec_command(program, args_owned).await })
    }

    fn is_available(&self) -> bool {
        let path = Path::new(&self.program);
        if path.components().count() > 1 {
            return std::fs::metadata(path)
                .map(|meta| meta.is_file() && (meta.permissions().mode() & 0o111) != 0)
                .unwrap_or(false);
        }
        self.program
            .to_str()
            .map(find_executable_in_path)
            .unwrap_or(false)
    }
}

fn find_executable_in_path(binary_name: &str) -> bool {
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(binary_name);
        if let Ok(meta) = std::fs::metadata(&candidate) {
            if meta.is_file() && (meta.permissions().mode() & 0o111) != 0 {
                return true;
            }
        }
    }
    false
}

/// Remove sequencias de escape ANSI (CSI/OSC) emitidas pelo `kscreen-doctor`
/// antes do parse JSON ou formatacao de mensagens de erro.
pub fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();

    while let Some(ch) = chars.next() {
        if ch != '\x1b' {
            out.push(ch);
            continue;
        }

        match chars.peek().copied() {
            Some('[') => {
                // Sequencia CSI: ESC [ ... <final byte 0x40..=0x7E>
                let _ = chars.next();
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
            Some(']') => {
                // Sequencia OSC: ESC ] ... (BEL ou ST = ESC \)
                let _ = chars.next();
                while let Some(c) = chars.next() {
                    if c == '\x07' {
                        break;
                    }
                    if c == '\x1b' && chars.peek() == Some(&'\\') {
                        let _ = chars.next();
                        break;
                    }
                }
            }
            Some(_) => {
                let _ = chars.next();
            }
            None => {}
        }
    }

    out
}

pub fn validate_mode_id(mode_id: &str) -> Result<(), KScreenError> {
    if mode_id.is_empty() || mode_id.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(KScreenError::InvalidModeId(mode_id.to_owned()));
    }
    Ok(())
}

fn default_regular_file_checker() -> RegularFileChecker {
    Arc::new(|path: &Path| {
        std::fs::symlink_metadata(path)
            .map(|meta| !meta.file_type().is_symlink() && meta.is_file())
            .unwrap_or(false)
    })
}

pub struct KScreenBridge {
    runner: Arc<dyn KScreenRunner>,
    is_regular_file: RegularFileChecker,
}

impl KScreenBridge {
    pub fn new(runner: Arc<dyn KScreenRunner>) -> Self {
        Self {
            runner,
            is_regular_file: default_regular_file_checker(),
        }
    }

    pub fn with_file_checker(
        runner: Arc<dyn KScreenRunner>,
        is_regular_file: RegularFileChecker,
    ) -> Self {
        Self {
            runner,
            is_regular_file,
        }
    }

    pub fn is_available(&self) -> bool {
        self.runner.is_available()
    }

    pub async fn list_outputs(&self) -> Result<Vec<DisplayOutputInfo>, KScreenError> {
        let args = vec![String::from("--json")];
        let output = self.exec_checked(&args).await?;
        let mut outputs = parse_kscreen_outputs(&output.stdout)?;

        let needs_text_enrichment = outputs.iter().any(|o| {
            o.color_profile_source.is_empty()
                || o.hdr_color_profile_source.is_empty()
                || !o.modes.iter().any(|m| m.is_custom)
        });
        if needs_text_enrichment {
            match self.query_text_outputs().await {
                Ok(text_info) => {
                    for out in &mut outputs {
                        if let Some(extra) = text_info.iter().find(|t| t.name == out.name) {
                            if out.color_profile_source.is_empty() {
                                out.color_profile_source = extra.color_profile_source.clone();
                            }
                            if out.hdr_color_profile_source.is_empty() {
                                out.hdr_color_profile_source =
                                    extra.hdr_color_profile_source.clone();
                            }
                            if out.hdr_icc_path.is_empty() && !extra.hdr_icc_path.is_empty() {
                                out.hdr_icc_path = extra.hdr_icc_path.clone();
                            }
                            if !extra.custom_modes.is_empty() {
                                for mode in &mut out.modes {
                                    if !mode.is_custom
                                        && matches_text_custom_modes(
                                            &extra.custom_modes,
                                            mode.width,
                                            mode.height,
                                            mode.refresh_mhz,
                                        )
                                    {
                                        mode.is_custom = true;
                                    }
                                }
                            }
                        }
                    }
                }
                Err(err) => {
                    warn!("falha ao enriquecer metadados de cor via kscreen-doctor -o: {err}");
                }
            }
        }

        Ok(outputs)
    }

    pub async fn query_text_outputs(&self) -> Result<Vec<TextOutputInfo>, KScreenError> {
        let args = vec![String::from("-o")];
        let output = self.exec_checked(&args).await?;
        Ok(parse_kscreen_text_outputs(&output.stdout))
    }

    /// Rele o estado atual da saida no KWin para confirmar que o modo solicitado foi
    /// realmente aplicado (o KWin pode rejeitar o framebuffer mantendo exit code 0).
    pub async fn verify_current_mode(
        &self,
        output_name: &str,
        expected_mode_id: &str,
    ) -> Result<(), KScreenError> {
        let outputs = self.list_outputs().await?;
        let Some(output) = outputs.iter().find(|o| o.name == output_name) else {
            return Err(KScreenError::ModeVerificationFailed(format!(
                "saida '{output_name}' nao encontrada ao confirmar aplicacao do modo '{expected_mode_id}'"
            )));
        };
        if output.current_mode_id != expected_mode_id {
            let current_mode = output.modes.iter().find(|m| m.id == output.current_mode_id);
            let requested_mode = output.modes.iter().find(|m| m.id == expected_mode_id);
            let reference_mode = output
                .modes
                .iter()
                .find(|m| m.is_preferred)
                .or(current_mode);

            let current_desc = format_mode_summary(&output.current_mode_id, current_mode);
            let requested_desc = format_mode_summary(expected_mode_id, requested_mode);

            let mut msg = format!(
                "Modo rejeitado pelo compositor KWin / driver NVIDIA DRM ou fora da faixa EDID/scaler do monitor (nao e falha do aplicativo): saida '{output_name}' permaneceu no modo {current_desc} em vez de {requested_desc}"
            );
            if let Some(cmd) = gamescope_suggestion(requested_mode, reference_mode) {
                msg.push_str(&format!(
                    ". Para usar esta resolucao no Wayland, use Gamescope: {cmd}"
                ));
            }
            return Err(KScreenError::ModeVerificationFailed(msg));
        }
        Ok(())
    }

    pub async fn add_custom_mode(&self, req: &CustomModeRequest) -> Result<(), KScreenError> {
        req.validate()?;
        let arg = format!(
            "output.{}.addCustomMode.{}.{}.{}.{}",
            req.output_name,
            req.width,
            req.height,
            req.refresh_mhz,
            req.timing.as_kscreen_str()
        );
        self.exec_checked(&[arg]).await?;
        Ok(())
    }

    pub async fn remove_custom_mode(
        &self,
        output_name: &str,
        mode_index: u32,
    ) -> Result<(), KScreenError> {
        validate_output_name(output_name)?;
        let arg = format!("output.{output_name}.removeCustomMode.{mode_index}");
        self.exec_checked(&[arg]).await?;
        Ok(())
    }

    pub async fn apply_mode(&self, output_name: &str, mode_id: &str) -> Result<(), KScreenError> {
        validate_output_name(output_name)?;
        validate_mode_id(mode_id)?;
        let arg = format!("output.{output_name}.mode.{mode_id}");
        let output = self.exec_checked(&[arg]).await?;
        let stderr_clean = strip_ansi(&output.stderr);
        let stdout_clean = strip_ansi(&output.stdout);
        if stderr_clean.contains("applying config failed")
            || stdout_clean.contains("applying config failed")
            || stderr_clean.contains("driver rejected")
            || stdout_clean.contains("driver rejected")
        {
            warn!(
                output = output_name,
                mode_id = mode_id,
                stderr = stderr_clean.trim(),
                stdout = stdout_clean.trim(),
                "kscreen-doctor reportou rejeicao do driver mesmo com exit code 0"
            );
        }
        Ok(())
    }

    pub async fn set_icc_profile(
        &self,
        output_name: &str,
        target: ColorProfileTarget,
        icc_path: &str,
    ) -> Result<(), KScreenError> {
        validate_output_name(output_name)?;

        if icc_path.is_empty() {
            // No libkscreen 6.8.4 (`doctor.cpp`), `output.<SAIDA>.iccprofile.` e
            // `output.<SAIDA>.hdrIccProfile.` (com ponto final) produzem 4 segmentos
            // com ops[3] == "", limpando `iccProfilePath` / `hdrIccProfilePath` no JSON.
            // `colorProfileSource` SDR aceita sRGB/ICC/EDID; `hdrColorProfileSource`
            // aceita apenas ICC/EDID.
            let reset_args = match target {
                ColorProfileTarget::Sdr => vec![
                    format!("output.{output_name}.iccprofile."),
                    format!("output.{output_name}.colorProfileSource.sRGB"),
                ],
                ColorProfileTarget::Hdr => vec![
                    format!("output.{output_name}.hdrIccProfile."),
                    format!("output.{output_name}.hdrColorProfileSource.EDID"),
                ],
            };
            self.exec_checked(&reset_args).await?;
            self.verify_icc_state(output_name, target, "").await?;
            return Ok(());
        }

        self.validate_icc_path(icc_path)?;

        // Como `tokio::process::Command::args` executa diretamente via `execve` (sem shell),
        // `<PATH>` e passado sem aspas literais extras; as aspas exibidas em `kscreen-doctor --help`
        // servem apenas para protecao em invocacoes interativas de shell.
        let args = match target {
            ColorProfileTarget::Sdr => vec![
                format!("output.{output_name}.iccprofile.{icc_path}"),
                format!("output.{output_name}.colorProfileSource.ICC"),
            ],
            ColorProfileTarget::Hdr => vec![
                format!("output.{output_name}.hdrIccProfile.{icc_path}"),
                format!("output.{output_name}.hdrColorProfileSource.ICC"),
            ],
        };

        self.exec_checked(&args).await?;

        // Reverifica estado real no KWin; se `colorProfileSource` ainda nao virou ICC,
        // envia uma segunda chamada explicita apenas para a fonte de cor antes de falhar.
        if let Err(first_err) = self.verify_icc_state(output_name, target, icc_path).await {
            let source_retry = match target {
                ColorProfileTarget::Sdr => {
                    vec![format!("output.{output_name}.colorProfileSource.ICC")]
                }
                ColorProfileTarget::Hdr => {
                    vec![format!("output.{output_name}.hdrColorProfileSource.ICC")]
                }
            };
            self.exec_checked(&source_retry).await?;
            self.verify_icc_state(output_name, target, icc_path)
                .await
                .map_err(|_| first_err)?;
        }
        Ok(())
    }

    async fn verify_icc_state(
        &self,
        output_name: &str,
        target: ColorProfileTarget,
        expected_path: &str,
    ) -> Result<(), KScreenError> {
        let text_outputs = self.query_text_outputs().await?;
        let Some(info) = text_outputs.iter().find(|o| o.name == output_name) else {
            return Ok(());
        };

        match target {
            ColorProfileTarget::Sdr => {
                if expected_path.is_empty() {
                    if info.color_profile_source.eq_ignore_ascii_case("ICC") {
                        return Err(KScreenError::IccVerificationFailed(format!(
                            "saida '{output_name}' permaneceu em Color profile source: ICC apos reset"
                        )));
                    }
                } else if !info.color_profile_source.is_empty()
                    && !info.color_profile_source.eq_ignore_ascii_case("ICC")
                {
                    return Err(KScreenError::IccVerificationFailed(format!(
                        "saida '{output_name}' manteve Color profile source: '{}' em vez de 'ICC' (arquivo '{expected_path}')",
                        info.color_profile_source
                    )));
                } else if !info.icc_profile_path.is_empty()
                    && info.icc_profile_path != expected_path
                {
                    return Err(KScreenError::IccVerificationFailed(format!(
                        "saida '{output_name}' reportou ICC '{}' em vez de '{expected_path}'",
                        info.icc_profile_path
                    )));
                }
            }
            ColorProfileTarget::Hdr => {
                if expected_path.is_empty() {
                    if info.hdr_color_profile_source.eq_ignore_ascii_case("ICC") {
                        return Err(KScreenError::IccVerificationFailed(format!(
                            "saida '{output_name}' permaneceu em HDR Color profile source: ICC apos reset"
                        )));
                    }
                } else if !info.hdr_color_profile_source.is_empty()
                    && !info.hdr_color_profile_source.eq_ignore_ascii_case("ICC")
                {
                    return Err(KScreenError::IccVerificationFailed(format!(
                        "saida '{output_name}' manteve HDR Color profile source: '{}' em vez de 'ICC'",
                        info.hdr_color_profile_source
                    )));
                } else if !info.hdr_icc_path.is_empty() && info.hdr_icc_path != expected_path {
                    return Err(KScreenError::IccVerificationFailed(format!(
                        "saida '{output_name}' reportou HDR ICC '{}' em vez de '{expected_path}'",
                        info.hdr_icc_path
                    )));
                }
            }
        }
        Ok(())
    }

    fn validate_icc_path(&self, icc_path: &str) -> Result<(), KScreenError> {
        let path = Path::new(icc_path);
        if icc_path.trim().is_empty()
            || !path.is_absolute()
            || icc_path.contains("..")
            || icc_path.chars().any(char::is_control)
            || icc_path.contains('"')
            || icc_path.contains('\'')
            || path.components().any(|c| matches!(c, Component::ParentDir))
        {
            return Err(KScreenError::InvalidIccPath(icc_path.to_owned()));
        }

        let valid_ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("icc") || e.eq_ignore_ascii_case("icm"))
            .unwrap_or(false);
        if !valid_ext {
            return Err(KScreenError::InvalidIccExtension(icc_path.to_owned()));
        }

        if !(self.is_regular_file)(path) {
            return Err(KScreenError::IccFileNotFound(icc_path.to_owned()));
        }

        Ok(())
    }

    async fn exec_checked(&self, args: &[String]) -> Result<CommandOutput, KScreenError> {
        let output = self.runner.run(args).await?;
        if !output.success {
            let clean_err = strip_ansi(&output.stderr).trim().to_owned();
            let detail = if clean_err.is_empty() {
                strip_ansi(&output.stdout).trim().to_owned()
            } else {
                clean_err
            };
            return Err(KScreenError::CommandFailed {
                exit_code: output.exit_code,
                stderr: detail,
            });
        }
        Ok(output)
    }
}

fn format_mode_summary(mode_id: &str, mode: Option<&DisplayModeInfo>) -> String {
    match mode {
        Some(m) => {
            let tag = if m.is_custom { ", custom" } else { "" };
            format!(
                "'{mode_id}' ({}x{}@{:.3} Hz{tag})",
                m.width,
                m.height,
                f64::from(m.refresh_mhz) / 1000.0
            )
        }
        None => format!("'{mode_id}'"),
    }
}

fn gamescope_suggestion(
    requested: Option<&DisplayModeInfo>,
    reference: Option<&DisplayModeInfo>,
) -> Option<String> {
    let req = requested?;
    let is_smaller = reference
        .map(|r| req.width < r.width || req.height < r.height)
        .unwrap_or(false);
    if !req.is_custom && !is_smaller {
        return None;
    }
    let (nat_w, nat_h) = reference
        .map(|r| (r.width, r.height))
        .filter(|(w, h)| *w > 0 && *h > 0)
        .unwrap_or((req.width, req.height));
    let hz_rounded = (f64::from(req.refresh_mhz) / 1000.0).round();
    let hz = if hz_rounded.is_finite() && hz_rounded >= 1.0 {
        hz_rounded.min(f64::from(u32::MAX)) as u32
    } else {
        60
    };
    Some(format!(
        "gamescope -w {} -h {} -W {nat_w} -H {nat_h} -S stretch -r {hz} -- %command%",
        req.width, req.height
    ))
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TextCustomMode {
    pub width: u32,
    pub height: u32,
    pub refresh_mhz: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TextOutputInfo {
    pub name: String,
    pub current_mode_id: String,
    pub icc_profile_path: String,
    pub color_profile_source: String,
    pub hdr_icc_path: String,
    pub hdr_color_profile_source: String,
    pub custom_modes: Vec<TextCustomMode>,
}

fn parse_text_custom_mode_line(line: &str) -> Option<TextCustomMode> {
    let (idx_str, spec) = line.split_once(':')?;
    let _idx: u32 = idx_str.trim().parse().ok()?;
    let (res, hz_str) = spec.trim().split_once('@')?;
    let (w_str, h_str) = res.split_once('x')?;
    let width: u32 = w_str.parse().ok()?;
    let height: u32 = h_str.parse().ok()?;
    let hz: f64 = hz_str.parse().ok()?;
    if !hz.is_finite() || hz < 0.0 {
        return None;
    }
    let refresh_mhz = (hz * 1000.0).round().clamp(0.0, f64::from(u32::MAX)) as u32;
    Some(TextCustomMode {
        width,
        height,
        refresh_mhz,
    })
}

fn matches_text_custom_modes(
    custom_modes: &[TextCustomMode],
    width: u32,
    height: u32,
    refresh_mhz: u32,
) -> bool {
    custom_modes.iter().any(|entry| {
        // `kscreen-doctor -o` arredonda Hz para 2 casas decimais (erro max <= 5 mHz).
        entry.width == width
            && entry.height == height
            && entry.refresh_mhz.abs_diff(refresh_mhz) <= 6
    })
}

/// Interpreta a saida textual de `kscreen-doctor -o` para capturar campos omitidos
/// por `kscreen-doctor --json` (como `Color profile source`, `HDR Color profile source`
/// e a lista `Custom modes`).
pub fn parse_kscreen_text_outputs(raw_stdout: &str) -> Vec<TextOutputInfo> {
    let cleaned = strip_ansi(raw_stdout);
    let mut outputs: Vec<TextOutputInfo> = Vec::new();
    let mut current: Option<TextOutputInfo> = None;
    let mut in_custom_modes = false;

    for raw_line in cleaned.lines() {
        let line = raw_line.trim();
        if let Some(rest) = line.strip_prefix("Output:") {
            if let Some(prev) = current.take() {
                outputs.push(prev);
            }
            in_custom_modes = false;
            let mut parts = rest.split_whitespace();
            let _id = parts.next();
            if let Some(name) = parts.next() {
                current = Some(TextOutputInfo {
                    name: name.to_owned(),
                    ..TextOutputInfo::default()
                });
            }
            continue;
        }

        let Some(info) = current.as_mut() else {
            continue;
        };

        if in_custom_modes {
            if let Some(custom) = parse_text_custom_mode_line(line) {
                info.custom_modes.push(custom);
                continue;
            }
            in_custom_modes = false;
        }

        if line == "Custom modes:" {
            in_custom_modes = true;
        } else if let Some(val) = line.strip_prefix("ICC profile:") {
            info.icc_profile_path = val.trim().to_owned();
        } else if let Some(val) = line.strip_prefix("Color profile source:") {
            info.color_profile_source = val.trim().to_owned();
        } else if let Some(val) = line.strip_prefix("HDR ICC profile:") {
            info.hdr_icc_path = val.trim().to_owned();
        } else if let Some(val) = line.strip_prefix("HDR color profile source:") {
            info.hdr_color_profile_source = val.trim().to_owned();
        } else if let Some(modes_rest) = line.strip_prefix("Modes:") {
            for token in modes_rest.split_whitespace() {
                if token.ends_with('*') {
                    if let Some((mode_id, _)) = token.split_once(':') {
                        info.current_mode_id = mode_id.to_owned();
                    }
                }
            }
        }
    }

    if let Some(last) = current {
        outputs.push(last);
    }
    outputs
}

#[derive(Debug, Deserialize)]
struct RawKScreenDoc {
    #[serde(default)]
    outputs: Vec<RawOutput>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawOutput {
    #[serde(default)]
    id: u32,
    #[serde(default)]
    name: String,
    #[serde(default)]
    enabled: bool,
    #[serde(default)]
    connected: bool,
    #[serde(default)]
    current_mode_id: Option<String>,
    #[serde(default)]
    preferred_modes: Vec<String>,
    #[serde(default)]
    scale: Option<f64>,
    #[serde(default)]
    hdr: bool,
    #[serde(default)]
    icc_profile_path: Option<String>,
    #[serde(default, alias = "hdrIccProfile")]
    hdr_icc_profile_path: Option<String>,
    #[serde(default)]
    color_profile_source: Option<String>,
    #[serde(default)]
    hdr_color_profile_source: Option<String>,
    #[serde(default)]
    modes: Vec<RawMode>,
    #[serde(default)]
    custom_modes: Vec<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawMode {
    #[serde(default)]
    id: String,
    #[serde(default)]
    size: RawSize,
    #[serde(default)]
    refresh_rate: f64,
    #[serde(default, alias = "custom")]
    is_custom: bool,
}

#[derive(Debug, Default, Deserialize)]
struct RawSize {
    #[serde(default)]
    width: u32,
    #[serde(default)]
    height: u32,
}

fn parse_kscreen_outputs(raw_stdout: &str) -> Result<Vec<DisplayOutputInfo>, KScreenError> {
    let cleaned = strip_ansi(raw_stdout);
    let trimmed = cleaned.trim();
    let doc: RawKScreenDoc =
        serde_json::from_str(trimmed).map_err(|err| KScreenError::JsonParse(err.to_string()))?;

    let mut outputs = Vec::with_capacity(doc.outputs.len());
    for raw in doc.outputs {
        let current_mode_id = raw.current_mode_id.unwrap_or_default();
        let scale = raw.scale.unwrap_or(1.0);
        let scale_percent = if scale.is_finite() && scale >= 0.0 {
            (scale * 100.0).round().clamp(0.0, f64::from(u32::MAX)) as u32
        } else {
            100
        };

        let modes = raw
            .modes
            .into_iter()
            .map(|mode| {
                let refresh_mhz = if mode.refresh_rate.is_finite() && mode.refresh_rate >= 0.0 {
                    (mode.refresh_rate * 1000.0)
                        .round()
                        .clamp(0.0, f64::from(u32::MAX)) as u32
                } else {
                    0
                };
                let is_current = !current_mode_id.is_empty() && mode.id == current_mode_id;
                let is_preferred = raw.preferred_modes.iter().any(|pref| pref == &mode.id);
                let is_custom = mode.is_custom
                    || matches_custom_mode_list(
                        &raw.custom_modes,
                        &mode.id,
                        mode.size.width,
                        mode.size.height,
                        refresh_mhz,
                    );

                DisplayModeInfo {
                    id: mode.id,
                    width: mode.size.width,
                    height: mode.size.height,
                    refresh_mhz,
                    is_current,
                    is_preferred,
                    is_custom,
                }
            })
            .collect();

        outputs.push(DisplayOutputInfo {
            id: raw.id,
            name: raw.name,
            enabled: raw.enabled,
            connected: raw.connected,
            current_mode_id,
            scale_percent,
            hdr_enabled: raw.hdr,
            sdr_icc_path: raw.icc_profile_path.unwrap_or_default(),
            hdr_icc_path: raw.hdr_icc_profile_path.unwrap_or_default(),
            color_profile_source: raw.color_profile_source.unwrap_or_default(),
            hdr_color_profile_source: raw.hdr_color_profile_source.unwrap_or_default(),
            color_space: nvpanel_core::ColorSpaceKind::Unknown,
            color_range: nvpanel_core::ColorRangeKind::Unknown,
            vibrance: 0,
            modes,
        });
    }

    Ok(outputs)
}

fn matches_custom_mode_list(
    custom_modes: &[serde_json::Value],
    mode_id: &str,
    width: u32,
    height: u32,
    refresh_mhz: u32,
) -> bool {
    custom_modes.iter().any(|entry| {
        if let Some(id) = entry.as_str() {
            return id == mode_id;
        }
        if let Some(obj) = entry.as_object() {
            if let Some(id) = obj.get("id").and_then(|v| v.as_str()) {
                if id == mode_id {
                    return true;
                }
            }
            let w = obj
                .get("size")
                .and_then(|s| s.get("width"))
                .and_then(|v| v.as_u64())
                .or_else(|| obj.get("width").and_then(|v| v.as_u64()));
            let h = obj
                .get("size")
                .and_then(|s| s.get("height"))
                .and_then(|v| v.as_u64())
                .or_else(|| obj.get("height").and_then(|v| v.as_u64()));
            let hz = obj.get("refreshRate").and_then(|v| v.as_f64());
            if let (Some(w), Some(h), Some(hz)) = (w, h, hz) {
                let entry_mhz = (hz * 1000.0).round().clamp(0.0, f64::from(u32::MAX)) as u32;
                return w == u64::from(width)
                    && h == u64::from(height)
                    && entry_mhz.abs_diff(refresh_mhz) <= 2;
            }
        }
        false
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use nvpanel_core::TimingStandard;
    use std::collections::HashSet;
    use std::sync::Mutex;

    pub(crate) struct MockKScreenRunner {
        pub(crate) available: bool,
        pub(crate) json_stdout: Mutex<String>,
        pub(crate) text_stdout: Mutex<String>,
        pub(crate) recorded_calls: Mutex<Vec<Vec<String>>>,
        pub(crate) fail_next_write: Mutex<bool>,
    }

    impl MockKScreenRunner {
        pub(crate) fn new(json_stdout: impl Into<String>) -> Arc<Self> {
            Arc::new(Self {
                available: true,
                json_stdout: Mutex::new(json_stdout.into()),
                text_stdout: Mutex::new(String::new()),
                recorded_calls: Mutex::new(Vec::new()),
                fail_next_write: Mutex::new(false),
            })
        }

        pub(crate) fn calls(&self) -> Vec<Vec<String>> {
            self.recorded_calls.lock().unwrap().clone()
        }
    }

    impl KScreenRunner for MockKScreenRunner {
        fn run<'a>(
            &'a self,
            args: &'a [String],
        ) -> KScreenFuture<'a, Result<CommandOutput, KScreenError>> {
            let args_owned = args.to_vec();
            Box::pin(async move {
                self.recorded_calls.lock().unwrap().push(args_owned.clone());

                if args_owned.len() == 1 && args_owned[0] == "--json" {
                    let stdout = self.json_stdout.lock().unwrap().clone();
                    return Ok(CommandOutput {
                        stdout,
                        stderr: String::new(),
                        success: true,
                        exit_code: 0,
                    });
                }

                if args_owned.len() == 1 && args_owned[0] == "-o" {
                    let stdout = self.text_stdout.lock().unwrap().clone();
                    return Ok(CommandOutput {
                        stdout,
                        stderr: String::new(),
                        success: true,
                        exit_code: 0,
                    });
                }

                let mut fail = self.fail_next_write.lock().unwrap();
                if *fail {
                    *fail = false;
                    return Ok(CommandOutput {
                        stdout: String::new(),
                        stderr: String::from("\x1b[31mfailed to apply output config\x1b[0m"),
                        success: false,
                        exit_code: 1,
                    });
                }

                // Simula transicao real de currentModeId no KWin ao aplicar modo.
                if args_owned.len() == 1 {
                    if let Some(rest) = args_owned[0].strip_prefix("output.") {
                        if let Some((_out, mode_id)) = rest.split_once(".mode.") {
                            let mut json = self.json_stdout.lock().unwrap();
                            if let Some(pos) = json.find("\"currentModeId\": \"") {
                                let start = pos + "\"currentModeId\": \"".len();
                                if let Some(end_rel) = json[start..].find('"') {
                                    json.replace_range(start..start + end_rel, mode_id);
                                }
                            }
                        }
                    }
                }

                Ok(CommandOutput {
                    stdout: String::new(),
                    stderr: String::new(),
                    success: true,
                    exit_code: 0,
                })
            })
        }

        fn is_available(&self) -> bool {
            self.available
        }
    }

    pub(crate) fn sample_plasma6_json_with_ansi() -> String {
        String::from(
            "\x1b[32m{\n\
            \"outputs\": [\n\
                {\n\
                    \"id\": 1,\n\
                    \"name\": \"DP-1\",\n\
                    \"enabled\": true,\n\
                    \"connected\": true,\n\
                    \"currentModeId\": \"2\",\n\
                    \"preferredModes\": [\"1\"],\n\
                    \"scale\": 1.25,\n\
                    \"hdr\": true,\n\
                    \"iccProfilePath\": \"/home/user/sdr.icc\",\n\
                    \"hdrIccProfilePath\": \"/home/user/hdr.icm\",\n\
                    \"modes\": [\n\
                        {\n\
                            \"id\": \"1\",\n\
                            \"name\": \"1920x1080@60\",\n\
                            \"refreshRate\": 59.94300079345703,\n\
                            \"size\": { \"width\": 1920, \"height\": 1080 }\n\
                        },\n\
                        {\n\
                            \"id\": \"2\",\n\
                            \"name\": \"1920x1080@180\",\n\
                            \"refreshRate\": 180.0030059814453,\n\
                            \"size\": { \"width\": 1920, \"height\": 1080 }\n\
                        },\n\
                        {\n\
                            \"id\": \"99\",\n\
                            \"name\": \"1920x1080@144\",\n\
                            \"refreshRate\": 144,\n\
                            \"size\": { \"width\": 1920, \"height\": 1080 },\n\
                            \"custom\": true\n\
                        }\n\
                    ]\n\
                },\n\
                {\n\
                    \"id\": 2,\n\
                    \"name\": \"HDMI-A-1\",\n\
                    \"enabled\": false,\n\
                    \"connected\": false,\n\
                    \"currentModeId\": null,\n\
                    \"scale\": null,\n\
                    \"hdr\": false,\n\
                    \"iccProfilePath\": null,\n\
                    \"modes\": []\n\
                }\n\
            ]\n\
            }\x1b[0m\n",
        )
    }

    #[tokio::test]
    async fn list_outputs_strips_ansi_and_converts_refresh_rate_to_mhz() {
        let runner = MockKScreenRunner::new(sample_plasma6_json_with_ansi());
        let bridge = KScreenBridge::new(Arc::clone(&runner) as Arc<dyn KScreenRunner>);

        let outputs = bridge.list_outputs().await.unwrap();
        assert_eq!(outputs.len(), 2);

        let dp1 = &outputs[0];
        assert_eq!(dp1.id, 1);
        assert_eq!(dp1.name, "DP-1");
        assert!(dp1.enabled);
        assert!(dp1.connected);
        assert_eq!(dp1.current_mode_id, "2");
        assert_eq!(dp1.scale_percent, 125);
        assert!(dp1.hdr_enabled);
        assert_eq!(dp1.sdr_icc_path, "/home/user/sdr.icc");
        assert_eq!(dp1.hdr_icc_path, "/home/user/hdr.icm");
        assert_eq!(dp1.vibrance, 0);
        assert_eq!(dp1.modes.len(), 3);

        assert_eq!(dp1.modes[0].id, "1");
        assert_eq!(dp1.modes[0].width, 1920);
        assert_eq!(dp1.modes[0].height, 1080);
        assert_eq!(dp1.modes[0].refresh_mhz, 59_943);
        assert!(!dp1.modes[0].is_current);
        assert!(dp1.modes[0].is_preferred);
        assert!(!dp1.modes[0].is_custom);

        assert_eq!(dp1.modes[1].id, "2");
        assert_eq!(dp1.modes[1].refresh_mhz, 180_003);
        assert!(dp1.modes[1].is_current);
        assert!(!dp1.modes[1].is_preferred);
        assert!(!dp1.modes[1].is_custom);

        assert_eq!(dp1.modes[2].id, "99");
        assert_eq!(dp1.modes[2].refresh_mhz, 144_000);
        assert!(!dp1.modes[2].is_current);
        assert!(dp1.modes[2].is_custom);

        let hdmi = &outputs[1];
        assert_eq!(hdmi.name, "HDMI-A-1");
        assert!(!hdmi.enabled);
        assert!(!hdmi.connected);
        assert_eq!(hdmi.current_mode_id, "");
        assert_eq!(hdmi.scale_percent, 100);
        assert_eq!(hdmi.sdr_icc_path, "");
        assert_eq!(hdmi.hdr_icc_path, "");

        assert_eq!(
            runner.calls(),
            vec![vec![String::from("--json")], vec![String::from("-o")]]
        );
    }

    #[tokio::test]
    async fn generates_exact_kscreen_cli_arguments_for_modes_and_icc() {
        let runner = MockKScreenRunner::new("{}");
        let valid_files: HashSet<String> = [
            String::from("/home/user/colors/monitor.icc"),
            String::from("/home/user/colors/monitor_hdr.ICM"),
        ]
        .into_iter()
        .collect();
        let checker: RegularFileChecker =
            Arc::new(move |p: &Path| valid_files.contains(&p.to_string_lossy().into_owned()));

        let bridge = KScreenBridge::with_file_checker(
            Arc::clone(&runner) as Arc<dyn KScreenRunner>,
            checker,
        );

        bridge
            .add_custom_mode(&CustomModeRequest {
                output_name: String::from("DP-1"),
                width: 1920,
                height: 1080,
                refresh_mhz: 180_000,
                timing: TimingStandard::Reduced,
            })
            .await
            .unwrap();

        bridge
            .add_custom_mode(&CustomModeRequest {
                output_name: String::from("HDMI-A-1"),
                width: 2560,
                height: 1440,
                refresh_mhz: 144_000,
                timing: TimingStandard::Full,
            })
            .await
            .unwrap();

        bridge.remove_custom_mode("DP-1", 0).await.unwrap();
        bridge.apply_mode("DP-1", "2").await.unwrap();

        bridge
            .set_icc_profile(
                "DP-1",
                ColorProfileTarget::Sdr,
                "/home/user/colors/monitor.icc",
            )
            .await
            .unwrap();
        bridge
            .set_icc_profile(
                "DP-1",
                ColorProfileTarget::Hdr,
                "/home/user/colors/monitor_hdr.ICM",
            )
            .await
            .unwrap();
        bridge
            .set_icc_profile("DP-1", ColorProfileTarget::Sdr, "")
            .await
            .unwrap();
        bridge
            .set_icc_profile("DP-1", ColorProfileTarget::Hdr, "")
            .await
            .unwrap();

        assert_eq!(
            runner.calls(),
            vec![
                vec!["output.DP-1.addCustomMode.1920.1080.180000.reduced"],
                vec!["output.HDMI-A-1.addCustomMode.2560.1440.144000.full"],
                vec!["output.DP-1.removeCustomMode.0"],
                vec!["output.DP-1.mode.2"],
                vec![
                    "output.DP-1.iccprofile./home/user/colors/monitor.icc",
                    "output.DP-1.colorProfileSource.ICC",
                ],
                vec!["-o"],
                vec![
                    "output.DP-1.hdrIccProfile./home/user/colors/monitor_hdr.ICM",
                    "output.DP-1.hdrColorProfileSource.ICC",
                ],
                vec!["-o"],
                vec![
                    "output.DP-1.iccprofile.",
                    "output.DP-1.colorProfileSource.sRGB",
                ],
                vec!["-o"],
                vec![
                    "output.DP-1.hdrIccProfile.",
                    "output.DP-1.hdrColorProfileSource.EDID",
                ],
                vec!["-o"],
            ]
        );
    }

    #[tokio::test]
    async fn reset_icc_clears_profile_path_and_resets_source_in_single_invocation() {
        let runner = MockKScreenRunner::new("{}");
        let valid_files: HashSet<String> = [
            String::from("/tmp/cal_sdr.icc"),
            String::from("/tmp/cal_hdr.icm"),
        ]
        .into_iter()
        .collect();
        let checker: RegularFileChecker =
            Arc::new(move |p: &Path| valid_files.contains(&p.to_string_lossy().into_owned()));
        let bridge = KScreenBridge::with_file_checker(
            Arc::clone(&runner) as Arc<dyn KScreenRunner>,
            checker,
        );

        bridge
            .set_icc_profile("DP-1", ColorProfileTarget::Sdr, "")
            .await
            .unwrap();
        bridge
            .set_icc_profile("DP-1", ColorProfileTarget::Hdr, "")
            .await
            .unwrap();
        bridge
            .set_icc_profile("DP-1", ColorProfileTarget::Sdr, "/tmp/cal_sdr.icc")
            .await
            .unwrap();
        bridge
            .set_icc_profile("DP-1", ColorProfileTarget::Hdr, "/tmp/cal_hdr.icm")
            .await
            .unwrap();

        let calls = runner.calls();
        assert_eq!(calls.len(), 8);
        // Reset SDR limpa iccprofile e restaura colorProfileSource na mesma invocacao execve
        assert_eq!(
            calls[0],
            vec![
                String::from("output.DP-1.iccprofile."),
                String::from("output.DP-1.colorProfileSource.sRGB"),
            ]
        );
        assert_eq!(calls[1], vec![String::from("-o")]);
        // Reset HDR limpa hdrIccProfile e restaura hdrColorProfileSource.EDID na mesma invocacao
        assert_eq!(
            calls[2],
            vec![
                String::from("output.DP-1.hdrIccProfile."),
                String::from("output.DP-1.hdrColorProfileSource.EDID"),
            ]
        );
        assert_eq!(calls[3], vec![String::from("-o")]);
        // Fluxo de aplicacao de arquivo .icc/.icm segue intacto
        assert_eq!(
            calls[4],
            vec![
                String::from("output.DP-1.iccprofile./tmp/cal_sdr.icc"),
                String::from("output.DP-1.colorProfileSource.ICC"),
            ]
        );
        assert_eq!(calls[5], vec![String::from("-o")]);
        assert_eq!(
            calls[6],
            vec![
                String::from("output.DP-1.hdrIccProfile./tmp/cal_hdr.icm"),
                String::from("output.DP-1.hdrColorProfileSource.ICC"),
            ]
        );
        assert_eq!(calls[7], vec![String::from("-o")]);
    }

    #[tokio::test]
    async fn rejects_path_traversal_invalid_extensions_and_malformed_outputs_before_exec() {
        let runner = MockKScreenRunner::new("{}");
        let existing_files: HashSet<String> = [
            String::from("/valid/profile.icc"),
            String::from("/valid/notes.txt"),
        ]
        .into_iter()
        .collect();
        let checker: RegularFileChecker =
            Arc::new(move |p: &Path| existing_files.contains(&p.to_string_lossy().into_owned()));

        let bridge = KScreenBridge::with_file_checker(
            Arc::clone(&runner) as Arc<dyn KScreenRunner>,
            checker,
        );

        // Path traversal, caminhos relativos e caracteres proibidos
        for unsafe_path in [
            "../profile.icc",
            "profile.icc",
            "./profile.icc",
            "subdir/profile.icc",
            "/valid/../etc/profile.icc",
            "/valid/bad\0.icc",
            "/valid/bad\n.icc",
            "/valid/\"quoted\".icc",
            "/valid/'quoted'.icc",
            "   ",
        ] {
            assert!(
                matches!(
                    bridge
                        .set_icc_profile("DP-1", ColorProfileTarget::Sdr, unsafe_path)
                        .await,
                    Err(KScreenError::InvalidIccPath(_))
                ),
                "esperava rejeicao para '{unsafe_path}'"
            );
        }

        // Extensoes invalidas
        for bad_ext in ["/valid/notes.txt", "/valid/noext", "/valid/profile.icc.bak"] {
            assert!(matches!(
                bridge
                    .set_icc_profile("DP-1", ColorProfileTarget::Sdr, bad_ext)
                    .await,
                Err(KScreenError::InvalidIccExtension(_))
            ));
        }

        // Arquivo inexistente / nao regular
        assert!(matches!(
            bridge
                .set_icc_profile("DP-1", ColorProfileTarget::Hdr, "/missing/profile.icc")
                .await,
            Err(KScreenError::IccFileNotFound(_))
        ));

        // Nomes de saida malformados
        for bad_output in ["", "DP 1", "DP.1", "../DP-1", "output;rm"] {
            assert!(matches!(
                bridge.remove_custom_mode(bad_output, 0).await,
                Err(KScreenError::Core(CoreError::InvalidOutputName(_)))
            ));
            assert!(matches!(
                bridge.apply_mode(bad_output, "1").await,
                Err(KScreenError::Core(CoreError::InvalidOutputName(_)))
            ));
            assert!(matches!(
                bridge
                    .set_icc_profile(bad_output, ColorProfileTarget::Sdr, "")
                    .await,
                Err(KScreenError::Core(CoreError::InvalidOutputName(_)))
            ));
        }

        // mode_id invalido
        for bad_mode in ["", "1 2", "1\n2", "\t"] {
            assert!(matches!(
                bridge.apply_mode("DP-1", bad_mode).await,
                Err(KScreenError::InvalidModeId(_))
            ));
        }

        // Nenhuma invocacao ao kscreen-doctor pode ter ocorrido
        assert!(runner.calls().is_empty());
    }

    /// Executor minimo baseado apenas em `std::thread::park`, garantindo ausencia
    /// total de contexto Tokio para simular a thread `zruntime` do `zbus`.
    pub(crate) fn block_on_without_tokio<F: Future>(fut: F) -> F::Output {
        use std::task::{Context, Poll, Wake, Waker};

        assert!(
            Handle::try_current().is_err(),
            "teste de regressao deve executar fora de qualquer runtime Tokio"
        );

        struct ThreadWaker(std::thread::Thread);
        impl Wake for ThreadWaker {
            fn wake(self: Arc<Self>) {
                self.0.unpark();
            }
            fn wake_by_ref(self: &Arc<Self>) {
                self.0.unpark();
            }
        }

        let waker = Waker::from(Arc::new(ThreadWaker(std::thread::current())));
        let mut cx = Context::from_waker(&waker);
        let mut fut = std::pin::pin!(fut);

        loop {
            match fut.as_mut().poll(&mut cx) {
                Poll::Ready(val) => return val,
                Poll::Pending => std::thread::park(),
            }
        }
    }

    #[test]
    fn real_kscreen_runner_executes_from_non_tokio_thread_without_panic() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("falha ao criar runtime Tokio de teste");
        let runner = RealKScreenRunner::new(rt.handle().clone());

        let join_result = std::thread::spawn(move || {
            // Exercita o mesmo caminho `self.runtime.spawn(Command::new(...).output())`
            // fora do Tokio, garantindo ausencia de panico no reactor de processos.
            let echo_out = block_on_without_tokio(
                runner.exec_command("echo", vec![String::from("nvpanel-zruntime-ok")]),
            )
            .expect("exec_command(echo) nao deve falhar");
            assert!(echo_out.success);
            assert_eq!(echo_out.stdout.trim(), "nvpanel-zruntime-ok");

            // Tambem exercita `KScreenRunner::run` em modo estritamente somente leitura (--help).
            let help_args = vec![String::from("--help")];
            let help_res = block_on_without_tokio(runner.run(&help_args));
            if runner.is_available() {
                let out = help_res.expect("kscreen-doctor --help nao deve falhar quando instalado");
                assert!(out.success);
            } else {
                assert!(matches!(help_res, Err(KScreenError::SpawnFailed(_))));
            }
        })
        .join();

        assert!(
            join_result.is_ok(),
            "thread sem contexto Tokio entrou em panico ao chamar RealKScreenRunner"
        );
    }

    #[tokio::test]
    async fn validate_icc_path_rejects_symlinks_and_accepts_regular_files() {
        let dir = std::env::temp_dir().join(format!(
            "nvpanel-kscreen-symlink-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let real_icc = dir.join("real.icc");
        let link_icc = dir.join("link.icc");
        std::fs::write(&real_icc, b"icc-dummy").unwrap();
        std::os::unix::fs::symlink(&real_icc, &link_icc).unwrap();

        let runner = MockKScreenRunner::new("{}");
        let bridge = KScreenBridge::new(Arc::clone(&runner) as Arc<dyn KScreenRunner>);

        assert!(matches!(
            bridge
                .set_icc_profile("DP-1", ColorProfileTarget::Sdr, link_icc.to_str().unwrap())
                .await,
            Err(KScreenError::IccFileNotFound(_))
        ));
        assert!(runner.calls().is_empty());

        bridge
            .set_icc_profile("DP-1", ColorProfileTarget::Sdr, real_icc.to_str().unwrap())
            .await
            .unwrap();
        assert_eq!(runner.calls().len(), 2);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parse_kscreen_text_outputs_extracts_color_profile_sources_and_paths() {
        let sample = "\x1b[01;32mOutput: \x1b[0;0m1 DP-1 555-uuid\n\
            \tenabled\n\
            \tconnected\n\
            \tICC profile: /home/user/.local/share/nvpanel/icc/DP-1_sdr_abcd1234.icc\n\
            \tColor profile source: ICC\n\
            \tHDR color profile source: EDID\n\
            \tHDR ICC profile: /home/user/hdr.icc\n";
        let parsed = parse_kscreen_text_outputs(sample);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].name, "DP-1");
        assert_eq!(parsed[0].color_profile_source, "ICC");
        assert_eq!(parsed[0].hdr_color_profile_source, "EDID");
        assert_eq!(
            parsed[0].icc_profile_path,
            "/home/user/.local/share/nvpanel/icc/DP-1_sdr_abcd1234.icc"
        );
        assert_eq!(parsed[0].hdr_icc_path, "/home/user/hdr.icc");
    }

    #[tokio::test]
    async fn set_icc_profile_retries_source_and_fails_when_kwin_keeps_srgb() {
        let dir =
            std::env::temp_dir().join(format!("nvpanel-kscreen-verify-icc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let icc = dir.join("DP-1_sdr_11223344.icc");
        std::fs::write(&icc, b"icc-dummy").unwrap();

        let runner = MockKScreenRunner::new("{}");
        *runner.text_stdout.lock().unwrap() =
            String::from("Output: 1 DP-1\n\tICC profile: none\n\tColor profile source: sRGB\n");
        let bridge = KScreenBridge::new(Arc::clone(&runner) as Arc<dyn KScreenRunner>);

        let err = bridge
            .set_icc_profile("DP-1", ColorProfileTarget::Sdr, icc.to_str().unwrap())
            .await
            .unwrap_err();
        assert!(matches!(err, KScreenError::IccVerificationFailed(_)));
        // Verifica tentativa inicial + retry explicito de colorProfileSource.ICC
        let calls = runner.calls();
        assert!(calls
            .iter()
            .any(|c| c == &vec![String::from("output.DP-1.colorProfileSource.ICC")]));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn verify_current_mode_returns_error_when_mode_did_not_change() {
        let runner = MockKScreenRunner::new(sample_plasma6_json_with_ansi());
        let bridge = KScreenBridge::new(Arc::clone(&runner) as Arc<dyn KScreenRunner>);
        let err = bridge.verify_current_mode("DP-1", "1").await.unwrap_err();
        assert!(matches!(err, KScreenError::ModeVerificationFailed(_)));
        let msg = err.to_string();
        assert!(
            msg.contains("Modo rejeitado pelo compositor KWin / driver NVIDIA DRM ou fora da faixa EDID/scaler do monitor (nao e falha do aplicativo)"),
            "mensagem inesperada: {msg}"
        );
        assert!(msg.contains("'2' (1920x1080@180.003 Hz)"), "msg: {msg}");
        assert!(msg.contains("'1' (1920x1080@59.943 Hz)"), "msg: {msg}");
        assert!(
            !msg.contains("gamescope"),
            "nao deve sugerir gamescope para mesma resolucao nativa nao-custom: {msg}"
        );
        assert!(bridge.verify_current_mode("DP-1", "2").await.is_ok());
    }

    #[tokio::test]
    async fn verify_current_mode_suggests_gamescope_for_custom_scaled_mode() {
        let json = r#"{
            "outputs": [{
                "id": 1,
                "name": "DP-1",
                "enabled": true,
                "connected": true,
                "currentModeId": "2",
                "preferredModes": ["1"],
                "scale": 1,
                "hdr": false,
                "modes": [
                    { "id": "1", "size": { "width": 1920, "height": 1080 }, "refreshRate": 60.0 },
                    { "id": "2", "size": { "width": 1920, "height": 1080 }, "refreshRate": 180.003 },
                    { "id": "32", "size": { "width": 1280, "height": 1080 }, "refreshRate": 169.908 }
                ]
            }]
        }"#;
        let runner = MockKScreenRunner::new(json);
        *runner.text_stdout.lock().unwrap() = String::from(
            "Output: 1 DP-1\n\
             \tModes: 1:1920x1080@60.00! 2:1920x1080@180.00* 32:1280x1080@169.91\n\
             \tCustom modes:\n\
             \t\t0: 1280x1024@179.91\n\
             \t\t1: 1280x1080@169.91\n\
             \tGeometry: 0,0 1920x1080\n\
             \tColor profile source: ICC\n",
        );
        let bridge = KScreenBridge::new(Arc::clone(&runner) as Arc<dyn KScreenRunner>);

        let outputs = bridge.list_outputs().await.unwrap();
        let mode32 = outputs[0].modes.iter().find(|m| m.id == "32").unwrap();
        assert!(
            mode32.is_custom,
            "modo 32 deve ser marcado como custom a partir de kscreen-doctor -o"
        );

        let err = bridge.verify_current_mode("DP-1", "32").await.unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("Modo rejeitado pelo compositor KWin / driver NVIDIA DRM ou fora da faixa EDID/scaler do monitor (nao e falha do aplicativo)"),
            "msg: {msg}"
        );
        assert!(msg.contains("'2' (1920x1080@180.003 Hz)"), "msg: {msg}");
        assert!(
            msg.contains("'32' (1280x1080@169.908 Hz, custom)"),
            "msg: {msg}"
        );
        assert!(
            msg.contains(
                "gamescope -w 1280 -h 1080 -W 1920 -H 1080 -S stretch -r 170 -- %command%"
            ),
            "msg: {msg}"
        );
    }

    #[test]
    fn parse_kscreen_text_outputs_extracts_custom_modes_list() {
        let sample = "Output: 1 DP-1 uuid\n\
            \tModes: 1:1920x1080@60.00! 2:1920x1080@180.00* 31:1280x1024@179.91 32:1280x1080@169.91\n\
            \tCustom modes:\n\
            \t\t0: 1280x1024@179.91\n\
            \t\t1: 1280x1080@169.91\n\
            \tGeometry: 0,0 1920x1080\n\
            \tColor profile source: ICC\n";
        let parsed = parse_kscreen_text_outputs(sample);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].current_mode_id, "2");
        assert_eq!(parsed[0].color_profile_source, "ICC");
        assert_eq!(
            parsed[0].custom_modes,
            vec![
                TextCustomMode {
                    width: 1280,
                    height: 1024,
                    refresh_mhz: 179_910,
                },
                TextCustomMode {
                    width: 1280,
                    height: 1080,
                    refresh_mhz: 169_910,
                },
            ]
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn real_kscreen_runner_enforces_timeout_and_kills_stalled_process() {
        let runner = RealKScreenRunner::with_program_and_timeout(
            "/bin/sh",
            Handle::current(),
            Duration::from_millis(100),
        );

        let started = std::time::Instant::now();
        let err = runner
            .run(&[String::from("-c"), String::from("sleep 5")])
            .await
            .unwrap_err();
        let elapsed = started.elapsed();

        assert!(
            matches!(
                err,
                KScreenError::Timeout {
                    timeout_ms: 100,
                    ..
                }
            ),
            "esperado Timeout(100ms), obtido: {err:?}"
        );
        assert!(
            elapsed < Duration::from_secs(2),
            "timeout demorou demais: {elapsed:?}"
        );
    }

    #[tokio::test]
    async fn strip_ansi_handles_osc_bel_and_st_and_command_failed_stderr() {
        assert_eq!(
            strip_ansi("\x1b]0;title\x07hello\x1b[31m!\x1b[0m"),
            "hello!"
        );
        assert_eq!(
            strip_ansi("\x1b]8;;https://example\x1b\\link\x1b]8;;\x1b\\"),
            "link"
        );

        let runner = MockKScreenRunner::new("{}");
        *runner.fail_next_write.lock().unwrap() = true;
        let bridge = KScreenBridge::new(Arc::clone(&runner) as Arc<dyn KScreenRunner>);

        let err = bridge.apply_mode("DP-1", "2").await.unwrap_err();
        match err {
            KScreenError::CommandFailed { exit_code, stderr } => {
                assert_eq!(exit_code, 1);
                assert_eq!(stderr, "failed to apply output config");
                assert!(!stderr.contains('\x1b'));
            }
            other => panic!("esperado CommandFailed, obtido: {other:?}"),
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn real_kscreen_runner_timeout_prevents_post_sleep_side_effect() {
        let dir =
            std::env::temp_dir().join(format!("nvpanel-kscreen-kill-proof-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let marker = dir.join("should-never-exist");
        let runner = RealKScreenRunner::with_program_and_timeout(
            "/bin/sh",
            Handle::current(),
            Duration::from_millis(80),
        );

        let err = runner
            .run(&[
                String::from("-c"),
                format!("sleep 0.6; : > '{}'", marker.display()),
            ])
            .await
            .unwrap_err();
        assert!(
            matches!(err, KScreenError::Timeout { timeout_ms: 80, .. }),
            "esperado Timeout(80ms), obtido: {err:?}"
        );

        tokio::time::sleep(Duration::from_millis(750)).await;
        assert!(
            !marker.exists(),
            "processo filho nao foi encerrado por kill_on_drop(true)"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn validate_icc_path_rejects_cr_control_char() {
        let runner = MockKScreenRunner::new("{}");
        let bridge = KScreenBridge::new(Arc::clone(&runner) as Arc<dyn KScreenRunner>);
        for bad in [
            "/valid/bad\r.icc",
            "/valid/bad\n.icc",
            "/valid/bad\0.icc",
            "/valid/bad\t.icc",
            "/valid/bad\x1b.icc",
            "/valid/bad\x7f.icc",
        ] {
            assert!(
                matches!(
                    bridge
                        .set_icc_profile("DP-1", ColorProfileTarget::Sdr, bad)
                        .await,
                    Err(KScreenError::InvalidIccPath(_))
                ),
                "esperado InvalidIccPath para {bad:?}"
            );
        }
        assert!(runner.calls().is_empty());
    }
}
