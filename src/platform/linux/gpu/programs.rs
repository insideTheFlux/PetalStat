//! The GPU's load from what each program has used of it. For every open graphics device the kernel keeps a record in
//! `/proc/<pid>/fdinfo` (<https://docs.kernel.org/gpu/drm-usage-stats.html>): the time each engine worked for that
//! program. The load is what all programs together used of an engine since the last look; the busiest engine counts, as
//! on Windows.
//!
//! Other users' programs cannot be read, so a program that runs as another user is missing from the sum.

use super::Source;
use crate::gpu::{GpuReading, LABEL_PLAIN};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

/// Looking through every program's open files costs some time, so new ones are only searched for on every fifth sample.
const SEARCH_EVERY: u32 = 5;
/// Drivers whose cards are read in a better way.
const READ_ELSEWHERE: [&str; 2] = ["amdgpu", "nvidia-drm"];

/// What an engine has done for one program so far.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Busy {
    /// Nanoseconds of work.
    Time(u64),
    /// The engine's own clock: cycles of work, and cycles that passed.
    Cycles { work: u64, passed: u64 },
}

/// One program's use of one card.
#[derive(Debug, PartialEq, Eq)]
struct Client {
    /// The card and the program's number on it. Two open files with the same are one and the same use of the card.
    id: String,
    device: String,
    /// Per engine: its name, its use, and how many such engines there are.
    engines: Vec<(String, Busy, u64)>,
}

/// Reads a record. `None` when it is not a graphics device's, or when that card has a source of its own.
fn parse(record: &str) -> Option<Client> {
    let fields: HashMap<&str, &str> = record
        .lines()
        .filter_map(|line| line.split_once(':'))
        .map(|(key, value)| (key.trim(), value.trim()))
        .collect();
    let driver = *fields.get("drm-driver")?;
    if READ_ELSEWHERE.contains(&driver) {
        return None;
    }
    // Boards without a PCI bus have no address; the driver's name stands in for it.
    let device = (*fields.get("drm-pdev").unwrap_or(&driver)).to_string();
    let id = format!("{device} {}", fields.get("drm-client-id")?);
    let number = |key: String| {
        let value = fields.get(key.as_str())?;
        value.split_whitespace().next()?.parse::<u64>().ok()
    };
    let mut engines = Vec::new();
    for key in fields.keys() {
        let (name, busy) = if let Some(name) = key.strip_prefix("drm-engine-") {
            if name.starts_with("capacity-") {
                continue;
            }
            (name, number((*key).to_string()).map(Busy::Time))
        } else if let Some(name) = key.strip_prefix("drm-total-cycles-") {
            let cycles = number(format!("drm-cycles-{name}")).zip(number((*key).to_string()));
            (name, cycles.map(|(work, passed)| Busy::Cycles { work, passed }))
        } else {
            continue;
        };
        if let Some(busy) = busy {
            let capacity = number(format!("drm-engine-capacity-{name}")).unwrap_or(1);
            engines.push((name.to_string(), busy, capacity.max(1)));
        }
    }
    Some(Client { id, device, engines })
}

/// The records of all programs at one time, by client and engine.
type Record = HashMap<(String, String), Busy>;

/// Percent of the busiest engine between two looks `nanos` apart, and the record to compare the next look with.
/// `NaN` when there is nothing to compare.
fn load(before: &Record, clients: &[Client], nanos: f64) -> (f32, Record) {
    let mut now = Record::new();
    let mut engines: HashMap<(&str, &str), f64> = HashMap::new();
    for client in clients {
        for (name, busy, capacity) in &client.engines {
            let key = (client.id.clone(), name.clone());
            let earlier = before.get(&key).copied();
            // A driver may report less than before for a moment; the larger value holds until it has caught up.
            let busy = match (earlier, *busy) {
                (Some(Busy::Time(old)), Busy::Time(new)) => Busy::Time(new.max(old)),
                (_, new) => new,
            };
            if now.insert(key, busy).is_some() {
                continue; // The same client through another open file.
            }
            let share = match (earlier, busy) {
                (Some(Busy::Time(old)), Busy::Time(new)) => (new - old) as f64 / nanos,
                (
                    Some(Busy::Cycles {
                        work: old_work,
                        passed: old_passed,
                    }),
                    Busy::Cycles { work, passed },
                ) if passed > old_passed => {
                    work.saturating_sub(old_work) as f64 / (passed - old_passed) as f64
                }
                (Some(_), _) => 0.0,
                // New since the last look: how much of its use is recent is not known.
                (None, _) => continue,
            };
            *engines.entry((&client.device, name)).or_insert(0.0) += share / *capacity as f64;
        }
    }
    let busiest = engines.into_values().reduce(f64::max);
    let percent = busiest.map_or(f32::NAN, |share| (share * 100.0).clamp(0.0, 100.0) as f32);
    (percent, now)
}

pub(super) struct Programs {
    proc: PathBuf,
    /// The records there are to read, as of the last search.
    records: Vec<PathBuf>,
    until_search: u32,
    before: Record,
    read_at: Instant,
}

impl Programs {
    /// Takes a first look, so that the first sample has something to compare with.
    pub(super) fn open(root: &Path) -> Self {
        let mut this = Self {
            proc: root.join("proc"),
            records: Vec::new(),
            until_search: 0,
            before: Record::new(),
            read_at: Instant::now(),
        };
        this.look();
        this
    }

    fn look(&mut self) -> f32 {
        if self.until_search == 0 {
            self.until_search = SEARCH_EVERY;
            self.records = records(&self.proc);
        }
        self.until_search -= 1;
        let clients: Vec<Client> = self
            .records
            .iter()
            .filter_map(|path| parse(&std::fs::read_to_string(path).ok()?))
            .collect();
        let now = Instant::now();
        let nanos = (now.duration_since(self.read_at).as_nanos() as f64).max(1.0);
        let (percent, record) = load(&self.before, &clients, nanos);
        self.before = record;
        self.read_at = now;
        percent
    }
}

impl Source for Programs {
    fn sample(&mut self) -> GpuReading {
        GpuReading::load(self.look(), LABEL_PLAIN)
    }
}

/// The records of every open graphics device this user may read.
fn records(proc: &Path) -> Vec<PathBuf> {
    let entries = |dir: &Path| {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
    };
    entries(proc)
        .map(|e| e.path())
        .filter(|process| {
            process
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.bytes().all(|b| b.is_ascii_digit()))
        })
        .flat_map(|process| {
            entries(&process.join("fd"))
                .filter(|open| std::fs::read_link(open.path()).is_ok_and(|at| at.starts_with("/dev/dri")))
                .map(|open| process.join("fdinfo").join(open.file_name()))
                .collect::<Vec<_>>()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::super::tests::Tree;
    use super::*;

    const SECOND: f64 = 1e9;

    /// As Intel's i915 driver writes it.
    fn intel(client: u32, render: u64, video: u64) -> String {
        format!(
            "pos:\t0\nflags:\t02100002\nmnt_id:\t27\nino:\t1140\ndrm-driver:\ti915\ndrm-client-id:\t{client}\n\
             drm-pdev:\t0000:00:02.0\ndrm-total-system0:\t124 KiB\ndrm-engine-render:\t{render} ns\n\
             drm-engine-copy:\t0 ns\ndrm-engine-video:\t{video} ns\ndrm-engine-capacity-video:\t2\n"
        )
    }

    fn percent(before: &[String], after: &[String]) -> f32 {
        let clients = |records: &[String]| records.iter().filter_map(|r| parse(r)).collect::<Vec<_>>();
        let (first, record) = load(&Record::new(), &clients(before), SECOND);
        assert!(first.is_nan(), "one look alone says nothing");
        load(&record, &clients(after), SECOND).0
    }

    fn close(value: f32, expected: f32) -> bool {
        (value - expected).abs() < 0.01
    }

    #[test]
    fn the_programs_use_of_an_engine_adds_up() {
        let before = [intel(7, 5_000_000_000, 0), intel(9, 0, 0)];
        let after = [intel(7, 5_250_000_000, 0), intel(9, 100_000_000, 0)];
        assert!(close(percent(&before, &after), 35.0));
        // Nothing done is idle, not unknown.
        assert_eq!(percent(&before, &before), 0.0);
    }

    #[test]
    fn the_busiest_engine_counts_and_twin_engines_share_the_work() {
        let before = [intel(7, 0, 0)];
        // One second of video work in a second, but there are two video engines.
        assert!(close(
            percent(&before, &[intel(7, 200_000_000, 1_000_000_000)]),
            50.0
        ));
        assert!(close(
            percent(&before, &[intel(7, 700_000_000, 1_000_000_000)]),
            70.0
        ));
        assert_eq!(percent(&before, &[intel(7, 9_000_000_000, 0)]), 100.0);
    }

    #[test]
    fn a_client_seen_through_two_files_counts_once() {
        let before = [intel(7, 0, 0), intel(7, 0, 0)];
        let after = [intel(7, 300_000_000, 0), intel(7, 300_000_000, 0)];
        assert!(close(percent(&before, &after), 30.0));
    }

    #[test]
    fn a_program_that_just_started_does_not_count_its_past() {
        let before = [intel(7, 0, 0)];
        let after = [intel(7, 0, 0), intel(8, 60_000_000_000, 0)];
        assert_eq!(percent(&before, &after), 0.0);
    }

    #[test]
    fn a_counter_that_steps_back_waits_until_it_has_caught_up() {
        let clients = |render| [parse(&intel(7, render, 0)).unwrap()];
        let (_, record) = load(&Record::new(), &clients(500_000_000), SECOND);
        let (back, record) = load(&record, &clients(400_000_000), SECOND);
        assert_eq!(back, 0.0);
        let (after, _) = load(&record, &clients(600_000_000), SECOND);
        assert!(close(after, 10.0), "{after}");
    }

    #[test]
    fn intels_newer_driver_counts_in_cycles() {
        let xe = |work: u64, passed: u64| {
            format!(
                "drm-driver:\txe\ndrm-client-id:\t3\ndrm-pdev:\t0000:00:02.0\ndrm-cycles-rcs:\t{work}\n\
                 drm-total-cycles-rcs:\t{passed}\ndrm-cycles-ccs:\t0\ndrm-total-cycles-ccs:\t{passed}\n\
                 drm-engine-capacity-ccs:\t4\n"
            )
        };
        assert!(close(percent(&[xe(100, 1000)], &[xe(500, 2000)]), 40.0));
        assert_eq!(
            percent(&[xe(100, 1000)], &[xe(100, 1000)]),
            0.0,
            "its clock stood still"
        );
    }

    #[test]
    fn records_of_other_kinds_are_ignored() {
        assert_eq!(parse(""), None);
        assert_eq!(parse("pos:\t0\nflags:\t02\n"), None);
        let elsewhere = "drm-driver:\tamdgpu\ndrm-client-id:\t1\ndrm-engine-gfx:\t5 ns\n";
        assert_eq!(parse(elsewhere), None);
        assert_eq!(
            parse("drm-driver:\ti915\ndrm-engine-render:\t5 ns\n"),
            None,
            "no client"
        );
        let odd = parse("drm-driver:\tv3d\ndrm-client-id:\t1\ndrm-engine-render:\tlots\n").unwrap();
        assert!(odd.engines.is_empty() && odd.device == "v3d");
    }

    #[test]
    fn only_open_graphics_devices_are_looked_at() {
        let tree = Tree::new("fdinfo");
        for (pid, fd, target) in [
            ("120", "3", "/dev/dri/renderD128"),
            ("120", "4", "/home/me/notes.txt"),
            ("77", "9", "/dev/dri/card0"),
            ("self", "3", "/dev/dri/card0"),
        ] {
            tree.link(&format!("proc/{pid}/fd/{fd}"), target);
            tree.file(&format!("proc/{pid}/fdinfo/{fd}"), &intel(7, 0, 0));
        }
        let mut found: Vec<PathBuf> = records(&tree.path().join("proc"));
        found.sort();
        let expected = ["proc/120/fdinfo/3", "proc/77/fdinfo/9"].map(|p| tree.path().join(p));
        assert_eq!(found, expected);
        let mut programs = Programs::open(tree.path());
        assert_eq!(programs.sample().percent, 0.0);
    }
}
