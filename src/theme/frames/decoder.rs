//! Decodes a theme's frames on demand into a small cache, ported from the decoding half of
//! `reference/FrameSequenceTheme.pde`. All the frames decoded would take about 1.6 GB, so a few worker
//! threads decode only those near the current position: the nearest first, then further ahead in the
//! direction of motion. The choice of what to decode, keep and drop is in pure functions on [`State`].

use crate::canvas::Bitmap;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;

/// Decoded frames kept, both light levels together.
const CACHE: usize = 24;
/// Bytes of decoded frames kept: 24 full-size (1280 px) frames.
const CACHE_BYTES: u64 = 24 * 1280 * 1280 * 4;
/// Decoding threads.
const WORKERS: usize = 3;
/// Frames decoded ahead of the position in the direction of motion, and behind it.
const AHEAD: i64 = 8;
const BEHIND: i64 = 2;

/// Light level: 0 = dim, 1 = bright.
pub(crate) type Level = usize;

/// One frame of one light level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct FrameKey {
    pub(crate) level: Level,
    pub(crate) index: usize,
}

/// Where the animation is, as the decoder needs to know it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Want {
    /// Position in the sequence, `0..=n-1` (fractional between frames).
    pub(crate) pos: f32,
    /// Direction of motion: `1` opening, `-1` closing.
    pub(crate) dir: i64,
    /// Weight of the bright level, `0..=1`.
    pub(crate) light: f32,
    /// Animation paused: only the two frames on screen are decoded, nothing ahead.
    pub(crate) paused: bool,
}

impl Default for Want {
    fn default() -> Self {
        Self {
            pos: 0.0,
            dir: 1,
            light: 0.5,
            paused: false,
        }
    }
}

/// The decoder's shared state. Its methods are the pure decisions.
#[derive(Debug, Default)]
pub(crate) struct State {
    n: usize,
    /// Only one light level exists; it stands in for both.
    single_level: bool,
    want: Want,
    /// Decode width in pixels; 0 = full size.
    size: u32,
    /// Bumped whenever earlier decodes become useless (new size, stop).
    revision: u64,
    running: bool,
    suspended: bool,
    decoded: HashMap<FrameKey, Arc<Bitmap>>,
    busy: HashSet<FrameKey>,
    failed: HashSet<FrameKey>,
    bytes: u64,
}

fn round(x: f32) -> i64 {
    x.round() as i64
}

fn floor(x: f32) -> i64 {
    x.floor() as i64
}

fn bitmap_bytes(b: &Bitmap) -> u64 {
    u64::from(b.width) * u64::from(b.height) * 4
}

impl State {
    pub(crate) fn new(n: usize, single_level: bool) -> Self {
        Self {
            n,
            single_level,
            running: n > 0,
            ..Self::default()
        }
    }

    /// Whether a light level shows at bright weight `light`.
    pub(crate) fn needed(&self, level: Level, light: f32) -> bool {
        if self.single_level {
            return level == 0;
        }
        if level == 0 { light < 0.995 } else { light > 0.005 }
    }

    /// The two frames on either side of the position.
    fn on_screen(&self) -> (i64, i64) {
        let last = self.n as i64 - 1;
        let low = floor(self.want.pos).clamp(0, last.max(0));
        (low, (low + 1).min(last))
    }

    /// Exactly the frames [`State::pick_next`] would decode: eviction protects them.
    pub(crate) fn wanted(&self, k: FrameKey) -> bool {
        if !self.needed(k.level, self.want.light) {
            return false;
        }
        let i = k.index as i64;
        if self.want.paused {
            let (a, b) = self.on_screen();
            return i == a || i == b;
        }
        let offset = (i - round(self.want.pos)) * self.want.dir;
        (-BEHIND..=AHEAD).contains(&offset)
    }

    fn available(&self, k: FrameKey) -> bool {
        self.needed(k.level, self.want.light)
            && !self.decoded.contains_key(&k)
            && !self.failed.contains(&k)
            && !self.busy.contains(&k)
    }

    /// The nearest frame not yet decoded, failed or being decoded, in each visible light level: up to 8 ahead in
    /// the direction of motion and 2 behind. While paused, only the two frames on screen.
    pub(crate) fn pick_next(&self) -> Option<FrameKey> {
        if !self.running || self.suspended || self.n == 0 {
            return None;
        }
        if self.want.paused {
            let (a, b) = self.on_screen();
            return (a..=b)
                .flat_map(|i| {
                    (0..2).map(move |level| FrameKey {
                        level,
                        index: i as usize,
                    })
                })
                .find(|k| self.available(*k));
        }
        let (c, dir) = (round(self.want.pos), self.want.dir);
        for d in 0..=AHEAD {
            for behind in [false, true] {
                if behind && (d == 0 || d > BEHIND) {
                    continue;
                }
                let i = c + if behind { -dir } else { dir } * d;
                if i < 0 || i >= self.n as i64 {
                    continue;
                }
                for level in 0..2 {
                    let k = FrameKey {
                        level,
                        index: i as usize,
                    };
                    if self.available(k) {
                        return Some(k);
                    }
                }
            }
        }
        None
    }

    /// Frames to drop to get back within the cache limits: those not wanted first, then the farthest.
    pub(crate) fn evictions(&self) -> Vec<FrameKey> {
        if self.decoded.len() <= CACHE && self.bytes <= CACHE_BYTES {
            return Vec::new();
        }
        let c = round(self.want.pos);
        let score = |k: &FrameKey| (k.index as i64 - c).abs() + if self.wanted(*k) { 0 } else { 100_000 };
        let mut keys: Vec<FrameKey> = self.decoded.keys().copied().collect();
        keys.sort_by_key(|k| (std::cmp::Reverse(score(k)), *k));
        let (mut count, mut bytes) = (self.decoded.len(), self.bytes);
        let mut out = Vec::new();
        for k in keys {
            if count <= CACHE && bytes <= CACHE_BYTES {
                break;
            }
            if let Some(b) = self.decoded.get(&k) {
                bytes = bytes.saturating_sub(bitmap_bytes(b));
            }
            count -= 1;
            out.push(k);
        }
        out
    }

    /// Stores a decoded frame (if it is still wanted) or notes a failure.
    pub(crate) fn publish(&mut self, k: FrameKey, result: Option<Bitmap>) {
        self.busy.remove(&k);
        match result {
            None => {
                self.failed.insert(k);
            }
            Some(bitmap) if !self.suspended && self.wanted(k) => {
                self.bytes += bitmap_bytes(&bitmap);
                if let Some(old) = self.decoded.insert(k, Arc::new(bitmap)) {
                    self.bytes = self.bytes.saturating_sub(bitmap_bytes(&old));
                }
            }
            Some(_) => {}
        }
    }

    fn remove(&mut self, k: FrameKey) {
        if let Some(b) = self.decoded.remove(&k) {
            self.bytes = self.bytes.saturating_sub(bitmap_bytes(&b));
        }
    }

    /// Forgets all decoded frames (new decode size).
    fn reset(&mut self) {
        self.revision += 1;
        self.busy.clear();
        self.failed.clear();
        self.decoded.clear();
        self.bytes = 0;
    }

    /// The frame at `index` in `level` or, while it decodes, the nearest one decoded (same level preferred),
    /// with the key of the frame actually returned.
    pub(crate) fn frame(&self, level: Level, index: usize, pos: f32) -> Option<(FrameKey, Arc<Bitmap>)> {
        let wanted = FrameKey { level, index };
        if let Some(b) = self.decoded.get(&wanted) {
            return Some((wanted, Arc::clone(b)));
        }
        self.decoded
            .iter()
            .map(|(k, b)| {
                let d = (k.index as f32 - pos).abs() + if k.level == level { 0.0 } else { 0.5 };
                (d, *k, b)
            })
            .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
            .map(|(_, k, b)| (k, Arc::clone(b)))
    }
}

/// Decodes one frame scaled to `size` pixels wide (0 = as stored). `None` when the file cannot be read or decoded.
pub(crate) fn decode(path: &std::path::Path, size: u32) -> Option<Bitmap> {
    let mut img = image::open(path).ok()?.into_rgba8();
    if size > 0 && size < img.width() {
        let h = (f64::from(size) * f64::from(img.height()) / f64::from(img.width()))
            .round()
            .max(1.0) as u32;
        img = image::imageops::resize(&img, size, h, image::imageops::FilterType::Triangle);
    }
    let (w, h) = img.dimensions();
    Bitmap::new(w, h, img.into_raw())
}

struct Shared {
    state: Mutex<State>,
    wake: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        // A worker that panicked cannot leave the state half-written in a harmful way: carry on with it.
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// The running decoder: worker threads plus the cache. Dropping it stops and joins the workers.
pub(crate) struct Decoder {
    shared: Arc<Shared>,
    files: Arc<[Vec<PathBuf>; 2]>,
    workers: Vec<JoinHandle<()>>,
    /// What the workers were last woken for: centre frame, direction, visible levels, paused.
    requested: Option<(i64, i64, u8, bool)>,
}

impl Decoder {
    /// Starts decoding `files` (`[dim, bright]`; one may be empty, then the other stands in for both).
    pub(crate) fn start(files: [Vec<PathBuf>; 2]) -> Self {
        let [mut dim, mut bright] = files;
        if dim.is_empty() {
            dim.clone_from(&bright);
        }
        if bright.is_empty() {
            bright.clone_from(&dim);
        }
        let single_level = dim == bright;
        let n = dim.len().min(bright.len());
        let shared = Arc::new(Shared {
            state: Mutex::new(State::new(n, single_level)),
            wake: Condvar::new(),
        });
        let files = Arc::new([dim, bright]);
        let workers = if n == 0 {
            Vec::new()
        } else {
            (0..WORKERS)
                .filter_map(|i| {
                    let (shared, files) = (Arc::clone(&shared), Arc::clone(&files));
                    std::thread::Builder::new()
                        .name(format!("frame-decoder-{i}"))
                        .spawn(move || work(&shared, &files))
                        .map_err(|e| eprintln!("petalstat: frame decoder thread: {e}"))
                        .ok()
                })
                .collect()
        };
        Self {
            shared,
            files,
            workers,
            requested: None,
        }
    }

    /// Frames per light level.
    pub(crate) fn len(&self) -> usize {
        self.files[0].len().min(self.files[1].len())
    }

    /// True when only one light level exists.
    pub(crate) fn single_level(&self) -> bool {
        self.shared.lock().single_level
    }

    /// Tells the workers where the animation is and at what size to decode. Wakes them when that changes
    /// what they should do.
    pub(crate) fn request(&mut self, want: Want, size: u32) {
        let mut state = self.shared.lock();
        let mut wake = false;
        if state.size != size {
            state.size = size;
            state.reset();
            self.requested = None;
            wake = true;
        }
        state.want = want;
        let levels = u8::from(state.needed(0, want.light)) | (u8::from(state.needed(1, want.light)) << 1);
        let request = (round(want.pos), want.dir, levels, want.paused);
        if self.requested != Some(request) {
            self.requested = Some(request);
            wake = true;
        }
        drop(state);
        if wake {
            self.shared.wake.notify_all();
        }
    }

    /// The frame to show for `level` and `index` (see [`State::frame`]).
    pub(crate) fn frame(&self, level: Level, index: usize, pos: f32) -> Option<(FrameKey, Arc<Bitmap>)> {
        self.shared.lock().frame(level, index, pos)
    }

    /// Drops frames beyond the cache limits.
    pub(crate) fn evict(&self) {
        let mut state = self.shared.lock();
        for k in state.evictions() {
            state.remove(k);
        }
    }

    /// Pauses or resumes decoding (window hidden).
    pub(crate) fn set_suspended(&self, suspended: bool) {
        self.shared.lock().suspended = suspended;
        self.shared.wake.notify_all();
    }

    /// Number of frames decoded and kept.
    #[cfg(test)]
    pub(crate) fn decoded(&self) -> usize {
        self.shared.lock().decoded.len()
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        {
            let mut state = self.shared.lock();
            state.running = false;
            state.revision += 1;
        }
        self.shared.wake.notify_all();
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}

/// A worker: take the next frame to decode, decode it without holding the lock, publish it.
fn work(shared: &Shared, files: &[Vec<PathBuf>; 2]) {
    loop {
        let (k, revision, size, path) = {
            let mut state = shared.lock();
            let k = loop {
                if !state.running {
                    return;
                }
                if let Some(k) = state.pick_next() {
                    break k;
                }
                state = shared
                    .wake
                    .wait(state)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
            };
            let Some(path) = files.get(k.level).and_then(|f| f.get(k.index)).cloned() else {
                state.failed.insert(k);
                continue;
            };
            state.busy.insert(k);
            (k, state.revision, state.size, path)
        };
        let result = decode(&path, size);
        if result.is_none() {
            eprintln!("petalstat: frame decode failed: {}", path.display());
        }
        let mut state = shared.lock();
        // A decode for an earlier size or run must not publish into (or clear the claims of) a newer one.
        if state.revision == revision {
            state.publish(k, result);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(level: Level, index: usize) -> FrameKey {
        FrameKey { level, index }
    }

    fn state(n: usize, pos: f32, dir: i64, light: f32) -> State {
        let mut s = State::new(n, false);
        s.want = Want {
            pos,
            dir,
            light,
            paused: false,
        };
        s
    }

    fn bitmap(side: u32) -> Bitmap {
        Bitmap::new(side, side, vec![0; (side * side * 4) as usize]).unwrap()
    }

    /// Picks and publishes frames until nothing more is wanted; returns them in order.
    fn drain(s: &mut State) -> Vec<FrameKey> {
        let mut order = Vec::new();
        while let Some(k) = s.pick_next() {
            order.push(k);
            s.publish(k, Some(bitmap(1)));
        }
        order
    }

    #[test]
    fn decodes_the_nearest_frame_first_then_ahead_and_a_little_behind() {
        // Only the dim level shows.
        let mut s = state(121, 50.4, 1, 0.0);
        let order: Vec<usize> = drain(&mut s).iter().map(|k| k.index).collect();
        assert_eq!(order, vec![50, 51, 49, 52, 48, 53, 54, 55, 56, 57, 58]);
        // Closing: ahead means lower numbers.
        let mut s = state(121, 50.0, -1, 0.0);
        let order: Vec<usize> = drain(&mut s).iter().map(|k| k.index).collect();
        assert_eq!(order, vec![50, 49, 51, 48, 52, 47, 46, 45, 44, 43, 42]);
    }

    #[test]
    fn both_light_levels_when_both_show_and_nothing_past_the_ends() {
        let mut s = state(3, 0.0, -1, 0.5);
        let order = drain(&mut s);
        assert_eq!(
            order,
            vec![key(0, 0), key(1, 0), key(0, 1), key(1, 1), key(0, 2), key(1, 2)]
        );
        // Bright only.
        let mut s = state(3, 2.0, 1, 1.0);
        assert!(drain(&mut s).iter().all(|k| k.level == 1));
        // A single rendered level is used for both.
        let mut single = State::new(3, true);
        single.want.light = 1.0;
        assert!(drain(&mut single).iter().all(|k| k.level == 0));
    }

    #[test]
    fn paused_decodes_only_the_two_frames_on_screen() {
        let mut s = state(121, 50.6, 1, 0.0);
        s.want.paused = true;
        let order: Vec<usize> = drain(&mut s).iter().map(|k| k.index).collect();
        assert_eq!(order, vec![50, 51]);
        assert!(s.wanted(key(0, 51)) && !s.wanted(key(0, 52)));
        let mut end = state(121, 120.0, 1, 0.0);
        end.want.paused = true;
        assert_eq!(drain(&mut end), vec![key(0, 120)]);
    }

    #[test]
    fn nothing_to_do_when_suspended_stopped_or_empty() {
        let mut s = state(10, 0.0, 1, 0.0);
        s.suspended = true;
        assert_eq!(s.pick_next(), None);
        s.suspended = false;
        s.running = false;
        assert_eq!(s.pick_next(), None);
        assert_eq!(State::new(0, false).pick_next(), None);
    }

    #[test]
    fn failures_and_claims_are_skipped_and_stale_results_dropped() {
        let mut s = state(121, 10.0, 1, 0.0);
        s.busy.insert(key(0, 10));
        s.publish(key(0, 11), None);
        assert_eq!(s.pick_next(), Some(key(0, 9)));
        assert!(s.failed.contains(&key(0, 11)));
        // A frame that is no longer wanted when its decode finishes is not kept.
        s.want.pos = 100.0;
        s.publish(key(0, 10), Some(bitmap(1)));
        assert!(s.decoded.is_empty() && s.busy.is_empty());
    }

    #[test]
    fn eviction_drops_unwanted_then_farthest_frames() {
        let mut s = state(121, 10.0, 1, 0.0);
        for i in 0..30 {
            s.decoded.insert(key(0, i), Arc::new(bitmap(1)));
        }
        s.bytes = 30 * 4;
        let out = s.evictions();
        assert_eq!(out.len(), 6);
        // Wanted are 8..=18; the farthest unwanted go first.
        assert_eq!(out[0], key(0, 29));
        assert!(out.iter().all(|k| !s.wanted(*k)));
        // Within limits: nothing to drop.
        let mut small = state(121, 0.0, 1, 0.0);
        small.decoded.insert(key(0, 0), Arc::new(bitmap(1)));
        assert!(small.evictions().is_empty());
        // Too many bytes also triggers eviction, of the farthest wanted frame when all are wanted.
        let mut big = state(121, 10.0, 1, 0.0);
        big.decoded.insert(key(0, 10), Arc::new(bitmap(1)));
        big.decoded.insert(key(0, 18), Arc::new(bitmap(1)));
        big.bytes = CACHE_BYTES + 1;
        assert_eq!(big.evictions(), vec![key(0, 18)]);
    }

    #[test]
    fn a_missing_frame_falls_back_to_the_nearest_decoded_one() {
        let mut s = state(121, 10.0, 1, 0.5);
        assert!(s.frame(0, 10, 10.0).is_none());
        s.decoded.insert(key(1, 10), Arc::new(bitmap(2)));
        s.decoded.insert(key(0, 13), Arc::new(bitmap(3)));
        // The other level at the same place (0.5) beats the same level three frames away.
        assert_eq!(
            s.frame(0, 10, 10.0).map(|(k, b)| (k, b.width)),
            Some((key(1, 10), 2))
        );
        assert_eq!(
            s.frame(0, 13, 13.0).map(|(k, b)| (k, b.width)),
            Some((key(0, 13), 3))
        );
    }

    /// Writes `count` small JPEGs per level into a fresh temp dir; returns the file lists.
    fn write_frames(name: &str, count: usize, side: u32) -> (PathBuf, [Vec<PathBuf>; 2]) {
        let dir = std::env::temp_dir().join(format!("petalstat-frames-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut files = [Vec::new(), Vec::new()];
        for (level, list) in files.iter_mut().enumerate() {
            let sub = dir.join(["dim", "bright"][level]);
            std::fs::create_dir_all(&sub).unwrap();
            for i in 0..count {
                let shade = (i * 20 + level * 100) as u8;
                let rgb: Vec<u8> = (0..side * side).flat_map(|_| [shade, 64, 128]).collect();
                let path = sub.join(format!("test_{i:03}.jpg"));
                image::save_buffer(&path, &rgb, side, side, image::ExtendedColorType::Rgb8).unwrap();
                list.push(path);
            }
        }
        (dir, files)
    }

    #[test]
    fn decode_keeps_the_shape_of_a_wide_frame() {
        let dir = std::env::temp_dir().join(format!("petalstat-wide-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("wide.jpg");
        let rgb: Vec<u8> = (0..160 * 90).flat_map(|_| [90, 64, 128]).collect();
        image::save_buffer(&path, &rgb, 160, 90, image::ExtendedColorType::Rgb8).unwrap();
        let b = decode(&path, 80).unwrap();
        assert_eq!((b.width, b.height), (80, 45));
        let full = decode(&path, 0).unwrap();
        assert_eq!((full.width, full.height), (160, 90));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn wait_for(mut done: impl FnMut() -> bool) -> bool {
        let start = std::time::Instant::now();
        while start.elapsed() < std::time::Duration::from_secs(10) {
            if done() {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        false
    }

    #[test]
    fn workers_decode_resize_and_stop() {
        let (dir, files) = write_frames("workers", 5, 32);
        let mut decoder = Decoder::start(files);
        assert_eq!(decoder.len(), 5);
        assert!(!decoder.single_level());
        decoder.request(
            Want {
                pos: 2.0,
                dir: 1,
                light: 0.0,
                paused: false,
            },
            16,
        );
        assert!(
            wait_for(|| decoder.decoded() == 5),
            "decoded {}",
            decoder.decoded()
        );
        let (_, frame) = decoder.frame(0, 2, 2.0).unwrap();
        assert_eq!((frame.width, frame.height), (16, 16));
        // JPEG is lossy: the shade is close to 40.
        assert!((i32::from(frame.pixel(8, 8)[0]) - 40).abs() <= 4);
        // A new size starts over at that size.
        decoder.request(
            Want {
                pos: 2.0,
                dir: 1,
                light: 0.0,
                paused: false,
            },
            0,
        );
        assert!(wait_for(|| decoder
            .frame(0, 2, 2.0)
            .is_some_and(|f| f.1.width == 32)));
        drop(decoder);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_or_broken_files_are_not_fatal() {
        let (dir, mut files) = write_frames("broken", 2, 8);
        std::fs::write(&files[0][1], b"not a jpeg").unwrap();
        files[1].clear();
        let mut decoder = Decoder::start(files);
        assert!(
            decoder.single_level(),
            "the dim level stands in for the bright one"
        );
        decoder.request(Want::default(), 0);
        assert!(wait_for(|| decoder.decoded() == 1));
        // The broken frame shows its neighbour instead.
        assert!(decoder.frame(0, 1, 1.0).is_some());
        assert!(decode(&dir.join("nope.jpg"), 0).is_none());
        drop(decoder);
        let _ = std::fs::remove_dir_all(&dir);
        // No files at all: no workers, nothing to show.
        let empty = Decoder::start([Vec::new(), Vec::new()]);
        assert_eq!(empty.len(), 0);
        assert!(empty.frame(0, 0, 0.0).is_none());
    }
}
