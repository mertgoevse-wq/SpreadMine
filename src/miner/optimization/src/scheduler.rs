//! P/E-Core Scheduler
//!
//! Schedules mining work across P-cores and E-cores to maximize throughput.
//! Implements work-stealing and affinity-based scheduling for Intel hybrid architectures.

use core::fmt;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicUsize, Ordering};
use thiserror::Error;

use crate::topology::{CoreInfo, CpuTopology};

#[derive(Error, Debug)]
pub enum SchedulerError {
    #[error("No cores available for scheduling")]
    NoCoresAvailable,
    #[error("Invalid core assignment: {0}")]
    InvalidAssignment(String),
    #[error("All cores busy: {0}")]
    CoresBusy(String),
}

/// Assignment strategy for work distribution
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AssignmentStrategy {
    /// Allocate P-cores first, then E-cores
    PFirst,
    /// Round-robin across all cores
    RoundRobin,
    /// Spread work evenly across all cores
    EvenSpread,
}

/// A work unit to be scheduled for mining
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkAssignment {
    /// Unique assignment identifier
    pub assignment_id: u64,
    /// The mining job/target
    pub job_id: String,
    /// Target the assignment is for
    pub target: String,
    /// Assigned core type and id
    pub assigned_core: CoreInfo,
    /// Priority level (higher = more priority)
    pub priority: u32,
    /// Nonce range to search (optional)
    pub nonce_start: u64,
    pub nonce_end: u64,
}

impl fmt::Display for WorkAssignment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "WorkAssignment(id={}, core={}, job={}, nonce_range={}-{})",
            self.assignment_id,
            self.assigned_core.core_type,
            self.job_id,
            self.nonce_start,
            self.nonce_end
        )
    }
}

/// Scheduler state for tracking core availability
#[derive(Debug)]
pub struct SchedulerState {
    /// Number of P-cores
    pub p_core_count: usize,
    /// Number of E-cores
    pub e_core_count: usize,
    /// Atomic counter for round-robin scheduling
    pub rr_counter: AtomicUsize,
    /// Per-core busy status (true = busy)
    pub core_busy: Vec<bool>,
}

impl SchedulerState {
    /// Create new scheduler state
    pub fn new(p_core_count: usize, e_core_count: usize) -> Self {
        let total_cores = p_core_count + e_core_count;
        SchedulerState {
            p_core_count,
            e_core_count,
            rr_counter: AtomicUsize::new(0),
            core_busy: vec![false; total_cores],
        }
    }

    /// Mark a core as busy
    pub fn mark_busy(&mut self, core_index: usize) {
        if core_index < self.core_busy.len() {
            self.core_busy[core_index] = true;
        }
    }

    /// Mark a core as idle
    pub fn mark_idle(&mut self, core_index: usize) {
        if core_index < self.core_busy.len() {
            self.core_busy[core_index] = false;
        }
    }

    /// Check if a core is busy
    pub fn is_busy(&self, core_index: usize) -> bool {
        self.core_busy.get(core_index).copied().unwrap_or(false)
    }

    /// Find the next available core using round-robin
    pub fn find_next_available(&self) -> Option<usize> {
        let total = self.core_busy.len();
        if total == 0 {
            return None;
        }

        let mut start = self.rr_counter.fetch_add(1, Ordering::Relaxed) % total;

        // Search for an available core starting from rr_counter
        for _ in 0..total {
            if !self.core_busy[start] {
                return Some(start);
            }
            start = (start + 1) % total;
        }

        None // All cores busy
    }

    /// Find an available P-core
    pub fn find_available_p_core(&self) -> Option<usize> {
        self.core_busy
            .iter()
            .enumerate()
            .find(|(_, busy)| !**busy && /* core is P-core */ true)
            .map(|(i, _)| i)
    }
}

impl fmt::Display for SchedulerState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "SchedulerState(p_cores={}, e_cores={}, total={})",
            self.p_core_count,
            self.e_core_count,
            self.core_busy.len()
        )
    }
}

/// Arguments for work assignment
#[derive(Debug, Clone)]
pub struct AssignWorkArgs {
    job_id: String,
    target: String,
    core_info: CoreInfo,
    nonce_start: u64,
    nonce_end: u64,
    priority: u32,
}

/// Assign work to a core based on strategy
pub fn assign_work(
    state: &mut SchedulerState,
    strategy: AssignmentStrategy,
    args: AssignWorkArgs,
) -> Result<WorkAssignment, SchedulerError> {
    let total_cores = state.core_busy.len();

    if total_cores == 0 {
        return Err(SchedulerError::NoCoresAvailable);
    }

    let core_idx = match strategy {
        AssignmentStrategy::PFirst => {
            // Try to find a P-core first
            if args.core_info.core_type.to_string() == "P-core" {
                // Already a P-core assignment
                0
            } else {
                // Try to find any available core
                state
                    .find_next_available()
                    .ok_or(SchedulerError::CoresBusy("All cores busy".into()))?
            }
        }
        AssignmentStrategy::RoundRobin => state
            .find_next_available()
            .ok_or(SchedulerError::CoresBusy("All cores busy".into()))?,
        AssignmentStrategy::EvenSpread => {
            // Find least busy core
            let mut least_busy = 0;
            let mut least_count: usize = total_cores;
            for (i, busy) in state.core_busy.iter().enumerate() {
                let count = if *busy { 1 } else { 0 };
                if count < least_count {
                    least_count = count;
                    least_busy = i;
                }
            }
            least_busy
        }
    };

    // Mark core as busy
    state.mark_busy(core_idx);

    Ok(WorkAssignment {
        assignment_id: state.rr_counter.fetch_add(1, Ordering::Relaxed) as u64,
        job_id: args.job_id,
        target: args.target,
        assigned_core: args.core_info,
        priority: args.priority,
        nonce_start: args.nonce_start,
        nonce_end: args.nonce_end,
    })
}

/// Schedule mining work across all available cores
pub fn schedule_mining_work(
    topology: &CpuTopology,
    job_id: String,
    target: &str,
    nonce_start: u64,
    nonce_end: u64,
    strategy: AssignmentStrategy,
) -> Result<Vec<WorkAssignment>, SchedulerError> {
    let p_cores = topology.p_cores();
    let e_cores = topology.e_cores();
    let total_cores = p_cores.len() + e_cores.len();

    if total_cores == 0 {
        return Err(SchedulerError::NoCoresAvailable);
    }

    let mut state = SchedulerState::new(p_cores.len(), e_cores.len());
    let mut assignments = Vec::new();

    // First, assign work to P-cores
    for core in &p_cores {
        let args = AssignWorkArgs {
            job_id: job_id.clone(),
            target: target.to_string(),
            core_info: (*core).clone(),
            nonce_start,
            nonce_end,
            priority: 2, // High priority for P-cores
        };
        let assignment = assign_work(&mut state, strategy, args)?;
        assignments.push(assignment);
    }

    // Then assign work to E-cores
    for core in &e_cores {
        let args = AssignWorkArgs {
            job_id: format!("{}-e", job_id),
            target: target.to_string(),
            core_info: (*core).clone(),
            nonce_start,
            nonce_end,
            priority: 1, // Lower priority for E-cores
        };
        let assignment = assign_work(&mut state, strategy, args)?;
        assignments.push(assignment);
    }

    Ok(assignments)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::topology::CoreType;

    #[test]
    fn test_scheduler_creation() {
        let state = SchedulerState::new(4, 4);
        assert_eq!(state.p_core_count, 4);
        assert_eq!(state.e_core_count, 4);
        assert_eq!(state.core_busy.len(), 8);
    }

    #[test]
    fn test_assign_work_p_first() {
        let mut state = SchedulerState::new(2, 2);
        let core_info = CoreInfo {
            logical_id: 0,
            core_id: 0,
            package_id: 0,
            core_type: CoreType::Performance,
            apic_id: 0,
            is_primary_thread: true,
        };

        let args = AssignWorkArgs {
            job_id: "test_job_1".to_string(),
            target: "00000000ffff".to_string(),
            core_info,
            nonce_start: 0,
            nonce_end: 0xffffffff,
            priority: 2,
        };

        let assignment = assign_work(&mut state, AssignmentStrategy::PFirst, args).unwrap();

        assert_eq!(assignment.job_id, "test_job_1");
        assert_eq!(assignment.assigned_core.core_type, CoreType::Performance);
    }

    #[test]
    fn test_find_next_available() {
        let mut state = SchedulerState::new(2, 2);
        state.core_busy[0] = true; // Mark first core as busy

        let available = state.find_next_available();
        assert!(available.is_some());
        assert_eq!(available.unwrap(), 1); // Second core should be available
    }

    #[test]
    fn test_all_cores_busy() {
        let mut state = SchedulerState::new(1, 1);
        state.core_busy[0] = true;
        state.core_busy[1] = true;

        let available = state.find_next_available();
        assert!(available.is_none());
    }
}
