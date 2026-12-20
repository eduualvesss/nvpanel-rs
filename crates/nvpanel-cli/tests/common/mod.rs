//! Helpers compartilhados para testes de integracao de `nvpanel-cli`.
//!
//! Usa apenas `std` (sem `tempfile`), sobe `dbus-daemon` privado efemero e
//! resolve binarios do workspace sem pulos silenciosos.

#![expect(
    clippy::expect_used,
    clippy::panic,
    reason = "integration test harness; production code denies these lints"
)]
#![allow(dead_code)]

use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

pub struct TempWorkDir {
    path: PathBuf,
}

impl TempWorkDir {
    pub fn new(label: &str) -> Self {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "nvpanel-cli-it-{label}-{}-{seq}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("falha ao criar diretorio temporario de teste");
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempWorkDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

pub struct PrivateDbusBus {
    child: Option<Child>,
    address: String,
    _work_dir: TempWorkDir,
}

impl PrivateDbusBus {
    pub fn start(label: &str) -> Self {
        let work_dir = TempWorkDir::new(label);
        let conf_path = work_dir.path().join("bus.conf");
        let tmp_str = work_dir.path().to_string_lossy();
        let config_xml = format!(
            "<!DOCTYPE busconfig PUBLIC \"-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN\"\n\
 \"http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd\">\n\
<busconfig>\n\
  <type>session</type>\n\
  <listen>unix:tmpdir={tmp_str}</listen>\n\
  <policy context=\"default\">\n\
    <allow own=\"*\"/>\n\
    <allow send_destination=\"*\"/>\n\
    <allow receive_sender=\"*\"/>\n\
    <allow send_type=\"signal\"/>\n\
    <allow receive_type=\"signal\"/>\n\
  </policy>\n\
</busconfig>\n"
        );
        fs::write(&conf_path, config_xml).expect("falha ao gravar bus.conf do dbus-daemon privado");

        let mut child = Command::new("dbus-daemon")
            .arg(format!("--config-file={}", conf_path.display()))
            .arg("--print-address")
            .arg("--nofork")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("dbus-daemon deve estar instalado no PATH para os testes de integracao");

        let stdout = child
            .stdout
            .take()
            .expect("stdout de dbus-daemon deve estar redirecionado");
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        let bytes = reader
            .read_line(&mut line)
            .expect("falha ao ler endereco do dbus-daemon privado");
        assert!(
            bytes > 0 && !line.trim().is_empty(),
            "dbus-daemon encerrou sem publicar endereco D-Bus"
        );

        Self {
            child: Some(child),
            address: line.trim().to_owned(),
            _work_dir: work_dir,
        }
    }

    pub fn address(&self) -> &str {
        &self.address
    }
}

impl Drop for PrivateDbusBus {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        // `_work_dir` e removido somente apos `child.kill()` + `child.wait()`.
    }
}

/// Resolve um binario compilado do workspace (`nvpanel-cli`, `nvpanel-run`, etc.).
///
/// Ordem:
/// 1. `NVPANEL_BIN_DIR` (se definido e nao vazio)
/// 2. Diretorio derivado de `std::env::current_exe()` (subindo de `deps/` se aplicavel)
///
/// Falha explicitamente se o binario nao existir (nunca pula silenciosamente).
pub fn resolve_workspace_bin(bin_name: &str) -> PathBuf {
    let path = if let Ok(dir) = std::env::var("NVPANEL_BIN_DIR") {
        if !dir.trim().is_empty() {
            PathBuf::from(dir).join(bin_name)
        } else {
            derive_bin_from_current_exe(bin_name)
        }
    } else {
        derive_bin_from_current_exe(bin_name)
    };

    if !path.is_file() {
        panic!(
            "binario '{}' nao encontrado em '{}'; execute cargo build --bins antes",
            bin_name,
            path.display()
        );
    }

    path
}

fn derive_bin_from_current_exe(bin_name: &str) -> PathBuf {
    let exe = std::env::current_exe().expect("falha ao obter std::env::current_exe()");
    let parent = exe
        .parent()
        .expect("executavel de teste deve possuir diretorio pai");
    let bin_dir = if parent.file_name().and_then(|n| n.to_str()) == Some("deps") {
        parent
            .parent()
            .expect("diretorio deps deve possuir diretorio pai")
    } else if parent.file_name().and_then(|n| n.to_str()) == Some("out") {
        // Suporta layout `target/<profile>/build/<pkg>/<hash>/out/<test-bin>`
        parent
            .ancestors()
            .find(|anc| anc.file_name().and_then(|n| n.to_str()) == Some("build"))
            .and_then(|build_dir| build_dir.parent())
            .unwrap_or(parent)
    } else {
        parent
    };
    bin_dir.join(bin_name)
}
