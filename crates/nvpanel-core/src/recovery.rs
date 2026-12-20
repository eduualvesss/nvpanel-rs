//! Guia puro e somente leitura de recuperacao de bootloader e modo seguro (`nvpanel.safe=1`).
//!
//! Este modulo nunca le nem modifica `/boot`, `/etc/default/grub` ou qualquer arquivo de sistema;
//! apenas gera instrucoes objetivas reutilizaveis pela UI e pela CLI.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecoveryGuideSection {
    pub title: &'static str,
    pub steps: &'static [&'static str],
}

const RECOVERY_SECTIONS: [RecoveryGuideSection; 3] = [
    RecoveryGuideSection {
        title: "systemd-boot (/boot/loader/entries/*.conf)",
        steps: &[
            "Temporario (unico boot): no menu do systemd-boot, pressione 'e' na entrada do kernel, adicione nvpanel.safe=1 ao final da linha 'options' e pressione Enter.",
            "Persistente (manutencao): edite o arquivo correspondente em /boot/loader/entries/*.conf e acrescente nvpanel.safe=1 ao final da linha 'options'. Remova o parametro apos corrigir o perfil.",
        ],
    },
    RecoveryGuideSection {
        title: "GRUB (/etc/default/grub)",
        steps: &[
            "Temporario (unico boot): no menu do GRUB, pressione 'e', localize a linha que inicia com 'linux', adicione nvpanel.safe=1 ao final e pressione Ctrl+X ou F10.",
            "Persistente (manutencao): adicione nvpanel.safe=1 em GRUB_CMDLINE_LINUX_DEFAULT dentro de /etc/default/grub e regenere a configuracao com: sudo grub-mkconfig -o /boot/grub/grub.cfg",
        ],
    },
    RecoveryGuideSection {
        title: "Reset de emergencia e limpeza do perfil de boot",
        steps: &[
            "Para restaurar a GPU imediatamente para stock: sudo /usr/bin/nvpanel-daemon --reset",
            "Inspecione /var/lib/nvpanel/applying.lock.crashed para diagnosticar travamentos ou crashes anteriores.",
            "Para impedir reaplicacao automatica no proximo boot, remova /etc/nvpanel/boot.toml (o daemon iniciara em stock).",
            "Aviso: o nvpanel-rs nunca altera arquivos de bootloader automaticamente.",
        ],
    },
];

/// Retorna as secoes estruturadas do guia de recuperacao de bootloader.
pub fn bootloader_recovery_sections() -> &'static [RecoveryGuideSection] {
    &RECOVERY_SECTIONS
}

/// Gera o guia completo em texto plano (sem emojis e sem travessoes longos).
pub fn bootloader_recovery_guide() -> String {
    let mut lines = Vec::new();
    lines.push(String::from(
        "=== Guia de Recuperacao de Bootloader (nvpanel-rs) ===",
    ));
    lines.push(String::from(
        "Use estes passos caso um perfil de boot cause instabilidade ou tela preta.",
    ));
    lines.push(String::from(
        "O nvpanel-rs opera apenas como instrucao de leitura e nunca edita /boot ou /etc/default/grub.",
    ));

    for section in &RECOVERY_SECTIONS {
        lines.push(String::new());
        lines.push(format!("[{}]", section.title));
        for (idx, step) in section.steps.iter().enumerate() {
            lines.push(format!("{}. {step}", idx + 1));
        }
    }

    lines.join("\n")
}

/// Resumo compacto para inclusao no relatorio de diagnostico.
pub fn bootloader_recovery_summary() -> &'static str {
    "nvpanel.safe=1 via systemd-boot (/boot/loader/entries/*.conf) ou GRUB (/etc/default/grub + grub-mkconfig); reset de emergencia: sudo /usr/bin/nvpanel-daemon --reset"
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_clean_ascii(text: &str, ctx: &str) {
        assert!(
            text.is_ascii(),
            "{ctx} contem caractere nao-ASCII: {text:?}"
        );
        assert!(!text.contains('\u{2013}'), "{ctx} contem en-dash");
        assert!(!text.contains('\u{2014}'), "{ctx} contem em-dash");
        assert!(
            !text.chars().any(|c| {
                let code = c as u32;
                (0x1F000..=0x1FAFF).contains(&code) || (0x2600..=0x27BF).contains(&code)
            }),
            "{ctx} contem emoji"
        );
    }

    #[test]
    fn recovery_sections_guide_and_summary_are_pure_ascii_and_consistent() {
        let sections = bootloader_recovery_sections();
        assert_eq!(sections.len(), 3);

        let guide = bootloader_recovery_guide();
        let summary = bootloader_recovery_summary();

        assert_clean_ascii(&guide, "guide");
        assert_clean_ascii(summary, "summary");

        for section in sections {
            assert!(!section.title.is_empty());
            assert_eq!(section.title.trim(), section.title);
            assert!(!section.steps.is_empty());
            assert_clean_ascii(section.title, "section.title");
            assert!(guide.contains(&format!("[{}]", section.title)));

            for (idx, step) in section.steps.iter().enumerate() {
                assert!(!step.is_empty());
                assert_eq!(step.trim(), *step);
                assert_clean_ascii(step, "section.step");
                assert!(guide.contains(&format!("{}. {step}", idx + 1)));
            }
        }

        for needle in [
            "nvpanel.safe=1",
            "systemd-boot",
            "/boot/loader/entries/*.conf",
            "GRUB",
            "/etc/default/grub",
            "grub-mkconfig",
            "nvpanel-daemon --reset",
        ] {
            assert!(
                summary.contains(needle),
                "item ausente no summary: {needle}"
            );
        }
    }
}
