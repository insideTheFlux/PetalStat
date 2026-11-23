//! Prints the topology and a few sampler readings. CPU only, no window: `cargo run --example stats`.

use petalstat::platform;
use petalstat::sampler::Sampler;
use petalstat::topology::Topology;
use std::sync::Arc;
use std::time::Duration;

fn main() {
    let platform: Arc<dyn platform::Platform> = Arc::from(platform::current());
    let topology = Topology::detect(platform.as_ref());
    println!(
        "{} | {} threads / {} cores",
        topology.cpu_model, topology.cpu_count, topology.core_count
    );
    let sampler = Sampler::spawn(topology.cpu_count, platform);
    for _ in 0..7 {
        std::thread::sleep(Duration::from_millis(700));
        let s = sampler.latest();
        let loads: Vec<String> = topology
            .display_order
            .iter()
            .map(|&cpu| match s.usage.get(cpu) {
                Some(v) if v.is_finite() => format!("{:.0}", v * 100.0),
                _ => "n/a".into(),
            })
            .collect();
        println!(
            "RAM {:.1}/{:.1} GiB | temp {:.0} | {} {:.0}% | load % [{}]",
            s.mem_used_gib,
            s.mem_total_gib,
            s.temp_c,
            s.gpu_label,
            s.gpu_util * 100.0,
            loads.join(" ")
        );
    }
}
