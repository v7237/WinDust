pub mod apps;
pub mod doctor;
pub mod maintenance;
pub mod optimizations;
pub mod palette;
pub mod plan_apply;
pub mod rollback;
pub mod schematic;
pub mod unattend;

use crate::worker::WorkerCmd;

/// Queued command paired with a static status-strip busy label.
pub struct QueuedCmd {
    pub busy_label: String,
    pub cmd: WorkerCmd,
}

impl QueuedCmd {
    #[must_use]
    pub fn new(busy_label: impl Into<String>, cmd: WorkerCmd) -> Self {
        Self {
            busy_label: busy_label.into(),
            cmd,
        }
    }
}
