#!/usr/bin/env bash
# Gate local de CI do nvpanel-rs:
# 1) Lint zruntime em dbus_service.rs e modulos auxiliares de producao
# 2) Isolamento de dependencias em nvpanel-ui e nvpanel-cli
# 3) cargo clippy --workspace --all-targets -- -D warnings
# 4) cargo test --workspace --no-fail-fast

set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

echo "[1/4] Verificando invariante zruntime em dbus_service.rs e helpers alcancaveis..."
if rg -n 'tokio::(spawn|time|process)|AsyncFd' crates/*/src/dbus_service.rs; then
    echo "ERRO: encontradas chamadas Tokio diretas em dbus_service.rs (risco de panico na thread zruntime)." >&2
    exit 1
fi

HELPER_FILES=(
    "crates/nvpanel-daemon/src/watchdog.rs"
    "crates/nvpanel-kde/src/kscreen.rs"
    "crates/nvpanel-kde/src/rollback.rs"
    "crates/nvpanel-kde/src/color_state.rs"
)

# Verifica fora de #[cfg(test)] que nao existam chamadas nuas a tokio::spawn,
# Handle::current() ou tokio::time::sleep fora de blocos `.spawn(async move { ... })`
# em um tokio::runtime::Handle injetado.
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
                if (line ~ /tokio::time::sleep[[:space:]]*\(/ && in_handle_spawn == 0) {
                    printf "%s:%d: tokio::time::sleep fora de Handle::spawn: %s\n", FILENAME, NR, trimmed > "/dev/stderr"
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

echo "[2/4] Verificando isolamento de linkagem em nvpanel-ui e nvpanel-cli..."
FORBIDDEN_DEPS='^\s*(nvpanel-daemon|nvpanel-kde|nvpanel-nvkms|nvml-wrapper|libloading|libc)\b'
for manifest in crates/nvpanel-ui/Cargo.toml crates/nvpanel-cli/Cargo.toml; do
    if rg -n "$FORBIDDEN_DEPS" "$manifest"; then
        echo "ERRO: dependencia privilegiada/hardware proibida encontrada em $manifest." >&2
        exit 1
    fi
done
echo "OK: nvpanel-ui e nvpanel-cli preservam isolamento estrito via D-Bus."

echo "[3/4] Executando cargo clippy --workspace --all-targets -- -D warnings..."
cargo clippy --workspace --all-targets -- -D warnings

echo "[4/4] Executando cargo test --workspace --no-fail-fast..."
cargo test --workspace --no-fail-fast

echo "CI check concluido com sucesso."
