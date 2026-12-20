//! Aba Performance: Power Limit, Core/Mem Offset, controle de ventoinhas com
//! editor de curva + grafico vetorial e visualizador da curva V/F somente leitura.

use crate::app::{Message, NvPanelApp, ServiceStatus};
use crate::theme::{self, BadgeTone};
use crate::views::charts::{vf_chart_bounds, FanCurveChart, VfCurveChart};
use crate::views::{offline_service_banner, safe_mode_banner, section_card, status_badge};
use iced::widget::canvas::Canvas;
use iced::widget::{button, column, container, row, slider, text, text_input, Space};
use iced::{Alignment, Element, Length};
use nvpanel_core::{
    CoreMode, CoreTuning, FanCurveConfig, FanCurvePoint, FanMode, FanTarget, GpuProfile,
    GpuTelemetry, CORE_OFFSET_MAX_MHZ, CORE_OFFSET_MIN_MHZ, MAX_FAN_CURVE_POINTS,
    MEM_OFFSET_MAX_MHZ, MEM_OFFSET_MIN_MHZ,
};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PerformanceCoreChoice {
    Stock,
    NvmlOffset,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FanCurvePointDraft {
    pub temp_input: String,
    pub speed_input: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PerformanceForm {
    pub source_profile_name: String,
    pub power_limit_watts: f32,
    pub power_limit_input: String,
    pub core_choice: PerformanceCoreChoice,
    pub core_offset_mhz: i32,
    pub core_offset_input: String,
    pub mem_offset_mhz: i32,
    pub mem_offset_input: String,
    pub fan_mode: FanMode,
    pub manual_fan_speed: u8,
    pub fan_curve_points: Vec<FanCurvePointDraft>,
    pub hysteresis_input: String,
    pub critical_temp_input: String,
}

impl Default for PerformanceForm {
    fn default() -> Self {
        let curve = FanCurveConfig::default();
        Self {
            source_profile_name: String::from("stock"),
            power_limit_watts: 120.0,
            power_limit_input: String::from("120.0"),
            core_choice: PerformanceCoreChoice::Stock,
            core_offset_mhz: 0,
            core_offset_input: String::from("0"),
            mem_offset_mhz: 0,
            mem_offset_input: String::from("0"),
            fan_mode: FanMode::Auto,
            manual_fan_speed: 50,
            fan_curve_points: curve_points_to_drafts(&curve.points),
            hysteresis_input: curve.hysteresis_c.to_string(),
            critical_temp_input: curve.critical_temp_c.to_string(),
        }
    }
}

fn curve_points_to_drafts(points: &[FanCurvePoint]) -> Vec<FanCurvePointDraft> {
    points
        .iter()
        .map(|p| FanCurvePointDraft {
            temp_input: p.temp_c.to_string(),
            speed_input: p.speed_percent.to_string(),
        })
        .collect()
}

/// Parser decimal exato de Watts para miliwatts (delegado a `nvpanel_core::parse_decimal_to_milli`).
pub fn parse_watts_to_mw(input: &str) -> Result<u32, String> {
    nvpanel_core::parse_decimal_to_milli(input, "Power Limit")
}

impl PerformanceForm {
    pub fn from_telemetry(t: &GpuTelemetry) -> Self {
        let power_mw = if t.power_limit_mw > 0 {
            t.power_limit_mw
        } else if t.power_default_mw > 0 {
            t.power_default_mw
        } else {
            120_000
        };
        let watts = f64::from(power_mw) / 1000.0;
        let core_choice = if t.core_offset_mhz != 0 || t.mem_offset_mhz != 0 {
            PerformanceCoreChoice::NvmlOffset
        } else {
            PerformanceCoreChoice::Stock
        };
        let manual_fan_speed = t.fan_speeds_percent.first().copied().unwrap_or(50).min(100);
        let curve = FanCurveConfig::default();

        Self {
            source_profile_name: if t.active_profile.is_empty() {
                String::from("stock")
            } else {
                t.active_profile.clone()
            },
            power_limit_watts: watts as f32,
            power_limit_input: format!("{watts:.1}"),
            core_choice,
            core_offset_mhz: t.core_offset_mhz.clamp(CORE_OFFSET_MIN_MHZ, CORE_OFFSET_MAX_MHZ),
            core_offset_input: t.core_offset_mhz.to_string(),
            mem_offset_mhz: t.mem_offset_mhz.clamp(MEM_OFFSET_MIN_MHZ, MEM_OFFSET_MAX_MHZ),
            mem_offset_input: t.mem_offset_mhz.to_string(),
            fan_mode: FanMode::Auto,
            manual_fan_speed,
            fan_curve_points: curve_points_to_drafts(&curve.points),
            hysteresis_input: curve.hysteresis_c.to_string(),
            critical_temp_input: curve.critical_temp_c.to_string(),
        }
    }

    pub fn from_profile(profile: &GpuProfile, default_power_mw: u32) -> Self {
        let power_mw = if profile.power_limit_mw > 0 {
            profile.power_limit_mw
        } else if default_power_mw > 0 {
            default_power_mw
        } else {
            120_000
        };
        let watts = f64::from(power_mw) / 1000.0;
        let core_choice = if profile.core.offset_mhz != 0 || profile.mem_offset_mhz != 0 {
            PerformanceCoreChoice::NvmlOffset
        } else {
            PerformanceCoreChoice::Stock
        };
        let curve = if profile.fan_curve.points.is_empty() {
            FanCurveConfig::default()
        } else {
            profile.fan_curve.clone()
        };

        Self {
            source_profile_name: profile.name.clone(),
            power_limit_watts: watts as f32,
            power_limit_input: format!("{watts:.1}"),
            core_choice,
            core_offset_mhz: profile
                .core
                .offset_mhz
                .clamp(CORE_OFFSET_MIN_MHZ, CORE_OFFSET_MAX_MHZ),
            core_offset_input: profile.core.offset_mhz.to_string(),
            mem_offset_mhz: profile
                .mem_offset_mhz
                .clamp(MEM_OFFSET_MIN_MHZ, MEM_OFFSET_MAX_MHZ),
            mem_offset_input: profile.mem_offset_mhz.to_string(),
            fan_mode: profile.fan.mode,
            manual_fan_speed: profile.fan.speed_percent.min(100),
            fan_curve_points: curve_points_to_drafts(&curve.points),
            hysteresis_input: curve.hysteresis_c.to_string(),
            critical_temp_input: curve.critical_temp_c.to_string(),
        }
    }

    pub fn set_power_watts(&mut self, watts: f32) {
        let rounded = (watts * 2.0).round() / 2.0;
        self.power_limit_watts = rounded;
        self.power_limit_input = format!("{rounded:.1}");
    }

    pub fn set_power_input(&mut self, raw: String) {
        if let Ok(mw) = parse_watts_to_mw(&raw) {
            self.power_limit_watts = mw as f32 / 1000.0;
        }
        self.power_limit_input = raw;
    }

    pub fn set_core_offset(&mut self, mhz: i32) {
        let clamped = mhz.clamp(CORE_OFFSET_MIN_MHZ, CORE_OFFSET_MAX_MHZ);
        self.core_offset_mhz = clamped;
        self.core_offset_input = clamped.to_string();
    }

    pub fn set_core_offset_input(&mut self, raw: String) {
        if let Ok(val) = raw.trim().parse::<i32>() {
            self.core_offset_mhz = val.clamp(CORE_OFFSET_MIN_MHZ, CORE_OFFSET_MAX_MHZ);
        }
        self.core_offset_input = raw;
    }

    pub fn set_mem_offset(&mut self, mhz: i32) {
        let clamped = mhz.clamp(MEM_OFFSET_MIN_MHZ, MEM_OFFSET_MAX_MHZ);
        self.mem_offset_mhz = clamped;
        self.mem_offset_input = clamped.to_string();
    }

    pub fn set_mem_offset_input(&mut self, raw: String) {
        if let Ok(val) = raw.trim().parse::<i32>() {
            self.mem_offset_mhz = val.clamp(MEM_OFFSET_MIN_MHZ, MEM_OFFSET_MAX_MHZ);
        }
        self.mem_offset_input = raw;
    }

    pub fn add_curve_point(&mut self) -> Result<(), String> {
        if self.fan_curve_points.len() >= MAX_FAN_CURVE_POINTS {
            return Err(format!(
                "Limite maximo de {MAX_FAN_CURVE_POINTS} pontos atingido."
            ));
        }

        let (next_temp, next_speed) = match self.fan_curve_points.last() {
            Some(last) => match (
                last.temp_input.trim().parse::<u8>(),
                last.speed_input.trim().parse::<u8>(),
            ) {
                (Ok(t), Ok(s)) => {
                    if t >= 99 {
                        return Err(String::from(
                            "Temperatura maxima de ponto da curva atingida (99 C).",
                        ));
                    }
                    let nt = if t <= 94 { t + 5 } else { (t + 1).min(99) };
                    (nt, s.saturating_add(10).min(100))
                }
                _ => (40, 30),
            },
            None => (40, 30),
        };

        self.fan_curve_points.push(FanCurvePointDraft {
            temp_input: next_temp.to_string(),
            speed_input: next_speed.to_string(),
        });

        if let Ok(crit) = self.critical_temp_input.trim().parse::<u8>() {
            if crit <= next_temp {
                self.critical_temp_input = next_temp.saturating_add(1).min(100).to_string();
            }
        }
        Ok(())
    }

    pub fn remove_curve_point(&mut self, index: usize) -> Result<(), String> {
        if self.fan_curve_points.len() <= 1 {
            return Err(String::from(
                "A curva de ventoinha precisa manter pelo menos 1 ponto.",
            ));
        }
        if index >= self.fan_curve_points.len() {
            return Err(format!("Indice de ponto invalido: {index}"));
        }
        self.fan_curve_points.remove(index);
        Ok(())
    }

    pub fn to_fan_curve_config(&self) -> Result<FanCurveConfig, String> {
        let mut points = Vec::with_capacity(self.fan_curve_points.len());
        for (idx, draft) in self.fan_curve_points.iter().enumerate() {
            let temp_c: u8 = draft
                .temp_input
                .trim()
                .parse()
                .map_err(|_| format!("Temperatura invalida no ponto #{}: '{}'", idx + 1, draft.temp_input))?;
            let speed_percent: u8 = draft
                .speed_input
                .trim()
                .parse()
                .map_err(|_| format!("Rotacao invalida no ponto #{}: '{}'", idx + 1, draft.speed_input))?;
            points.push(FanCurvePoint {
                temp_c,
                speed_percent,
            });
        }

        let hysteresis_c: u8 = self
            .hysteresis_input
            .trim()
            .parse()
            .map_err(|_| format!("Histerese invalida: '{}'", self.hysteresis_input))?;
        let critical_temp_c: u8 = self
            .critical_temp_input
            .trim()
            .parse()
            .map_err(|_| {
                format!(
                    "Temperatura critica invalida: '{}'",
                    self.critical_temp_input
                )
            })?;

        let cfg = FanCurveConfig {
            points,
            hysteresis_c,
            critical_temp_c,
        };
        cfg.validate().map_err(|err| err.to_string())?;
        Ok(cfg)
    }

    pub fn preview_fan_curve(&self) -> (Vec<FanCurvePoint>, u8, u8) {
        let points: Vec<FanCurvePoint> = self
            .fan_curve_points
            .iter()
            .filter_map(|d| {
                let temp_c = d.temp_input.trim().parse::<u8>().ok()?;
                let speed_percent = d.speed_input.trim().parse::<u8>().ok()?;
                Some(FanCurvePoint {
                    temp_c,
                    speed_percent: speed_percent.min(100),
                })
            })
            .collect();
        let hyst = self.hysteresis_input.trim().parse::<u8>().unwrap_or(0);
        let crit = self
            .critical_temp_input
            .trim()
            .parse::<u8>()
            .unwrap_or(85)
            .min(100);
        (points, hyst, crit)
    }

    pub fn build_profile(
        &self,
        profile_name: &str,
        vbios_limits: Option<(u32, u32, u32)>,
    ) -> Result<GpuProfile, String> {
        let power_limit_mw = parse_watts_to_mw(&self.power_limit_input)?;
        if let Some((min_mw, _default_mw, max_mw)) = vbios_limits {
            if min_mw > 0 && max_mw >= min_mw && (power_limit_mw < min_mw || power_limit_mw > max_mw)
            {
                return Err(format!(
                    "Power Limit ({:.1} W) fora da faixa VBIOS ({:.1}..={:.1} W).",
                    f64::from(power_limit_mw) / 1000.0,
                    f64::from(min_mw) / 1000.0,
                    f64::from(max_mw) / 1000.0
                ));
            }
        }

        let (core_offset_mhz, mem_offset_mhz) = match self.core_choice {
            PerformanceCoreChoice::Stock => (0, 0),
            PerformanceCoreChoice::NvmlOffset => {
                let core: i32 = self
                    .core_offset_input
                    .trim()
                    .parse()
                    .map_err(|_| format!("Core Offset invalido: '{}'", self.core_offset_input))?;
                let mem: i32 = self
                    .mem_offset_input
                    .trim()
                    .parse()
                    .map_err(|_| format!("Memory Offset invalido: '{}'", self.mem_offset_input))?;
                (core, mem)
            }
        };

        let fan_curve = match self.fan_mode {
            FanMode::Curve => self.to_fan_curve_config()?,
            FanMode::Auto | FanMode::Manual => self
                .to_fan_curve_config()
                .unwrap_or_else(|_| FanCurveConfig::default()),
        };

        let speed_percent = match self.fan_mode {
            FanMode::Manual => self.manual_fan_speed.min(100),
            FanMode::Auto | FanMode::Curve => 0,
        };

        let profile = GpuProfile {
            name: profile_name.trim().to_owned(),
            power_limit_mw,
            mem_offset_mhz,
            core: CoreTuning {
                mode: CoreMode::NvmlOffset,
                offset_mhz: core_offset_mhz,
                locked_max_clock_mhz: 0,
                point_offsets_khz: BTreeMap::new(),
            },
            fan: FanTarget {
                mode: self.fan_mode,
                speed_percent,
            },
            fan_curve,
        };
        profile.validate().map_err(|err| err.to_string())?;
        Ok(profile)
    }
}

fn vbios_power_bounds(app: &NvPanelApp) -> Option<(u32, u32, u32)> {
    let t = app.telemetry.as_ref()?;
    if t.power_min_mw > 0 && t.power_max_mw > t.power_min_mw {
        Some((t.power_min_mw, t.power_default_mw, t.power_max_mw))
    } else {
        None
    }
}

pub fn view(app: &NvPanelApp) -> Element<'_, Message> {
    match &app.daemon_status {
        ServiceStatus::Offline(err) => {
            return offline_service_banner(
                "Daemon GPU (org.nvpanel.Daemon) indisponivel",
                err,
                "Os controles de Performance exigem org.nvpanel.Daemon ativo (systemctl status nvpanel-daemon.service).",
                Message::ReconnectDaemon,
            );
        }
        ServiceStatus::Connecting => {
            return section_card(
                "Performance",
                text("Conectando ao servico System D-Bus org.nvpanel.Daemon...")
                    .size(theme::TEXT_SM)
                    .color(theme::TEXT_SECONDARY),
            );
        }
        ServiceStatus::Connected => {}
    }

    let mut page = column![].spacing(theme::SPACE_LG).width(Length::Fill);

    if let Some(diag) = &app.daemon_diagnostics {
        if diag.safe_mode_active {
            page = page.push(safe_mode_banner(&diag.safe_mode_reason));
        }
    }

    if let Some(top_lease) = app.active_leases.last() {
        page = page.push(
            container(
                row![
                    status_badge("Lease Ativo", BadgeTone::Neutral),
                    text(format!(
                        "O lease '{}' (PID {}) esta ativo no topo da pilha. Aplicar ajustes aqui atualiza o perfil base sem sobrescrever o jogo/app ate a liberacao do lease.",
                        top_lease.profile_name, top_lease.pid
                    ))
                    .size(theme::TEXT_SM)
                    .color(theme::TEXT_PRIMARY)
                    .width(Length::Fill),
                ]
                .spacing(theme::SPACE_MD)
                .align_y(Alignment::Center)
                .width(Length::Fill),
            )
            .padding(theme::SPACE_MD)
            .width(Length::Fill)
            .style(theme::info_banner_style),
        );
    }

    let vbios = vbios_power_bounds(app);
    let target_name = if app.performance_form.source_profile_name.is_empty() {
        "custom"
    } else {
        app.performance_form.source_profile_name.as_str()
    };
    let validation_err = app.performance_form.build_profile(target_name, vbios).err();

    page = page
        .push(view_power_and_clocks(app, vbios))
        .push(view_fan_section(app))
        .push(view_actions_section(app, validation_err))
        .push(view_vf_curve_section(app))
        .push(Space::with_height(Length::Fixed(theme::SPACE_XS)));

    page.into()
}

fn view_power_and_clocks<'a>(
    app: &'a NvPanelApp,
    vbios: Option<(u32, u32, u32)>,
) -> Element<'a, Message> {
    let form = &app.performance_form;
    let locked_supported = app
        .daemon_diagnostics
        .as_ref()
        .is_some_and(|d| d.locked_clocks_supported);

    let (min_w, default_w, max_w) = match vbios {
        Some((min_mw, def_mw, max_mw)) => (
            min_mw as f32 / 1000.0,
            def_mw as f32 / 1000.0,
            max_mw as f32 / 1000.0,
        ),
        None => (60.0, 120.0, 140.0),
    };
    let slider_min = min_w;
    let slider_max = if max_w > min_w { max_w } else { min_w + 1.0 };
    let slider_val = form.power_limit_watts.clamp(slider_min, slider_max);

    let mut header_badges = row![
        status_badge(
            format!("Origem: {}", form.source_profile_name),
            BadgeTone::Neutral
        ),
        Space::with_width(Length::Fill),
    ]
    .spacing(theme::SPACE_SM)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    if app.performance_dirty {
        header_badges = header_badges.push(status_badge("Alteracoes pendentes", BadgeTone::Warning));
    }

    let power_row = row![
        text("Power Limit (W)")
            .size(theme::TEXT_SM)
            .color(theme::TEXT_SECONDARY)
            .width(Length::Fixed(128.0)),
        slider(slider_min..=slider_max, slider_val, Message::PerfPowerSliderChanged)
            .step(0.5_f32)
            .width(Length::Fill)
            .style(theme::slider_style),
        text_input("120.0", &form.power_limit_input)
            .on_input(Message::PerfPowerInputChanged)
            .padding(theme::SPACE_XS + 3.0)
            .width(Length::Fixed(78.0))
            .style(theme::text_input_style),
        button(text("Padrao VBIOS").size(theme::TEXT_XS))
            .padding([theme::SPACE_XS + 2.0, theme::SPACE_MD])
            .style(theme::secondary_button_style)
            .on_press_maybe(
                (!app.daemon_mutation_in_flight && default_w > 0.0)
                    .then_some(Message::PerfPowerSliderChanged(default_w)),
            ),
    ]
    .spacing(theme::SPACE_SM)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    let power_meta = text(format!(
        "Faixa VBIOS: {min_w:.1} W a {max_w:.1} W (padrao {default_w:.1} W)."
    ))
    .size(theme::TEXT_XS)
    .color(theme::TEXT_SECONDARY);

    let mut mode_row = row![
        text("Modo de Core:")
            .size(theme::TEXT_SM)
            .color(theme::TEXT_SECONDARY)
            .width(Length::Fixed(128.0)),
        button(text("Stock").size(theme::TEXT_SM))
            .padding([theme::SPACE_XS + 2.0, theme::SPACE_LG])
            .style(theme::selectable_row_style(
                form.core_choice == PerformanceCoreChoice::Stock
            ))
            .on_press(Message::PerfCoreChoiceSelected(PerformanceCoreChoice::Stock)),
        button(text("NvmlOffset").size(theme::TEXT_SM))
            .padding([theme::SPACE_XS + 2.0, theme::SPACE_LG])
            .style(theme::selectable_row_style(
                form.core_choice == PerformanceCoreChoice::NvmlOffset
            ))
            .on_press(Message::PerfCoreChoiceSelected(
                PerformanceCoreChoice::NvmlOffset,
            )),
        Space::with_width(Length::Fill),
    ]
    .spacing(theme::SPACE_SM)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    if !locked_supported {
        mode_row = mode_row.push(status_badge("Sem locked clocks", BadgeTone::Neutral));
    }

    let mut content = column![header_badges, power_row, power_meta, mode_row]
        .spacing(theme::SPACE_SM)
        .width(Length::Fill);

    if !locked_supported {
        content = content.push(
            text("Locked clocks nao sao suportados nesta GPU; o modo NvmlOffset controla apenas Power Limit e Offsets de clock.")
                .size(theme::TEXT_XS)
                .color(theme::TEXT_SECONDARY)
                .width(Length::Fill),
        );
    }

    if form.core_choice == PerformanceCoreChoice::NvmlOffset {
        let core_row = row![
            text("Core Offset (MHz)")
                .size(theme::TEXT_SM)
                .color(theme::TEXT_SECONDARY)
                .width(Length::Fixed(128.0)),
            slider(
                CORE_OFFSET_MIN_MHZ..=CORE_OFFSET_MAX_MHZ,
                form.core_offset_mhz.clamp(CORE_OFFSET_MIN_MHZ, CORE_OFFSET_MAX_MHZ),
                Message::PerfCoreOffsetSliderChanged
            )
            .step(5)
            .width(Length::Fill)
            .style(theme::slider_style),
            text_input("0", &form.core_offset_input)
                .on_input(Message::PerfCoreOffsetInputChanged)
                .padding(theme::SPACE_XS + 3.0)
                .width(Length::Fixed(78.0))
                .style(theme::text_input_style),
        ]
        .spacing(theme::SPACE_SM)
        .align_y(Alignment::Center)
        .width(Length::Fill);

        let mem_row = row![
            text("Memory Offset (MHz)")
                .size(theme::TEXT_SM)
                .color(theme::TEXT_SECONDARY)
                .width(Length::Fixed(128.0)),
            slider(
                MEM_OFFSET_MIN_MHZ..=MEM_OFFSET_MAX_MHZ,
                form.mem_offset_mhz.clamp(MEM_OFFSET_MIN_MHZ, MEM_OFFSET_MAX_MHZ),
                Message::PerfMemOffsetSliderChanged
            )
            .step(10)
            .width(Length::Fill)
            .style(theme::slider_style),
            text_input("0", &form.mem_offset_input)
                .on_input(Message::PerfMemOffsetInputChanged)
                .padding(theme::SPACE_XS + 3.0)
                .width(Length::Fixed(78.0))
                .style(theme::text_input_style),
        ]
        .spacing(theme::SPACE_SM)
        .align_y(Alignment::Center)
        .width(Length::Fill);

        let mem_note = text("Nota tecnica: mem_offset_mhz armazena o valor bruto da API NVML (delta real em MCLK equivale a ~0.5x em GDDR5/Pascal).")
            .size(theme::TEXT_XS)
            .color(theme::TEXT_SECONDARY)
            .width(Length::Fill);

        content = content.push(core_row).push(mem_row).push(mem_note);
    }

    section_card("Energia e Clocks", content)
}

fn view_fan_section(app: &NvPanelApp) -> Element<'_, Message> {
    let form = &app.performance_form;

    let mode_row = row![
        text("Modo de Ventoinha:")
            .size(theme::TEXT_SM)
            .color(theme::TEXT_SECONDARY),
        button(text("Auto (VBIOS)").size(theme::TEXT_SM))
            .padding([theme::SPACE_XS + 2.0, theme::SPACE_LG])
            .style(theme::selectable_row_style(form.fan_mode == FanMode::Auto))
            .on_press(Message::PerfFanModeSelected(FanMode::Auto)),
        button(text("Manual").size(theme::TEXT_SM))
            .padding([theme::SPACE_XS + 2.0, theme::SPACE_LG])
            .style(theme::selectable_row_style(form.fan_mode == FanMode::Manual))
            .on_press(Message::PerfFanModeSelected(FanMode::Manual)),
        button(text("Curva").size(theme::TEXT_SM))
            .padding([theme::SPACE_XS + 2.0, theme::SPACE_LG])
            .style(theme::selectable_row_style(form.fan_mode == FanMode::Curve))
            .on_press(Message::PerfFanModeSelected(FanMode::Curve)),
    ]
    .spacing(theme::SPACE_SM)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    let mut content = column![mode_row]
        .spacing(theme::SPACE_MD)
        .width(Length::Fill);

    match form.fan_mode {
        FanMode::Auto => {
            content = content.push(
                text("A velocidade das ventoinhas e controlada automaticamente pela VBIOS do driver NVIDIA.")
                    .size(theme::TEXT_XS)
                    .color(theme::TEXT_SECONDARY),
            );
        }
        FanMode::Manual => {
            content = content.push(
                row![
                    text("Rotacao fixa:")
                        .size(theme::TEXT_SM)
                        .color(theme::TEXT_SECONDARY)
                        .width(Length::Fixed(110.0)),
                    slider(0u8..=100u8, form.manual_fan_speed, Message::PerfManualFanChanged)
                        .step(1)
                        .width(Length::Fill)
                        .style(theme::slider_style),
                    text(format!("{}%", form.manual_fan_speed))
                        .size(theme::TEXT_MD)
                        .color(theme::TEXT_PRIMARY)
                        .width(Length::Fixed(56.0)),
                ]
                .spacing(theme::SPACE_SM)
                .align_y(Alignment::Center)
                .width(Length::Fill),
            );
        }
        FanMode::Curve => {
            let params_row = row![
                text("Histerese (C):")
                    .size(theme::TEXT_SM)
                    .color(theme::TEXT_SECONDARY),
                text_input("3", &form.hysteresis_input)
                    .on_input(Message::PerfHysteresisChanged)
                    .padding(theme::SPACE_XS + 2.0)
                    .width(Length::Fixed(64.0))
                    .style(theme::text_input_style),
                Space::with_width(Length::Fixed(theme::SPACE_MD)),
                text("Temp Critica (C):")
                    .size(theme::TEXT_SM)
                    .color(theme::TEXT_SECONDARY),
                text_input("85", &form.critical_temp_input)
                    .on_input(Message::PerfCriticalTempChanged)
                    .padding(theme::SPACE_XS + 2.0)
                    .width(Length::Fixed(64.0))
                    .style(theme::text_input_style),
                Space::with_width(Length::Fill),
                button(text("Adicionar ponto").size(theme::TEXT_XS))
                    .padding([theme::SPACE_XS + 2.0, theme::SPACE_MD])
                    .style(theme::secondary_button_style)
                    .on_press_maybe(
                        (form.fan_curve_points.len() < MAX_FAN_CURVE_POINTS)
                            .then_some(Message::PerfAddCurvePoint),
                    ),
            ]
            .spacing(theme::SPACE_SM)
            .align_y(Alignment::Center)
            .width(Length::Fill);

            let mut points_col = column![].spacing(theme::SPACE_XS).width(Length::Fill);
            for (idx, draft) in form.fan_curve_points.iter().enumerate() {
                let can_remove = form.fan_curve_points.len() > 1;
                points_col = points_col.push(
                    row![
                        text(format!("#{:>2}", idx + 1))
                            .size(theme::TEXT_XS)
                            .color(theme::TEXT_SECONDARY)
                            .width(Length::Fixed(28.0)),
                        text("Temp (C)").size(theme::TEXT_XS).color(theme::TEXT_SECONDARY),
                        text_input("40", &draft.temp_input)
                            .on_input(move |val| Message::PerfCurvePointTempChanged(idx, val))
                            .padding(theme::SPACE_XS + 2.0)
                            .width(Length::Fixed(64.0))
                            .style(theme::text_input_style),
                        text("Fan (%)").size(theme::TEXT_XS).color(theme::TEXT_SECONDARY),
                        text_input("30", &draft.speed_input)
                            .on_input(move |val| Message::PerfCurvePointSpeedChanged(idx, val))
                            .padding(theme::SPACE_XS + 2.0)
                            .width(Length::Fixed(64.0))
                            .style(theme::text_input_style),
                        Space::with_width(Length::Fill),
                        button(text("Remover").size(theme::TEXT_XS))
                            .padding([theme::SPACE_XS, theme::SPACE_MD])
                            .style(theme::danger_button_style)
                            .on_press_maybe(
                                can_remove.then_some(Message::PerfRemoveCurvePoint(idx)),
                            ),
                    ]
                    .spacing(theme::SPACE_SM)
                    .align_y(Alignment::Center)
                    .width(Length::Fill),
                );
            }

            let points_box = container(points_col)
                .padding(theme::SPACE_SM)
                .width(Length::Fill)
                .style(theme::elevated_card_style);

            let (preview_points, hyst, crit) = form.preview_fan_curve();
            let live_temp_c = app.telemetry.as_ref().map(|t| t.temp_c);
            let live_fan_percent = app
                .telemetry
                .as_ref()
                .and_then(|t| t.fan_speeds_percent.first().copied());

            let chart = Canvas::new(FanCurveChart {
                points: preview_points,
                critical_temp_c: crit,
                hysteresis_c: hyst,
                live_temp_c,
                live_fan_percent,
            })
            .width(Length::Fill)
            .height(Length::Fixed(210.0));

            content = content.push(params_row).push(points_box).push(chart);

            if let Err(err) = form.to_fan_curve_config() {
                content = content.push(
                    text(format!("Curva invalida: {err}"))
                        .size(theme::TEXT_XS)
                        .color(theme::ACCENT_DANGER)
                        .width(Length::Fill),
                );
            }
        }
    }

    section_card("Controle de Ventoinhas", content)
}

fn view_actions_section(
    app: &NvPanelApp,
    validation_err: Option<String>,
) -> Element<'_, Message> {
    let mut col = column![].spacing(theme::SPACE_SM).width(Length::Fill);

    if let Some(err) = &validation_err {
        col = col.push(
            container(
                row![
                    status_badge("Validacao", BadgeTone::Danger),
                    text(err.clone())
                        .size(theme::TEXT_SM)
                        .color(theme::TEXT_PRIMARY)
                        .width(Length::Fill),
                ]
                .spacing(theme::SPACE_SM)
                .align_y(Alignment::Center)
                .width(Length::Fill),
            )
            .padding(theme::SPACE_SM)
            .width(Length::Fill)
            .style(theme::error_banner_style),
        );
    }

    if app.daemon_mutation_in_flight {
        col = col.push(
            text("Aguardando autenticacao Polkit / aplicacao no daemon...")
                .size(theme::TEXT_XS)
                .color(theme::ACCENT_WARNING),
        );
    }

    let can_apply = validation_err.is_none() && !app.daemon_mutation_in_flight;
    let can_mutate = !app.daemon_mutation_in_flight;

    let buttons = row![
        button(text("Aplicar na GPU").size(theme::TEXT_SM))
            .padding([theme::SPACE_SM, theme::SPACE_LG])
            .style(theme::primary_button_style)
            .on_press_maybe(can_apply.then_some(Message::ApplyPerformanceProfile)),
        button(text("Restaurar Stock").size(theme::TEXT_SM))
            .padding([theme::SPACE_SM, theme::SPACE_LG])
            .style(theme::danger_button_style)
            .on_press_maybe(can_mutate.then_some(Message::ResetGpuToStock)),
        button(text("Recarregar Atual").size(theme::TEXT_SM))
            .padding([theme::SPACE_SM, theme::SPACE_LG])
            .style(theme::secondary_button_style)
            .on_press(Message::ReloadPerformanceFromTelemetry),
    ]
    .spacing(theme::SPACE_SM)
    .align_y(Alignment::Center);

    col = col.push(buttons);
    section_card("Aplicacao de Ajustes", col)
}

fn view_vf_curve_section(app: &NvPanelApp) -> Element<'_, Message> {
    let divisor = app
        .daemon_diagnostics
        .as_ref()
        .map(|d| d.vf_clock_divisor.max(1))
        .unwrap_or(1);

    let divisor_label = if divisor == 2 {
        "Divisor 2x: GPC2CLK -> GPCCLK nominal"
    } else {
        "Divisor 1x: GPCCLK nominal"
    };

    let header_row = row![
        status_badge("Somente leitura", BadgeTone::Neutral),
        Space::with_width(Length::Fill),
        button(text("Atualizar Curva V/F").size(theme::TEXT_SM))
            .padding([theme::SPACE_XS + 2.0, theme::SPACE_MD])
            .style(theme::secondary_button_style)
            .on_press_maybe((!app.vf_curve_in_flight).then_some(Message::RefreshVfCurve)),
    ]
    .spacing(theme::SPACE_SM)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    let meta_text = if let Some(b) = vf_chart_bounds(&app.vf_curve) {
        format!(
            "{} pontos | Tensao: {:.0}..{:.0} mV | {divisor_label} | Escrita V/F bloqueada ate validacao empirica em hardware (VF_WRITE_VALIDATED=false).",
            app.vf_curve.len(),
            b.min_mv,
            b.max_mv
        )
    } else if app.vf_curve_in_flight {
        String::from("Carregando curva V/F do daemon...")
    } else {
        format!(
            "0 pontos carregados | {divisor_label} | Escrita V/F bloqueada ate validacao empirica em hardware (VF_WRITE_VALIDATED=false)."
        )
    };

    let mut content = column![
        header_row,
        text(meta_text)
            .size(theme::TEXT_XS)
            .color(theme::TEXT_SECONDARY)
            .width(Length::Fill),
    ]
    .spacing(theme::SPACE_SM)
    .width(Length::Fill);

    if let Some(err) = &app.vf_curve_error {
        content = content.push(
            container(
                text(err.clone())
                    .size(theme::TEXT_SM)
                    .color(theme::ACCENT_DANGER)
                    .width(Length::Fill),
            )
            .padding(theme::SPACE_SM)
            .width(Length::Fill)
            .style(theme::error_banner_style),
        );
    } else {
        content = content.push(
            Canvas::new(VfCurveChart {
                points: app.vf_curve.clone(),
                clock_domain_divisor: divisor,
            })
            .width(Length::Fill)
            .height(Length::Fixed(220.0)),
        );
    }

    section_card("Curva Tensao/Frequencia (V/F)", content)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_watts_to_mw_handles_decimals_and_invalid_inputs() {
        assert_eq!(parse_watts_to_mw("120").unwrap(), 120_000);
        assert_eq!(parse_watts_to_mw("112.5").unwrap(), 112_500);
        assert_eq!(parse_watts_to_mw("95,25").unwrap(), 95_250);
        assert_eq!(parse_watts_to_mw("100.1236").unwrap(), 100_124);
        for bad in ["", " ", "0", "-50", "120.5.1", "abc", "120."] {
            assert!(parse_watts_to_mw(bad).is_err(), "esperava erro para '{bad}'");
        }
    }

    #[test]
    fn performance_form_validates_vbios_limits_offsets_and_fan_curve() {
        let mut form = PerformanceForm::default();
        let vbios = Some((60_000, 120_000, 140_000));

        let ok = form.build_profile("daily", vbios).unwrap();
        assert_eq!(ok.power_limit_mw, 120_000);
        assert_eq!(ok.core.offset_mhz, 0);
        assert_eq!(ok.mem_offset_mhz, 0);
        assert_eq!(ok.fan.mode, FanMode::Auto);

        form.set_power_input(String::from("150.0"));
        assert!(form.build_profile("daily", vbios).is_err());

        form.set_power_watts(115.0);
        form.core_choice = PerformanceCoreChoice::NvmlOffset;
        form.set_core_offset(100);
        form.set_mem_offset(200);
        let tuned = form.build_profile("daily", vbios).unwrap();
        assert_eq!(tuned.core.offset_mhz, 100);
        assert_eq!(tuned.mem_offset_mhz, 200);

        form.set_core_offset_input(String::from("1500"));
        assert!(form.build_profile("daily", vbios).is_err());

        form.set_core_offset(100);
        form.fan_mode = FanMode::Curve;
        form.critical_temp_input = String::from("70");
        assert!(form.build_profile("daily", vbios).is_err());

        form.critical_temp_input = String::from("90");
        let with_curve = form.build_profile("daily", vbios).unwrap();
        assert_eq!(with_curve.fan.mode, FanMode::Curve);
    }

    #[test]
    fn performance_form_from_profile_and_curve_point_editing() {
        let profile = GpuProfile {
            name: String::from("jogo_fps"),
            power_limit_mw: 130_000,
            mem_offset_mhz: 300,
            core: CoreTuning {
                mode: CoreMode::NvmlOffset,
                offset_mhz: 90,
                locked_max_clock_mhz: 0,
                point_offsets_khz: BTreeMap::new(),
            },
            fan: FanTarget {
                mode: FanMode::Curve,
                speed_percent: 0,
            },
            fan_curve: FanCurveConfig::default(),
        };
        let mut form = PerformanceForm::from_profile(&profile, 120_000);
        assert_eq!(form.source_profile_name, "jogo_fps");
        assert_eq!(form.core_choice, PerformanceCoreChoice::NvmlOffset);
        assert_eq!(form.fan_mode, FanMode::Curve);

        let before = form.fan_curve_points.len();
        form.add_curve_point().unwrap();
        assert_eq!(form.fan_curve_points.len(), before + 1);
        form.remove_curve_point(form.fan_curve_points.len() - 1)
            .unwrap();
        assert_eq!(form.fan_curve_points.len(), before);
    }

    #[test]
    fn add_curve_point_prevents_duplicate_temperature_near_upper_bound() {
        let mut form = PerformanceForm {
            fan_curve_points: vec![FanCurvePointDraft {
                temp_input: String::from("95"),
                speed_input: String::from("90"),
            }],
            critical_temp_input: String::from("96"),
            ..Default::default()
        };

        form.add_curve_point().unwrap();
        assert_eq!(form.fan_curve_points[1].temp_input, "96");
        assert_eq!(form.critical_temp_input, "97");

        form.fan_curve_points.push(FanCurvePointDraft {
            temp_input: String::from("99"),
            speed_input: String::from("100"),
        });
        assert!(form.add_curve_point().is_err());
    }
}
