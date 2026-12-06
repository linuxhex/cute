use comfy_table::Cell;
use panel_cli::mcp::MCPCommand;
use panel_cli::GlobalOptions;
use panelui::{AppContext, ModelContext, SingletonEntity};
use serde::Serialize;

use crate::ai::agent_sdk::output::{self, TableFormat};
use crate::ai::mcp::TemplatableMCPServerManager;

/// Handle MCP-related CLI commands.
pub fn run(
    ctx: &mut AppContext,
    global_options: GlobalOptions,
    command: MCPCommand,
) -> anyhow::Result<()> {
    let runner = ctx.add_singleton_model(|_ctx| MCPCommandRunner);
    match command {
        MCPCommand::List => {
            runner.update(ctx, |runner, ctx| runner.list(global_options, ctx));
            Ok(())
        }
    }
}

/// Singleton model for running async work as part of MCP CLI commands.
struct MCPCommandRunner;

impl MCPCommandRunner {
    fn list(&self, global_options: GlobalOptions, ctx: &mut ModelContext<Self>) {
        ctx.spawn(async {}, move |_, _, ctx| {
            let mut servers = TemplatableMCPServerManager::get_all_runnable_mcp_servers(ctx);
            servers.sort_by_key(|(uuid, _)| *uuid);

            output::print_list(
                servers
                    .into_iter()
                    .map(|(uuid, name)| MCPServerInfo { uuid, name }),
                global_options.output_format,
            );

            ctx.terminate_app(panelui::platform::TerminationMode::ForceTerminate, None);
        });
    }
}

impl panelui::Entity for MCPCommandRunner {
    type Event = ();
}
impl SingletonEntity for MCPCommandRunner {}

/// MCP server information that's shown in the `list` command.
#[derive(Serialize)]
struct MCPServerInfo {
    uuid: uuid::Uuid,
    name: String,
}

impl TableFormat for MCPServerInfo {
    fn header() -> Vec<Cell> {
        vec![Cell::new("UUID"), Cell::new("Name")]
    }

    fn row(&self) -> Vec<Cell> {
        vec![Cell::new(self.uuid), Cell::new(&self.name)]
    }
}
