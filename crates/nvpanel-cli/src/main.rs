use anyhow::{Context, Result};
use nvml_wrapper::enum_wrappers::device::{Clock, TemperatureSensor};
use nvml_wrapper::Nvml;

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();

    match args.get(1).map(String::as_str) {
        Some("probe") => {
            let test_mem = args
                .windows(2)
                .find(|w| w[0] == "--test-mem-offset")
                .and_then(|w| w[1].parse::<i32>().ok());
            run_nvml_probe(test_mem)
        }
        _ => {
            println!("Uso:");
            println!("  nvpanel-cli probe");
            println!("  sudo nvpanel-cli probe --test-mem-offset 50");
            Ok(())
        }
    }
}

fn run_nvml_probe(test_mem_offset: Option<i32>) -> Result<()> {
    let nvml = Nvml::init().context("falha ao inicializar NVML (libnvidia-ml.so)")?;
    let dev = nvml.device_by_index(0).context("nenhuma GPU NVIDIA no indice 0")?;

    let name = dev.name()?;
    let driver = nvml.sys_driver_version()?;
    let pci = dev.pci_info()?;

    let pwr_default = dev.power_management_limit_default()? as f64 / 1000.0;
    let pwr_current = dev.power_management_limit()? as f64 / 1000.0;
    let pwr_limits = dev.power_management_limit_constraints()?;

    let num_fans = dev.num_fans().unwrap_or(0);
    let temp = dev.temperature(TemperatureSensor::Gpu)?;
    let gr_clk = dev.clock_info(Clock::Graphics)?;
    let mem_clk = dev.clock_info(Clock::Memory)?;

    println!("=== NVML Probe (Fase 0) ===");
    println!("GPU:              {name} ({})", pci.bus_id);
    println!("Driver NVML:      {driver}");
    println!("Temperatura:      {temp} C");
    println!(
        "Power Limit:      atual {pwr_current:.1} W | padrao {pwr_default:.1} W | faixa {:.1} W .. {:.1} W",
        pwr_limits.min_limit as f64 / 1000.0,
        pwr_limits.max_limit as f64 / 1000.0
    );
    println!("Clocks atuais:    Core {gr_clk} MHz | Mem {mem_clk} MHz");
    println!("Ventoinhas:       {num_fans}");
    for idx in 0..num_fans {
        let speed = dev.fan_speed(idx).unwrap_or(0);
        println!("  Fan #{idx}:        {speed}%");
    }

    match dev.gpc_clock_vf_offset() {
        Ok(v) => println!("Core VF Offset:   {v} MHz"),
        Err(e) => println!("Core VF Offset:   indisponivel ({e})"),
    }
    match dev.mem_clock_vf_offset() {
        Ok(v) => println!("Mem VF Offset:    {v} MHz"),
        Err(e) => println!("Mem VF Offset:    indisponivel ({e})"),
    }

    if let Some(delta) = test_mem_offset {
        println!();
        println!("--- Teste de Multiplicador Mem Offset (+{delta} MHz) ---");
        let before_offset = dev.mem_clock_vf_offset().unwrap_or(0);
        let before_clk = dev.clock_info(Clock::Memory)?;

        if let Err(e) = dev.set_mem_clock_vf_offset(delta) {
            println!("Falha ao aplicar set_mem_clock_vf_offset({delta}): {e}");
            return Ok(());
        }

        let after_offset = dev.mem_clock_vf_offset().unwrap_or(0);
        let after_clk = dev.clock_info(Clock::Memory)?;

        let _ = dev.set_mem_clock_vf_offset(before_offset);

        println!("Offset antes: {before_offset} MHz -> lido apos escrita: {after_offset} MHz");
        println!(
            "Clock Mem antes: {before_clk} MHz -> apos escrita: {after_clk} MHz (delta observado: {} MHz)",
            after_clk as i32 - before_clk as i32
        );
        println!("Offset restaurado para {before_offset} MHz.");
    }

    Ok(())
}

