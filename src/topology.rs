//! CPU topology, ported from `SystemSampler.pde`: which logical CPUs share a physical core, and the order to
//! draw them in so SMT siblings sit next to each other.

use crate::platform::Platform;

/// Which package and physical core a logical CPU belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoreId {
    /// Physical package (socket).
    pub package: u32,
    /// Physical core number, unique within the package.
    pub core: u32,
}

/// Layout of the machine's logical CPUs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Topology {
    /// Number of logical CPUs.
    pub cpu_count: usize,
    /// Number of physical cores.
    pub core_count: usize,
    /// Display slot -> logical CPU, SMT siblings adjacent.
    pub display_order: Vec<usize>,
    /// Logical CPU -> physical core index (0-based, in order of first appearance).
    pub core_rank: Vec<usize>,
    /// Marketing name of the CPU.
    pub cpu_model: String,
}

/// Shown when the model cannot be read.
pub const UNKNOWN_CPU: &str = "Unknown CPU";

impl Topology {
    /// Builds the topology from the per-logical-CPU core ids (index = logical CPU).
    ///
    /// Same rule as the original's Windows path: a core's rank is the order its first logical CPU appears in,
    /// and the display order is a stable sort of the logical CPUs by that rank.
    pub fn from_cores(cores: &[CoreId], cpu_model: impl Into<String>) -> Self {
        let mut seen: Vec<CoreId> = Vec::new();
        for id in cores {
            if !seen.contains(id) {
                seen.push(*id);
            }
        }
        Self::ranked(cores, &seen, cpu_model)
    }

    /// The same, by the original's rule for Linux: a core's rank follows its package and core number. Two processors
    /// whose logical CPUs are numbered in turns are then still drawn one after the other.
    pub fn from_cores_by_id(cores: &[CoreId], cpu_model: impl Into<String>) -> Self {
        let mut by_id = cores.to_vec();
        by_id.sort_unstable_by_key(|id| (id.package, id.core));
        by_id.dedup();
        Self::ranked(cores, &by_id, cpu_model)
    }

    /// `ranking` holds every core once; a core's place in it is its rank.
    fn ranked(cores: &[CoreId], ranking: &[CoreId], cpu_model: impl Into<String>) -> Self {
        let core_rank: Vec<usize> = cores
            .iter()
            .map(|id| ranking.iter().position(|r| r == id).unwrap_or(0))
            .collect();
        let mut display_order: Vec<usize> = (0..cores.len()).collect();
        display_order.sort_by_key(|&cpu| core_rank[cpu]);
        Self {
            cpu_count: cores.len(),
            core_count: ranking.len(),
            display_order,
            core_rank,
            cpu_model: cpu_model.into(),
        }
    }

    /// Reads the topology through the platform. If the OS will not say, falls back to one core per logical CPU
    /// (so the layout still works, just without SMT pairing) and at least one CPU.
    pub fn detect(platform: &dyn Platform) -> Self {
        let model = platform.cpu_model().unwrap_or_else(|_| UNKNOWN_CPU.to_string());
        let cores = match platform.logical_cores() {
            Ok(c) if !c.is_empty() => c,
            _ => {
                let n = std::thread::available_parallelism().map_or(1, |n| n.get());
                (0..n)
                    .map(|i| CoreId {
                        package: 0,
                        core: i as u32,
                    })
                    .collect()
            }
        };
        if cfg!(windows) {
            Self::from_cores(&cores, model)
        } else {
            Self::from_cores_by_id(&cores, model)
        }
    }

    /// True when logical CPU `cpu` is the second (or later) thread of a core in display order.
    pub fn is_sibling_slot(&self, slot: usize) -> bool {
        slot > 0
            && match (self.display_order.get(slot), self.display_order.get(slot - 1)) {
                (Some(&a), Some(&b)) => self.core_rank[a] == self.core_rank[b],
                _ => false,
            }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(pairs: &[(u32, u32)]) -> Vec<CoreId> {
        pairs
            .iter()
            .map(|&(package, core)| CoreId { package, core })
            .collect()
    }

    #[test]
    fn smt_pairs_numbered_adjacently() {
        // Typical Windows: logical 0,1 are one core, 2,3 the next.
        let t = Topology::from_cores(&ids(&[(0, 0), (0, 0), (0, 1), (0, 1)]), "x");
        assert_eq!((t.cpu_count, t.core_count), (4, 2));
        assert_eq!(t.core_rank, vec![0, 0, 1, 1]);
        assert_eq!(t.display_order, vec![0, 1, 2, 3]);
        assert!(!t.is_sibling_slot(0) && t.is_sibling_slot(1));
        assert!(!t.is_sibling_slot(2) && t.is_sibling_slot(3));
    }

    #[test]
    fn siblings_far_apart_are_brought_together() {
        // Linux-style numbering: cpu i and i+2 share a core.
        let t = Topology::from_cores(&ids(&[(0, 0), (0, 1), (0, 0), (0, 1)]), "x");
        assert_eq!(t.core_rank, vec![0, 1, 0, 1]);
        assert_eq!(t.display_order, vec![0, 2, 1, 3]);
    }

    #[test]
    fn hybrid_cores_without_smt() {
        // Two SMT P-cores then two single-thread E-cores.
        let t = Topology::from_cores(&ids(&[(0, 0), (0, 0), (0, 1), (0, 1), (0, 2), (0, 3)]), "x");
        assert_eq!(t.core_count, 4);
        assert_eq!(t.display_order, vec![0, 1, 2, 3, 4, 5]);
        assert!(!t.is_sibling_slot(4) && !t.is_sibling_slot(5));
    }

    #[test]
    fn same_core_number_in_two_packages_is_two_cores() {
        let t = Topology::from_cores(&ids(&[(0, 0), (1, 0)]), "x");
        assert_eq!(t.core_count, 2);
        assert_eq!(t.core_rank, vec![0, 1]);
    }

    #[test]
    fn ranking_by_id_keeps_packages_together() {
        // CPUs numbered in turns over two packages, as some two-socket servers do.
        let cores = ids(&[(0, 0), (1, 0), (0, 1), (1, 1)]);
        let seen = Topology::from_cores(&cores, "x");
        assert_eq!(seen.display_order, vec![0, 1, 2, 3]);
        let by_id = Topology::from_cores_by_id(&cores, "x");
        assert_eq!(by_id.display_order, vec![0, 2, 1, 3]);
        assert_eq!(by_id.core_rank, vec![0, 2, 1, 3]);
        assert_eq!((by_id.cpu_count, by_id.core_count), (4, 4));
        assert_eq!(Topology::from_cores_by_id(&[], "x").core_count, 0);
    }

    #[test]
    fn empty_input_is_empty_not_a_panic() {
        let t = Topology::from_cores(&[], "x");
        assert_eq!((t.cpu_count, t.core_count), (0, 0));
        assert!(!t.is_sibling_slot(0) && !t.is_sibling_slot(5));
    }

    #[test]
    fn detect_always_yields_at_least_one_cpu() {
        let t = Topology::detect(crate::platform::current().as_ref());
        assert!(t.cpu_count >= 1 && t.core_count >= 1);
        assert_eq!(t.display_order.len(), t.cpu_count);
        assert!(!t.cpu_model.is_empty());
    }
}
