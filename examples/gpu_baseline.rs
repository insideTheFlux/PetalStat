//! GPU memory baseline: opens a bare graphics device (no window, no textures) the way PetalStat does and waits,
//! so the driver's own share of "GPU Process Memory" can be read from outside (Task Manager or `Get-Counter`).
//! `cargo run --release --example gpu_baseline -- <vulkan|dx12|gl> [seconds] [performance]`.

use std::time::Duration;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let backends = match args.first().map(String::as_str) {
        Some("dx12") => wgpu::Backends::DX12,
        Some("gl") => wgpu::Backends::GL,
        _ => wgpu::Backends::VULKAN,
    };
    let seconds = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(8.0);
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = backends;
    let instance = wgpu::Instance::new(descriptor);
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
    else {
        eprintln!("gpu_baseline: no adapter for {backends:?}");
        return;
    };
    let device_descriptor = if args.get(2).is_some_and(|a| a == "performance") {
        wgpu::DeviceDescriptor::default()
    } else {
        petalstat::render::device_descriptor(&adapter)
    };
    let Ok((_device, _queue)) = pollster::block_on(adapter.request_device(&device_descriptor)) else {
        eprintln!("gpu_baseline: no device");
        return;
    };
    println!(
        "pid {} device open: {:?} {}",
        std::process::id(),
        adapter.get_info().backend,
        adapter.get_info().name
    );
    std::thread::sleep(Duration::from_secs_f64(seconds));
}
