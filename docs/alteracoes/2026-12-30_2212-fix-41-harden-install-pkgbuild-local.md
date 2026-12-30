# Relatorio de Alteracoes: Issue #41 (Endurecimento de `install.sh` e `packaging/arch/PKGBUILD.local`)

- **Data**: 2026-12-30 22:12
- **Issue**: #41
- **Branch**: `fix/41-harden-install-and-pkgbuild-local`

## Causa Raiz

- `install.sh` nao bloqueava execucao como `EUID == 0` antecipadamente, falhando tardiamente ao invocar `makepkg`.
- `install.sh` executava `systemctl enable --now` seguido imediatamente de `systemctl restart` nos servicos `nvpanel-daemon.service` e `nvpanel-kde.service`, causando duplo ciclo de aplicacao/reset de GPU e EDID em instalacoes novas.
- `packaging/arch/PKGBUILD.local` compilava sem `--locked` e omitia a auditoria de `test-backend` caso `strings` estivesse ausente (sem checar `nm` nem falhar fechado).

## Alteracoes Realizadas

- `install.sh`:
  - Adicionada guarda fail-fast rejeitando `EUID == 0` com instrucao clara antes do `makepkg`.
  - Substituido `enable --now` + `restart` por `enable` + `restart` em `nvpanel-daemon.service` e `nvpanel-kde.service`.
- `packaging/arch/PKGBUILD.local`:
  - Adicionado `--locked` ao `cargo build --release --locked --no-default-features --workspace`.
  - Auditoria fail-closed de ausencia de `NVPANEL_TEST_BACKEND_ACTIVE|FaultInjectingBackend` via `nm --defined-only` e `strings`, retornando erro se ambos estiverem indisponiveis.
- `docs/CONTEXTO_PROJETO.md`: registro minimo da correcao da issue #41.

## Verificacao

- `bash -n install.sh packaging/arch/PKGBUILD.local` aprovado.
- `./scripts/ci-check.sh`: etapas `[0/6]` a `[6/6]` aprovadas com `0 warnings` (validacao estatica e suite completa do workspace; instalacao no sistema real nao executada neste PR).
