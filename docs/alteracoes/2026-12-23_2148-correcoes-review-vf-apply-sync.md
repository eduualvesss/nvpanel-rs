# Correcoes de review: V/F, limites termicos, Apply e sincronizacao

- **Escopo:** Validacao e correcao dos 11 apontamentos de review em daemon, worker NVML e UI.
- **Resultado:** Todos os apontamentos foram confirmados no codigo atual e corrigidos; nenhum foi descartado.

## Alteracoes

| Area | Arquivos | Resultado |
|---|---|---|
| V/F no daemon | `crates/nvpanel-daemon/src/dbus_service.rs` | Merge de requests parciais com os offsets anteriores antes de selecionar o modo; preserva offsets omitidos e mapas totalmente zero; mapa vazio permanece reset completo. A curva base resultante e validada antes de atualizar o perfil. |
| Limites termicos | `crates/nvpanel-daemon/src/hw/nvml.rs`, `crates/nvpanel-daemon/src/hw/worker.rs` | Mantem o candidato persistido quando a faixa NVML nao esta disponivel e revalida quando a leitura se recupera. Evita writes quando nao ha snapshot restauravel, trata suporte ausente para o limite padrao sem alterar hardware e limita rollback as alteracoes realmente feitas. |
| Plano Apply | `crates/nvpanel-ui/src/app/apply.rs`, `crates/nvpanel-ui/src/app/mod.rs`, `crates/nvpanel-ui/src/state/messages.rs` | Mantem a persistencia de perfil/boot pendente separada dos diffs de hardware para permitir retry apos falha. Helpers de producao seguem reexportados; `validate_batch_apply_plan` e reexportado apenas em testes. |
| Sincronizacao e V/F na UI | `crates/nvpanel-ui/src/app/sync.rs`, `crates/nvpanel-ui/src/app/update.rs` | Snapshot forcado sincroniza somente dominios inalterados desde a captura. Leituras V/F antigas sao invalidadas durante Apply e uma leitura nova e solicitada ao concluir. Evita reset V/F vazio redundante apos aplicar perfil `NvmlOffset`. |
| Operacoes de perfil | `crates/nvpanel-ui/src/app/update.rs`, `crates/nvpanel-ui/src/app/update_profiles.rs` | Cada selecao rapida invalida requests anteriores, Applies de perfil nomeado nao se sobrepoem, e a exclusao so altera selecao/staging apos sucesso. |
| Compatibilidade do teste E2E | `tests/tests/e2e_08_ui_headless.rs` | Atualiza o caso de erro para a forma atual da mensagem `BatchApplyFinished`. |

## Validacao

- `cargo clippy --workspace --all-targets -- -D warnings`: OK.
- `cargo test --workspace --no-fail-fast`: OK; nenhuma falha, 3 testes ignorados.
- `git diff --check`: OK.
- Nenhuma validacao em hardware foi executada nesta tarefa.
