//! Snapshot file writer handle for declarations tracking.
//!
//! Stub module: all snapshot upload functionality has been removed.

use std::time::Duration;

/// Upper bound on declarations-script runtime.
pub(super) const DEFAULT_DECLARATIONS_SCRIPT_TIMEOUT: Duration = Duration::from_secs(60);

/// Upper bound on the end-of-run upload pipeline's total runtime.
pub(super) const DEFAULT_SNAPSHOT_UPLOAD_TIMEOUT: Duration = Duration::from_secs(120);
