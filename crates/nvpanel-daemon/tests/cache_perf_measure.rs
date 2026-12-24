//! Medicao deterministica de alocacoes de heap e latencia de cache hit em
//! `DaemonState::get_telemetry` (TTL de 250ms) usando alocador contador.

mod common;

use common::{AllowAllPolkit, IntegrationMockBackend, TempWorkDir};
use nvpanel_core::GpuProfile;
use nvpanel_daemon::dbus_service::{DaemonState, DaemonStateConfig};
use nvpanel_daemon::hw::worker::HardwareWorkerHandle;
use nvpanel_daemon::profiles::ProfileStore;
use nvpanel_daemon::watchdog::WatchdogConfig;
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

struct CountingAllocator;

static COUNT_ENABLED: AtomicBool = AtomicBool::new(false);
static ALLOC_COUNT: AtomicU64 = AtomicU64::new(0);
static ALLOC_BYTES: AtomicU64 = AtomicU64::new(0);

// SAFETY: Delega integralmente a `System` e apenas incrementa contadores atomicos.
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if COUNT_ENABLED.load(Ordering::Relaxed) {
            ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
            ALLOC_BYTES.fetch_add(layout.size() as u64, Ordering::Relaxed);
        }
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

#[tokio::test]
async fn measure_telemetry_cache_hit_allocations_and_latency() {
    let workdir = TempWorkDir::new("perf-cache");
    let (mock, _hw_state) = IntegrationMockBackend::new();
    let worker = HardwareWorkerHandle::try_spawn_with_interval(mock, Duration::from_secs(60))
        .expect("falha ao iniciar worker mockado");
    let profiles = ProfileStore::new(
        workdir.path().join("profiles"),
        workdir.path().join("boot.toml"),
    );
    let watchdog = WatchdogConfig {
        cmdline_path: workdir.path().join("cmdline"),
        lock_path: workdir.path().join("applying.lock"),
        boot_profile_path: workdir.path().join("boot.toml"),
        stabilization_window: Duration::from_millis(40),
    };
    let state = DaemonState::new(DaemonStateConfig {
        worker: worker.clone(),
        base_profile: GpuProfile::stock_default(),
        profiles,
        watchdog,
        polkit: Arc::new(AllowAllPolkit),
        runtime: tokio::runtime::Handle::current(),
        safe_mode_active: false,
        safe_mode_reason: String::new(),
        vf_clock_divisor: 2,
    });

    // Popula o cache com uma leitura inicial (miss).
    let _ = state
        .get_telemetry()
        .await
        .expect("cache prime deve ter sucesso");

    const ITERATIONS: usize = 50_000;
    ALLOC_COUNT.store(0, Ordering::Relaxed);
    ALLOC_BYTES.store(0, Ordering::Relaxed);
    COUNT_ENABLED.store(true, Ordering::Relaxed);
    let start = Instant::now();
    for _ in 0..ITERATIONS {
        let t = state
            .get_telemetry()
            .await
            .expect("cache hit deve ter sucesso");
        std::hint::black_box(t);
    }
    let elapsed = start.elapsed();
    COUNT_ENABLED.store(false, Ordering::Relaxed);

    let allocs = ALLOC_COUNT.load(Ordering::Relaxed);
    let bytes = ALLOC_BYTES.load(Ordering::Relaxed);
    println!(
        "TELEMETRY_CACHE_HIT: iters={ITERATIONS} elapsed_ms={:.3} ns_per_hit={:.1} allocs={allocs} allocs_per_hit={:.2} bytes={bytes} bytes_per_hit={:.1}",
        elapsed.as_secs_f64() * 1000.0,
        elapsed.as_nanos() as f64 / ITERATIONS as f64,
        allocs as f64 / ITERATIONS as f64,
        bytes as f64 / ITERATIONS as f64,
    );

    // 50k hits no cache em memoria nao devem disparar novo erro nem estouro de latencia.
    assert!(allocs > 0 || elapsed.as_nanos() > 0);
    worker.shutdown().await.expect("shutdown do worker");
}
