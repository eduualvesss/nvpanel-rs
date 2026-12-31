//! Tela 3: Clocks & Limite de Energia (presets + 2/3 controles + 1/3 Aplicado vs Pendente).

use crate::app::NvPanelApp;
use crate::staged::{compute_diff, ChangeDomain};
use crate::state::{Message, ServiceStatus};
use crate::theme::{self, BadgeTone};
use crate::views::{offline_service_banner, section_card, status_badge};
use iced::widget::{button, column, container, row, slider, text, text_input, toggler, Space};
use iced::{Alignment, Element, Length};
use nvpanel_core::{
    CORE_OFFSET_MAX_MHZ, CORE_OFFSET_MIN_MHZ, MEM_OFFSET_MAX_MHZ, MEM_OFFSET_MIN_MHZ,
};

pub fn view(app: &NvPanelApp) -> Element<'_, Message> {
    if let ServiceStatus::Offline(err) = &app.daemon_status {
        return offline_service_banner(
            "Daemon GPU (org.nvpanel.Daemon) indisponivel",
            err,
            "Os ajustes de clocks e energia exigem org.nvpanel.Daemon ativo.",
            Message::ReconnectDaemon,
        );
    }

    // Faixa de presets rapidos
    let mut presets_row = row![text("Presets")
        .font(theme::font_ui())
        .size(theme::TEXT_LABEL)
        .color(theme::TEXT_MUTED),]
    .spacing(6)
    .align_y(Alignment::Center);

    let mut presets = vec![String::from("stock")];
    for p in &app.saved_profiles {
        if !presets.contains(p) {
            presets.push(p.clone());
        }
    }
    for name in presets.into_iter().take(6) {
        let active = app.staged.tuning.profile_name == name;
        let label = name.clone();
        presets_row = presets_row.push(
            button(
                text(label)
                    .font(theme::font_mono_medium())
                    .size(theme::TEXT_LABEL),
            )
            .padding([4.0, 10.0])
            .style(theme::segmented_button_style(active))
            .on_press(Message::SelectQuickPreset(name)),
        );
    }
    let presets_bar = container(presets_row)
        .padding([10.0, 12.0])
        .width(Length::Fill)
        .style(theme::card_style);

    let (p_min_mw, p_def_mw, p_max_mw) = app
        .telemetry
        .as_ref()
        .map(|t| {
            (
                t.power_min_mw.max(1_000),
                t.power_default_mw.max(1_000),
                t.power_max_mw.max(t.power_min_mw.max(1_000) + 1_000),
            )
        })
        .unwrap_or((60_000, 120_000, 140_000));

    let power_watts = f64::from(app.staged.tuning.power_limit_mw) as f32 / 1000.0;
    let power_min_w = f64::from(p_min_mw) as f32 / 1000.0;
    let power_max_w = f64::from(p_max_mw) as f32 / 1000.0;
    let power_pct =
        (f64::from(app.staged.tuning.power_limit_mw) / f64::from(p_def_mw) * 100.0) as f32;
    let power_min_pct = (f64::from(p_min_mw) / f64::from(p_def_mw) * 100.0) as f32;
    let power_max_pct = (f64::from(p_max_mw) / f64::from(p_def_mw) * 100.0) as f32;

    let temp_limit_c = app.staged.tuning.temp_limit_c;
    let def_temp_limit_c = app
        .telemetry
        .as_ref()
        .map(|t| t.default_temp_limit_c)
        .filter(|&v| v > 0)
        .unwrap_or(83);
    let temp_range = app.temp_limit_range_c();
    let temp_block: Element<'_, Message> = if let Some((t_min, t_max)) = temp_range {
        column![
            row![
                text("Limite de Temperatura (Acoustic Target)")
                    .font(theme::font_ui_medium())
                    .size(theme::TEXT_BODY)
                    .color(theme::TEXT_PRIMARY),
                Space::with_width(Length::Fill),
                text(format!("{temp_limit_c} C (padrao {def_temp_limit_c} C)"))
                    .font(theme::font_mono_semibold())
                    .size(theme::TEXT_BODY)
                    .color(theme::TEXT_PRIMARY),
            ]
            .align_y(Alignment::Center),
            row![
                slider(
                    t_min as f32..=t_max as f32,
                    temp_limit_c.clamp(t_min, t_max) as f32,
                    |v| Message::TempLimitChanged(v.round() as u32),
                )
                .step(1.0_f32)
                .width(Length::Fill)
                .style(theme::slider_style),
                text_input("83", &app.temp_limit_input)
                    .on_input(Message::TempLimitInputChanged)
                    .font(theme::font_mono())
                    .size(theme::TEXT_BODY)
                    .padding([5.0, 8.0])
                    .width(Length::Fixed(86.0))
                    .style(theme::text_input_style),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
            row![
                text(format!("Min {t_min} C"))
                    .font(theme::font_mono())
                    .size(theme::TEXT_MICRO)
                    .color(theme::TEXT_MUTED),
                Space::with_width(Length::Fill),
                text(format!("Max {t_max} C (VBIOS)"))
                    .font(theme::font_mono())
                    .size(theme::TEXT_MICRO)
                    .color(theme::TEXT_MUTED),
            ],
        ]
        .spacing(6)
        .into()
    } else {
        container(
            row![
                column![
                    text("Limite de Temperatura (Acoustic Target)")
                        .font(theme::font_ui_medium())
                        .size(theme::TEXT_BODY)
                        .color(theme::TEXT_PRIMARY),
                    text(format!(
                        "Valor atual reportado pela VBIOS/NVML (padrao {def_temp_limit_c} C)."
                    ))
                    .font(theme::font_ui())
                    .size(theme::TEXT_MICRO)
                    .color(theme::TEXT_MUTED),
                ]
                .spacing(2)
                .width(Length::Fill),
                status_badge(format!("{temp_limit_c} C (VBIOS)"), BadgeTone::Neutral),
            ]
            .align_y(Alignment::Center)
            .width(Length::Fill),
        )
        .padding(10)
        .width(Length::Fill)
        .style(theme::inset_surface_style)
        .into()
    };

    // 2/3 controles
    let controls = column![
        // Core Offset
        column![
            row![
                text("Core Clock Offset (GPCCLK)")
                    .font(theme::font_ui_medium())
                    .size(theme::TEXT_BODY)
                    .color(theme::TEXT_PRIMARY),
                Space::with_width(Length::Fill),
                text(format!("{:+} MHz", app.staged.tuning.core_offset_mhz))
                    .font(theme::font_mono_semibold())
                    .size(theme::TEXT_BODY)
                    .color(theme::ACCENT_NV),
            ]
            .align_y(Alignment::Center),
            row![
                slider(
                    CORE_OFFSET_MIN_MHZ as f32..=CORE_OFFSET_MAX_MHZ as f32,
                    app.staged.tuning.core_offset_mhz as f32,
                    |v| Message::CoreOffsetChanged(v.round() as i32),
                )
                .width(Length::Fill)
                .style(theme::slider_style),
                text_input("0", &app.core_offset_input)
                    .on_input(Message::CoreOffsetInputChanged)
                    .font(theme::font_mono())
                    .size(theme::TEXT_BODY)
                    .padding([5.0, 8.0])
                    .width(Length::Fixed(86.0))
                    .style(theme::text_input_style),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
        ]
        .spacing(6),
        // Memory Offset
        column![
            row![
                text("Memory Clock Offset (NVML)")
                    .font(theme::font_ui_medium())
                    .size(theme::TEXT_BODY)
                    .color(theme::TEXT_PRIMARY),
                Space::with_width(Length::Fill),
                text(format!("{:+} MHz", app.staged.tuning.mem_offset_mhz))
                    .font(theme::font_mono_semibold())
                    .size(theme::TEXT_BODY)
                    .color(theme::TEXT_PRIMARY),
            ]
            .align_y(Alignment::Center),
            row![
                slider(
                    MEM_OFFSET_MIN_MHZ as f32..=MEM_OFFSET_MAX_MHZ as f32,
                    app.staged.tuning.mem_offset_mhz as f32,
                    |v| Message::MemOffsetChanged(v.round() as i32),
                )
                .width(Length::Fill)
                .style(theme::slider_style),
                text_input("0", &app.mem_offset_input)
                    .on_input(Message::MemOffsetInputChanged)
                    .font(theme::font_mono())
                    .size(theme::TEXT_BODY)
                    .padding([5.0, 8.0])
                    .width(Length::Fixed(86.0))
                    .style(theme::text_input_style),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
            text(vram_offset_caption(
                app.telemetry.as_ref().map(|t| t.name.as_str()),
            ))
            .font(theme::font_ui())
            .size(theme::TEXT_MICRO)
            .color(theme::TEXT_MUTED),
        ]
        .spacing(6),
        // Power Limit (sincronizado W e %)
        column![
            row![
                text("Limite de Energia (Power Limit)")
                    .font(theme::font_ui_medium())
                    .size(theme::TEXT_BODY)
                    .color(theme::TEXT_PRIMARY),
                Space::with_width(Length::Fill),
                text(format!("{power_pct:.0}% | {power_watts:.1} W"))
                    .font(theme::font_mono_semibold())
                    .size(theme::TEXT_BODY)
                    .color(theme::TEXT_PRIMARY),
            ]
            .align_y(Alignment::Center),
            row![
                slider(
                    power_min_w..=power_max_w,
                    power_watts,
                    Message::PowerLimitWattsChanged
                )
                .step(1.0_f32)
                .width(Length::Fill)
                .style(theme::slider_style),
                text_input("120.0", &app.power_limit_input)
                    .on_input(Message::PowerLimitInputChanged)
                    .font(theme::font_mono())
                    .size(theme::TEXT_BODY)
                    .padding([5.0, 8.0])
                    .width(Length::Fixed(86.0))
                    .style(theme::text_input_style),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
            row![
                text(format!("Min {power_min_w:.0} W ({power_min_pct:.0}%)"))
                    .font(theme::font_mono())
                    .size(theme::TEXT_MICRO)
                    .color(theme::TEXT_MUTED),
                Space::with_width(Length::Fill),
                text(format!("Max {power_max_w:.0} W ({power_max_pct:.0}%)"))
                    .font(theme::font_mono())
                    .size(theme::TEXT_MICRO)
                    .color(theme::TEXT_MUTED),
            ],
        ]
        .spacing(6),
        // Temp Limit (editavel via NVML AcousticCurr quando VBIOS declara Min/Max)
        temp_block,
        toggler(app.staged.tuning.persist_boot)
            .label("Persistir configuracoes ao iniciar o daemon (systemd)")
            .on_toggle(Message::TogglePersistBoot)
            .text_size(theme::TEXT_BODY)
            .style(theme::toggler_style),
    ]
    .spacing(16)
    .width(Length::Fill);

    // 1/3 Resumo: Aplicado vs Pendente
    let diff = compute_diff(&app.applied, &app.staged);
    let tuning_diff: Vec<_> = diff
        .into_iter()
        .filter(|c| matches!(c.domain, ChangeDomain::Tuning | ChangeDomain::VfCurve))
        .collect();

    let summary_body: Element<'_, Message> = if tuning_diff.is_empty() {
        column![
            status_badge("Sincronizado", BadgeTone::Success),
            text("Nenhuma alteracao de clocks ou energia pendente. Ajuste os controles ao lado para preparar o envio via zbus.")
                .font(theme::font_ui())
                .size(theme::TEXT_LABEL)
                .color(theme::TEXT_SECONDARY),
        ]
        .spacing(8)
        .width(Length::Fill)
        .into()
    } else {
        let mut list = column![].spacing(8).width(Length::Fill);
        for item in tuning_diff {
            list = list.push(
                container(
                    column![
                        text(item.label)
                            .font(theme::font_ui())
                            .size(theme::TEXT_LABEL)
                            .color(theme::TEXT_SECONDARY),
                        text(format!("{} -> {}", item.from, item.to))
                            .font(theme::font_mono_semibold())
                            .size(theme::TEXT_BODY)
                            .color(theme::SEMANTIC_WARN),
                    ]
                    .spacing(2),
                )
                .padding([8.0, 10.0])
                .width(Length::Fill)
                .style(theme::inset_surface_style),
            );
        }
        list.into()
    };

    let main_grid = row![
        container(section_card("Clocks, Energia e Persistencia", controls))
            .width(Length::FillPortion(2)),
        container(section_card("Resumo: Aplicado vs Pendente", summary_body))
            .width(Length::FillPortion(1)),
    ]
    .spacing(12)
    .width(Length::Fill);

    column![presets_bar, main_grid]
        .spacing(14)
        .width(Length::Fill)
        .into()
}

pub(crate) const VRAM_OFFSET_NOTE_PASCAL_GDDR5: &str =
    "Nota Pascal/GDDR5: NVML aplica valor bruto (~0.5x efetivo em MCLK real).";
pub(crate) const VRAM_OFFSET_NOTE_GENERIC: &str =
    "Nota NVML: o offset de VRAM e aplicado em taxa efetiva bruta reportada pelo driver (a escala MCLK varia conforme GDDR6/GDDR6X/GDDR7).";

pub(crate) fn is_maxwell_or_pascal_gddr5_gpu(gpu_name: &str) -> bool {
    let upper = gpu_name.to_ascii_uppercase();
    let tokens: Vec<&str> = upper
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty())
        .collect();

    if tokens.contains(&"RTX") {
        return false;
    }

    for window in tokens.windows(2) {
        if matches!(window[0], "GTX" | "GT") {
            let digits: String = window[1].chars().take_while(char::is_ascii_digit).collect();
            if let Ok(model) = digits.parse::<u32>() {
                if (900..=1099).contains(&model) {
                    return true;
                }
            }
        }
        if window[0] == "TITAN" && matches!(window[1], "X" | "XP") {
            return true;
        }
    }

    false
}

pub(crate) fn vram_offset_caption(gpu_name: Option<&str>) -> &'static str {
    match gpu_name {
        Some(name) if is_maxwell_or_pascal_gddr5_gpu(name) => VRAM_OFFSET_NOTE_PASCAL_GDDR5,
        _ => VRAM_OFFSET_NOTE_GENERIC,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vram_offset_caption_shows_gddr5_hint_for_maxwell_and_pascal_gpus() {
        for name in [
            "NVIDIA GeForce GTX 1060 6GB",
            "NVIDIA GeForce GTX 1080 Ti",
            "NVIDIA GeForce GTX 1050 Ti",
            "NVIDIA GeForce GTX 970",
            "NVIDIA GeForce GTX 980M",
            "NVIDIA GeForce GT 1030",
            "NVIDIA TITAN Xp",
        ] {
            assert_eq!(
                vram_offset_caption(Some(name)),
                VRAM_OFFSET_NOTE_PASCAL_GDDR5,
                "expected Pascal/GDDR5 hint for {name}"
            );
        }
    }

    #[test]
    fn vram_offset_caption_shows_neutral_note_for_turing_ampere_ada_blackwell_and_unknown() {
        for name in [
            "NVIDIA GeForce GTX 1660 SUPER",
            "NVIDIA GeForce RTX 2060",
            "NVIDIA GeForce RTX 3080",
            "NVIDIA GeForce RTX 4070",
            "NVIDIA GeForce RTX 5090",
            "Unknown GPU",
            "",
        ] {
            assert_eq!(
                vram_offset_caption(Some(name)),
                VRAM_OFFSET_NOTE_GENERIC,
                "expected architecture-neutral note for {name}"
            );
        }
        assert_eq!(vram_offset_caption(None), VRAM_OFFSET_NOTE_GENERIC);
    }
}
