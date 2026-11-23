//! `CPU_BLOOM_MEMLOG=<file>`: appends one line a minute with the app's memory, so a long run leaves a curve to
//! look at (`seconds  working-set MB  virtual MB  handles`; handles is "n/a" where the platform cannot count them).
//! Off unless the variable is set; never fails the app.

use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use sysinfo::{Pid, ProcessesToUpdate, System};

/// Time between two lines.
const PERIOD: Duration = Duration::from_secs(60);

/// The log file and what is needed to read this process's memory.
pub struct MemLog {
    path: PathBuf,
    system: System,
    pid: Pid,
    started: Instant,
    last: Option<Instant>,
}

impl MemLog {
    /// A log writing to `path`, with the first line due at once.
    pub fn new(path: PathBuf) -> Option<Self> {
        Some(Self {
            path,
            system: System::new().ok()?,
            pid: Pid::from_u32(std::process::id()),
            started: Instant::now(),
            last: None,
        })
    }

    /// A log from `CPU_BLOOM_MEMLOG`, or `None` when it is not set.
    pub fn from_env() -> Option<Self> {
        std::env::var_os("CPU_BLOOM_MEMLOG")
            .filter(|p| !p.is_empty())
            .and_then(|p| Self::new(PathBuf::from(p)))
    }

    /// Call often; writes a line when a minute has passed since the last. `handles` is asked only then. Returns the
    /// line it wrote.
    pub fn tick(&mut self, now: Instant, handles: impl FnOnce() -> Option<u32>) -> Option<String> {
        if self
            .last
            .is_some_and(|t| now.saturating_duration_since(t) < PERIOD)
        {
            return None;
        }
        self.last = Some(now);
        self.system
            .refresh_processes(ProcessesToUpdate::Some(&[self.pid]), true);
        let process = self.system.process(self.pid)?;
        let mb = |bytes: u64| bytes as f64 / 1_048_576.0;
        let handles = handles().map_or_else(|| "n/a".to_string(), |n| n.to_string());
        let line = format!(
            "{} {:.1} {:.1} {handles}",
            now.saturating_duration_since(self.started).as_secs(),
            mb(process.memory()),
            mb(process.virtual_memory())
        );
        let written = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .and_then(|mut file| writeln!(file, "{line}"));
        if let Err(e) = written {
            eprintln!("petalstat: memory log {}: {e}", self.path.display());
        }
        Some(line)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_written_at_once_then_once_a_minute() {
        let path = std::env::temp_dir().join(format!("petalstat-memlog-{}.txt", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let mut log = MemLog::new(path.clone()).unwrap();
        let t0 = Instant::now();
        let first = log.tick(t0, || Some(123)).unwrap();
        assert!(
            log.tick(t0 + Duration::from_secs(59), || panic!("asked between lines"))
                .is_none()
        );
        let second = log.tick(t0 + Duration::from_secs(60), || None).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text.lines().count(), 2);
        // "seconds working-set virtual handles", all numbers, and a process uses more than a megabyte.
        let fields: Vec<f64> = first.split(' ').map(|f| f.parse().unwrap()).collect();
        assert_eq!(fields.len(), 4);
        assert!(fields[1] > 1.0 && fields[2] > 1.0, "{first}");
        assert_eq!(fields[3], 123.0);
        assert!(second.ends_with(" n/a"), "{second}");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn an_unwritable_path_is_reported_not_fatal() {
        let mut log = MemLog::new(
            std::env::temp_dir()
                .join("no-such-folder")
                .join("x")
                .join("log.txt"),
        )
        .unwrap();
        assert!(log.tick(Instant::now(), || None).is_some());
    }

    #[test]
    fn it_is_off_without_the_variable() {
        // The variable is not set in test runs.
        if std::env::var_os("CPU_BLOOM_MEMLOG").is_none() {
            assert!(MemLog::from_env().is_none());
        }
    }
}
