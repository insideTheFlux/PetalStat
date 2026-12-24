//! The sampler thread, ported from `SystemSampler.pde`: per-thread load every 200 ms, RAM every 500 ms,
//! temperature every second, published as an `Arc<Snapshot>` the render thread can grab without blocking on a read.

use crate::fake::{LOAD_RANGE, Schedule, TEMP_RANGE};
use crate::gpu::{GpuReading, LABEL_PLAIN};
use crate::platform::Platform;
use crate::sensors::{Selected, select};
use crate::snapshot::Snapshot;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// CPU sampling period while the window is visible.
pub const CPU_PERIOD: Duration = Duration::from_millis(200);
/// CPU sampling period while hidden or minimised.
pub const BACKGROUND_PERIOD: Duration = Duration::from_millis(2000);
/// RAM sampling period.
pub const MEM_PERIOD: Duration = Duration::from_millis(500);
/// Temperature sampling period.
pub const SLOW_PERIOD: Duration = Duration::from_millis(1000);
/// GPU sampling period.
pub const GPU_PERIOD: Duration = Duration::from_millis(2000);
/// The GPU counters are closed and reopened this often. Windows keeps an entry for every GPU-using process a
/// wildcard counter query has ever seen, so a query held open for days grows slowly; a fresh one starts empty.
/// The last reading stays on screen meanwhile.
pub const GPU_RECYCLE: Duration = Duration::from_secs(600);

const GIB: f32 = 1_073_741_824.0;

/// Where readings come from. The real one wraps `sysinfo`; tests supply their own.
pub trait Probe {
    /// Load per logical CPU, `0.0..=1.0`, or `None` when the reading failed.
    fn cpu(&mut self) -> Option<Vec<f32>>;
    /// `(used, total)` RAM in GiB, or `None` when the reading failed.
    fn mem(&mut self) -> Option<(f32, f32)>;
    /// Temperatures and fans from a hardware monitor, `None` when there is none.
    fn hw(&mut self) -> Option<Selected> {
        None
    }
    /// Load average over 1, 5 and 15 minutes, `None` where the system keeps none.
    fn load_average(&mut self) -> Option<[f32; 3]> {
        None
    }
}

/// The sampling logic without the thread or the clock, so it can be tested with a fake probe and fake time.
pub struct Core<P: Probe> {
    probe: P,
    fake_load: Option<Schedule>,
    fake_temp: Option<Schedule>,
    next_mem: Duration,
    next_slow: Duration,
    /// GPU temperature that came with the GPU thread's reading; the hardware monitor's goes first.
    gpu_temp_c: f32,
    current: Snapshot,
}

impl<P: Probe> Core<P> {
    /// Creates the core for `cpu_count` logical CPUs. Every value starts as missing (`NaN`).
    pub fn new(probe: P, cpu_count: usize, fake_load: Option<Schedule>, fake_temp: Option<Schedule>) -> Self {
        Self {
            probe,
            fake_load,
            fake_temp,
            next_mem: Duration::ZERO,
            next_slow: Duration::ZERO,
            gpu_temp_c: f32::NAN,
            current: Snapshot::empty(cpu_count),
        }
    }

    /// Records the GPU thread's latest reading.
    pub fn set_gpu(&mut self, reading: GpuReading) {
        let seen = reading.percent.is_finite();
        self.current.gpu_util = if seen {
            (reading.percent / 100.0).clamp(0.0, 1.0)
        } else {
            f32::NAN
        };
        self.current.gpu_label = String::from(if seen { reading.label } else { LABEL_PLAIN });
        self.current.gpu_mem_used_gib = reading.mem_used_gib;
        self.current.gpu_mem_total_gib = reading.mem_total_gib;
        self.gpu_temp_c = reading.temp_c;
    }

    /// Makes the next tick refresh RAM and temperature at once (used when the window comes back).
    pub fn reset_timers(&mut self) {
        self.next_mem = Duration::ZERO;
        self.next_slow = Duration::ZERO;
    }

    /// Takes one sample. `elapsed` is the time since the sampler started.
    pub fn tick(&mut self, elapsed: Duration) -> Snapshot {
        let count = self.current.usage.len();
        if let Some(schedule) = &self.fake_load {
            self.current.usage = vec![schedule.value_at(elapsed.as_secs_f32()); count];
        } else if let Some(reading) = self.probe.cpu() {
            // A CPU without a usable reading keeps its previous value, as the original does.
            for (slot, value) in self.current.usage.iter_mut().zip(reading) {
                if value.is_finite() {
                    *slot = value.clamp(0.0, 1.0);
                }
            }
        }
        if elapsed >= self.next_mem {
            if let Some((used, total)) = self.probe.mem() {
                self.current.mem_used_gib = used;
                self.current.mem_total_gib = total;
            }
            self.next_mem = elapsed + MEM_PERIOD;
        }
        if elapsed >= self.next_slow {
            // Linux and macOS have sensors of their own. Windows has no standard temperature or fan API: PawnIO (CPU
            // package, when elevated) and HWiNFO (when it runs) supply them. Missing means NaN / no fans, never
            // zero. The test hook overrides the CPU temperature.
            let hw = self.probe.hw().unwrap_or_default();
            self.current.temp_c = hw.cpu_temp_c.unwrap_or(f32::NAN);
            self.current.gpu_temp_c = hw.gpu_temp_c.unwrap_or(self.gpu_temp_c);
            self.current.cpu_fans = hw.cpu_fans;
            self.current.load_avg = self.probe.load_average();
            if let Some(schedule) = &self.fake_temp {
                self.current.temp_c = schedule.value_at(elapsed.as_secs_f32());
            }
            self.next_slow = elapsed + SLOW_PERIOD;
        }
        self.current.clone()
    }
}

/// Reads load and RAM through `sysinfo`, temperatures and fans through the platform's hardware monitor.
pub struct SysinfoProbe {
    system: Option<sysinfo::System>,
    platform: Arc<dyn Platform>,
}

impl SysinfoProbe {
    /// Opens `sysinfo` and primes the CPU counters so the first real sample is meaningful.
    /// If `sysinfo` cannot start, every reading is `None`.
    pub fn new(platform: Arc<dyn Platform>) -> Self {
        let mut system = sysinfo::System::new().ok();
        if let Some(s) = system.as_mut() {
            s.refresh_cpu_usage();
        }
        Self { system, platform }
    }
}

impl Probe for SysinfoProbe {
    fn hw(&mut self) -> Option<Selected> {
        self.platform.hw_sensors().ok().map(|r| select(&r))
    }

    fn cpu(&mut self) -> Option<Vec<f32>> {
        let system = self.system.as_mut()?;
        system.refresh_cpu_usage();
        Some(system.cpus().iter().map(|c| c.usage() / 100.0).collect())
    }

    fn mem(&mut self) -> Option<(f32, f32)> {
        let system = self.system.as_mut()?;
        system.refresh_memory();
        let total = system.total_memory();
        if total == 0 {
            return None;
        }
        // On macOS "available" also counts memory that programs are using at the moment, so everything but it is far
        // too little; sysinfo's own figure there is the one Activity Monitor shows as "Memory Used".
        let used = if cfg!(target_os = "macos") {
            system.used_memory()
        } else {
            total.saturating_sub(system.available_memory())
        };
        Some((used as f32 / GIB, total as f32 / GIB))
    }

    fn load_average(&mut self) -> Option<[f32; 3]> {
        // Windows keeps none (sysinfo would start counting one of its own there), and the original shows none.
        if cfg!(windows) {
            return None;
        }
        let load = sysinfo::System::load_average().ok()?;
        Some([load.one as f32, load.five as f32, load.fifteen as f32])
    }
}

struct Shared {
    latest: Mutex<Arc<Snapshot>>,
    running: AtomicBool,
    background: AtomicBool,
    /// Latest GPU reading. Only the two sampler threads touch it, never the render thread.
    gpu: Mutex<GpuReading>,
}

impl Shared {
    fn set_gpu(&self, reading: GpuReading) {
        *self.gpu.lock().unwrap_or_else(PoisonError::into_inner) = reading;
    }

    fn gpu(&self) -> GpuReading {
        *self.gpu.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The running sampler. Dropping it stops and joins the thread.
pub struct Sampler {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
    gpu_thread: Option<JoinHandle<()>>,
}

impl Sampler {
    /// Starts the sampler thread with the real probe and the `CPU_BLOOM_FAKE_*` hooks from the environment.
    /// If the thread cannot be started the sampler still works: every value stays missing.
    pub fn spawn(cpu_count: usize, platform: Arc<dyn Platform>) -> Self {
        let fake_load = Schedule::from_env("CPU_BLOOM_FAKE_LOAD", LOAD_RANGE);
        let fake_temp = Schedule::from_env("CPU_BLOOM_FAKE_TEMP", TEMP_RANGE);
        let shared = Arc::new(Shared {
            latest: Mutex::new(Arc::new(Snapshot::empty(cpu_count))),
            running: AtomicBool::new(true),
            background: AtomicBool::new(false),
            gpu: Mutex::new(GpuReading::MISSING),
        });
        let worker = Arc::clone(&shared);
        let probe_platform = Arc::clone(&platform);
        let thread = std::thread::Builder::new()
            .name("sampler".into())
            .spawn(move || {
                // The probe is created here: it must live on the thread that uses it.
                let mut core = Core::new(
                    SysinfoProbe::new(Arc::clone(&probe_platform)),
                    cpu_count,
                    fake_load,
                    fake_temp,
                );
                let start = Instant::now();
                let mut was_background = false;
                while worker.running.load(Ordering::Acquire) {
                    let background = worker.background.load(Ordering::Acquire);
                    if was_background && !background {
                        core.reset_timers();
                    }
                    was_background = background;
                    core.set_gpu(worker.gpu());
                    let snapshot = Arc::new(core.tick(start.elapsed()));
                    *worker.latest.lock().unwrap_or_else(PoisonError::into_inner) = snapshot;
                    std::thread::park_timeout(if background { BACKGROUND_PERIOD } else { CPU_PERIOD });
                }
            })
            .map_err(|e| eprintln!("petalstat: sampler thread: {e}"))
            .ok();
        let worker = Arc::clone(&shared);
        let gpu_thread = std::thread::Builder::new()
            .name("gpu-sampler".into())
            .spawn(move || gpu_loop(&worker, platform.as_ref()))
            .map_err(|e| eprintln!("petalstat: gpu sampler thread: {e}"))
            .ok();
        Self {
            shared,
            thread,
            gpu_thread,
        }
    }

    /// The most recent snapshot. Cheap: clones an `Arc` under a short lock.
    pub fn latest(&self) -> Arc<Snapshot> {
        Arc::clone(&self.shared.latest.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Slows sampling while the window is hidden; coming back wakes the thread at once.
    pub fn set_background(&self, background: bool) {
        if self.shared.background.swap(background, Ordering::AcqRel) != background {
            self.wake();
        }
    }

    fn wake(&self) {
        for t in [&self.thread, &self.gpu_thread].into_iter().flatten() {
            t.thread().unpark();
        }
    }
}

impl Drop for Sampler {
    fn drop(&mut self) {
        self.shared.running.store(false, Ordering::Release);
        self.wake();
        for t in [self.thread.take(), self.gpu_thread.take()].into_iter().flatten() {
            let _ = t.join();
        }
    }
}

/// The GPU thread: owns the counters, samples every two seconds, and never touches the render thread.
/// While hidden it closes the counters; reopening primes fresh deltas instead of averaging the hidden time.
/// If the counters cannot be opened the reading stays `NaN` and the thread ends.
fn gpu_loop(shared: &Shared, platform: &dyn Platform) {
    let missing = || shared.set_gpu(GpuReading::MISSING);
    let mut counters = None;
    let mut opened = Instant::now();
    while shared.running.load(Ordering::Acquire) {
        if shared.background.load(Ordering::Acquire) {
            counters = None;
            missing();
            std::thread::park();
            continue;
        }
        if counters.is_none() {
            match platform.gpu_counters() {
                Ok(c) => {
                    counters = Some(c);
                    opened = Instant::now();
                }
                Err(e) => {
                    eprintln!("petalstat: GPU counters unavailable: {e}");
                    missing();
                    return;
                }
            }
        }
        // `park_timeout` may return early (a wake-up or a spurious one): wait out the full period so the rate
        // counter always has a real interval behind it.
        let wait_start = Instant::now();
        while shared.running.load(Ordering::Acquire) && !shared.background.load(Ordering::Acquire) {
            match GPU_PERIOD.checked_sub(wait_start.elapsed()) {
                Some(left) if !left.is_zero() => std::thread::park_timeout(left),
                _ => break,
            }
        }
        if !shared.running.load(Ordering::Acquire) || shared.background.load(Ordering::Acquire) {
            continue;
        }
        if opened.elapsed() >= GPU_RECYCLE {
            // Start a fresh query; the previous reading stays until the new one has a full interval behind it.
            counters = None;
            continue;
        }
        if let Some(c) = counters.as_mut() {
            shared.set_gpu(c.sample());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct FakeProbe {
        cpu: Option<Vec<f32>>,
        mem: Option<(f32, f32)>,
        mem_reads: usize,
    }

    impl Probe for FakeProbe {
        fn cpu(&mut self) -> Option<Vec<f32>> {
            self.cpu.clone()
        }
        fn mem(&mut self) -> Option<(f32, f32)> {
            self.mem_reads += 1;
            self.mem
        }
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn missing_sensors_stay_nan_not_zero() {
        let mut core = Core::new(FakeProbe::default(), 2, None, None);
        let s = core.tick(ms(0));
        assert!(s.usage.iter().all(|v| v.is_nan()));
        assert!(s.mem_used_gib.is_nan() && s.temp_c.is_nan());
    }

    #[test]
    fn readings_are_clamped_and_bad_values_keep_the_previous_one() {
        let probe = FakeProbe {
            cpu: Some(vec![0.25, 7.0, -1.0]),
            ..Default::default()
        };
        let mut core = Core::new(probe, 3, None, None);
        assert_eq!(core.tick(ms(0)).usage, vec![0.25, 1.0, 0.0]);
        core.probe.cpu = Some(vec![f32::NAN, 0.5, f32::INFINITY]);
        assert_eq!(core.tick(ms(200)).usage, vec![0.25, 0.5, 0.0]);
        core.probe.cpu = None;
        assert_eq!(core.tick(ms(400)).usage, vec![0.25, 0.5, 0.0]);
    }

    #[test]
    fn short_or_long_readings_do_not_panic() {
        let probe = FakeProbe {
            cpu: Some(vec![0.5]),
            ..Default::default()
        };
        let mut core = Core::new(probe, 2, None, None);
        let s = core.tick(ms(0));
        assert_eq!(s.usage[0], 0.5);
        assert!(s.usage[1].is_nan());
        core.probe.cpu = Some(vec![0.1, 0.2, 0.3, 0.4]);
        assert_eq!(core.tick(ms(200)).usage, vec![0.1, 0.2]);
    }

    #[test]
    fn fake_load_overrides_every_thread() {
        let probe = FakeProbe {
            cpu: Some(vec![0.9, 0.9]),
            ..Default::default()
        };
        let schedule = Schedule::parse("t", "0:0,2:1", LOAD_RANGE).unwrap();
        let mut core = Core::new(probe, 2, Some(schedule), None);
        assert_eq!(core.tick(ms(0)).usage, vec![0.0, 0.0]);
        assert_eq!(core.tick(ms(1000)).usage, vec![0.5, 0.5]);
        assert_eq!(core.tick(ms(9000)).usage, vec![1.0, 1.0]);
    }

    #[test]
    fn memory_is_read_every_500_ms_only() {
        let probe = FakeProbe {
            mem: Some((8.0, 32.0)),
            ..Default::default()
        };
        let mut core = Core::new(probe, 1, None, None);
        for t in [0, 200, 400, 600, 800, 1000] {
            core.tick(ms(t));
        }
        // Reads at 0, 600 (first tick at or after 500) and 1200 would be next: two so far... plus none at 1000.
        assert_eq!(core.probe.mem_reads, 2);
        assert_eq!(core.tick(ms(1200)).mem_total_gib, 32.0);
        assert_eq!(core.probe.mem_reads, 3);
        core.reset_timers();
        core.tick(ms(1250));
        assert_eq!(core.probe.mem_reads, 4);
    }

    #[test]
    fn fake_temperature_follows_its_schedule() {
        let schedule = Schedule::parse("t", "0:40,10:90", TEMP_RANGE).unwrap();
        let mut core = Core::new(FakeProbe::default(), 1, None, Some(schedule));
        assert_eq!(core.tick(ms(0)).temp_c, 40.0);
        // Not refreshed before a second has passed.
        assert_eq!(core.tick(ms(600)).temp_c, 40.0);
        assert_eq!(core.tick(ms(5000)).temp_c, 65.0);
    }

    #[test]
    fn real_sampler_starts_reports_and_stops() {
        let sampler = Sampler::spawn(1, Arc::from(crate::platform::current()));
        std::thread::sleep(ms(700));
        let s = sampler.latest();
        assert_eq!(s.usage.len(), 1);
        assert!(s.usage[0].is_nan() || (0.0..=1.0).contains(&s.usage[0]));
        assert!(s.mem_total_gib.is_nan() || s.mem_total_gib > 0.0);
        sampler.set_background(true);
        sampler.set_background(false);
        drop(sampler); // joins promptly even though the thread was parked
    }
}

#[cfg(test)]
mod gpu_tests {
    use super::*;
    use crate::gpu::LABEL_BUSIEST;

    /// Knows nothing but a GPU temperature, when it has one.
    struct NoProbe(Option<f32>);
    impl Probe for NoProbe {
        fn cpu(&mut self) -> Option<Vec<f32>> {
            None
        }
        fn mem(&mut self) -> Option<(f32, f32)> {
            None
        }
        fn hw(&mut self) -> Option<Selected> {
            Some(Selected {
                gpu_temp_c: self.0,
                ..Selected::default()
            })
        }
    }

    #[test]
    fn gpu_reading_is_scaled_and_missing_is_nan() {
        let mut core = Core::new(NoProbe(None), 1, None, None);
        let s = core.tick(Duration::ZERO);
        assert!(s.gpu_util.is_nan());
        assert_eq!(s.gpu_label, LABEL_PLAIN);
        core.set_gpu(GpuReading::load(55.0, LABEL_BUSIEST));
        let s = core.tick(Duration::ZERO);
        assert_eq!(s.gpu_util, 0.55);
        assert_eq!(s.gpu_label, LABEL_BUSIEST);
        assert!(s.gpu_temp_c.is_nan() && s.gpu_mem_used_gib.is_nan() && s.gpu_mem_total_gib.is_nan());
        core.set_gpu(GpuReading::MISSING);
        let s = core.tick(Duration::ZERO);
        assert!(s.gpu_util.is_nan());
        assert_eq!(s.gpu_label, LABEL_PLAIN);
    }

    #[test]
    fn a_full_gpu_reading_fills_every_field_and_the_hardware_monitors_temperature_goes_first() {
        let full = GpuReading {
            percent: 12.0,
            temp_c: 48.0,
            mem_used_gib: 1.5,
            mem_total_gib: 8.0,
            label: LABEL_PLAIN,
        };
        let mut core = Core::new(NoProbe(None), 1, None, None);
        core.set_gpu(full);
        let s = core.tick(Duration::ZERO);
        assert_eq!((s.gpu_util, s.gpu_temp_c), (0.12, 48.0));
        assert_eq!((s.gpu_mem_used_gib, s.gpu_mem_total_gib), (1.5, 8.0));
        let mut core = Core::new(NoProbe(Some(51.0)), 1, None, None);
        core.set_gpu(full);
        assert_eq!(core.tick(Duration::ZERO).gpu_temp_c, 51.0);
    }
}
