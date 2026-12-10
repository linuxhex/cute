//! Local child completion. Each hidden child gets a separate loopback endpoint and a
//! random capability. Dispatch IDs are public selectors. No caller supplies a host identity.
use super::{AIConversationId, HostTaskRun, OrchestrationEventService};
use crate::ai::ambient_agent_types::AmbientAgentTaskId;
use crate::terminal::{Event, TerminalView};
use anyhow::{anyhow, ensure, Context, Result};
use async_io::Async;
use futures::{
    future::AbortHandle,
    stream::{self, Abortable},
};
use panel_cli::{
    agent::OutputFormat,
    harness_support::{HarnessSupportCommand, TaskStatus},
    CliCommand,
};
use panelui::{ModelContext, ViewHandle};
use std::{
    collections::HashMap,
    ffi::OsString,
    net::{Ipv4Addr, SocketAddr, UdpSocket},
    sync::Arc,
    time::Duration,
};
use uuid::Uuid;

const ENDPOINT: &str = "PANEL_CHILD_FINISH_ENDPOINT";
const LOCAL: Ipv4Addr = Ipv4Addr::LOCALHOST;
// capability UUID, dispatch UUID, successful completion flag
const SIZE: usize = 33;

#[derive(Clone)]
pub(crate) struct Channel {
    socket: Arc<Async<UdpSocket>>,
    port: u16,
    capability: Uuid,
}

impl Channel {
    pub(crate) fn bind() -> std::io::Result<Self> {
        let socket = UdpSocket::bind((LOCAL, 0))?;
        let port = socket.local_addr()?.port();
        Ok(Self {
            socket: Arc::new(Async::new(socket)?),
            port,
            capability: Uuid::new_v4(),
        })
    }

    pub(crate) fn add_child_environment(&self, env: &mut HashMap<OsString, OsString>) {
        env.insert(
            ENDPOINT.into(),
            format!("{}:{}", self.port, self.capability).into(),
        );
    }

    fn respond(
        &self,
        service: &mut OrchestrationEventService,
        origin: &HostTaskRun,
        packet: &[u8],
        peer: SocketAddr,
        ctx: &mut ModelContext<OrchestrationEventService>,
    ) {
        if !peer.ip().is_loopback()
            || packet.len() != SIZE
            || packet[..16] != self.capability.as_bytes()[..]
        {
            return;
        }
        let Ok(dispatch) = Uuid::from_slice(&packet[16..32]) else {
            return;
        };
        let task = service
            .task_offers
            .iter()
            .find(|(_, o)| o.dispatch == dispatch)
            .map(|(id, _)| id.clone());
        let registered = service
            .finish_channels
            .get(&origin.conversation)
            .is_some_and(|(key, _)| *key == self.capability);
        let result = match (packet[32], task) {
            (1, Some(task)) if registered => service.finish_accepted_task(
                Some(origin),
                &task,
                dispatch,
                TaskStatus::Success,
                ctx,
            ),
            _ => Ok(false),
        };
        let reply = match result {
            Ok(true) => 1,
            Ok(false) => 0,
            Err(error) => {
                log::warn!("Persisting dispatch {dispatch} failed: {error}");
                2
            }
        };
        if let Err(error) = self.socket.get_ref().send_to(&[reply], peer) {
            log::warn!("Sending local finish acknowledgement failed: {error}");
        }
    }
}

impl OrchestrationEventService {
    pub(crate) fn register_finish_channel(
        &mut self,
        channel: Channel,
        view: &ViewHandle<TerminalView>,
        conversation: AIConversationId,
        run: AmbientAgentTaskId,
        ctx: &mut ModelContext<Self>,
    ) {
        let origin = HostTaskRun {
            conversation,
            view: view.id(),
            run,
            controller: view.as_ref(ctx).ai_controller().downgrade(),
        };
        let socket = channel.socket.clone();
        let requests = stream::unfold(socket, |socket| async move {
            let mut bytes = [0; SIZE + 1];
            let (n, peer) = socket.recv_from(&mut bytes).await.ok()?;
            Some(((bytes, n, peer), socket))
        });
        let (abort, registration) = AbortHandle::new_pair();
        let key = channel.capability;
        if let Some((_, old)) = self.finish_channels.insert(conversation, (key, abort)) {
            old.abort();
        }
        ctx.spawn_stream_local(
            Abortable::new(requests, registration),
            move |service, (bytes, n, peer), cx| {
                channel.respond(service, &origin, &bytes[..n], peer, cx)
            },
            |_, _| {},
        );
        ctx.subscribe_to_view(view, move |service, event, _| {
            if matches!(event, Event::PendingCommandCompleted | Event::Exited) {
                if let std::collections::hash_map::Entry::Occupied(entry) =
                    service.finish_channels.entry(conversation)
                {
                    if entry.get().0 == key {
                        entry.remove().1.abort();
                    }
                }
            }
        });
    }
}

/// Handle the scoped local CLI before starting another application runtime. The normal
/// unscoped harness command keeps its configured backend. No summary is sent over IPC.
pub(crate) fn cli(command: &CliCommand, format: OutputFormat) -> Option<Result<()>> {
    let CliCommand::HarnessSupport(args) = command else {
        return None;
    };
    let HarnessSupportCommand::FinishTask(finish) = &args.command else {
        return None;
    };
    let endpoint = std::env::var_os(ENDPOINT);
    if endpoint.is_none() && finish.dispatch_id.is_none() {
        return None;
    }
    Some((|| {
        ensure!(
            panel_core::features::FeatureFlag::AgentHarness.is_enabled(),
            "Agent harness is disabled"
        );
        // Preserve the CLI's run-id syntax contract. Only the child channel selects the host run.
        args.run_id
            .parse::<AmbientAgentTaskId>()
            .context("Invalid run ID")?;
        let endpoint = endpoint
            .and_then(|s| s.into_string().ok())
            .context("Missing local child endpoint")?;
        let (port, key) = endpoint
            .split_once(':')
            .context("Invalid local child endpoint")?;
        let dispatch = finish
            .dispatch_id
            .context("Missing --dispatch-id from task offer")?;
        let mut packet = [0; SIZE];
        packet[..16].copy_from_slice(Uuid::parse_str(key)?.as_bytes());
        packet[16..32].copy_from_slice(dispatch.as_bytes());
        packet[32] = u8::from(finish.status == TaskStatus::Success);
        let socket = UdpSocket::bind((LOCAL, 0))?;
        socket.connect((LOCAL, port.parse::<u16>()?))?;
        socket.set_read_timeout(Some(Duration::from_secs(5)))?;
        socket.send(&packet)?;
        let mut reply = [0; 2];
        ensure!(
            socket
                .recv(&mut reply)
                .context("Missing host acknowledgement; re-read task before retry")?
                == 1,
            "Invalid host acknowledgement"
        );
        match reply[0] {
            1 => (),
            0 => return Err(anyhow!("Host rejected completion")),
            _ => return Err(anyhow!("Host could not persist completion")),
        }
        match format {
            OutputFormat::Json | OutputFormat::Ndjson => println!("{{}}"),
            _ => println!("Task finished."),
        }
        Ok(())
    })())
}
