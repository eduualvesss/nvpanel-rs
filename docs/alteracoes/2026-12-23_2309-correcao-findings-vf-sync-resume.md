# Correcao de findings V/F, sincronizacao e resume

- **Escopo:** Validacao dos tres findings da UI/core e do finding adicional no teste de resume do daemon.
- **Resultado:** Tres findings validos corrigidos. O apontamento sobre o re-export em `app/mod.rs` foi verificado e pulado: `format_vf_voltage_mv` e `parse_vf_cap_uv` ja sao exportados sem `#[cfg(test)]`.

## Alteracoes

| Area | Arquivos | Resultado |
|---|---|---|
| Monotonicidade V/F | `crates/nvpanel-core/src/vf.rs` | Sem `f_cap_khz`, usa a frequencia efetiva da ancora como cap; a validacao seguinte agora rejeita quedas superiores ao limite de snap. Adicionado teste para queda grande. |
| Resumo do cap na sincronizacao | `crates/nvpanel-ui/src/app/sync.rs`, `crates/nvpanel-ui/src/app/mod.rs` | Os handlers comparam core offset e mapa V/F staged antes/depois da sincronizacao e limpam `vf_active_cap` apenas quando esse estado muda. Testes cobrem mudanca de offsets/modo nos dois fluxos e preservacao quando a leitura pos-Apply nao altera o staged. |
| Resume do daemon | `crates/nvpanel-daemon/src/dbus_service.rs` | O teste limpa os offsets V/F do mock antes de `handle_system_resume`, simulando o reset do driver e mantendo as assercoes de reaplicacao. |

## Validacao

- Testes direcionados de `nvpanel-core`, `nvpanel-ui` e `nvpanel-daemon`: OK.
- `cargo clippy --workspace --all-targets -- -D warnings`: OK.
- `cargo test --workspace --no-fail-fast`: OK; sem falhas, 3 testes ignorados.
- `cargo fmt --all -- --check` e `git diff --check`: OK.
- Nenhuma validacao em hardware foi executada.
