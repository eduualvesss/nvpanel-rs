#!/usr/bin/env bash
# Instalador nativo 1-comando do nvpanel-rs para CachyOS / Arch Linux.
# Compativel com execucao direta a partir do Fish shell (`./install.sh`).
# Uso:
#   ./install.sh               # build incremental, gera .pkg.tar.zst, instala, reinicia servicos e atualiza Menu Iniciar
#   ./install.sh --build-only  # apenas compila e gera o pacote .pkg.tar.zst (sem sudo)

set -euo pipefail

require_cmd() {
  local cmd="$1"
  local hint="${2:-}"
  if ! command -v "$cmd" >/dev/null 2>&1; then
    if [ -n "$hint" ]; then
      echo "Erro: dependencia obrigatoria ausente: '$cmd' ($hint)." >&2
    else
      echo "Erro: dependencia obrigatoria ausente: '$cmd'." >&2
    fi
    exit 1
  fi
}

BUILD_ONLY=0
for arg in "$@"; do
  case "$arg" in
    --build-only) BUILD_ONLY=1 ;;
    -h|--help)
      echo "Uso: ./install.sh [--build-only]"
      exit 0
      ;;
    *)
      echo "Erro: argumento desconhecido '$arg'. Use ./install.sh [--build-only]." >&2
      exit 2
      ;;
  esac
done

if [ "$EUID" -eq 0 ]; then
  echo "Erro: nao execute ./install.sh como root (makepkg recusa root). Execute como usuario normal; o script chama sudo apenas nas etapas necessarias." >&2
  exit 1
fi

require_cmd makepkg "instale o pacote base-devel"
if [ "$BUILD_ONLY" -eq 0 ]; then
  require_cmd pacman "ambiente Arch/CachyOS obrigatorio"
  require_cmd systemctl "systemd obrigatorio"
  require_cmd udevadm "systemd/udev obrigatorio"
  require_cmd sudo "necessario para instalar o pacote e recarregar servicos do sistema"
fi

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PKG_DIR="$REPO_ROOT/packaging/arch"
export NVPANEL_REPO_ROOT="$REPO_ROOT"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$REPO_ROOT/target}"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
export PKGEXT='.pkg.tar.zst'

if command -v mold >/dev/null 2>&1; then
  echo "==> Linker detectado: mold"
  export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS="-C link-arg=-fuse-ld=mold"
elif command -v ld.lld >/dev/null 2>&1; then
  echo "==> Linker detectado: ld.lld"
else
  echo "==> Aviso: mold e ld.lld nao encontrados; usando linker padrao."
fi

if command -v sccache >/dev/null 2>&1; then
  echo "==> Cache de compilacao detectado: sccache"
  export RUSTC_WRAPPER=sccache
fi

echo "==> [1/5] Compilando e gerando pacote nativo .pkg.tar.zst (cache em $CARGO_TARGET_DIR, jobs=$CARGO_BUILD_JOBS)..."
cd "$PKG_DIR"
makepkg -f -p PKGBUILD.local --nodeps

PKG_FILE=""
while IFS= read -r -d '' entry; do
  PKG_FILE="${entry#* }"
  break
done < <(find "$PKG_DIR" -maxdepth 1 -type f -name 'nvpanel-rs-*.pkg.tar.zst' -printf '%T@ %p\0' | sort -z -rn)

if [ -z "$PKG_FILE" ] || [ ! -f "$PKG_FILE" ]; then
  echo "Erro: pacote .pkg.tar.zst nao encontrado apos makepkg." >&2
  exit 1
fi
echo "==> Pacote gerado: $PKG_FILE"

if [ "$BUILD_ONLY" -eq 1 ]; then
  echo "==> Modo --build-only concluido sem alterar o sistema."
  exit 0
fi

echo "==> [2/5] Instalando pacote via pacman..."
sudo pacman -U --noconfirm "$PKG_FILE"

echo "==> [3/5] Limpando overrides legados em ~/.config/systemd/user/ (com backup)..."
USER_SYSTEMD_DIR="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
BACKUP_DIR="$USER_SYSTEMD_DIR/.nvpanel-legacy-backup"
for legacy in nvpanel-kde.service nvpanel-vibrance.service; do
  legacy_unit="$USER_SYSTEMD_DIR/$legacy"
  legacy_want="$USER_SYSTEMD_DIR/graphical-session.target.wants/$legacy"
  if [ -e "$legacy_unit" ] || [ -L "$legacy_unit" ]; then
    mkdir -p "$BACKUP_DIR"
    cp -a "$legacy_unit" "$BACKUP_DIR/$legacy.$(date +%Y%m%d_%H%M%S)"
    rm -f "$legacy_unit"
    echo "    Backup e remocao: $legacy_unit"
  fi
  if [ -e "$legacy_want" ] || [ -L "$legacy_want" ]; then
    rm -f "$legacy_want"
    echo "    Symlink removido: $legacy_want"
  fi
done

echo "==> [4/5] Recarregando udev/D-Bus e reiniciando servicos systemd..."
sudo systemctl daemon-reload
sudo systemctl reload dbus || true
sudo udevadm control --reload-rules
sudo udevadm trigger --subsystem-match=drm --subsystem-match=misc || true
sudo systemctl enable nvpanel-daemon.service
sudo systemctl restart nvpanel-daemon.service

systemctl --user daemon-reload
systemctl --user enable nvpanel-kde.service
systemctl --user restart nvpanel-kde.service

echo "==> [5/5] Atualizando caches do Menu Iniciar do KDE Plasma 6..."
sudo update-desktop-database /usr/share/applications || true
sudo gtk-update-icon-cache -f -t /usr/share/icons/hicolor || true
if command -v kbuildsycoca6 >/dev/null 2>&1; then
  kbuildsycoca6 --noincremental || true
fi

echo "==> Verificando binarios em execucao..."
DAEMON_PID="$(systemctl show -p MainPID --value nvpanel-daemon.service)"
KDE_PID="$(systemctl --user show -p MainPID --value nvpanel-kde.service)"

if [ -z "$DAEMON_PID" ] || [ "$DAEMON_PID" = "0" ]; then
  echo "Erro: nvpanel-daemon.service nao esta ativo." >&2
  exit 1
fi
if [ -z "$KDE_PID" ] || [ "$KDE_PID" = "0" ]; then
  echo "Erro: nvpanel-kde.service nao esta ativo." >&2
  exit 1
fi

DAEMON_EXE="$(sudo readlink -f "/proc/$DAEMON_PID/exe" || true)"
KDE_EXE="$(readlink -f "/proc/$KDE_PID/exe" || true)"
echo "    nvpanel-daemon (PID $DAEMON_PID): $DAEMON_EXE"
echo "    nvpanel-kde    (PID $KDE_PID): $KDE_EXE"

if [ "$DAEMON_EXE" != "/usr/bin/nvpanel-daemon" ]; then
  echo "Erro: nvpanel-daemon nao esta rodando de /usr/bin/nvpanel-daemon ($DAEMON_EXE)." >&2
  exit 1
fi
if [ "$KDE_EXE" != "/usr/bin/nvpanel-kde" ]; then
  echo "Erro: nvpanel-kde nao esta rodando de /usr/bin/nvpanel-kde ($KDE_EXE)." >&2
  exit 1
fi

echo "==> Instalacao concluida com sucesso. O nvpanel esta disponivel no Menu Iniciar do KDE Plasma 6."
