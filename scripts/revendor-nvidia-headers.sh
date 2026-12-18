#!/usr/bin/env bash
# Utilitario para revendorizar o subconjunto minimo de headers MIT do driver
# NVIDIA (NVIDIA/open-gpu-kernel-modules) usados pelo crate nvpanel-nvkms.
#
# Uso:
#   ./scripts/revendor-nvidia-headers.sh <VERSAO> <CAMINHO_CHECKOUT_OPEN_GPU_MODULES>
#
# Exemplo:
#   git clone --depth 1 --branch 580.196.11 \
#     https://github.com/NVIDIA/open-gpu-kernel-modules.git /tmp/nv-open-580.196.11
#   ./scripts/revendor-nvidia-headers.sh 580.196.11 /tmp/nv-open-580.196.11

set -euo pipefail

if [ "$#" -ne 2 ]; then
    echo "Uso: $0 <VERSAO> <CAMINHO_CHECKOUT_OPEN_GPU_MODULES>" >&2
    exit 1
fi

VERSION="$1"
SRC_DIR="$2"

if ! printf '%s' "$VERSION" | grep -Eq '^[0-9]+(\.[0-9]+)+$'; then
    echo "ERRO: versao invalida '$VERSION' (esperado formato numerico como 580.196.11)." >&2
    exit 1
fi

if [ ! -d "$SRC_DIR" ] || [ ! -f "$SRC_DIR/COPYING" ]; then
    echo "ERRO: diretorio de origem invalido ou sem arquivo COPYING: $SRC_DIR" >&2
    exit 1
fi

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DEST_DIR="$REPO_ROOT/headers/nvidia-$VERSION"
WRAPPER_H="$REPO_ROOT/crates/nvpanel-nvkms/wrapper.h"

REQUIRED_HEADERS=(
    "nvkms-ioctl.h"
    "nvkms-api.h"
    "nvkms-api-types.h"
    "nvkms-format.h"
    "nv_mig_types.h"
    "nv_dpy_id.h"
    "nv_common_utils.h"
    "nv_mode_timings.h"
    "nvtypes.h"
    "nvlimits.h"
    "nvmisc.h"
    "nvgputypes.h"
    "cpuopsys.h"
)

SEARCH_ROOTS=(
    "kernel-open/nvidia-modeset"
    "src/nvidia-modeset/interface"
    "src/common/sdk/nvidia/inc"
    "src/common/unix/common/inc"
    "src/common/inc"
)

mkdir -p "$DEST_DIR"

for hdr in "${REQUIRED_HEADERS[@]}"; do
    found=""
    for rel in "${SEARCH_ROOTS[@]}"; do
        candidate="$SRC_DIR/$rel/$hdr"
        if [ -f "$candidate" ]; then
            found="$candidate"
            break
        fi
    done
    if [ -z "$found" ]; then
        echo "ERRO: header obrigatorio '$hdr' nao encontrado em $SRC_DIR." >&2
        exit 1
    fi
    cp "$found" "$DEST_DIR/$hdr"
done

cp "$SRC_DIR/COPYING" "$REPO_ROOT/LICENSE-NVIDIA-MIT"

SOURCE_COMMIT="unknown"
if command -v git >/dev/null 2>&1 && [ -d "$SRC_DIR/.git" ]; then
    SOURCE_COMMIT="$(git -C "$SRC_DIR" rev-parse HEAD)"
fi

cat > "$DEST_DIR/VERSION.txt" <<EOF
NVIDIA_VERSION=$VERSION
SOURCE_REPOSITORY=NVIDIA/open-gpu-kernel-modules
SOURCE_TAG=$VERSION
SOURCE_COMMIT=$SOURCE_COMMIT
LICENSE=MIT (see LICENSE-NVIDIA-MIT at repository root)
EOF

echo "Validando sintaxe dos headers com clang -fsyntax-only..."
clang -fsyntax-only -I "$DEST_DIR" "$WRAPPER_H"

echo "Headers vendorizados em: $DEST_DIR"
echo "Proximos passos manuais obrigatorios:"
echo "  1. Atualizar o diretorio 'nvidia-$VERSION' em crates/nvpanel-nvkms/build.rs e crates/nvpanel-nvkms/src/abi.rs."
echo "  2. Rodar ./scripts/ci-check.sh e conferir os testes de layout FFI em nvpanel-nvkms."
