# Regras Permanentes do Projeto (nvpanel-rs)

Estas regras são obrigatórias para qualquer sessão ou tarefa neste repositório.

1. **Leitura de contexto obrigatória**: No início de qualquer sessão ou tarefa neste repositório, leia obrigatoriamente `docs/CONTEXTO_PROJETO.md`.
2. **Isolamento de privilégios**: Respeite estritamente a separação entre `nvpanel-ui` (nunca root), `nvpanel-kde` (sessão do usuário) e `nvpanel-daemon` (root via systemd com verificação Polkit em todos os métodos mutáveis).
3. **Contratos D-Bus planos**: Não utilize `Option<T>` nem enums heterogêneos na fronteira IPC (`zvariant::Type`).
4. **Trava de escrita na curva V/F**: Mantenha `VF_WRITE_VALIDATED = false` até autorização explícita após teste empírico validado em hardware.
5. **Diretrizes visuais da UI (`nvpanel-ui` em `iced 0.13`)**:
   - Dark mode tecnico minimalista e 100% flat (zero sombras projetadas, zero gradientes na interface, zero icones Lucide).
   - Paleta oficial: backdrop `#0b0d10`, app `#121417`, surface `#171a1f`, panel `#1d2128`, hover `#242933`, bordas `#2a303a`, acento NVIDIA `#76b900` (`#84cc08` hover, `rgba(118, 185, 0, 0.14)` tint), texto `#e8edf2`/`#98a2b3`/`#667085`, semanticas `#3ecf8e`/`#f59e0b`/`#ef4444`.
   - Tipografia: `Inter` (UI) e `JetBrains Mono` (todos os valores numericos, status D-Bus, pendencias e console de logs).
   - Raios controlados oficiais: janela `10px`, cards `6px`, botoes/inputs/selects `5px`, badges/nav/canvas `4px`, toggle pill `9px`, slider thumb `3px` (icone SVG `rx="4"`).
   - Sem emojis nativos.
   - Sem travessões.
6. **Atualização da memória técnica**: Sempre que uma etapa ou validação em hardware for concluída, atualize `docs/CONTEXTO_PROJETO.md` antes de encerrar a tarefa.
7. **Registro de alterações em `docs/alteracoes/`**: Toda vez que o agente produzir alterações no repositório, salve um arquivo `.md` dentro da pasta já existente `docs/alteracoes/` (sem criar outras pastas paralelas) contendo o relatório de alterações enviado no chat (padrão de nome `YYYY-MM-DD_HHMM-<slug>.md`).
