use anyhow::{ensure, Context, Result};
use panel_agent_group::tasks_file::dispatch::{self, Phase};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap, ffi::OsString, fs, os::unix::fs::MetadataExt, path::PathBuf,
    process::Command,
};
use uuid::Uuid;

pub(super) fn exercise(
    channels: [HashMap<OsString, OsString>; 3],
    dispatch: Uuid,
    path: PathBuf,
) -> Result<()> {
    let cli = std::env::current_exe()?.with_file_name("panel");
    let dir = path.parent().context("missing tasks directory")?;
    let before = dispatch::read(&path).map_err(|e| anyhow::anyhow!(e.reason))?;
    ensure!(before
        .attribution
        .is_some_and(|a| a.phase == Phase::Accepted && a.dispatch_id == dispatch));
    let state = || -> Result<_> {
        let meta = fs::metadata(&path)?;
        Ok((
            meta.ino(),
            meta.mtime(),
            meta.mtime_nsec(),
            format!("{:x}", Sha256::digest(fs::read(&path)?)),
        ))
    };
    let initial = state()?;
    println!(
        "runtime task={} path={} dispatch={dispatch} accepted={initial:?}",
        before.task.id,
        path.display()
    );
    println!("accepted bytes\n{}", fs::read_to_string(&path)?);
    // Each shell inherits only its own host-issued endpoint. All invoke the same production CLI
    // and use identical caller-supplied run IDs (including the successful child).
    let run = |label, child: usize, attempt: Uuid, status, expected: bool| -> Result<()> {
        let output = Command::new("/bin/sh")
            .args(["-c", "\"$@\"; exit $?", "local-child"])
            .arg(&cli)
            .args([
                "harness-support",
                "--run-id",
                "08bd2d9f-5880-4230-a92e-415a61398e8d",
                "finish-task",
                "--status",
                status,
                "--summary",
                "controlled local runtime",
                "--dispatch-id",
            ])
            .arg(attempt.to_string())
            .envs(&channels[child])
            .output()?;
        println!(
            "{label}: exit={:?} state={:?} stdout={} stderr={}",
            output.status.code(),
            state()?,
            String::from_utf8_lossy(&output.stdout).trim(),
            String::from_utf8_lossy(&output.stderr).trim()
        );
        ensure!(
            output.status.success() == expected,
            "{label}: unexpected exit"
        );
        if !expected {
            let expected_error = match label {
                "old A" => "Missing host acknowledgement",
                "write error" => "Host could not persist completion",
                _ => "Host rejected completion",
            };
            ensure!(
                String::from_utf8_lossy(&output.stderr).contains(expected_error),
                "{label}: missing expected host outcome"
            );
        }
        Ok(())
    };
    for (label, child, attempt, status) in [
        ("B", 0, dispatch, "success"),
        ("old A", 1, dispatch, "success"),
        ("wrong dispatch", 2, Uuid::new_v4(), "success"),
        ("failure", 2, dispatch, "failure"),
    ] {
        run(label, child, attempt, status, false)?;
        ensure!(state()? == initial, "{label}: unexpected write");
    }
    let shutdown = Command::new("/bin/sh")
        .args(["-c", "exit 0"])
        .envs(&channels[2])
        .status()?;
    ensure!(shutdown.success() && state()? == initial);
    println!("ordinary child exit=0 state={initial:?}");
    super::with_blocked_writer(dir, || run("write error", 2, dispatch, "success", false))
        .map_err(anyhow::Error::msg)??;
    ensure!(state()? == initial);
    run("A retry", 2, dispatch, "success", true)?;
    let finished = state()?;
    let after = dispatch::read(&path).map_err(|e| anyhow::anyhow!(e.reason))?;
    ensure!(
        after
            .attribution
            .is_some_and(|a| a.phase == Phase::Finished && a.dispatch_id == dispatch)
            && initial.0 != finished.0
            && before.task.id == after.task.id
    );
    println!("finished bytes\n{}", fs::read_to_string(&path)?);
    run("replay", 2, dispatch, "success", false)?;
    ensure!(state()? == finished);
    Ok(())
}

use panel::gui_drive_probe as gp;

use panelui::{AppContext, ModelContext, WindowId};
use std::time::{Duration, Instant};

fn probe_dir() -> Result<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("HOME").context("missing isolated HOME")?)
        .join("pty-finish");
    ensure!(dir.join("enabled").is_file(), "missing PTY exercise marker");
    Ok(dir)
}

fn wait_file(path: PathBuf) -> Result<String> {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(25) {
        match fs::read_to_string(&path) {
            Ok(value) if !value.is_empty() => return Ok(value),
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error.into()),
            _ => std::thread::sleep(Duration::from_millis(50)),
        }
    }
    anyhow::bail!("timeout waiting for {}", path.display())
}

/// Deterministic third-party runtime launched by the real child pane via its PTY shell.
/// The rendezvous files contain public selectors and outcomes only.
pub(super) fn pty_child() -> Result<()> {
    ensure!(std::env::args().nth(2).as_deref() == Some("local-finish-probe"));
    let dir = probe_dir()?;
    let run = std::env::var("OZ_RUN_ID")?;
    let advertised = PathBuf::from(std::env::var_os("OZ_CLI").context("missing child CLI")?);
    let cli = if dir.join("bundle-cli").exists() {
        fs::canonicalize(dir.join("bundle-cli"))?
    } else {
        advertised.with_file_name("panel")
    };
    fs::write(dir.join("pid"), std::process::id().to_string())?;
    fs::write(dir.join("ready"), &run)?;
    let dispatch = wait_file(dir.join("dispatch"))?;
    if dispatch == "stop" {
        fs::write(dir.join("result"), "child exited without finish-task")?;
        return Ok(());
    }
    let output = Command::new(&cli)
        .args([
            "harness-support",
            "finish-task",
            "--dispatch-id",
            &dispatch,
            "--status",
            "success",
            "--summary",
            "actual PTY child",
        ])
        .output()?;
    let receipt = format!(
        "run={run} dispatch={dispatch} cli={} pid={} cli_exit={:?} stdout={} stderr={}",
        cli.display(),
        std::process::id(),
        output.status.code(),
        String::from_utf8_lossy(&output.stdout).trim(),
        String::from_utf8_lossy(&output.stderr).trim()
    );
    fs::write(dir.join("result"), receipt)?;
    ensure!(output.status.success());
    Ok(())
}

pub(super) fn terminate(cx: &mut AppContext, result: Result<()>) {
    match result {
        Ok(()) => println!("PTY finish: PASS"),
        Err(error) => {
            eprintln!("finish probe: {error:#}");
            super::FAILED.store(1, std::sync::atomic::Ordering::SeqCst);
        }
    }
    cx.terminate_app(panelui::platform::TerminationMode::ForceTerminate, None);
}

struct Probe;
impl panelui::Entity for Probe {
    type Event = ();
}
impl panelui::SingletonEntity for Probe {}

pub(super) fn start(cx: &mut AppContext, window: WindowId, pty: bool) {
    cx.add_singleton_model(|vc: &mut ModelContext<Probe>| {
        vc.spawn(
            async_io::Timer::after(Duration::from_secs(3)),
            move |_, _, vc| {
                let result = if pty {
                    launch_pty(window, vc)
                } else {
                    super::drive_target_accept(vc, window).map_err(anyhow::Error::msg)
                };
                if let Err(error) = result {
                    terminate(vc, Err(error));
                }
            },
        );
        Probe
    });
}

fn launch_pty(window: WindowId, cx: &mut ModelContext<Probe>) -> Result<()> {
    let dir = probe_dir()?;
    // Only run with the controlled harness in PATH, even on a machine with Qoder installed.
    let harness = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .map(|p| p.join("qoder"))
        .find(|p| p.is_file())
        .context("missing controlled harness")?;
    ensure!(
        fs::canonicalize(harness)? == fs::canonicalize(std::env::current_exe()?)?,
        "qoder must resolve to gui_drive"
    );
    let source =
        gp::seed_task_receiver(cx, window, "pty-source", None).context("missing parent")?;
    gp::start_pty_finish_probe(cx, window, source)?;
    let ready = dir.join("ready");
    cx.spawn(async move { wait_file(ready) }, move |_, ready, cx| {
        let stage = (|| -> Result<()> {
            let token = ready?;
            let child = gp::reveal_pty_finish_child(cx, window, &token)
                .context("real child missing from host routing table")?;
            let (group, _) = gp::seed_group_on_disk("PTY accept", "/tmp", &["pty-source", &token])
                .context("group missing")?;
            let task = panel_agent_group::Task::new(
                "PTY child finish",
                "runtime fixture",
                Some(panel_agent_group::GroupId::from_raw(group)),
            )?;
            let path =
                panel_agent_group::tasks_file::write_task_file(&gp::tasks_dir_for_probe(), &task)
                    .map_err(|e| anyhow::anyhow!(e.reason))?;
            let body = format!("handle [[HANDOFF member={token}]]");
            gp::send_message_gate_probe(cx, source, &token, &body).context("missing handoff")?;
            let proposal = gp::probe_handoff_proposals(cx)
                .into_iter()
                .find(|p| p.target_token == token)
                .context("missing review")?;
            super::lp_action(
                cx,
                window,
                super::LeftAction::ConfirmTaskOffer {
                    proposal_id: proposal.proposal_id,
                    task: Box::new(dispatch::read(&path).map_err(|e| anyhow::anyhow!(e.reason))?),
                    target: child,
                },
            );
            cx.force_drain_effects_for_probe();
            cx.drive_render_frame(window);
            let (x, y, w, h) =
                gp::probe_element_rect(cx, window, &format!("task-accept-{}", task.id))
                    .context("actual child has no acceptance control")?;
            #[cfg(target_os = "macos")]
            if std::env::args().any(|a| a == "--native-fonts") {
                capture_label(cx, window, (x, y, w, h))?;
            }
            gp::probe_click(cx, window, x + w / 2., y + h / 2.).context("click failed")?;
            cx.force_drain_effects_for_probe();
            let record = dispatch::read(&path)
                .map_err(|e| anyhow::anyhow!(e.reason))?
                .attribution
                .context("no attribution")?;
            ensure!(
                record.phase == Phase::Accepted && record.session_id == format!("panel:{child}")
            );
            println!(
                "PTY accepted file={} inode={}\n{}",
                path.display(),
                fs::metadata(&path)?.ino(),
                fs::read_to_string(&path)?
            );
            let stop = std::env::args().any(|a| a == "--ordinary-exit");
            let initial = fs::read(&path)?;
            let inode = fs::metadata(&path)?.ino();
            fs::write(
                dir.join("dispatch"),
                if stop {
                    "stop".into()
                } else {
                    record.dispatch_id.to_string()
                },
            )?;
            cx.spawn(
                async move {
                    let receipt = wait_file(dir.join("result"))?;
                    println!("PTY receipt {receipt}");
                    if stop {
                        ensure!(receipt == "child exited without finish-task");
                        let pid = fs::read_to_string(dir.join("pid"))?.parse::<u32>()?;
                        let deadline = Instant::now() + Duration::from_secs(5);
                        while Command::new("/bin/ps")
                            .args(["-p", &pid.to_string(), "-o", "pid="])
                            .output()?
                            .status
                            .success()
                        {
                            ensure!(Instant::now() < deadline, "child still alive");
                            std::thread::sleep(Duration::from_millis(50));
                        }
                        ensure!(fs::metadata(&path)?.ino() == inode && fs::read(&path)? == initial);
                        println!(
                            "PTY ordinary exit pid={pid} inode={inode} sha256={:x} unchanged",
                            Sha256::digest(initial)
                        );
                        return Ok(());
                    }
                    ensure!(receipt.contains("cli_exit=Some(0)"));
                    let finished = dispatch::read(&path)
                        .map_err(|e| anyhow::anyhow!(e.reason))?
                        .attribution
                        .context("missing result")?;
                    ensure!(
                        finished.phase == Phase::Finished
                            && finished.dispatch_id == record.dispatch_id
                            && finished.session_id == record.session_id
                    );
                    println!(
                        "PTY finished inode={}\n{}",
                        fs::metadata(&path)?.ino(),
                        fs::read_to_string(path)?
                    );
                    Ok(())
                },
                |_, result, cx| terminate(cx, result),
            );
            Ok(())
        })();
        if let Err(error) = stage {
            terminate(cx, Err(error));
        }
    });
    Ok(())
}

/// Composite the glyphs actually emitted inside the acceptance anchor over its software-rendered background.
#[cfg(target_os = "macos")]
pub(super) fn capture_label(
    ctx: &AppContext,
    window: WindowId,
    (x, y, w, h): (f32, f32, f32, f32),
) -> Result<()> {
    use panelui::fonts::{canvas::RasterFormat, SubpixelAlignment};
    use pathfinder_geometry::vector::vec2f;
    let dir = probe_dir()?;
    ensure!(w > 0. && h > 0., "acceptance anchor has zero area");
    let frame = dir.join("background.png");
    super::dump_scene_png_rects(ctx, window, frame.to_str().context("invalid output path")?)
        .context("missing scene")?;
    let left = x.floor() as i32;
    let top = y.floor() as i32;
    ensure!(left >= 0 && top >= 0);
    let width = (x + w).ceil() as u32 - left as u32;
    let height = (y + h).ceil() as u32 - top as u32;
    let mut image = image::open(frame)?
        .crop_imm(left as u32, top as u32, width, height)
        .to_rgba8();
    let presenter = ctx.presenter(window).context("missing presenter")?;
    let presenter = presenter.borrow();
    let scene = presenter.scene().context("missing scene")?;
    let config = &scene.rendering_config().glyphs;
    let scale = vec2f(1., 1.);
    let mut glyphs = 0;
    let mut pixels = 0;
    for layer in scene.layers() {
        for glyph in &layer.glyphs {
            let pos = glyph.position;
            if pos.x() < x - 0.5 || pos.x() >= x + w || pos.y() < y || pos.y() > y + h {
                continue;
            }
            let align = SubpixelAlignment::new(pos);
            let bounds = ctx
                .font_cache()
                .glyph_raster_bounds(glyph.glyph_key, scale, config)?;
            let raster = ctx
                .font_cache()
                .rasterized_glyph(glyph.glyph_key, scale, align, config, RasterFormat::A8)?
                .canvas;
            let stride = usize::from(raster.format.bytes_per_pixel());
            let origin = pos - align.to_offset() + bounds.origin().to_f32();
            for row in 0..raster.size.y() {
                for col in 0..raster.size.x() {
                    let gx = origin.x().round() as i32 + col;
                    let gy = origin.y().round() as i32 + row;
                    let px = gx - left;
                    let py = gy - top;
                    if px < 0
                        || py < 0
                        || px >= width as i32
                        || py >= height as i32
                        || layer
                            .clip_bounds
                            .is_some_and(|rect| !rect.contains_point(vec2f(gx as f32, gy as f32)))
                    {
                        continue;
                    }
                    let mask =
                        raster.pixels[row as usize * raster.row_stride + col as usize * stride];
                    if mask > 0 {
                        let c = glyph.color;
                        let dest = image.get_pixel_mut(px as u32, py as u32);
                        super::blend_over(
                            std::slice::from_mut(&mut dest.0),
                            0,
                            [
                                c.r,
                                c.g,
                                c.b,
                                (u16::from(c.a) * u16::from(mask) / 255) as u8,
                            ],
                        );
                        pixels += 1;
                    }
                }
            }
            glyphs += 1;
        }
    }
    ensure!(glyphs > 0 && pixels > 0, "no visible glyphs in anchor");
    let path = dir.join("accept-label.png");
    image.save(&path)?;
    println!("native font anchor: bounds=({x},{y},{w},{h}) glyphs={glyphs} painted_samples={pixels} crop={}",path.display());
    Ok(())
}
