use std::time::Duration;

pub mod cuteify;
pub mod error;
pub mod install_tmux;
pub mod root_access;
pub mod ssh_detection;
pub mod util;

pub const SSH_CUTEIFY_TIMEOUT_DURATION: Duration = Duration::from_secs(8);
