# Regras Permanentes do Projeto (nvpanel-rs)

Estas regras são obrigatórias para qualquer sessão ou tarefa neste repositório.

1. **Leitura de contexto obrigatória**: No início de qualquer sessão ou tarefa neste repositório, leia obrigatoriamente `docs/CONTEXTO_PROJETO.md`.
2. **Isolamento de privilégios**: Respeite estritamente a separação entre `nvpanel-ui` (nunca root), `nvpanel-kde` (sessão do usuário) e `nvpanel-daemon` (root via systemd com verificação Polkit em todos os métodos mutáveis).
3. **Contratos D-Bus planos**: Não utilize `Option<T>` nem enums heterogêneos na fronteira IPC (`zvariant::Type`).
4. **Trava de escrita na curva V/F**: Mantenha `VF_WRITE_VALIDATED = false` até autorização explícita após teste empírico validado em hardware.
5. **Diretrizes visuais da UI (`nvpanel-ui` em `iced 0.13`)**:
   - Dark mode minimalista e alto contraste.
   - Cantos retos (`border.radius = 0.0`).
   - Sem gradientes fortes.
   - Sem emojis nativos.
   - Sem travessões.
6. **Atualização da memória técnica**: Sempre que uma etapa ou validação em hardware for concluída, atualize `docs/CONTEXTO_PROJETO.md` antes de encerrar a tarefa.
7. **Registro de alterações em `docs/alteracoes/`**: Toda vez que o agente produzir alterações no repositório, salve um arquivo `.md` dentro da pasta já existente `docs/alteracoes/` (sem criar outras pastas paralelas) contendo o relatório de alterações enviado no chat (padrão de nome `YYYY-MM-DD_HHMM-<slug>.md`).
