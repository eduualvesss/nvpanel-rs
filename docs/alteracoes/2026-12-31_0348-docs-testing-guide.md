# 2026-12-31 03:48 - docs-testing-guide

## Alteracoes realizadas

- Adicionado `docs/TESTING.md` documentando:
  - Testes headless unitarios/E2E via `./scripts/ci-check.sh` e build isolado do daemon E2E (`target/e2e-test-daemon`).
  - Variaveis de ambiente e todos os campos JSON de `FaultInjectingBackend` conferidos diretamente em `crates/nvpanel-daemon/src/hw/test_backend.rs` e `crates/nvpanel-daemon/src/main.rs`.
  - As 3 sondas manuais `#[ignore]` de hardware real com comandos `cargo test` exatos e pre-condicoes de seguranca (`real_hardware_readonly_probe_smoke_test`, `real_hardware_nvapi_vf_readonly_smoke_test`, `real_hardware_nvapi_vf_write_safe_smoke_test`).
- Vinculado `docs/TESTING.md` a partir de `CONTRIBUTING.md` e atualizada a referencia cruzada apos sincronizacao com `main`.

## Verificacao

- Sem emojis e sem travessoes (`\u2013` / `\u2014`) nos arquivos adicionados.
- `git diff --check` aprovado.
- `./scripts/ci-check.sh` nao foi executado neste ambiente (alteracao somente de documentacao).
