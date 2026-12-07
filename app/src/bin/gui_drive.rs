//! Headless GUI verification driver（cwork-do 实测通道）— master 移植版。
//!
//! 用途：在 TCC（屏幕录制/辅助功能）未授权、无法像素截图时，用 panel 的
//! headless 平台后端把功能页面真实操作一遍——动作一律走与鼠标点击同一条
//! responder-chain（`dispatch_typed_action_for_view` / presenter 事件派发），
//! 断言读的是真实视图状态（active_view / snapshot / 元素树），不是推演。
//!
//! 来源：`feature/20261120_panel_capabilities_merge` 的 579b6fb62
//! （headless 实测通道 + probe 最小生产面）。移植到 master 时做了两类裁剪：
//!
//! 1. **群/角色/任务板/名单（roster）整段不在 master 上**（`crates/panel_agent_group`
//!    这个 crate 只存在于融合分支，master 已决定座位层走 roster_pins/order），
//!    所以 S3/S4/S5/S6e–S6q/G1/S8/S9/S10/S13/S14/S15/S16/S18/S19/U20e/U21/U22b/U23
//!    以及 `face_acceptance_case`、`rp_action` 全部删除；lib.rs 的 probe 模块同步
//!    删掉 81 个依赖这些能力的用例。保留下来的腿：S1/S2/S7/S11/S12/S17。
//! 2. **新增四条腿**（`run_master_fix_legs`），验证 master 上刚做的三处修复：
//!    L1 竖排页签悬停跑马灯的 hover Arc 共享、L2 无插件事件时按 cwd+detected_at
//!    认领会话、L3 detected_at 下界的误认领反例、L4 页签改名真落盘。
//!
//! 运行（**必须带 profile + HOME 隔离，见下**）：
//! `PANEL_DATA_PROFILE=panel_selftest HOME=/tmp/panel_test_home \`
//! `  cargo run -q -p panel --bin gui_drive --features gui_drive`
//!
//! 落盘口径必须写清楚，别再让人按「只读」理解：本驱动**不是**只读工具。
//! 它除了写 sqlite / 偏好，`run_master_fix_legs` 还会在 `$HOME/.claude/projects/`
//! 下种两份**合成**会话档（正例 mtime=-5s、反例 mtime=-3600s，跑完自删），
//! 并让外部会话扫描器真扫、把改名写进 `external_cli_session_title_overrides.json`。
//! 隔离口径：`PANEL_DATA_PROFILE=<name>`（注意 master 的真名是这个，融合分支文档里
//! 写的 `CUTE_DATA_PROFILE` 是旧名；且 `ChannelState::data_profile()` 只在
//! `cfg!(debug_assertions)` 下生效，release 里恒为 None → 探针隔离会失效）把
//! `data_dir()`/`state_dir()` 挪到 `~/.panel-oss-<name>`（channel=Oss，单点见
//! `panel_core::paths::panel_home_config_dir_name`）；`HOME` 覆盖则同时挪走
//! `~/.claude/projects` 与 macOS 的 Group Containers，避免误读/误写用户真实数据。
//! 合成会话档只在本进程 HOME 下的临时目录，绝不读、也绝不复制用户真实
//! `~/.claude/projects` 里的任何内容。
//!
//! 另有一个可选开关 `GUI_DRIVE_RASTER=1`：把 headless 画布钉成 1440×900 并跑
//! S17 软件光栅（PNG + 矩形 dump）。默认关闭以保持既有几何基线不变。

// 移植裁剪：融合分支那份还导入 RightActiveView（右栏 Directory/CodeReview 双标签），
// master 的 RightPanelView 没有这套活动视图，故连 rp_action 助手一并裁掉。
use panel::gui_drive_probe::{LeftAction, LeftActiveView};
use panel::workspace::view::global_search::view::GlobalSearchEntryFocus;
use panel::workspace::{Workspace, WorkspaceAction};
use panel_assets::Assets;
use panel_core::channel::{Channel, ChannelConfig, ChannelState, PanelServerConfig, OzConfig};
use panel_core::AppId;
use panelui::platform::app::AppCallbacks;
use panelui::platform::{AppBuilder, TerminationMode};
use panelui::prelude::Vector2F;
use panelui::{AppContext, ViewHandle};
use pathfinder_geometry::rect::RectF;

// ---------------------------------------------------------------------------
// 结果记录
// ---------------------------------------------------------------------------

struct Report {
    lines: Vec<String>,
    failed: usize,
}

impl Report {
    fn new() -> Self {
        Self {
            lines: Vec::new(),
            failed: 0,
        }
    }
    fn ok(&mut self, step: &str, detail: impl std::fmt::Display) {
        let line = format!("✓ {step}: {detail}");
        println!("{line}");
        self.lines.push(line);
    }
    fn fail(&mut self, step: &str, detail: impl std::fmt::Display) {
        let line = format!("✗ {step}: {detail}");
        println!("{line}");
        self.lines.push(line);
        self.failed += 1;
    }
}

/// 渲染探针：对窗口内全部视图执行一次 render（构建元素树）。
/// render panic 会直接崩驱动 → 能走到断言即证明「画得出来」。
/// 软件光栅器：把上一帧 Scene 的矩形绘制指令合成 PNG。
/// headless 测试平台的 glyph/icon 栅格化是空实现，故像素只含背景、色块与
/// 描边——足以对账布局几何（左栏宽、搜索行、tab 条位置），不含文字。
fn dump_scene_png(
    ctx: &AppContext,
    window_id: panelui::WindowId,
    path: &str,
) -> Option<(u32, u32, usize)> {
    let (w, h, n) = dump_scene_png_rects(ctx, window_id, path)?;
    let presenter = ctx.presenter(window_id)?;
    let scene = {
        let borrowed = presenter.borrow();
        borrowed.scene()?.clone()
    };
    if let Err(err) = dump_scene_rects(&scene, "/tmp/gui_drive_rects.txt") {
        eprintln!("geometry dump failed: {err:#}");
        return None;
    }
    Some((w, h, n))
}

/// 把 Scene 的矩形指令（层序 + 边界 + 填充色）落盘为文本，供离线几何对账：
/// 用 /tmp/layout_measure.py 对照 panel 参考帧的边缘线（x=259 / y=43）。
fn dump_scene_rects(scene: &panelui::scene::Scene, path: &str) -> anyhow::Result<()> {
    use std::fmt::Write as _;
    let mut out = String::new();
    for (li, layer) in scene.layers().enumerate() {
        for rect in &layer.rects {
            let b = rect.bounds;
            let fill = match &rect.background {
                panelui::elements::Fill::Solid(c) => {
                    format!("#{:02x}{:02x}{:02x}{:02x}", c.r, c.g, c.b, c.a)
                }
                _ => "none".to_string(),
            };
            writeln!(
                out,
                "L{li} [{:.1},{:.1} {:.1}x{:.1}] {fill}",
                b.origin().x(),
                b.origin().y(),
                b.size().x(),
                b.size().y(),
            )?;
        }
        for image in &layer.images {
            let b = image.bounds;
            writeln!(
                out,
                "L{li} IMG [{:.1},{:.1} {:.1}x{:.1}] asset {}x{} op {:.2} r {:.1}",
                b.origin().x(),
                b.origin().y(),
                b.size().x(),
                b.size().y(),
                image.asset.width(),
                image.asset.height(),
                image.opacity,
                image_corner_radius(&image.corner_radius),
            )?;
        }
    }
    std::fs::write(path, out)?;
    Ok(())
}

/// 面板色叠加（source-over）：dst = src×a + dst×(1−a)，与 GPU 混合口径一致。
fn blend_over(buf: &mut [[u8; 4]], idx: usize, color: [u8; 4]) {
    let a = color[3] as f32 / 255.;
    if a <= 0. {
        return;
    }
    let d = buf[idx];
    buf[idx] = [
        (color[0] as f32 * a + d[0] as f32 * (1. - a)) as u8,
        (color[1] as f32 * a + d[1] as f32 * (1. - a)) as u8,
        (color[2] as f32 * a + d[2] as f32 * (1. - a)) as u8,
        255,
    ];
}

fn paint_image_rect(
    buf: &mut Vec<[u8; 4]>,
    w: u32,
    h: u32,
    rgba: &[u8],
    iw: u32,
    ih: u32,
    bounds: pathfinder_geometry::rect::RectF,
    opacity: f32,
    tint: Option<pathfinder_color::ColorU>,
    clip: Option<(f32, f32, f32, f32)>,
    radius: f32,
) {
    if iw == 0 || ih == 0 || opacity <= 0. {
        return;
    }
    // contain 适配：等比缩放居中进 bounds（scale = min）。
    let scale = (bounds.size().x() / iw as f32)
        .min(bounds.size().y() / ih as f32)
        .max(0.);
    if scale <= 0. {
        return;
    }
    let dw = iw as f32 * scale;
    let dh = ih as f32 * scale;
    let ox = bounds.origin().x() + (bounds.size().x() - dw) / 2.;
    let oy = bounds.origin().y() + (bounds.size().y() - dh) / 2.;
    // 元素框（clip）与圆角半径：对应 image_shader.wgsl 的 distance_from_rect 裁切。
    let (cx0, cy0, cx1, cy1) = clip.unwrap_or((ox, oy, ox + dw, oy + dh));
    let lx = ox.max(cx0);
    let ty = oy.max(cy0);
    let rx = (ox + dw).min(cx1);
    let by = (oy + dh).min(cy1);
    if rx <= lx || by <= ty {
        return;
    }
    for py in (ty.floor() as i32).max(0)..(by.ceil() as i32).min(h as i32) {
        for px in (lx.floor() as i32).max(0)..(rx.ceil() as i32).min(w as i32) {
            let fx = px as f32 + 0.5;
            let fy = py as f32 + 0.5;
            if radius > 0. {
                let r = radius.min((cx1 - cx0).min((cy1 - cy0)) / 2.);
                let q = vec![
                    (fx - (cx0 + cx1) / 2.).abs() - (cx1 - cx0) / 2. + r,
                    (fy - (cy0 + cy1) / 2.).abs() - (cy1 - cy0) / 2. + r,
                ];
                let dist = (q[0].max(0.).hypot(q[1].max(0.)) + q[0].min(q[1]).min(0.) - r)
                    .clamp(-0.5, 0.5);
                if dist >= 0.5 {
                    continue;
                }
                // shader: color.a *= 1 - saturate(dist + 0.5)，边界做灰度近似
                let edge = (0.5 - dist).min(1.);
                if edge < 0.5 {
                    continue;
                }
            }
            let sx = ((fx - ox) / scale).clamp(0., iw as f32 - 1e-3) as u32;
            let sy = ((fy - oy) / scale).clamp(0., ih as f32 - 1e-3) as u32;
            let i = ((sy * iw + sx) as usize) * 4;
            let a = rgba[i + 3] as f32 / 255. * opacity;
            if a <= 0.002 {
                continue;
            }
            let color = match tint {
                // 与 wgpu image_shader.wgsl 的 icon 分支同式：alpha 取纹理红通道 ×色 alpha。
                Some(c) => [
                    c.r,
                    c.g,
                    c.b,
                    ((rgba[i] as f32 / 255.) * c.a as f32 * opacity) as u8,
                ],
                None => [
                    rgba[i],
                    rgba[i + 1],
                    rgba[i + 2],
                    (rgba[i + 3] as f32 * a) as u8,
                ],
            };
            blend_over(buf, (py as u32 * w + px as u32) as usize, color);
        }
    }
}

fn image_corner_radius(cr: &panelui::elements::CornerRadius) -> f32 {
    use panelui::elements::Radius;
    let px = |r: Radius| match r {
        Radius::Pixels(v) => v,
        _ => 0.,
    };
    [
        px(cr.get_top_left()),
        px(cr.get_top_right()),
        px(cr.get_bottom_left()),
        px(cr.get_bottom_right()),
    ]
    .into_iter()
    .reduce(f32::min)
    .unwrap_or(0.)
}

fn dump_scene_png_rects(
    ctx: &AppContext,
    window_id: panelui::WindowId,
    path: &str,
) -> Option<(u32, u32, usize)> {
    use panelui::elements::Fill;

    let presenter = ctx.presenter(window_id)?;
    let scene = {
        let borrowed = presenter.borrow();
        borrowed.scene()?.clone()
    };
    let w = (ctx
        .window_bounds(&window_id)
        .map(|r| r.size().x())
        .unwrap_or(0.))
    .max(1.)
    .ceil() as u32;
    let h = (ctx
        .window_bounds(&window_id)
        .map(|r| r.size().y())
        .unwrap_or(0.))
    .max(1.)
    .ceil() as u32;
    // 预铺黑底：GPU 上窗口本身不透明，dump 里 a=0 会让半透明叠加显形为空洞。
    let mut buf = vec![[0u8, 0u8, 0u8, 255u8]; (w * h) as usize];
    let sf = scene.scale_factor().max(1.);
    let mut rects_painted = 0usize;

    for layer in scene.layers() {
        for rect in &layer.rects {
            let b = rect.bounds;
            let x0 = b.origin().x().max(0.).floor() as u32;
            let y0 = b.origin().y().max(0.).floor() as u32;
            let x1 = (b.origin().x() + b.size().x()).min(w as f32).ceil() as u32;
            let y1 = (b.origin().y() + b.size().y()).min(h as f32).ceil() as u32;
            if x1 <= x0 || y1 <= y0 {
                continue;
            }
            let solid = match &rect.background {
                Fill::Solid(c) => Some([c.r, c.g, c.b, c.a]),
                _ => None,
            };
            let border_solid = match &rect.border.color {
                Fill::Solid(c) if rect.border.width > 0. => Some((
                    [c.r, c.g, c.b, c.a],
                    rect.border.width,
                    rect.border.top,
                    rect.border.bottom,
                    rect.border.left,
                    rect.border.right,
                )),
                _ => None,
            };
            let radius = match (
                rect.corner_radius.get_top_left(),
                rect.corner_radius.get_top_right(),
                rect.corner_radius.get_bottom_left(),
                rect.corner_radius.get_bottom_right(),
            ) {
                (
                    panelui::elements::Radius::Pixels(r1),
                    panelui::elements::Radius::Pixels(r2),
                    panelui::elements::Radius::Pixels(r3),
                    panelui::elements::Radius::Pixels(r4),
                ) => Some((r1, r2, r3, r4)),
                _ => None,
            };
            for py in y0..y1 {
                for px in x0..x1 {
                    let fx = px as f32 + 0.5;
                    let fy = py as f32 + 0.5;
                    if let Some((tl, tr, br_, bl)) = radius {
                        // 圆角外沿丢弃（四角各一象限）
                        let inside = |cx: f32, cy: f32, r: f32| {
                            r <= 0. || ((fx - cx).powi(2) + (fy - cy).powi(2)) <= r * r
                        };
                        let lx = b.origin().x();
                        let rx = b.origin().x() + b.size().x();
                        let ty = b.origin().y();
                        let by = b.origin().y() + b.size().y();
                        let skip = (fx < lx + tl && fy < ty + tl && !inside(lx + tl, ty + tl, tl))
                            || (fx > rx - tr && fy < ty + tr && !inside(rx - tr, ty + tr, tr))
                            || (fx > rx - br_ && fy > by - br_ && !inside(rx - br_, by - br_, br_))
                            || (fx < lx + bl && fy > by - bl && !inside(lx + bl, by - bl, bl));
                        if skip {
                            continue;
                        }
                    }
                    if let Some(color) = solid {
                        blend_over(&mut buf, (py * w + px) as usize, color);
                    }
                    if let Some((bc, bw, top, bottom, left, right)) = &border_solid {
                        let (top, bottom, left, right) = (*top, *bottom, *left, *right);
                        let on_edge = (top && fy < b.origin().y() + bw)
                            || (bottom && fy > b.origin().y() + b.size().y() - bw)
                            || (left && fx < b.origin().x() + bw)
                            || (right && fx > b.origin().x() + b.size().x() - bw);
                        if on_edge {
                            blend_over(&mut buf, (py * w + px) as usize, *bc);
                        }
                    }
                }
            }
            rects_painted += 1;
        }
        // 位图与单色图标：contain 适配 + 最近邻采样。SVG 在 headless 由 resvg
        // 真实栅格化（Icon::paint 走同一 ImageCache 管线），draw_icon 的着色是
        // 「非透明像素 × 指定色」——正好用来对账 brand_face 的着色修复是否生效。
        // clip_rects = 本层「有背景或圆角」的矩形，模拟 GPU 上 Container 圆角框
        // 对越界图片的裁切（负 padding 的拼块格靠它裁出中间列）。
        let clip_rects: Vec<(f32, f32, f32, f32, f32)> = layer
            .rects
            .iter()
            .filter(|r| {
                !matches!(r.background, Fill::Solid(c) if c.a == 0)
                    || image_corner_radius(&r.corner_radius) > 0.
            })
            .map(|r| {
                let b = r.bounds;
                (
                    b.origin().x(),
                    b.origin().y(),
                    b.origin().x() + b.size().x(),
                    b.origin().y() + b.size().y(),
                    image_corner_radius(&r.corner_radius),
                )
            })
            .collect();
        for image in &layer.images {
            let ib = image.bounds;
            let (ix0, iy0) = (ib.origin().x(), ib.origin().y());
            let (ix1, iy1) = (ix0 + ib.size().x(), iy0 + ib.size().y());
            // 取「完全包含**元素框**的最小矩形」为裁切框（与 wgpu scissor 到
            // 元素 bounds 再画的行为对齐）。元素框 = contain 时 scene bounds 与
            // BySize 资产尺寸一致；cover/溢出时按资产比例反推元素框：
            // asset_px = (元素框 × scale_factor).round()（image.rs paint 口径）。
            let aw = image.asset.width() as f32;
            let ah = image.asset.height() as f32;
            let iw = ix1 - ix0;
            let ih = iy1 - iy0;
            let (ex0, ey0, ex1, ey1) = if aw > 0. && ah > 0. {
                let pw = (iw * sf).round();
                let ph = (ih * sf).round();
                if (aw - pw).abs() <= 1.5 && (ah - ph).abs() > 1.5 {
                    // 资产宽=元素宽、高溢出 → tall 元素（contain 以宽为准）
                    let eh = ah / sf;
                    (ix0, iy0, ix1, iy0 + eh)
                } else if (ah - ph).abs() <= 1.5 && (aw - pw).abs() > 1.5 {
                    let ew = aw / sf;
                    (ix0, iy0, ix0 + ew, iy1)
                } else {
                    (ix0, iy0, ix1, iy1)
                }
            } else {
                (ix0, iy0, ix1, iy1)
            };
            let mut clip = (ex0, ey0, ex1, ey1);
            let mut radius = image_corner_radius(&image.corner_radius);
            let mut best_area = f32::INFINITY;
            for &(cx0, cy0, cx1, cy1, cr) in &clip_rects {
                if cx0 <= ex0 && cy0 <= ey0 && cx1 >= ex1 && cy1 >= ey1 {
                    let area = (cx1 - cx0) * (cy1 - cy0);
                    if area < best_area {
                        best_area = area;
                        clip = (cx0, cy0, cx1, cy1);
                        radius = radius.max(cr);
                    }
                }
            }
            // contain 语义下 scene bounds 就是元素框本身；painter 需要元素框。
            paint_image_rect(
                &mut buf,
                w,
                h,
                image.asset.rgba_bytes(),
                image.asset.width(),
                image.asset.height(),
                RectF::new(Vector2F::new(ex0, ey0), Vector2F::new(ex1 - ex0, ey1 - ey0)),
                image.opacity,
                None,
                Some(clip),
                radius,
            );
        }
        for icon in &layer.icons {
            paint_image_rect(
                &mut buf,
                w,
                h,
                icon.asset.rgba_bytes(),
                icon.asset.width(),
                icon.asset.height(),
                icon.bounds,
                icon.opacity,
                Some(icon.color),
                None,
                0.,
            );
        }
    }

    // PNG（无过滤：每行前置一个 0 字节）
    let mut raw = Vec::with_capacity((h as usize) * (1 + w as usize * 4));
    for y in 0..h {
        raw.push(0u8);
        for x in 0..w {
            raw.extend_from_slice(&buf[(y * w + x) as usize]);
        }
    }
    let png = build_png(w, h, &raw)?;
    std::fs::write(path, png).ok()?;
    Some((w, h, rects_painted))
}

fn crc32(data: &[u8]) -> u32 {
    let mut table = [0u32; 256];
    for (i, entry) in table.iter_mut().enumerate() {
        let mut c = i as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 {
                0xedb8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
        }
        *entry = c;
    }
    let mut crc = 0xffff_ffffu32;
    for &b in data {
        crc = table[((crc ^ b as u32) & 0xff) as usize] ^ (crc >> 8);
    }
    crc ^ 0xffff_ffff
}

fn png_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut crc_input = Vec::with_capacity(4 + data.len());
    crc_input.extend_from_slice(kind);
    crc_input.extend_from_slice(data);
    out.extend_from_slice(&crc32(&crc_input).to_be_bytes());
}

fn build_png(w: u32, h: u32, rgba_rows: &[u8]) -> Option<Vec<u8>> {
    use flate2::write::ZlibEncoder;
    use flate2::Compression;
    use std::io::Write;

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    let mut out: Vec<u8> = Vec::new();
    out.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);
    png_chunk(&mut out, b"IHDR", &ihdr);
    let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
    enc.write_all(rgba_rows).ok()?;
    let idat = enc.finish().ok()?;
    png_chunk(&mut out, b"IDAT", &idat);
    png_chunk(&mut out, b"IEND", b"");
    Some(out)
}

fn render_all(ctx: &mut AppContext, window_id: panelui::WindowId, rep: &mut Report, step: &str) {
    let res =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| ctx.render_views(window_id)));
    match res {
        Ok(Ok(views)) => rep.ok(
            &format!("{step}/render"),
            format!("{} 个视图 render 成功", views.len()),
        ),
        Ok(Err(e)) => rep.fail(&format!("{step}/render"), format!("render error: {e}")),
        Err(_) => rep.fail(&format!("{step}/render"), "render panic"),
    }
    // 同步建帧：布局+paint 走真流程，位置缓存即刻可查（几何对账用）。
    let framed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        ctx.drive_render_frame(window_id)
    }));
    match framed {
        Ok(true) => rep.ok(&format!("{step}/frame"), "build_scene 同步成帧"),
        Ok(false) => rep.fail(&format!("{step}/frame"), "无平台窗口，未成帧"),
        Err(_) => rep.fail(&format!("{step}/frame"), "build_scene panic"),
    }
}

fn main() {
    let mut state = ChannelState::new(
        Channel::Oss,
        ChannelConfig {
            app_id: AppId::new("dev", "panel", "Panel"),
            logfile_name: "gui_drive.log".into(),
            server_config: PanelServerConfig::production(),
            oz_config: OzConfig::production(),
            telemetry_config: None,
            crash_reporting_config: None,
            autoupdate_config: None,
            mcp_static_config: None,
        },
    );
    state = state.with_additional_features(panel_core::features::DEBUG_FLAGS);
    ChannelState::set(state);
    // 与 lib.rs run_internal 同序：先初始化 flags（读 channel 默认值），再建偏好存储。
    panel::features::init_feature_flags();
    // 诊断链：log::* 需要全局 logger，否则 open_rename/mutate 的 warn/info 全被丢弃。
    // 调试开关 GUI_DRIVE_NO_LOG=1 时跳过（排查 logger 线程与 setlocale fork-lock 死锁）。
    if std::env::var("GUI_DRIVE_NO_LOG").is_err() {
        let _ = panel_logging::init(panel_logging::LogConfig {
            is_cli: false,
            log_destination: Some(panel_logging::LogDestination::Stderr),
            ..Default::default()
        });
    }

    let builder = AppBuilder::new_headless(AppCallbacks::default(), Box::new(Assets), None);
    let result = builder.run(|ctx: &mut AppContext| {
        let (public_preferences, _toml_err) = panel::settings::init_public_user_preferences();
        let private_preferences = panel::settings::init_private_user_preferences();
        ctx.add_singleton_model(move |_ctx| settings::PublicPreferences::new(public_preferences));
        ctx.add_singleton_model(move |_ctx| private_preferences);
        panel::gui_drive_probe::init_probe_singletons(ctx);
        // settings::init 内部会调 register_all_settings（含 appearance 注册），
        // probe 已提前完成全部注册，这里跳过 init 避免单例重复注册。
        // panel::settings::init(None, ctx);

        // headless 平台无真实窗口：把布局画布钉成参考项目 panel 的桌面尺寸。
        // ExactPosition 让 window_bounds 缓存与测试平台 WindowContext::size()
        // 在开窗首帧起就是 1440×900（仅驱动侧状态注入；默认关闭以保持 S1-S16
        // 既有几何基线不变，GUI_DRIVE_RASTER=1 时开启）。
        let raster_size = if std::env::var("GUI_DRIVE_RASTER").is_ok() {
            pathfinder_geometry::rect::RectF::new(
                pathfinder_geometry::vector::Vector2F::new(0., 0.),
                pathfinder_geometry::vector::Vector2F::new(1440., 900.),
            )
        } else {
            Default::default()
        };
        let bounds =
            panelui::platform::WindowBounds::new((!raster_size.is_empty()).then_some(raster_size));
        let (window_id, ws) = ctx.add_window(
            panelui::AddWindowOptions {
                window_bounds: bounds,
                ..Default::default()
            },
            |vc| {
                Workspace::new(
                    panel::gui_drive_probe::global_resource_handles(vc),
                    None,
                    panel::root_view::NewWorkspaceSource::Empty {
                        previous_active_window: None,
                        shell: None,
                    },
                    vc,
                )
            },
        );
        if std::env::var("GUI_DRIVE_RASTER").is_ok() {
            ctx.set_test_window_size_for_probe(window_id, raster_size.size());
        }

        let mut report = Report::new();
        run_steps(ctx, window_id, &ws, &mut report);


        println!(
            "RESULT summary: {} lines, {} failed",
            report.lines.len(),
            report.failed
        );
        FAILED.store(report.failed, std::sync::atomic::Ordering::SeqCst);
        ctx.terminate_app(TerminationMode::ForceTerminate, None);
    });
    // ForceTerminate 后 headless 事件循环即返回，但 shell env 捕获等 blocking 任务的
    // fork 可能正卡在 libSystem fork-lock 上（进程不退出、OS 不调度）。断言结果已
    // 全部产出，直接按退出码收场，不等运行时 join 后台线程。
    let _ = result;
    std::process::exit(if FAILED.load(std::sync::atomic::Ordering::SeqCst) > 0 {
        1
    } else {
        0
    });
}

static FAILED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn dispatch_ws(ctx: &mut AppContext, ws: &ViewHandle<Workspace>, action: WorkspaceAction) {
    let window_id = ws.window_id(ctx);
    ctx.dispatch_typed_action_for_view(window_id, ws.id(), &action);
}

/// 面板动作：经 lib 侧唯一新增的探测入口（只转发到既有 handle_action 链）。
fn lp_action(
    ctx: &mut AppContext,
    window_id: panelui::WindowId,
    action: LeftAction,
) -> Option<LeftActiveView> {
    panel::gui_drive_probe::left_panel_action(ctx, window_id, action)
}

fn run_steps(
    ctx: &mut AppContext,
    window_id: panelui::WindowId,
    ws: &ViewHandle<Workspace>,
    rep: &mut Report,
) {
    // S1 启动：headless 窗口 + Workspace 根视图存在
    match ctx.root_view::<Workspace>(window_id) {
        Some(_) => rep.ok("S1 boot", "workspace window created (headless)"),
        None => {
            rep.fail("S1 boot", "no workspace root view");
            return;
        }
    }
    render_all(ctx, window_id, rep, "S1 boot");

    // S2 打开左栏（真动作链：WorkspaceAction::ToggleLeftPanel）。
    // 移植改动（master 与融合分支的语义差）：原版直接
    // `pg.set_left_panel_open(true)` 绕过 workspace，而 master 上
    // `reconcile_left_panel_open_for_active_tab`（view.rs:4636）会把
    // `self.left_panel_open` 这个镜像位**推回** pane group——于是 S2 刚设的
    // true 在下一帧被冲掉，S12 的收起断言拿到的其实是「从关态打开」而翻红。
    // 改走真动作入口后两侧状态同源，断言本身一字未改。
    let before = ws.read(ctx, |w, cx| w.is_left_panel_open(cx));
    dispatch_ws(ctx, ws, WorkspaceAction::ToggleLeftPanel);
    let open = ws.read(ctx, |w, cx| w.is_left_panel_open(cx));
    if before {
        rep.fail("S2 open left panel", format!("起点就是开的（{before}），本腿要求关态起步"));
    }
    if open {
        rep.ok("S2 open left panel", "is_left_panel_open == true");
    } else {
        rep.fail("S2 open left panel", "panel did not open");
    }
    render_all(ctx, window_id, rep, "S2 open left panel");

    // S7 全局搜索页
    let after = lp_action(
        ctx,
        window_id,
        LeftAction::GlobalSearch {
            entry_focus: GlobalSearchEntryFocus::QueryEditor,
        },
    );
    match after {
        Some(LeftActiveView::GlobalSearch { .. }) => {
            rep.ok("S7 global search page", format!("{after:?}"))
        }
        other => rep.fail("S7 global search page", format!("got {other:?}")),
    }
    render_all(ctx, window_id, rep, "S7 global search page");
    // 宿主链路：ToggleGlobalSearch 走真实 WorkspaceAction 链（可能被开关拦截，只验不 panic）
    dispatch_ws(ctx, ws, WorkspaceAction::ToggleGlobalSearch);
    rep.ok(
        "S7b host toggle search",
        "WorkspaceAction::ToggleGlobalSearch dispatch 无 panic",
    );

    // S11 共享 FileTreeView：WD 模型登记可查 + set_is_active 往返
    let pg_id = ws.read(ctx, |w, _cx| w.active_tab_pane_group().id());
    let tree = panel::gui_drive_probe::file_tree_view(ctx, pg_id);
    match tree {
        Some(t) => {
            let ok = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                t.update(ctx, |v, cx| v.set_is_active(true, cx));
                t.update(ctx, |v, cx| v.set_is_active(false, cx));
            }))
            .is_ok();
            if ok {
                rep.ok(
                    "S11 shared file tree",
                    "WD 模型取到 FileTreeView 且 set_is_active 往返无 panic",
                );
            } else {
                rep.fail("S11 shared file tree", "set_is_active panic");
            }
        }
        None => rep.fail(
            "S11 shared file tree",
            "WD 模型无该 pane group 的 FileTreeView",
        ),
    }

    // S12 收起左栏 + 终态快照（走 workspace 收口：同步自身镜像位 left_panel_open）
    // 移植改动：S7/S7b 的嵌套 `ctx.update` 会把 typed-action 留在 pending 队列里
    // （融合分支靠 `invalidate_roster` 顺带排空，那个 probe 在 master 已随名单裁掉），
    // 所以这里显式排空 effects 再派发，否则 ToggleLeftPanel 根本到不了 handler。
    panel::gui_drive_probe::probe_flush_effects(ctx);
    let mut pre = ws.read(ctx, |w, cx| w.is_left_panel_open(cx));
    // 移植改动：本腿要求「开态起步」，但 S7（切全局搜索页）/ S7b（ToggleGlobalSearch）
    // 在 master 上已经把左栏收掉了（融合分支的名单栏不收）。这里显式补一次开，
    // 让 S12 自洽、不再依赖上游腿遗留的状态——收起断言本身一字未改。
    if !pre {
        dispatch_ws(ctx, ws, WorkspaceAction::ToggleLeftPanel);
        panel::gui_drive_probe::probe_flush_effects(ctx);
        pre = ws.read(ctx, |w, cx| w.is_left_panel_open(cx));
        rep.ok(
            "S12 precondition",
            format!("补开左栏后 pane_group={pre}（开态起步）"),
        );
    }
    dispatch_ws(ctx, ws, WorkspaceAction::ToggleLeftPanel);
    panel::gui_drive_probe::probe_flush_effects(ctx);
    let snap = ws.read(ctx, |w, cx| w.snapshot(window_id, false, cx));
    let pg_open = ws.read(ctx, |w, cx| w.is_left_panel_open(cx));
    if !snap.left_panel_open {
        rep.ok("S12 collapse left", "snapshot.left_panel_open == false");
    } else {
        rep.fail(
            "S12 collapse left",
            format!(
                "still open（toggle 前 pane_group={pre} / toggle 后 pane_group={pg_open} / snapshot={}）",
                snap.left_panel_open
            ),
        );
    }
    if !snap.tabs.is_empty() {
        rep.ok(
            "S12 final snapshot",
            format!(
                "tabs={}, bounds={:?}",
                snap.tabs.len(),
                snap.bounds.is_some()
            ),
        );
    } else {
        rep.fail("S12 final snapshot", "no tabs in snapshot");
    }
    // ToggleLeftPanel 真实动作链再验一次（开→收）
    dispatch_ws(ctx, ws, WorkspaceAction::ToggleLeftPanel);
    dispatch_ws(ctx, ws, WorkspaceAction::ToggleLeftPanel);
    render_all(ctx, window_id, rep, "S12b toggle chain");
    rep.ok(
        "S12b toggle chain",
        "WorkspaceAction::ToggleLeftPanel 往返无 panic",
    );
    leg_scene_raster(ctx, window_id, ws, rep);
    // 移植新增：master 三处修复的验收腿
    run_master_fix_legs(ctx, window_id, ws, rep);
}

// ===========================================================================
// 移植新增（master 上做的三处修复的验收腿；融合分支没有这四条）。
//
// 全部走真实生产链：合成会话档写进隔离 HOME 的 `~/.claude/projects/<编码目录>/`，
// 由真实扫描线程建索引，再直接调被测函数
// `TerminalView::bound_agent_session_id` / `preferred_tab_title` /
// `rename_current_conversation`，并到元素树里核对跑马灯的 hover Arc 配对。
//
// 造数只在 `HOME` 覆盖下的临时目录，绝不读/复制用户真实 `~/.claude/projects`。
// ===========================================================================


/// 合成会话档的目录名（同时也是「目录名兜底」断言要排除的串）。
const LEG_CWD_POS: &str = "/tmp/gui_drive_leg_cwd_pos";
const LEG_CWD_NEG: &str = "/tmp/gui_drive_leg_cwd_neg";
/// 首条用户消息文本——刻意取到 8 字符以下：`title_is_fallback` 为假时
/// `needs_summary=false`，扫描链不会把这条合成会话投给 AI 总结（不 spawn claude -p）。
const LEG_PROMPT_POS: &str = "验收甲";
const LEG_PROMPT_NEG: &str = "旧会话乙";

fn fake_session_id(tag: &str) -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{tag}-0000-0000-0000-{:012x}", nanos as u64 & 0xffff_ffff_ffff)
}

fn ago(secs: u64) -> std::time::SystemTime {
    std::time::SystemTime::now() - std::time::Duration::from_secs(secs)
}

/// 在「外层 hoverable → 内层跑马灯」配对里找文本匹配的那一条。
/// 腿 L1（需求2：竖排页签悬停跑马灯）：断言传给 `MarqueeTextElement` 的
/// mouse_state 与外层 `Hoverable` 是**同一个 Arc**，且该句柄跨帧持久
/// —— 修复前这里每帧 `MouseStateHandle::default()`，两个判据都会翻红。
fn leg_marquee_hover_arc(
    ctx: &mut AppContext,
    window_id: panelui::WindowId,
    rep: &mut Report,
    want_text: &str,
) {
    let switched = panel::gui_drive_probe::set_use_vertical_tabs_for_probe(ctx, true);
    if switched {
        rep.ok("L0 vertical tabs on", "use_vertical_tabs.set_value(true) 成功");
    } else {
        rep.fail("L0 vertical tabs on", "setter 返回 false");
    }
    // 切布局是 effect 驱动的：不冲刷的话竖排视图这一轮根本不会挂上。
    panel::gui_drive_probe::probe_flush_effects(ctx);
    panel::gui_drive_probe::force_full_reframe(ctx, window_id);
    render_all(ctx, window_id, rep, "L0 vertical tabs");

    let captures = panel::gui_drive_probe::probe_marquee_hover_captures(ctx, window_id);
    if captures.is_empty() {
        rep.fail(
            "L1 marquee captures",
            "render_pane_title_slot 一次都没走到（竖排页签没挂载，或 title_mouse_state 全为 None）",
        );
        return;
    }
    rep.ok(
        "L1 marquee captures",
        format!(
            "页签标题槽配对 {} 条: {:?}",
            captures.len(),
            captures
                .iter()
                .map(|c| (c.title.clone(), c.marquee_arc.is_some()))
                .collect::<Vec<_>>()
        ),
    );

    let pick = captures.iter().find(|c| c.title == want_text);
    let Some(cap) = pick else {
        rep.fail(
            "L1 定位页签标题跑马灯",
            format!("找不到 title={want_text:?} 的配对"),
        );
        return;
    };
    match cap.marquee_arc {
        Some(m) if m == cap.outer_arc => rep.ok(
            "L1 Arc::ptr_eq(outer Hoverable, MarqueeTextElement)",
            format!("同一个 Arc (ptr={:#x})，标题={:?}", cap.outer_arc, cap.title),
        ),
        Some(m) => rep.fail(
            "L1 Arc::ptr_eq(outer Hoverable, MarqueeTextElement)",
            format!(
                "不是同一个 Arc：outer={:#x} marquee={:#x}——跑马灯收不到外层 hover，正是需求2 的原 bug",
                cap.outer_arc, m
            ),
        ),
        None => rep.fail(
            "L1 Arc::ptr_eq(outer Hoverable, MarqueeTextElement)",
            format!("标题子树里没找到 marquee_text（退化成静态截断文本？）标题={:?}", cap.title),
        ),
    }

    // 跨帧稳定性：修复前每帧新建 default 句柄，指针必然漂移。
    let again = panel::gui_drive_probe::probe_marquee_hover_captures(ctx, window_id);
    match again.iter().find(|c| c.title == want_text) {
        Some(c2) if Some(c2.outer_arc) == cap.marquee_arc && c2.outer_arc == cap.outer_arc => rep.ok(
            "L1 hover Arc 跨帧持久",
            format!("第二帧仍是 {:#x}（不是每帧新建的 default 句柄）", c2.outer_arc),
        ),
        Some(c2) => rep.fail(
            "L1 hover Arc 跨帧持久",
            format!(
                "第一帧 outer={:#x} marquee={:#?} → 第二帧 outer={:#x} marquee={:#?}",
                cap.outer_arc, cap.marquee_arc, c2.outer_arc, c2.marquee_arc
            ),
        ),
        None => rep.fail("L1 hover Arc 跨帧持久", "第二帧找不到该页签标题的配对"),
    }
}

/// 腿 L2（需求1：无插件事件时新会话不再显示目录名）。
fn leg_session_claim_by_cwd_and_detected_at(
    ctx: &mut AppContext,
    window_id: panelui::WindowId,
    rep: &mut Report,
    pos_session_id: &str,
) -> Option<String> {
    let pos_dir = std::path::Path::new(LEG_CWD_POS);
    // detected_at 取 10s 前，合成档 mtime 取 5s 前 → 下界应放行。
    let detected = ago(10);
    let view_id = panel::gui_drive_probe::probe_seed_cli_session_for_active_terminal(
        ctx,
        window_id,
        LEG_CWD_POS,
        None, // 关键：插件未装，session_id 为空
        detected,
    );
    match view_id {
        Some(id) => rep.ok("L2 seed cli session (no plugin session_id)", format!("pane view_id={id}")),
        None => {
            rep.fail("L2 seed cli session (no plugin session_id)", "没有可用的活动终端 pane");
            return None;
        }
    }

    let (hit, n_sessions, polls) =
        panel::gui_drive_probe::probe_rescan_and_wait_for_session(pos_dir, pos_session_id, 60);
    if hit {
        rep.ok(
            "L2 external scan indexed fixture",
            format!("{LEG_CWD_POS} 命中合成档 {pos_session_id}（目录会话数={n_sessions}，轮询={polls}）"),
        );
    } else {
        rep.fail(
            "L2 external scan indexed fixture",
            format!("轮询 {polls} 次仍未命中（目录会话数={n_sessions}）——索引链断，后续断言不可信"),
        );
        return None;
    }

    match panel::gui_drive_probe::probe_bound_agent_session_id(ctx, window_id) {
        Some(Some(id)) if id == pos_session_id => rep.ok(
            "L2 bound_agent_session_id 靠 cwd+detected_at 认领",
            format!("= {id}"),
        ),
        Some(other) => {
            rep.fail(
                "L2 bound_agent_session_id 靠 cwd+detected_at 认领",
                format!("期望 {pos_session_id}，实际 {other:?}"),
            );
            return None;
        }
        None => {
            rep.fail("L2 bound_agent_session_id 靠 cwd+detected_at 认领", "无活动终端 pane");
            return None;
        }
    }

    let title = panel::gui_drive_probe::probe_preferred_tab_title(ctx, window_id);
    let dir_name = pos_dir
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    match title.as_deref() {
        Some(t) if t.trim().is_empty() => {
            rep.fail("L1 preferred_tab_title 不再是目录名", "标题为空串");
            None
        }
        Some(t) if t == dir_name => {
            rep.fail(
                "L1 preferred_tab_title 不再是目录名",
                format!("仍返回目录名 {t:?}"),
            );
            None
        }
        Some(t) => {
            rep.ok(
                "L1 preferred_tab_title 不再是目录名",
                format!("标题={t:?}（目录名={dir_name:?}，索引标题={:?}）",
                    panel::gui_drive_probe::probe_session_title_by_id(pos_session_id)),
            );
            title
        }
        None => {
            rep.fail("L1 preferred_tab_title 不再是目录名", "取不到活动终端 pane");
            None
        }
    }
}

/// 腿 L3（需求1 反例：detected_at 下界不得误认领旧会话）。
fn leg_detected_at_lower_bound_negative(
    ctx: &mut AppContext,
    window_id: panelui::WindowId,
    rep: &mut Report,
    neg_session_id: &str,
) {
    let neg_dir = std::path::Path::new(LEG_CWD_NEG);
    // 合成档 mtime = 1 小时前；detected_at = 现在 → 下界必须把它挡掉。
    let view_id = panel::gui_drive_probe::probe_seed_cli_session_for_active_terminal(
        ctx,
        window_id,
        LEG_CWD_NEG,
        None,
        std::time::SystemTime::now(),
    );
    if view_id.is_none() {
        rep.fail("L3 seed stale session", "没有可用的活动终端 pane");
        return;
    }
    let (hit, n, polls) =
        panel::gui_drive_probe::probe_rescan_and_wait_for_session(neg_dir, neg_session_id, 60);
    if !hit {
        rep.fail(
            "L3 stale fixture indexed (前提)",
            format!("合成旧会话 {neg_session_id} 没进索引（目录会话数={n}，轮询={polls}），下界判据无从验证"),
        );
        return;
    }
    rep.ok(
        "L3 stale fixture indexed (前提)",
        format!("{LEG_CWD_NEG} 里确有会话 {neg_session_id}（mtime 早于 detected_at）"),
    );

    match panel::gui_drive_probe::probe_bound_agent_session_id(ctx, window_id) {
        Some(None) => rep.ok(
            "L3 detected_at 下界挡住旧会话",
            "bound_agent_session_id = None（没有把同目录旧会话抢来当标题，符合 ad8102788 的产品决策）",
        ),
        Some(Some(id)) => rep.fail(
            "L3 detected_at 下界挡住旧会话",
            format!("误认领 {id}（mtime 早于 detected_at，本应被下界挡掉）"),
        ),
        None => rep.fail("L3 detected_at 下界挡住旧会话", "无活动终端 pane"),
    }
}

/// 腿 L4（需求3：页签改名持久化降级可见 + 真落盘）。
fn leg_rename_persistence(
    ctx: &mut AppContext,
    window_id: panelui::WindowId,
    rep: &mut Report,
    session_id: &str,
) {
    let new_title = "验收改名丙";
    let result = panel::gui_drive_probe::probe_rename_active_terminal_tab(ctx, window_id, new_title);
    match result {
        Some(Ok("Durable")) => rep.ok(
            "L4 rename_current_conversation 落点",
            "TabRenamePersistence::Durable（不再静默退到 DisplayOnly）",
        ),
        Some(Ok(other)) => rep.fail(
            "L4 rename_current_conversation 落点",
            format!("落点={other:?}，期望 Durable"),
        ),
        Some(Err(e)) => {
            rep.fail("L4 rename_current_conversation 落点", format!("Err: {e}"));
            return;
        }
        None => {
            rep.fail("L4 rename_current_conversation 落点", "无活动终端 pane");
            return;
        }
    }

    let path = panel::gui_drive_probe::probe_manual_title_override_path();
    let path_str = match path.as_deref() {
        Some(p) => p,
        None => {
            rep.fail("L4 override 档落盘", "取不到 external_cli_session_title_overrides.json 路径");
            return;
        }
    };
    let written = std::path::Path::new(path_str).exists();
    if written {
        rep.ok("L4 override 档落盘", path_str.to_owned());
    } else {
        rep.fail("L4 override 档落盘", format!("{path_str} 不存在"));
    }

    match panel::gui_drive_probe::probe_read_manual_title_override(session_id) {
        Some(t) if t == new_title => rep.ok(
            "L4 从磁盘回读 override",
            format!("{session_id} → {t:?}"),
        ),
        other => rep.fail(
            "L4 从磁盘回读 override",
            format!("期望 {new_title:?}，实际 {other:?}（文件={path_str}）"),
        ),
    }
}

fn run_master_fix_legs(
    ctx: &mut AppContext,
    window_id: panelui::WindowId,
    _ws: &ViewHandle<Workspace>,
    rep: &mut Report,
) {
    // 造数前置：两个互不相干的临时工作目录 + 两份合成会话档。
    let pos_id = fake_session_id("1111");
    let neg_id = fake_session_id("2222");
    if std::fs::create_dir_all(LEG_CWD_POS).is_err() || std::fs::create_dir_all(LEG_CWD_NEG).is_err() {
        rep.fail("L-prep fixture dirs", "create_dir_all 失败");
        return;
    }
    let pos = panel::gui_drive_probe::probe_write_synthetic_session(
        std::path::Path::new(LEG_CWD_POS),
        &pos_id,
        LEG_PROMPT_POS,
        ago(5),
    );
    let neg = panel::gui_drive_probe::probe_write_synthetic_session(
        std::path::Path::new(LEG_CWD_NEG),
        &neg_id,
        LEG_PROMPT_NEG,
        ago(3600),
    );
    match (&pos, &neg) {
        (Some((_, p, _)), Some((_, n, _))) => rep.ok(
            "L-prep synthetic jsonl",
            format!("正例 mtime=-5s {p}；反例 mtime=-3600s {n}"),
        ),
        other => {
            rep.fail("L-prep synthetic jsonl", format!("种档失败 {other:?}"));
            return;
        }
    }

    // L2 在前：L1 需要页签已有会话标题，L4 也依赖同一条绑定。
    let title = leg_session_claim_by_cwd_and_detected_at(ctx, window_id, rep, &pos_id);
    match title {
        Some(t) => leg_marquee_hover_arc(ctx, window_id, rep, &t),
        None => rep.fail(
            "L1 marquee hover Arc",
            "跳过：L2 没拿到会话标题，无从定位页签跑马灯",
        ),
    }
    leg_rename_persistence(ctx, window_id, rep, &pos_id);
    leg_detected_at_lower_bound_negative(ctx, window_id, rep, &neg_id);

    // 造数收尾：删掉合成会话档与临时目录，不给隔离 profile 留 residue。
    let home = dirs::home_dir();
    for (r, dir) in [(&pos, LEG_CWD_POS), (&neg, LEG_CWD_NEG)] {
        if let Some((_, path, target_dir)) = r {
            let _ = std::fs::remove_file(path);
            let _ = std::fs::remove_dir(target_dir);
            if let Some(h) = &home {
                let _ = std::fs::remove_dir(h.join(".claude").join("projects").join(
                    dir.replace('/', "-"),
                ));
            }
            let _ = std::fs::remove_dir(dir);
        }
    }
    rep.ok("L-cleanup", "合成会话档与临时目录已删除");
}

/// S17（移植保留）：软件光栅器把 paint 后的 Scene 矩形指令合成 PNG + 矩形文本
/// dump，供几何对账。headless 默认窗口是零尺寸，出不了图，故整段在
/// `GUI_DRIVE_RASTER=1` 下才跑（跑的时候画布被 main 钉成 1440×900）。
/// 融合分支原版里的 `invalidate_roster` 调用已删——master 没有名单缓存。
fn leg_scene_raster(
    ctx: &mut AppContext,
    window_id: panelui::WindowId,
    ws: &ViewHandle<Workspace>,
    rep: &mut Report,
) {
    if std::env::var("GUI_DRIVE_RASTER").is_err() {
        rep.ok("S17 scene raster", "skip（未设 GUI_DRIVE_RASTER，零尺寸画布不出图）");
        return;
    }
    dispatch_ws(ctx, ws, WorkspaceAction::ToggleRightPanel);
    render_all(ctx, window_id, rep, "S17 raster state render");
    match dump_scene_png(ctx, window_id, "/tmp/gui_drive_frame.png") {
        Some((w, h, n)) => {
            let sample = |px: u32, py: u32| -> Option<[u8; 4]> {
                if px < w && py < h {
                    use image::GenericImageView;
                    let img = image::open("/tmp/gui_drive_frame.png").ok()?;
                    let p = img.get_pixel(px, py);
                    Some(p.0)
                } else {
                    None
                }
            };
            let left_px = sample(80, 500);
            let right_px = sample(w.saturating_sub(80), 500);
            let header_px = sample(80, 50);
            rep.ok("S17 scene raster", format!("{w}x{h}, {n} rects → /tmp/gui_drive_frame.png"));
            match (left_px, right_px, header_px) {
                (Some(l), Some(r), Some(hd)) => rep.ok(
                    "S17 pixel sampling",
                    format!(
                        "左栏(80,500)={l:?} 右栏({},{})={r:?} 头行(80,50)={hd:?}",
                        w.saturating_sub(80),
                        500
                    ),
                ),
                ps => rep.fail("S17 pixel sampling", format!("采样失败 {ps:?}")),
            }
            if std::fs::metadata("/tmp/gui_drive_rects.txt").is_ok() {
                rep.ok("S17 geometry dump", "/tmp/gui_drive_rects.txt");
            } else {
                rep.fail("S17 geometry dump", "矩形落盘失败");
            }
        }
        None => rep.fail("S17 scene raster", "PNG 导出失败（窗口尺寸 0？）"),
    }
    dispatch_ws(ctx, ws, WorkspaceAction::ToggleRightPanel);
}
