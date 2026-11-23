//! Test hook `CPU_BLOOM_GPU_TIMING=1`: how long the GPU spends on each render pass, averaged over the run and
//! printed on exit. Uses the adapter's timestamp queries; without them the hook does nothing. Timestamps are
//! resolved only for spans written in the same command buffer, so no query is ever waited on that was not written.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

/// The timed spans, in query order.
const SPANS: [&str; 4] = [
    "trail layer pass (fade, streaks, resolve)",
    "3D pass (Ridge)",
    "frame pass (everything else, resolve to the window)",
    "  inside it: adding the trail layer",
];
pub(super) const TRAIL: usize = 0;
pub(super) const THREE_D: usize = 1;
pub(super) const FRAME: usize = 2;
pub(super) const COMPOSITE: usize = 3;
/// Each span's two timestamps are resolved this far apart (the alignment wgpu requires).
const STRIDE: u64 = wgpu::QUERY_RESOLVE_BUFFER_ALIGNMENT;

/// The device features the hook asks for when the adapter has them.
pub(super) const FEATURES: wgpu::Features =
    wgpu::Features::TIMESTAMP_QUERY.union(wgpu::Features::TIMESTAMP_QUERY_INSIDE_PASSES);

/// True when the hook is on.
pub(super) fn wanted() -> bool {
    std::env::var_os("CPU_BLOOM_GPU_TIMING").is_some()
}

const MAP_PENDING: u8 = 0;
const MAP_DONE: u8 = 1;
const MAP_FAILED: u8 = 2;

pub(super) struct GpuTimer {
    queries: wgpu::QuerySet,
    resolve: wgpu::Buffer,
    readback: wgpu::Buffer,
    period_ns: f64,
    inside_passes: bool,
    /// Spans written in the frame being recorded.
    written: [bool; SPANS.len()],
    /// Spans copied into `readback`, waiting for it to map.
    in_flight: Option<[bool; SPANS.len()]>,
    map_requested: bool,
    map_state: Arc<AtomicU8>,
    total_ns: [f64; SPANS.len()],
    frames: [u64; SPANS.len()],
}

impl GpuTimer {
    /// `None` unless the hook is on and the device has timestamp queries.
    pub(super) fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Option<Self> {
        if !wanted() || !device.features().contains(wgpu::Features::TIMESTAMP_QUERY) {
            return None;
        }
        let spans = SPANS.len() as u32;
        let size = STRIDE * u64::from(spans);
        let buffer = |label, usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage,
                mapped_at_creation: false,
            })
        };
        Some(Self {
            queries: device.create_query_set(&wgpu::QuerySetDescriptor {
                label: Some("gpu timing"),
                ty: wgpu::QueryType::Timestamp,
                count: 2 * spans,
            }),
            resolve: buffer(
                "gpu timing resolve",
                wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
            ),
            readback: buffer(
                "gpu timing readback",
                wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            ),
            period_ns: f64::from(queue.get_timestamp_period()),
            inside_passes: device
                .features()
                .contains(wgpu::Features::TIMESTAMP_QUERY_INSIDE_PASSES),
            written: [false; SPANS.len()],
            in_flight: None,
            map_requested: false,
            map_state: Arc::new(AtomicU8::new(MAP_PENDING)),
            total_ns: [0.0; SPANS.len()],
            frames: [0; SPANS.len()],
        })
    }

    /// Forgets what an earlier frame wrote: a frame that failed before its submit must not leave a span marked
    /// whose queries this frame's command buffer never writes.
    pub(super) fn start_frame(&mut self) {
        self.written = [false; SPANS.len()];
    }

    /// Timestamps at the start and end of a whole pass. Call [`GpuTimer::wrote`] once the pass is recorded.
    pub(super) fn pass_writes(&self, span: usize) -> wgpu::RenderPassTimestampWrites<'_> {
        let at = 2 * span as u32;
        wgpu::RenderPassTimestampWrites {
            query_set: &self.queries,
            beginning_of_pass_write_index: Some(at),
            end_of_pass_write_index: Some(at + 1),
        }
    }

    /// Writes the start (`end` false) or end timestamp of a span inside a pass. False when the device cannot.
    pub(super) fn stamp(&self, pass: &mut wgpu::RenderPass<'_>, span: usize, end: bool) -> bool {
        if self.inside_passes {
            pass.write_timestamp(&self.queries, 2 * span as u32 + u32::from(end));
        }
        self.inside_passes
    }

    /// Records that both timestamps of `span` were written in this frame's command buffer.
    pub(super) fn wrote(&mut self, span: usize) {
        if let Some(w) = self.written.get_mut(span) {
            *w = true;
        }
    }

    /// Copies this frame's timestamps towards the CPU. Call just before the encoder is finished. Skipped while the
    /// previous copy is still being read.
    pub(super) fn resolve(&mut self, encoder: &mut wgpu::CommandEncoder) {
        let written = std::mem::take(&mut self.written);
        if self.in_flight.is_some() || !written.contains(&true) {
            return;
        }
        for span in (0..SPANS.len()).filter(|&s| written[s]) {
            let at = 2 * span as u32;
            encoder.resolve_query_set(&self.queries, at..at + 2, &self.resolve, STRIDE * span as u64);
        }
        encoder.copy_buffer_to_buffer(&self.resolve, 0, &self.readback, 0, self.readback.size());
        self.in_flight = Some(written);
    }

    /// Adds the copied timestamps to the totals once the GPU has finished with them. Call after the submit.
    pub(super) fn collect(&mut self, device: &wgpu::Device) {
        let Some(spans) = self.in_flight else {
            return;
        };
        if !self.map_requested {
            let state = Arc::clone(&self.map_state);
            self.readback.map_async(wgpu::MapMode::Read, .., move |result| {
                let done = if result.is_ok() { MAP_DONE } else { MAP_FAILED };
                state.store(done, Ordering::Release);
            });
            self.map_requested = true;
        }
        let _ = device.poll(wgpu::PollType::Poll);
        match self.map_state.swap(MAP_PENDING, Ordering::Acquire) {
            MAP_DONE => {
                if let Ok(bytes) = self.readback.get_mapped_range(..) {
                    let read = |at: u64| {
                        let at = at as usize;
                        bytes
                            .get(at..at + 8)
                            .and_then(|b| b.try_into().ok())
                            .map(u64::from_ne_bytes)
                    };
                    for span in (0..SPANS.len()).filter(|&s| spans[s]) {
                        let at = STRIDE * span as u64;
                        if let (Some(start), Some(end)) = (read(at), read(at + 8))
                            && end > start
                        {
                            self.total_ns[span] += (end - start) as f64 * self.period_ns;
                            self.frames[span] += 1;
                        }
                    }
                }
                self.readback.unmap();
            }
            MAP_FAILED => {}
            _ => return,
        }
        self.in_flight = None;
        self.map_requested = false;
    }

    /// The averages, as text.
    pub(super) fn summary(&self) -> String {
        let mut out = String::from("GPU time per frame, averaged:");
        for (span, name) in SPANS.iter().enumerate() {
            if self.frames[span] > 0 {
                let ms = self.total_ns[span] / self.frames[span] as f64 / 1e6;
                out.push_str(&format!(
                    "\n  {ms:>7.3} ms  {name}  ({} frames)",
                    self.frames[span]
                ));
            }
        }
        if !self.inside_passes {
            out.push_str("\n  (this device cannot time spans inside a pass)");
        }
        out
    }
}
