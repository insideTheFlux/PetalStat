//! The processor's name and layout, from `/proc` and `/sys`. Every function takes the folder those two are in, so the
//! tests can bring their own.

use crate::error::{Error, Result};
use crate::topology::CoreId;
use std::path::Path;

/// Where the kernel puts one logical CPU.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Place {
    package: u32,
    core_id: u32,
    /// The lowest-numbered CPU of the threads that share the core. On some ARM chips core numbers repeat from one
    /// cluster to the next; this tells such cores apart.
    first_thread: u32,
}

fn read(path: &Path) -> Option<String> {
    std::fs::read_to_string(path).ok()
}

/// Numbers of the CPUs that are online, in the order of `/proc/stat`.
fn online(proc_stat: &str) -> Vec<u32> {
    proc_stat
        .lines()
        .filter_map(|line| line.strip_prefix("cpu")?.split(' ').next()?.parse().ok())
        .collect()
}

/// Package and core of every logical CPU. The order is that of `/proc/stat`, which is also the order the load is read
/// in; a CPU that is offline is in neither.
pub(super) fn logical_cores(root: &Path) -> Result<Vec<CoreId>> {
    let stat = root.join("proc/stat");
    let stat = std::fs::read_to_string(&stat).map_err(|source| Error::Io { path: stat, source })?;
    let places: Vec<Place> = online(&stat).into_iter().map(|cpu| place(root, cpu)).collect();
    // Numbered from 0 in the kernel's order, so sorting by number is sorting by package and core id, as the original
    // does.
    let mut cores = places.clone();
    cores.sort_unstable();
    cores.dedup();
    Ok(places
        .iter()
        .map(|place| CoreId {
            package: place.package,
            core: cores
                .binary_search(place)
                .map_or(0, |at| u32::try_from(at).unwrap_or(u32::MAX)),
        })
        .collect())
}

/// Without an answer from the kernel a CPU counts as a core of its own, as in the original.
fn place(root: &Path, cpu: u32) -> Place {
    let topology = root.join(format!("sys/devices/system/cpu/cpu{cpu}/topology"));
    let number = |name: &str| read(&topology.join(name))?.trim().parse::<u32>().ok();
    Place {
        package: number("physical_package_id").unwrap_or(0),
        core_id: number("core_id").unwrap_or(cpu),
        // A list such as "0,12" or "0-1".
        first_thread: read(&topology.join("thread_siblings_list"))
            .and_then(|list| list.trim().split([',', '-']).next()?.parse().ok())
            .unwrap_or(cpu),
    }
}

/// The CPU's marketing name: what `/proc/cpuinfo` calls it, or (on ARM, where that has no name) what sysinfo makes of
/// the part numbers, or the name of the board.
pub(super) fn cpu_model(root: &Path) -> Result<String> {
    read(&root.join("proc/cpuinfo"))
        .and_then(|text| model_name(&text))
        .or_else(brand)
        .or_else(|| {
            let board = read(&root.join("proc/device-tree/model"))?;
            Some(board.trim_end_matches('\0').trim().to_string())
        })
        .filter(|name| !name.is_empty())
        .ok_or_else(|| Error::Sensor("CPU model".into()))
}

fn model_name(cpuinfo: &str) -> Option<String> {
    cpuinfo
        .lines()
        .find_map(|line| line.strip_prefix("model name")?.split_once(':'))
        .map(|(_, name)| name.trim().to_string())
        .filter(|name| !name.is_empty())
}

fn brand() -> Option<String> {
    let cpus = sysinfo::RefreshKind::nothing().with_cpu(sysinfo::CpuRefreshKind::nothing());
    let system = sysinfo::System::new_with_specifics(cpus).ok()?;
    let name = system.cpus().first()?.brand().trim().to_string();
    (!name.is_empty()).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::super::tests::Tree;
    use super::*;
    use crate::topology::Topology;

    /// A machine whose CPUs are `(number, package, core id, siblings)`.
    fn machine(test: &str, cpus: &[(u32, u32, u32, &str)]) -> Tree {
        let tree = Tree::new(test);
        let mut stat = String::from("cpu  10 0 10 100 0 0 0 0 0 0\n");
        for (cpu, package, core, siblings) in cpus {
            stat.push_str(&format!("cpu{cpu} 1 0 1 10 0 0 0 0 0 0\n"));
            let dir = format!("sys/devices/system/cpu/cpu{cpu}/topology");
            tree.file(&format!("{dir}/physical_package_id"), &format!("{package}\n"));
            tree.file(&format!("{dir}/core_id"), &format!("{core}\n"));
            tree.file(&format!("{dir}/thread_siblings_list"), &format!("{siblings}\n"));
        }
        stat.push_str("intr 1 2 3\nctxt 5\n");
        tree.file("proc/stat", &stat);
        tree
    }

    fn topology(tree: &Tree) -> Topology {
        Topology::from_cores_by_id(&logical_cores(tree.path()).unwrap(), "x")
    }

    #[test]
    fn hyper_threads_numbered_far_apart_share_their_core() {
        // Shaped like a 12-core Xeon E5 v2, in small: core ids have gaps.
        let tree = machine(
            "xeon",
            &[
                (0, 0, 0, "0,3"),
                (1, 0, 1, "1,4"),
                (2, 0, 8, "2,5"),
                (3, 0, 0, "0,3"),
                (4, 0, 1, "1,4"),
                (5, 0, 8, "2,5"),
            ],
        );
        let t = topology(&tree);
        assert_eq!((t.cpu_count, t.core_count), (6, 3));
        assert_eq!(t.display_order, vec![0, 3, 1, 4, 2, 5]);
        assert_eq!(t.core_rank, vec![0, 1, 2, 0, 1, 2]);
    }

    #[test]
    fn two_packages_are_drawn_one_after_the_other_even_when_numbered_in_turns() {
        let tree = machine(
            "dual",
            &[(0, 0, 0, "0"), (1, 1, 0, "1"), (2, 0, 1, "2"), (3, 1, 1, "3")],
        );
        let t = topology(&tree);
        assert_eq!(t.core_count, 4);
        assert_eq!(t.display_order, vec![0, 2, 1, 3]);
    }

    #[test]
    fn clusters_that_repeat_core_numbers_are_not_taken_for_hyper_threads() {
        let tree = machine(
            "arm",
            &[(0, 0, 0, "0"), (1, 0, 1, "1"), (2, 0, 0, "2"), (3, 0, 1, "3")],
        );
        assert_eq!(topology(&tree).core_count, 4);
    }

    #[test]
    fn cpus_that_are_offline_leave_no_gap() {
        // CPU 1 is offline: it is not in /proc/stat.
        let tree = machine("offline", &[(0, 0, 0, "0"), (2, 0, 1, "2"), (3, 0, 1, "2-3")]);
        let t = topology(&tree);
        assert_eq!((t.cpu_count, t.display_order.len()), (3, 3));
    }

    #[test]
    fn without_topology_files_every_cpu_is_a_core() {
        let tree = Tree::new("bare");
        tree.file("proc/stat", "cpu 1 1 1 1\ncpu0 1 1 1 1\ncpu1 1 1 1 1\n");
        assert_eq!(topology(&tree).core_count, 2);
        assert!(logical_cores(Path::new("/no/such/folder")).is_err());
    }

    #[test]
    fn the_name_comes_from_cpuinfo() {
        let text = "processor\t: 0\nvendor_id\t: GenuineIntel\nmodel\t\t: 62\n\
                    model name\t: Intel(R) Xeon(R) CPU E5-2697 v2 @ 2.70GHz\nstepping\t: 4\n";
        assert_eq!(
            model_name(text).as_deref(),
            Some("Intel(R) Xeon(R) CPU E5-2697 v2 @ 2.70GHz")
        );
        assert_eq!(model_name("processor : 0\nBogoMIPS : 108.00\n"), None);
        assert_eq!(model_name("model name\t:  \n"), None);
    }

    #[test]
    fn this_machine_agrees_with_sysinfo() {
        let mut system = sysinfo::System::new().unwrap();
        system.refresh_cpu_usage();
        assert_eq!(logical_cores(Path::new("/")).unwrap().len(), system.cpus().len());
        assert!(!cpu_model(Path::new("/")).unwrap().is_empty());
    }
}
