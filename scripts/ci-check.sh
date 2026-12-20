#!/usr/bin/env bash
# Gate local de CI do nvpanel-rs:
# 0) Formatacao (cargo fmt --all -- --check)
# 1) Lint zruntime em dbus_service.rs e modulos auxiliares de producao
# 2) Varredura estatica de higiene em crates/*/src/ (fora de #[cfg(test)])
# 3) Isolamento de dependencias em nvpanel-ui e nvpanel-cli
# 4) Validacao estatica de scripts, empacotamento Arch, .desktop e icone SVG flat
# 5) cargo clippy --workspace --all-targets -- -D warnings
# 6) cargo build --bins, checagem de ausencia de test-backend, build do daemon E2E e cargo test --workspace

set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"

echo "[0/6] Verificando formatacao com cargo fmt --all -- --check..."
if ! cargo fmt --all -- --check; then
    echo "ERRO: formatacao divergente. Execute 'cargo fmt --all' e tente novamente." >&2
    exit 1
fi
echo "OK: formatacao em conformidade."

echo "[1/6] Verificando invariante zruntime em dbus_service.rs e helpers alcancaveis..."
if rg -n 'tokio::(spawn|time|process)|AsyncFd' crates/*/src/dbus_service.rs; then
    echo "ERRO: encontradas chamadas Tokio diretas em dbus_service.rs (risco de panico na thread zruntime)." >&2
    exit 1
fi

HELPER_FILES=(
    "crates/nvpanel-daemon/src/dbus_service.rs"
    "crates/nvpanel-daemon/src/watchdog.rs"
    "crates/nvpanel-kde/src/dbus_service.rs"
    "crates/nvpanel-kde/src/kscreen.rs"
    "crates/nvpanel-kde/src/rollback.rs"
    "crates/nvpanel-kde/src/color_state.rs"
)

# Verifica fora de #[cfg(test)] que nao existam chamadas nuas a tokio::spawn,
# Handle::current(), tokio::time::sleep, tokio::time::timeout ou Command::new
# fora de blocos `.spawn(async move { ... })` em um tokio::runtime::Handle injetado.
HELPER_VIOLATIONS=0
for helper in "${HELPER_FILES[@]}"; do
    if ! awk '
        BEGIN {
            in_cfg_test = 0
            cfg_test_pending = 0
            cfg_test_depth = 0
            in_handle_spawn = 0
            handle_spawn_depth = 0
            brace_depth = 0
            violations = 0
        }
        {
            line = $0
            trimmed = line
            sub(/^[[:space:]]+/, "", trimmed)
            if (trimmed ~ /^\/\//) {
                next
            }

            if (in_cfg_test == 0 && trimmed ~ /^#\[cfg\(test\)\]/) {
                cfg_test_pending = 1
                next
            }

            if (cfg_test_pending == 1) {
                if (index(line, "{") > 0) {
                    in_cfg_test = 1
                    cfg_test_pending = 0
                    cfg_test_depth = brace_depth
                }
            }

            if (in_cfg_test == 0 && line ~ /\.spawn\(async move[[:space:]]*\{/) {
                in_handle_spawn = 1
                handle_spawn_depth = brace_depth
            }

            if (in_cfg_test == 0) {
                if (line ~ /tokio::spawn[[:space:]]*\(/ || line ~ /Handle::current[[:space:]]*\(/) {
                    printf "%s:%d: chamada Tokio nua proibida fora de #[cfg(test)]: %s\n", FILENAME, NR, trimmed > "/dev/stderr"
                    violations++
                }
                if ((line ~ /tokio::time::sleep[[:space:]]*\(/ || line ~ /tokio::time::timeout[[:space:]]*\(/ || line ~ /Command::new[[:space:]]*\(/) && in_handle_spawn == 0) {
                    printf "%s:%d: chamada Tokio/processo fora de Handle::spawn: %s\n", FILENAME, NR, trimmed > "/dev/stderr"
                    violations++
                }
            }

            tmp = line
            opens = gsub(/\{/, "{", tmp)
            closes = gsub(/\}/, "}", tmp)
            brace_depth += opens - closes

            if (in_cfg_test == 1 && brace_depth <= cfg_test_depth) {
                in_cfg_test = 0
            }
            if (in_handle_spawn == 1 && brace_depth <= handle_spawn_depth) {
                in_handle_spawn = 0
            }
        }
        END {
            if (violations > 0) exit 1
        }
    ' "$helper"; then
        HELPER_VIOLATIONS=1
    fi
done

if [ "$HELPER_VIOLATIONS" -ne 0 ]; then
    echo "ERRO: encontradas chamadas Tokio nuas proibidas em modulos auxiliares alcancaveis via zruntime." >&2
    exit 1
fi
echo "OK: 0 ocorrencias proibidas em dbus_service.rs e modulos auxiliares."

echo "[2/6] Varrendo higiene estatica em crates/*/src/ fora de #[cfg(test)]..."
python3 - <<'PY'
import pathlib
import re
import sys

root = pathlib.Path(".")
forbidden_re = re.compile(
    r"\.unwrap\(|\.expect\(|panic!\(|todo!\(|unimplemented!\(|unreachable!\("
)
allow_re = re.compile(r"#\[allow\(")
str_re = re.compile(r'"(?:\\.|[^"\\])*"')

def strip_comments_and_strings(line, in_block_comment):
    out = []
    i = 0
    n = len(line)
    while i < n:
        if in_block_comment:
            end = line.find("*/", i)
            if end == -1:
                return "".join(out), True
            i = end + 2
            in_block_comment = False
            continue
        if line.startswith("//", i):
            break
        if line.startswith("/*", i):
            in_block_comment = True
            i += 2
            continue
        if line[i] == '"':
            m = str_re.match(line, i)
            if m:
                out.append('""')
                i = m.end()
                continue
        out.append(line[i])
        i += 1
    return "".join(out), in_block_comment

violations = []
nvkms_lib = pathlib.Path("crates/nvpanel-nvkms/src/lib.rs")

for path in sorted(root.glob("crates/*/src/**/*.rs")):
    lines = path.read_text(encoding="utf-8").splitlines()
    brace_depth = 0
    in_cfg_test = False
    cfg_test_pending = False
    cfg_test_depth = 0
    in_block_comment = False
    in_allow_attr = False
    allow_start_line = 0
    allow_awaiting_ffi = False

    for lineno, raw in enumerate(lines, 1):
        cleaned, in_block_comment = strip_comments_and_strings(raw, in_block_comment)
        trimmed = cleaned.strip()

        if not in_cfg_test:
            if re.match(r"^#\[cfg\(test\)\]", trimmed):
                cfg_test_pending = True
            elif cfg_test_pending:
                if "{" in cleaned:
                    in_cfg_test = True
                    cfg_test_pending = False
                    cfg_test_depth = brace_depth
                elif trimmed.endswith(";"):
                    cfg_test_pending = False

        if not in_cfg_test:
            if allow_awaiting_ffi and trimmed:
                if re.match(r"^pub\s+mod\s+ffi\b", trimmed):
                    allow_awaiting_ffi = False
                elif not trimmed.startswith("#["):
                    violations.append(
                        f"{path}:{allow_start_line}: #[allow(...)] fora do modulo ffi em {nvkms_lib}"
                    )
                    allow_awaiting_ffi = False

            if in_allow_attr:
                if "]" in cleaned:
                    in_allow_attr = False
                    allow_awaiting_ffi = (path == nvkms_lib)
            elif allow_re.search(cleaned):
                if path != nvkms_lib:
                    violations.append(f"{path}:{lineno}: #[allow( proibido fora de {nvkms_lib}::ffi: {raw.strip()}")
                else:
                    if "]" in cleaned:
                        allow_awaiting_ffi = True
                    else:
                        in_allow_attr = True
                        allow_start_line = lineno

            m_forb = forbidden_re.search(cleaned)
            if m_forb:
                violations.append(f"{path}:{lineno}: '{m_forb.group(0)}' proibido fora de #[cfg(test)]: {raw.strip()}")

        brace_depth += cleaned.count("{") - cleaned.count("}")
        if in_cfg_test and brace_depth <= cfg_test_depth:
            in_cfg_test = False

if violations:
    for v in violations:
        print(v, file=sys.stderr)
    sys.exit(f"ERRO: {len(violations)} violacao(oes) de higiene estatica encontrada(s) em crates/*/src/.")

print("OK: 0 violacoes de higiene estatica fora de #[cfg(test)] (apenas #[allow(...)] em nvpanel-nvkms::ffi).")
PY

echo "[3/6] Verificando isolamento de linkagem em nvpanel-ui e nvpanel-cli..."
FORBIDDEN_DEPS='^\s*(nvpanel-daemon|nvpanel-kde|nvpanel-nvkms|nvml-wrapper|libloading|libc)\b'
for manifest in crates/nvpanel-ui/Cargo.toml crates/nvpanel-cli/Cargo.toml; do
    if rg -n "$FORBIDDEN_DEPS" "$manifest"; then
        echo "ERRO: dependencia privilegiada/hardware proibida encontrada em $manifest." >&2
        exit 1
    fi
done
echo "OK: nvpanel-ui e nvpanel-cli preservam isolamento estrito via D-Bus."

echo "[4/6] Validando scripts, empacotamento Arch, .desktop e icone SVG flat..."
bash -n install.sh packaging/arch/PKGBUILD packaging/arch/PKGBUILD.local packaging/arch/nvpanel-rs.install scripts/*.sh

python3 - <<'PY'
import pathlib
import re
import sys
import tomllib
import xml.etree.ElementTree as ET

root = pathlib.Path(".")

# 1. Sincronizacao de versao e licenca entre Cargo.toml e PKGBUILD
cargo = tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8"))
ws_version = cargo["workspace"]["package"]["version"]
ws_license = cargo["workspace"]["package"]["license"]

pkgbuild = (root / "packaging/arch/PKGBUILD").read_text(encoding="utf-8")
m_ver = re.search(r'^pkgver=(.+)$', pkgbuild, re.MULTILINE)
if not m_ver:
    sys.exit("ERRO: pkgver ausente em packaging/arch/PKGBUILD")
pkgver = m_ver.group(1).strip().strip("'\"")
if pkgver != ws_version:
    sys.exit(f"ERRO: pkgver ({pkgver}) != workspace.package.version ({ws_version})")

m_lic = re.search(r"^license=\(([^)]+)\)$", pkgbuild, re.MULTILINE)
if not m_lic:
    sys.exit("ERRO: license ausente em packaging/arch/PKGBUILD")
pkg_licenses = re.findall(r"['\"]([^'\"]+)['\"]", m_lic.group(1))
if ws_license not in pkg_licenses:
    sys.exit(f"ERRO: license do PKGBUILD ({pkg_licenses}) nao inclui workspace.package.license ({ws_license})")

# 1b. Sincronizacao basica entre PKGBUILD e PKGBUILD.local + ausencia de test-backend
pkgbuild_local = (root / "packaging/arch/PKGBUILD.local").read_text(encoding="utf-8")
for field_name, pattern in (
    ("pkgver", r'^pkgver=(.+)$'),
    ("license", r'^license=\(([^)]+)\)$'),
    ("optdepends", r'^optdepends=\(([^)]+)\)$'),
):
    m_main = re.search(pattern, pkgbuild, re.MULTILINE)
    m_local = re.search(pattern, pkgbuild_local, re.MULTILINE)
    if not m_main or not m_local or m_main.group(1).strip() != m_local.group(1).strip():
        sys.exit(f"ERRO: campo {field_name} divergente entre PKGBUILD e PKGBUILD.local")

for pkg_name, pkg_text in (("PKGBUILD", pkgbuild), ("PKGBUILD.local", pkgbuild_local)):
    for lineno, raw in enumerate(pkg_text.splitlines(), 1):
        s = raw.strip()
        if s.startswith("#"):
            continue
        if re.search(r"cargo\s+build\b.*test-backend", s):
            sys.exit(f"ERRO: packaging/arch/{pkg_name}:{lineno} compila com feature test-backend")

# 2. Existencia dos binarios declarados no workspace e dos arquivos instalados pelo PKGBUILD
declared_bins = set()
for member in cargo["workspace"]["members"]:
    m_path = root / member / "Cargo.toml"
    manifest = tomllib.loads(m_path.read_text(encoding="utf-8"))
    for bin_entry in manifest.get("bin", []):
        declared_bins.add(bin_entry["name"])
    if (root / member / "src/main.rs").is_file():
        declared_bins.add(manifest["package"]["name"])

for line in pkgbuild.splitlines():
    m_inst = re.match(r'\s*install\s+-Dm\d+\s+"?([^"\s]+)"?\s+"\$pkgdir/[^"]+"', line)
    if not m_inst:
        continue
    src = m_inst.group(1)
    if src.startswith("target/release/"):
        bin_name = src.removeprefix("target/release/")
        if bin_name not in declared_bins:
            sys.exit(f"ERRO: binario '{bin_name}' instalado no PKGBUILD nao existe no workspace ({sorted(declared_bins)})")
    else:
        if not (root / src).is_file():
            sys.exit(f"ERRO: arquivo '{src}' referenciado no PKGBUILD nao existe no repositorio")

# 3. nvpanel-rs.install nao pode executar systemctl fora de blocos heredoc informativos
install_script = (root / "packaging/arch/nvpanel-rs.install").read_text(encoding="utf-8")
in_heredoc = False
heredoc_tag = ""
for lineno, raw in enumerate(install_script.splitlines(), 1):
    if in_heredoc:
        if raw.strip() == heredoc_tag:
            in_heredoc = False
        continue
    m_hd = re.search(r"<<-?'?([A-Za-z0-9_]+)'?", raw)
    if m_hd:
        in_heredoc = True
        heredoc_tag = m_hd.group(1)
        continue
    stripped = raw.strip()
    if not stripped or stripped.startswith("#"):
        continue
    if re.search(r"\bsystemctl\b", stripped):
        sys.exit(f"ERRO: packaging/arch/nvpanel-rs.install:{lineno} executa systemctl diretamente: {stripped}")

# 4. Campos obrigatorios do arquivo .desktop
desktop_path = root / "system/applications/nvpanel.desktop"
desktop_text = desktop_path.read_text(encoding="utf-8")
kv = {}
for line in desktop_text.splitlines():
    s = line.strip()
    if not s or s.startswith("#") or s.startswith("["):
        continue
    if "=" in s:
        k, v = s.split("=", 1)
        kv[k.strip()] = v.strip()

required_desktop = {
    "Type": "Application",
    "Name": "nvpanel",
    "Exec": "/usr/bin/nvpanel-ui",
    "Icon": "nvpanel",
    "Terminal": "false",
}
for k, expected in required_desktop.items():
    if kv.get(k) != expected:
        sys.exit(f"ERRO: {desktop_path} campo {k}='{kv.get(k)}' (esperado '{expected}')")
for k in ("Comment", "Categories", "Keywords"):
    if not kv.get(k):
        sys.exit(f"ERRO: {desktop_path} campo obrigatorio vazio/ausente: {k}")

# 5. Restricoes flat do icone SVG
svg_path = root / "system/icons/nvpanel.svg"
svg_text = svg_path.read_text(encoding="utf-8")
tree = ET.fromstring(svg_text)
if "viewBox" not in tree.attrib:
    sys.exit(f"ERRO: {svg_path} deve definir viewBox")

forbidden_tags = {"lineargradient", "radialgradient", "filter", "text"}
for elem in tree.iter():
    local = elem.tag.split("}")[-1].lower()
    if local in forbidden_tags:
        sys.exit(f"ERRO: tag proibida <{local}> encontrada em {svg_path}")
    for attr in ("rx", "ry"):
        if attr in elem.attrib and elem.attrib[attr] not in ("0", "0.0", "4", "4.0"):
            sys.exit(f"ERRO: canto arredondado ({attr}={elem.attrib[attr]}) fora do padrao oficial (0 ou 4) em {svg_path}")
    for attr_name, attr_val in elem.attrib.items():
        if re.search(r"#(?:fff|ffffff)\b", attr_val, re.IGNORECASE):
            sys.exit(f"ERRO: branco puro encontrado em {svg_path} ({attr_name}={attr_val})")

# 6. Sincronizacao de ABI NVKMS entre headers, build.rs e nvpanel-rs.install
build_rs_text = (root / "crates/nvpanel-nvkms/build.rs").read_text(encoding="utf-8")
m_hdr = re.search(r'\.join\("nvidia-([0-9]+(?:\.[0-9]+)+)"\)', build_rs_text)
if not m_hdr:
    sys.exit("ERRO: versao de headers nvidia-* nao encontrada em crates/nvpanel-nvkms/build.rs")
build_nvkms_ver = m_hdr.group(1)

version_files = sorted(root.glob("headers/nvidia-*/VERSION.txt"))
if not version_files:
    sys.exit("ERRO: nenhum headers/nvidia-*/VERSION.txt encontrado")
expected_version_file = root / f"headers/nvidia-{build_nvkms_ver}/VERSION.txt"
if expected_version_file not in version_files:
    sys.exit(f"ERRO: {expected_version_file} ausente para a versao usada em build.rs ({build_nvkms_ver})")
if len(version_files) != 1:
    sys.exit(f"ERRO: esperado exatamente 1 diretorio ativo em headers/nvidia-*, encontrados: {[str(p) for p in version_files]}")

m_nv_ver = re.search(r'^NVIDIA_VERSION=(.+)$', expected_version_file.read_text(encoding="utf-8"), re.MULTILINE)
if not m_nv_ver:
    sys.exit(f"ERRO: chave NVIDIA_VERSION= ausente em {expected_version_file}")
hdr_ver = m_nv_ver.group(1).strip()
if hdr_ver != build_nvkms_ver:
    sys.exit(f"ERRO: NVIDIA_VERSION ({hdr_ver}) != diretorio em build.rs ({build_nvkms_ver})")

if hdr_ver not in install_script:
    sys.exit(f"ERRO: packaging/arch/nvpanel-rs.install nao referencia a ABI NVKMS ativa ({hdr_ver})")

# 7. Higiene: zero emojis e zero travessoes longos em packaging, desktop, svg e scripts
emoji_re = re.compile(r"[\U0001F300-\U0001FAFF\u2600-\u27BF]")
hygiene_targets = (
    [root / "install.sh"]
    + sorted(root.glob("packaging/arch/*"))
    + sorted(root.glob("system/applications/*"))
    + sorted(root.glob("system/icons/*"))
    + sorted(root.glob("scripts/*.sh"))
)
for target in hygiene_targets:
    if not target.is_file() or target.name.endswith((".pkg.tar.zst", ".pkg.tar.xz", ".tar.gz", ".tar.zst")):
        continue
    for lineno, line in enumerate(target.read_text(encoding="utf-8").splitlines(), 1):
        if "\u2013" in line or "\u2014" in line:
            sys.exit(f"ERRO: travessao longo encontrado em {target}:{lineno}")
        if emoji_re.search(line):
            sys.exit(f"ERRO: emoji encontrado em {target}:{lineno}")

print(f"OK: PKGBUILD v{pkgver} ({ws_license}), {len(declared_bins)} binarios, ABI NVKMS {hdr_ver}, .desktop, .svg flat e higiene validados.")
PY

if command -v desktop-file-validate >/dev/null 2>&1; then
    desktop-file-validate system/applications/nvpanel.desktop
    echo "OK: desktop-file-validate aprovado."
else
    echo "AVISO: desktop-file-validate indisponivel no ambiente; validacao Python aplicada."
fi

echo "[5/6] Executando cargo clippy --workspace --all-targets -- -D warnings..."
cargo clippy --workspace --all-targets -- -D warnings

echo "[6/6] Compilando binarios, validando ausencia de test-backend e executando testes..."
cargo build --bins

check_no_test_backend() {
    local bin_path="$1"
    local pattern='NVPANEL_TEST_BACKEND_ACTIVE|FaultInjectingBackend'
    local checked=0

    if command -v nm >/dev/null 2>&1; then
        checked=1
        if nm --defined-only "$bin_path" 2>/dev/null | grep -Eq "$pattern"; then
            echo "ERRO: simbolo proibido de test-backend encontrado (via nm) em $bin_path." >&2
            exit 1
        fi
    fi

    if command -v strings >/dev/null 2>&1; then
        checked=1
        if strings "$bin_path" | grep -Eq "$pattern"; then
            echo "ERRO: string proibida de test-backend encontrada (via strings) em $bin_path." >&2
            exit 1
        fi
    fi

    if [ "$checked" -eq 0 ]; then
        echo "ERRO: nem 'nm' nem 'strings' estao disponiveis para auditar $bin_path." >&2
        exit 1
    fi
    echo "OK: $bin_path sem test-backend."
}

check_no_test_backend "$REPO_ROOT/target/debug/nvpanel-daemon"
if [ -f "$REPO_ROOT/target/release/nvpanel-daemon" ]; then
    check_no_test_backend "$REPO_ROOT/target/release/nvpanel-daemon"
fi

echo "==> Compilando daemon E2E isolado com --features test-backend (jobs=$CARGO_BUILD_JOBS)..."
cargo build -p nvpanel-daemon --features test-backend --target-dir target/e2e-test-daemon
export NVPANEL_TEST_DAEMON_BIN="$REPO_ROOT/target/e2e-test-daemon/debug/nvpanel-daemon"
if [ ! -x "$NVPANEL_TEST_DAEMON_BIN" ]; then
    echo "ERRO: daemon E2E esperado nao encontrado em $NVPANEL_TEST_DAEMON_BIN." >&2
    exit 1
fi

cargo test --workspace --no-fail-fast

echo "CI check concluido com sucesso."
