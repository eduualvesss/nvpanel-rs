# Relatorio de Alteracoes: Fase B (Redesign 1:1 do `nvpanel-ui` Alinhado ao Prototipo Oficial)

- **Data:** 2026-12-20 19:12 (-03:00)
- **Escopo:** Alinhamento de governanca visual, design system oficial, fontes `Inter` + `JetBrains Mono`, refatoracao modular do monolito `app.rs`, shell de 5 zonas fixas, modelo `Applied vs Staged` e implementacao completa das 10 telas conectadas ao backend real da Fase A.
- **Commit:** nao realizado automaticamente (`SUDO_NOPASSWD=no`; instalacao `./install.sh` pendente de execucao interativa pelo usuario).

## 1. Governanca Visual, Icone SVG e CI

- `GEMINI.md` (Regra 5): atualizada com aprovacao explicita do usuario para manter 100% flat (zero sombras projetadas, zero gradientes, zero emojis, zero travessoes, zero icones Lucide) adotando a paleta `#76b900` e raios controlados (`4px`/`5px`/`6px`/`9px`/`10px`, slider thumb `3px`, icone SVG `rx="4"`).
- `system/icons/nvpanel.svg`: substituido pelo logo geometrico minimalista `N` do prototipo (`#1d2128` com borda `#76b900` `rx="4"` e path geometrico `N` em `#76b900`).
- `scripts/ci-check.sh`:
  - Validacao SVG atualizada para aceitar `rx`/`ry` em `("0", "0.0", "4", "4.0")`.
  - Loop de higiene de texto atualizado para ignorar arquivos binarios `.pkg.tar.zst`/`.pkg.tar.xz`/`.tar.gz`/`.tar.zst` em `packaging/arch/`.

## 2. Design System, Tokens e Fontes

- `crates/nvpanel-ui/src/theme.rs`:
  - Paleta exata oficial: `BG_BACKDROP` (`#0b0d10`), `BG_APP` (`#121417`), `BG_SURFACE` (`#171a1f`), `BG_PANEL` (`#1d2128`), `BG_HOVER` (`#242933`), `BORDER` (`#2a303a`), `CHART_GRID` (`#222730`), `CHART_REF_LINE` (`#3b4452`), `ACCENT_NV` (`#76b900`), `ACCENT_NV_HOVER` (`#84cc08`), `ACCENT_NV_TINT` (`rgba(118,185,0,0.14)`), `TEXT_PRIMARY` (`#e8edf2`), `TEXT_SECONDARY` (`#98a2b3`), `TEXT_MUTED` (`#667085`), `SEMANTIC_OK` (`#3ecf8e`), `SEMANTIC_WARN` (`#f59e0b`), `SEMANTIC_ERR` (`#ef4444`).
  - Raios controlados: `RADIUS_WINDOW=10.0`, `RADIUS_CARD=6.0`, `RADIUS_CONTROL=5.0`, `RADIUS_COMPACT=4.0`, `RADIUS_PILL=9.0`, `RADIUS_SLIDER_THUMB=3.0`.
  - Tipografia deterministica via `load_system_fonts()` (carrega `Inter Variable`/`Inter` e `JetBrains Mono`/`JetBrainsMono Nerd Font Mono` em runtime sem inflar o binario) com helpers `font_ui*()` e `font_mono*()`.
  - Novos estilos: `toggler_style`, `status_pill_button_style`, `monitor_card_style`, `segmented_button_style`, `ghost_button_style`, `nav_item_style`, `nv_accent_bar_style`, `dropdown_panel_style`, `modal_card_style`, `scrim_style`, `toast_style`, `slider_style` (`width: 4.0`, thumb `13px`, `radius: 3.0`).
  - Testes unitarios atualizados validando raios oficiais, zero sombras, zero gradientes, zero branco puro e contraste WCAG AA >= 4.5:1 em todos os pares semanticos.
- `crates/nvpanel-ui/src/main.rs`: registra fontes carregadas, define `default_font(theme::font_ui())` e `window_size(Size::new(1240.0, 800.0))` mantendo decoracoes nativas do KWin (SSD).

## 3. Refatoracao Modular e Shell de 5 Zonas

- `crates/nvpanel-ui/src/lib.rs`: exporta `app`, `ipc`, `shell`, `staged`, `state`, `theme`, `views` preservando `ensure_not_root` e `is_effective_root_status`.
- `crates/nvpanel-ui/src/state.rs`: enums `Category` (5), `Screen` (10), `PollingInterval`, `LogFilter`, `ThreeDScope`, `ColorChannelSelection`, `TimingChoice`, `TelemetryHistory` (120 amostras), `LogRecord`, `NewProfileModal`, `ToastState`, `THREE_D_OPTIONS`, parser EDID local (std puro) e `Message`.
- `crates/nvpanel-ui/src/staged.rs`: modelo **Applied vs Staged** (`TuningState`, `ColorState`, `DisplayState`, `ThreeDState`, `AppSettingsSnapshot`, `compute_diff`, `build_profile`). Nenhuma edicao dispara D-Bus diretamente.
- `crates/nvpanel-ui/src/shell.rs`: 5 zonas fixas (Top Header `38px`, Barra Utilitaria `34px`, Sidebar Arvore `255px` expansivel com barra esquerda `2px #76b900`, Area Principal com breadcrumb + badge + `max_width(960)`, Rodape Persistente `48px`) + overlays `stack!` (menus dropdown, modal `+ Novo Perfil` e Toast flat).
- `crates/nvpanel-ui/src/app.rs`: maquina de estados enxuta com pipeline de `ApplyStagedChanges` em lote, polling dinamico (`500ms/1s/2s`), leitura combinada de logs (`GetRecentLogs()`), exportacao de diagnostico e testes headless de todas as 10 telas.

## 4. Widgets Canvas e as 10 Telas

Views legadas removidas (`display.rs`, `performance.rs`, `profiles.rs`, `diagnostics.rs`) e substituidas por:
- `views/mod.rs`: helpers compartilhados e `LogoCanvas`.
- `views/charts.rs`: `RealtimeLineChart`, `InteractiveVfCurveChart` (stock tracejada + ativa `#76b900` + crosshair/tooltip + drag `13 MHz`), `InteractiveFanCurveChart` (5 nos arrastaveis + linha vertical ambar temp live + critica `#ef4444`) e `ColorPreviewCanvas` (paisagem geometrica flat + 12 swatches RGBCMY/cinzas reagindo em tempo real).
- `views/overview.rs` (Tela 1): 5 KPI cards + 2 tabelas (*Placa de Video*, *Ambiente Linux*) + card 3 colunas *Arquitetura de Processos*.
- `views/realtime.rs` (Tela 2): toolbar Pausar/Retomar, Limpar Historico, Polling `500 ms`/`1 s`/`2 s` + grid 2x2 de graficos live com Min/Max.
- `views/clocks_power.rs` (Tela 3): presets rapidos + 2/3 sliders/inputs (Core, Mem, Power %/W, Temp Limit VBIOS, toggle systemd) + 1/3 card **Resumo: Aplicado vs Pendente**.
- `views/vf_curve.rs` (Tela 4): toolbar (*Achatar 900 mV*, *±15 MHz*, *Resetar*) + 3/4 `InteractiveVfCurveChart` + 1/4 *Inspetor do Ponto* (`±13 MHz`). Exibe aviso honesto somente leitura quando `VF_WRITE_VALIDATED=false` e habilita escrita via `ApplyVfCurve` quando `true`.
- `views/fan_control.rs` (Tela 5): segmentado (`Automatico (VBIOS)` / `Manual (Fixo)` / `Curva Personalizada`), leitura ao vivo, modo manual + Zero RPM e curva 5 nos + Histerese (`2-8 C`), Intervalo e Temp Critica.
- `views/resolution.rs` (Tela 6): diagrama do monitor (`2px #76b900`), lista selecionavel, form inline CVT + validacao EDID em tempo real, taxa de atualizacao e secao honesta *Escala no Wayland* com copia do comando `gamescope -S stretch`.
- `views/desktop_color.rs` (Tela 7): `ColorPreviewCanvas` ao vivo, sliders `Digital Vibrance`, `Gama`, `Brilho`, `Contraste`, SDR/HDR (aviso se HDR desativado), `Saida de Cor` (`RGB`/`YCbCr444`/`YCbCr422`, `Completo`/`Limitado`, Canal R/G/B/Todos).
- `views/manage_3d.rs` (Tela 8): abas Globais/Programa, tabela densa 2 colunas (`KNOWN_ENV_3D_KEYS`) e descricao contextual no rodape.
- `views/app_profiles.rs` (Tela 9): layout 5/12 + 7/12, lista de perfis, modal `+ Novo Perfil`, leases ativos, inspetor completo (Troca Automatica, Executavel, Ventoinha, Vibrance Override, Gamescope, Boot, Exclusao 2 passos, copia Steam).
- `views/daemon_logs.rs` (Tela 10): faixa 3 camadas (`nvpanel-daemon`, `zbus`, `nvpanel-kde`), filtros (`Todos`, `IPC`, `NVML`, `Aviso`), acoes (`Atualizar`, `Reconectar IPC`, `Exportar Diagnostico`, `Limpar Logs`), console monospace `GetRecentLogs()` e card de recuperacao de bootloader.

## 5. Verificacao Final

- `bash scripts/ci-check.sh`: **5/5 aprovado** (`230 passed / 0 failed / 3 ignored`, **0 warnings** no Clippy em `3.06s`, isolamento estrito OK, `zruntime` OK, SVG e `.desktop` OK).
- Higiene de UI (`crates/nvpanel-ui/src/` e `system/icons/nvpanel.svg`): **zero travessoes longos, zero emojis**.
- `./install.sh --build-only`: **23.18s** (incremental release), gerando `packaging/arch/nvpanel-rs-0.1.0-1-x86_64.pkg.tar.zst` (**10,247,606 bytes / 9.8M**).
- `target/release/nvpanel-ui`: **11,938,752 bytes (11.4 MiB / 12M)**.

## 6. Proximo Passo (Instalacao Interativa)

Executar no terminal Fish da raiz do repositorio:

```fish
./install.sh
```

Apos a instalacao, abrir `nvpanel` pelo Menu Iniciar do KDE Plasma 6.
