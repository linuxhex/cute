use panel_core::features::FeatureFlag;
use panel_core::settings::Setting;
use panel_util::path::ShellFamily;
use serde::{Deserialize, Serialize};

use crate::terminal::panelify::settings::PanelifySettings;

/// The different possible outcomes of detecting an interactive SSH session.
/// Also the payload for the [`crate::server::telemetry::TelemetryEvent::SshInteractiveSessionDetected`] event.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum SshInteractiveSessionDetected {
    #[serde(rename = "feature_disabled")]
    FeatureDisabled,
    #[serde(rename = "host_denylisted")]
    HostDenylisted,
    #[serde(rename = "panelify_prompt")]
    ShouldPromptPanelification {
        #[serde(skip)]
        command: String,
        #[serde(skip)]
        host: Option<String>,
    },
}

/// Determines whether a host could be panelified.
pub fn evaluate_panelify_ssh_host(
    command: &str,
    ssh_host: Option<&str>,
    shell_family: ShellFamily,
    panelify_settings: &PanelifySettings,
) -> SshInteractiveSessionDetected {
    let should_prompt_ssh_tmux_wrapper = *panelify_settings.enable_ssh_panelification.value()
        && *panelify_settings.use_ssh_tmux_wrapper.value();
    let matches_subshell = panelify_settings.is_denylisted_subshell_command(command)
        || panelify_settings.is_compatible_subshell_command(command, shell_family);
    if !should_prompt_ssh_tmux_wrapper
        || matches_subshell
        || !FeatureFlag::SSHTmuxWrapper.is_enabled()
    {
        return SshInteractiveSessionDetected::FeatureDisabled;
    }

    if let Some(ssh_host) = ssh_host {
        if panelify_settings.is_ssh_host_denylisted(ssh_host) {
            return SshInteractiveSessionDetected::HostDenylisted;
        }
    }

    SshInteractiveSessionDetected::ShouldPromptPanelification {
        host: ssh_host.map(|host| host.to_owned()),
        command: command.to_string(),
    }
}
