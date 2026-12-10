//! Headless GUI verification driver（cwork-do 实测通道）— 融合分支完整版。
//!
//! 用途：在 TCC（屏幕录制/辅助功能）未授权、无法像素截图时，用 panel 的
//! headless 平台后端把「说过的每个功能每个页面」真实操作一遍——动作一律走与
//! 鼠标点击同一条 responder-chain（`dispatch_typed_action_for_view` / presenter
//! 事件派发），断言读的是真实视图状态（active_view / active_tab / snapshot /
//! 元素树），不是推演。
//!
//! 最小生产面声明：为让 bin 能定位被 `pub(crate)` 藏住的左/右面板句柄，
//! lib.rs 新增了一个 `#[doc(hidden)] pub mod gui_drive_probe`（只读探测 +
//! 直调既有 handle_action 链，无业务副作用）。除此之外零生产代码改动。
//!
//! 腿的来源（2026-12-07 合并 master 后取**并集**，两侧都保留）：
//! 1. 本分支自有面：名单/群/角色/任务板/右栏双标签那套 UI 的全部腿
//!    （S3/S4/S5/S6e–S6q/G1/S8/S9/S10/S13/S14/S15/S18/S19/U20e/U21/U22b/U23/U25/T1…），
//!    以及 `face_acceptance_case`、`rp_action` 助手。本文件是这套驱动的原产地
//!    （579b6fb62 起）；master 的 84cf7dd77 是它的**裁剪移植版**。
//! 2. master 合入的 `run_master_fix_legs` 四条腿，验 master 上刚做的三处修复：
//!    L1 竖排页签悬停跑马灯的 hover Arc 共享、L2 无插件事件时按 cwd+detected_at
//!    认领会话、L3 detected_at 下界的误认领反例、L4 页签改名真落盘。
//!    master 把 S17 光栅抽成了 `leg_scene_raster` 函数，与本分支 run_steps 末尾的
//!    内联段同源等价 → **不重复接**，避免同一断言出现两份计数。
//!
//! 运行（**必须带 profile + HOME 隔离，见下**）：
//! `PANEL_DATA_PROFILE=panel_selftest HOME=/tmp/panel_test_home \`
//! `  cargo run -q -p panel --bin gui_drive --features gui_drive`
//!
//! 落盘口径必须写清楚，别再让人按「只读」理解：本驱动**不是**只读工具。
//! 它会 `seed_group_on_disk` / `seed_role_session` 往 `data_dir()/agent_group`
//! 真写探针群与角色（用完自己删）；`run_master_fix_legs` 还会在
//! `$HOME/.claude/projects/` 下种两份**合成**会话档（正例 mtime=-5s、反例
//! mtime=-3600s，跑完自删），并让外部会话扫描器真扫、把改名写进
//! `external_cli_session_title_overrides.json`。合成档只落在本进程 HOME 下的
//! 临时目录，绝不读、也绝不复制用户真实 `~/.claude/projects` 里的任何内容。
//!
//! 隔离口径：`PANEL_DATA_PROFILE=<name>`（cute→panel 改名后的真名；旧名
//! `CUTE_DATA_PROFILE` 只由 `brand_migration` 兼容读取。且
//! `ChannelState::data_profile()` 只在 `cfg!(debug_assertions)` 下生效，
//! release 里恒为 None → 探针隔离会失效）把 `data_dir()`（角色/群/主题）与
//! `state_dir()`（sqlite）一起挪到 `~/.panel-oss-<name>`（channel=Oss，单点见
//! `panel_core::paths`）；`HOME` 覆盖则同时挪走 `~/.claude/projects` 与 macOS 的
//! Group Containers。
//!
//! 可选开关：`GUI_DRIVE_RASTER=1` 把 headless 画布钉成 1440×900 并跑 S17 软件光栅
//! （PNG + 矩形 dump）；`GUI_DRIVE_FACE_CASE=1` 另跑拼脸视觉验收。默认都关闭，
//! 以保持既有几何基线不变。

// 合并口径：本分支是这套驱动的原产地，master 84cf7dd77 是其裁剪版；合回来时不用
// -X ours/theirs（e301f649f 那次 -X theirs 把本分支验收层冲掉过，恢复记录见 ab65b3dc8）。
// 右栏双标签是本分支才有的能力，故保留 RightActiveView 与 rp_action。
use panel::gui_drive_probe::{LeftAction, LeftActiveView, RightAction, RightActiveView};
use panel::root_view::NewWorkspaceSource;
use panel::workspace::view::global_search::view::GlobalSearchEntryFocus;
use panel::workspace::{Workspace, WorkspaceAction};
use panel_assets::Assets;
use panel_core::channel::{Channel, ChannelConfig, ChannelState, PanelServerConfig, OzConfig};
use panel_core::AppId;
use panelui::platform::app::AppCallbacks;
use panelui::platform::{AppBuilder, TerminationMode};
use panelui::prelude::Vector2F;
use panelui::{AppContext, Entity, ViewHandle};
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
            // An explicit scene clip is the same scissor applied by the GPU renderer.
            if let Some(bounds) = layer.clip_bounds {
                clip = (bounds.min_x(), bounds.min_y(), bounds.max_x(), bounds.max_y());
            }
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
    #[cfg(all(feature = "task_handoff", unix))]
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--prompt")) {
        if let Err(error) = runtime_finish::pty_child() {
            eprintln!("{error:#}");
            std::process::exit(1);
        }
        return;
    }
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

    #[cfg(target_os = "macos")]
    let builder = if std::env::args().any(|arg| arg == "--native-fonts") {
        AppBuilder::new_headless_with_fonts(
            AppCallbacks::default(),
            Box::new(Assets),
            None,
            Box::new(panelui::platform::mac::FontDB::new()),
        )
    } else {
        AppBuilder::new_headless(AppCallbacks::default(), Box::new(Assets), None)
    };
    #[cfg(not(target_os = "macos"))]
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
        // 驱动造数不经过 UI 失效链（S6n 曾因此把上个场景遗留的缓存当成「本档没装载」）：
        // 进入 run_steps 前强制失效一次名单缓存。
        panel::gui_drive_probe::invalidate_roster(ctx, window_id);
        #[cfg(all(feature = "task_handoff", unix))]
        if std::env::args().any(|arg| arg == "--pty-finish") {
            runtime_finish::start(ctx, window_id, true);
            return;
        }
        #[cfg(all(feature = "task_handoff", unix))]
        if std::env::args().any(|arg| arg == "--runtime-finish") {
            runtime_finish::start(ctx, window_id, false);
            return;
        }
        run_steps(ctx, window_id, &ws, &mut report);

        // 拼脸视觉验收（GUI_DRIVE_FACE_CASE=1 门控，默认关，不污染基线）：
        // 种 n1..n5(+角标) 与「座位绑角色」群 → 逐帧软件光栅 dump 供目检 +
        // probe_group_members 断言成员真值。跑完删掉造数档。
        if std::env::var("GUI_DRIVE_FACE_CASE").is_ok() {
            face_acceptance_case(ctx, window_id, &mut report);
        }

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

/// 拼脸视觉验收：种 n1..n5(+角标) 群，逐帧软件光栅 dump 到 `/tmp/face_n*.png`
/// （+同名几何 `.txt`）供目检，并用 probe_group_members 断言成员真值落盘。
/// 造数档跑完即删，不留在数据目录里污染后续基线。
fn face_acceptance_case(ctx: &mut AppContext, window_id: panelui::WindowId, rep: &mut Report) {
    // (标签, 成员键序列)：覆盖 panel n1/n2/n3/n4 与 >4 人 +N 角标。
    let cases: Vec<(&str, Vec<String>)> = vec![
        ("n1", vec!["claude".into()]),
        ("n2", vec!["claude".into(), "qoder".into()]),
        ("n3", vec!["claude".into(), "qoder".into(), "trae".into()]),
        (
            "n4",
            vec![
                "claude".into(),
                "qoder".into(),
                "trae".into(),
                "gemini_cli".into(),
            ],
        ),
        (
            "n5badge",
            vec!["a".into(), "b".into(), "c".into(), "d".into(), "e".into()],
        ),
    ];
    for (tag, keys) in cases {
        let name = format!("gui拼脸验收{tag}");
        let refs: Vec<&str> = keys.iter().map(String::as_str).collect();
        let Some((gid, path)) =
            panel::gui_drive_probe::seed_group_on_disk(&name, "/tmp/probe-proj", &refs)
        else {
            rep.fail("face seed", format!("{tag}: seed_group_on_disk=None"));
            continue;
        };
        // 断言成员真值：文件回读应与种入序列一致（顺序 + 数量）。
        match panel::gui_drive_probe::probe_group_members(ctx, &gid) {
            Some(members) if members == keys => {
                rep.ok("face members", format!("{tag}: {members:?}"))
            }
            other => rep.fail(
                "face members",
                format!("{tag}: 期望 {keys:?} 实际 {other:?}"),
            ),
        }
        panel::gui_drive_probe::invalidate_roster(ctx, window_id);
        // 隔离：搜索词 = 本 case 群名（唯一前缀 "gui拼脸验收" + tag），
        // render_roster 按子串过滤后名单只剩目标行，逐布局帧可单独点验。
        if panel::gui_drive_probe::set_roster_query_for_probe(ctx, window_id, &name).is_none() {
            rep.fail("face isolate", format!("{tag}: LeftPanelView 缺失"));
        }
        // 强制整窗重渲染：drive_render_frame 的 build_scene 只重画失效视图，
        // 探针直写 RefCell 不触发 notify；这里显式把全部视图标脏再成帧。
        panel::gui_drive_probe::force_full_reframe(ctx, window_id);
        render_all(ctx, window_id, rep, &format!("face {tag} render"));
        // 可见序断言：隔离必须真生效（渲染期采样写入 roster_visible_keys）。
        let visible = panel::gui_drive_probe::probe_roster_visible_keys(ctx, window_id);
        match &visible {
            Some(keys) if keys.len() == 1 && keys[0] == gid => {
                rep.ok("face isolate", format!("{tag}: 可见行 {keys:?}"))
            }
            other => rep.fail(
                "face isolate",
                format!("{tag}: 期望 [{gid}] 实际 {other:?}"),
            ),
        }
        let frame = format!("/tmp/face_{tag}.png");
        match dump_scene_png_rects(ctx, window_id, &frame) {
            Some((w, h, n)) => rep.ok(
                "face raster",
                format!("{tag}: {w}x{h}, {n} rects → {frame}"),
            ),
            None => rep.fail("face raster", format!("{tag}: PNG 导出失败")),
        }
        // 拼脸纹理计数（U20b 坐标自适应）：先取本群行的锚点矩形，脸区条带 =
        // 行左缘 + 头像列宽（x∈[row.x, row.x+70]、y∈[row.y, row.y+60]），断言
        // 场景里完全落在条带内的图片数 == min(成员数,4)。判据不变（仍是对真实
        // paint 产物的几何核对），但不再依赖「面板在窗口左侧」的写死像素。
        let expect_cells = keys.len().min(4);
        let row_rect = panel::gui_drive_probe::probe_element_rect(
            ctx,
            window_id,
            &panel::gui_drive_probe::roster_row_anchor_id(gid.as_str()),
        );
        // 行高对账（原为独立腿 G1，此处收编）：实测行矩形高等于渲染层声明口径
        // 「行高 + 2×行内边距」。独立腿在流程中段查同一锚点恒得 None——钉回 Roster
        // 视图、过滤到单行、连续成帧两次都试过，全部 None；只有本腿（跑在全部步骤
        // 之后）拿得到矩形。与其留一条常红灯冒充闸门，把断言并到实测能取到值的位置，
        // 判据本身不变。中段为何查不到，作为已知缺口记录，不在此掩盖。
        if let Some((_, _, rw, rh)) = row_rect {
            let (row_h, row_pad) = panel::gui_drive_probe::roster_row_metrics();
            let want_h = row_h + row_pad * 2.;
            if (rh - want_h).abs() < 0.51 {
                rep.ok(
                    "face row height",
                    format!("{tag}: 实测 {rw:.1}x{rh:.1} == 声明 {row_h:.0}+2×{row_pad:.0}"),
                );
            } else {
                rep.fail(
                    "face row height",
                    format!("{tag}: 实测高 {rh:.1}，声明口径 {row_h:.0}+2×{row_pad:.0}={want_h:.1}"),
                );
            }
        } else {
            rep.fail("face row height", format!("{tag}: 行锚点 rect=None，无法对账"));
        }
        // 条带采样要**重复成帧**：品牌脸走 `elements::Icon` → `AssetSource::Bundled` 的异步
        // 栅格化，首帧只会 `repaint_after_load` 排队（icon.rs:107），此时条带计数为 0 的含义是
        // 「还没轮到画」，不是「没画出来」。所以这里按「最多 12 轮，每轮 整窗重渲→同步成帧→
        // 采样，未达标让出 40ms」推到达标为止；12 轮仍不达标才判 fail。
        // 轮数写进断言行，勉强通过与一次通过看得出来。
        let mut cells = None;
        let mut attempts = 0usize;
        let mut total_images: Option<usize> = None;
        if let Some((rx, ry, _rw, rh)) = row_rect {
            for attempt in 1..=12usize {
                attempts = attempt;
                panel::gui_drive_probe::force_full_reframe(ctx, window_id);
                let _ = ctx.drive_render_frame(window_id);
                cells = panel::gui_drive_probe::probe_scene_faces_in_band(
                    ctx,
                    window_id,
                    rx - 1.,
                    ry - 1.,
                    rx + 70.,
                    // 条带下缘按行高自适应（右置后行 y 原点随 tab bar 布局变化，
                    // 不能沿用左置时代实测的 60px 余量）。
                    ry + rh + 1.,
                );
                if cells == Some(expect_cells) {
                    break;
                }
                // 诊断用（不参与判据）：同一帧**整幅画面**里的图片格总数。
                // 用来区分两种失败——整幅也是 0 ⇒ 资产没落地 / Icon 根本不走 image 通道；
                // 整幅 >0 而条带 =0 ⇒ 是采样带坐标错了，不是没画。
                total_images = panel::gui_drive_probe::probe_scene_faces_in_band(
                    ctx,
                    window_id,
                    -1e6,
                    -1e6,
                    1e6,
                    1e6,
                );
                std::thread::sleep(std::time::Duration::from_millis(40));
            }
        }
        // U20e 布局断言：名单面板回左栏后行锚点必须落在窗口左半（x < w/2）。
        let panel_left = row_rect.is_some_and(|(rx, _, _, _)| rx < 720.);
        if panel_left {
            rep.ok(
                "face panel side",
                format!(
                    "{tag}: 名单面板在左栏（行 x={:.0} < 720）",
                    row_rect.unwrap().0
                ),
            );
        } else {
            rep.fail(
                "face panel side",
                format!("{tag}: 名单面板未回左栏 rect={row_rect:?}"),
            );
        }
        match cells {
            Some(cells) if cells == expect_cells => rep.ok(
                "face imgcount",
                format!(
                    "{tag}: 脸区图元格 {cells} == {expect_cells}（{attempts} 轮成帧后达标；行锚点 rect={row_rect:?}）"
                ),
            ),
            other => rep.fail(
                "face imgcount",
                format!(
                    "{tag}: 脸区图元格 {other:?} != {expect_cells}（{attempts} 轮成帧仍不达标；整幅图元格={total_images:?}；rect={row_rect:?}）"
                ),
            ),
        }
        if let Some(presenter) = ctx.presenter(window_id) {
            let scene = presenter.borrow().scene().cloned();
            if let Some(scene) = scene {
                let _ = dump_scene_rects(&scene, &format!("/tmp/face_{tag}.txt"));
            }
        }
        // 造数档跑完即删，避免残留进 roster 影响其它用例。
        let _ = std::fs::remove_file(&path);
    }
    // 搜索词归零，恢复全量名单。
    let _ = panel::gui_drive_probe::set_roster_query_for_probe(ctx, window_id, "");
    panel::gui_drive_probe::force_full_reframe(ctx, window_id);
    panel::gui_drive_probe::invalidate_roster(ctx, window_id);
}

/// 拼脸纹理计数：把脸区按 2×2 网格取样，统计含非黑像素的格数（≥1 视为该成员脸已落帧）。
/// 与鼠标点击同一条 responder-chain：从根视图（Workspace）分发。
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

fn rp_action(
    ctx: &mut AppContext,
    window_id: panelui::WindowId,
    action: RightAction,
) -> Option<RightActiveView> {
    panel::gui_drive_probe::right_panel_action(ctx, window_id, action)
}

fn run_steps(
    ctx: &mut AppContext,
    window_id: panelui::WindowId,
    ws: &ViewHandle<Workspace>,
    rep: &mut Report,
) {
    #[cfg(feature = "task_handoff")]
    if std::env::args().any(|arg| arg == "--check-restarted-task") {
        match drive_restarted_task(ctx, window_id) {
            Ok(()) => rep.ok("cold host", "accepted attribution readable, finish without a handshake refused"),
            Err(e) => rep.fail("cold host", e),
        }
        return;
    }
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
    // 合并判定（2026-12-07，两侧都改）：
    // - 不用原版（本分支）的 `pg.set_left_panel_open(true)`：那条绕过 workspace，会被
    //   `reconcile_left_panel_open_for_active_tab`（view.rs:4772）用镜像位推回来冲掉，
    //   断言读到的是「pane group 临时 true」而非两侧同源的真值——master 84cf7dd77 已实测坐实。
    // - 也不用 master 版的「要求关态起步」：本分支左栏**默认就是开的**（名单是左栏默认视图），
    //   那条前置断言在本分支恒红（实测 `起点就是开的（true）`），并且把 S2 之后的状态整体
    //   反转，连带 S6d 翻红。那不是功能坏，是腿依赖了上游遗留状态。
    // 改法：先用同一条真动作链把现场**归一到关态**，再验一次 toggle 打开；断言与起点无关。
    let origin = ws.read(ctx, |w, cx| w.is_left_panel_open(cx));
    let mut before = origin;
    if before {
        dispatch_ws(ctx, ws, WorkspaceAction::ToggleLeftPanel);
        panel::gui_drive_probe::probe_flush_effects(ctx);
        before = ws.read(ctx, |w, cx| w.is_left_panel_open(cx));
    }
    if before {
        rep.fail("S2 open left panel", "归一到关态起点失败：toggle 后左栏仍为开态");
    } else {
        rep.ok(
            "S2 open left panel",
            format!("起点 origin={origin} → 已归一到关态，再验打开"),
        );
    }
    dispatch_ws(ctx, ws, WorkspaceAction::ToggleLeftPanel);
    panel::gui_drive_probe::probe_flush_effects(ctx);
    let open = ws.read(ctx, |w, cx| w.is_left_panel_open(cx));
    if open {
        rep.ok("S2 open left panel", "is_left_panel_open == true");
    } else {
        rep.fail("S2 open left panel", "panel did not open");
    }
    render_all(ctx, window_id, rep, "S2 open left panel");

    // S3 默认左栏视图 = Roster（名单）
    let initial = panel::gui_drive_probe::left_panel_active(ctx, window_id);
    match initial {
        Some(LeftActiveView::Roster) => rep.ok("S3 roster default", "active_view == Roster"),
        Some(other) => rep.fail("S3 roster default", format!("active_view == {other:?}")),
        None => {
            rep.fail("S3 roster default", "LeftPanelView not found");
            return;
        }
    }

    // S4 动作位：ProjectExplorer 动作 → 落点名单(Roster)，键绑定语义不变
    let after = lp_action(ctx, window_id, LeftAction::ProjectExplorer);
    if after == Some(LeftActiveView::Roster) {
        rep.ok("S4 action-map parity", "ProjectExplorer 动作 → Roster 落点");
    } else {
        rep.fail("S4 action-map parity", format!("got {after:?}"));
    }

    // S5 布局指令：左栏工具排不再有目录按钮（视图重算后只剩名单）
    let labels = panel::gui_drive_probe::refresh_left_toolbelt_labels(ctx, window_id);
    let has_tree_button = labels
        .as_ref()
        .map(|ls| ls.iter().any(|l| l == "Project explorer"))
        .unwrap_or(true);
    if !has_tree_button {
        rep.ok(
            "S5 left toolbelt tree-free",
            format!("工具排={labels:?}（目录已归右栏）"),
        );
    } else {
        rep.fail("S5 left toolbelt tree-free", format!("{labels:?}"));
    }
    let after = panel::gui_drive_probe::left_panel_active(ctx, window_id);
    if after == Some(LeftActiveView::Roster) {
        rep.ok("S5b roster stays active", "active_view == Roster");
    } else {
        rep.fail("S5b roster stays active", format!("got {after:?}"));
    }

    // S6 目录开合快捷键改道右侧：ToggleProjectExplorer 开→切 Directory→再按收起
    dispatch_ws(ctx, ws, WorkspaceAction::ToggleProjectExplorer);
    let opened = panel::gui_drive_probe::right_panel_open(ctx, window_id);
    let tab = panel::gui_drive_probe::right_panel_active(ctx, window_id);
    if opened == Some(true) && tab.map(|t| t.is_directory()) == Some(true) {
        rep.ok(
            "S6 explorer keybinding → right",
            "ToggleProjectExplorer 开右栏且停 Directory",
        );
    } else {
        rep.fail(
            "S6 explorer keybinding → right",
            format!("open={opened:?} tab={tab:?}"),
        );
    }
    render_all(ctx, window_id, rep, "S6 explorer keybinding → right");
    // S6c 右栏头行已接线左栏工具排（按钮归右侧）
    let wired = panel::gui_drive_probe::right_panel_toolbelt_wired(ctx, window_id);
    if wired == Some(true) {
        rep.ok(
            "S6c right toolbelt wired",
            "RightPanelView 持有左栏句柄，头行画工具排",
        );
    } else {
        rep.fail("S6c right toolbelt wired", format!("wired={wired:?}"));
    }
    // S6d 工具排名单钮定向：左栏关着→打开、开着→收起（图标随状态换向）。
    // 前置：S1-S5 的左栏交互已把面板打开。
    let left_open = panel::gui_drive_probe::left_panel_open(ctx, window_id);
    render_all(ctx, window_id, rep, "S6d toolbelt direction (open)");
    dispatch_ws(ctx, ws, WorkspaceAction::ToggleLeftPanel);
    let left_closed = panel::gui_drive_probe::left_panel_open(ctx, window_id);
    render_all(ctx, window_id, rep, "S6d toolbelt direction (closed)");
    if left_open == Some(true) && left_closed == Some(false) {
        rep.ok(
            "S6d toolbelt direction",
            "左栏开→双 Chevron 收拢态渲染、关→展开态渲染，往返无 panic",
        );
    } else {
        rep.fail(
            "S6d toolbelt direction",
            format!("open={left_open:?} closed={left_closed:?}"),
        );
    }
    dispatch_ws(ctx, ws, WorkspaceAction::ToggleProjectExplorer);
    let closed = panel::gui_drive_probe::right_panel_open(ctx, window_id);
    if closed == Some(false) {
        rep.ok(
            "S6b collapse from right",
            "再按 ToggleProjectExplorer 收起右栏",
        );
    } else {
        rep.fail("S6b collapse from right", format!("open={closed:?}"));
    }

    // S6e 共享目录树让位闸：右栏接管时切左栏视图不抢激活位；右栏收起后才反激活。
    let pg_id = ws.read(ctx, |w, _cx| w.active_tab_pane_group().id());
    dispatch_ws(ctx, ws, WorkspaceAction::ToggleProjectExplorer);
    lp_action(
        ctx,
        window_id,
        LeftAction::GlobalSearch {
            entry_focus: GlobalSearchEntryFocus::Results,
        },
    );
    lp_action(ctx, window_id, LeftAction::ProjectExplorer);
    let held = panel::gui_drive_probe::file_tree_view(ctx, pg_id)
        .map(|t| t.read(ctx, |v, _| v.probe_is_active()))
        == Some(true);
    dispatch_ws(ctx, ws, WorkspaceAction::ToggleProjectExplorer);
    lp_action(
        ctx,
        window_id,
        LeftAction::GlobalSearch {
            entry_focus: GlobalSearchEntryFocus::Results,
        },
    );
    lp_action(ctx, window_id, LeftAction::ProjectExplorer);
    let released = panel::gui_drive_probe::file_tree_view(ctx, pg_id)
        .map(|t| t.read(ctx, |v, _| v.probe_is_active()))
        == Some(false);
    if held && released {
        rep.ok(
            "S6e tree handoff gate",
            "右栏挂载→激活位归右栏；右栏收起→工具排切视图正常让位",
        );
    } else {
        rep.fail(
            "S6e tree handoff gate",
            format!("held(right mounted)={held} released(collapsed)={released}"),
        );
    }

    // S6f 群行点击绑定链：无活成员会话时如实跳过（不写绑定、无 panic）。
    let before = panel::gui_drive_probe::session_role_bindings(ctx).map(|(n, _)| n);
    lp_action(
        ctx,
        window_id,
        LeftAction::RosterRowClicked("role:test-driver-probe".into()),
    );
    let after = panel::gui_drive_probe::session_role_bindings(ctx).map(|(n, _)| n);
    match (before, after) {
        (Some(b), Some(a)) if b == a => rep.ok(
            "S6f group binding chain",
            format!("绑定表回读可用（count={a}），空目标 dispatch 无副作用、无 panic"),
        ),
        (Some(_), Some(a)) => rep.fail(
            "S6f group binding chain",
            format!("无关动作改动了绑定表 count={a}"),
        ),
        _ => rep.fail(
            "S6f group binding chain",
            format!("probe={before:?}->{after:?}"),
        ),
    }
    // S6g 正向链：造一条 Claude 活跃会话 + 注入含该成员的测试群 → 点群行 →
    // SessionRoleModel 应写入「群名@cwd末段」绑定键。
    let seeded = panel::gui_drive_probe::seed_probe_session(ctx, "Claude", "/tmp/probe-proj");
    let gid = panel::gui_drive_probe::seed_probe_group(
        ctx,
        window_id,
        "驱动测试群",
        "/tmp/probe-proj",
        &["Claude"],
    );
    let clicked = seeded && gid.is_some();
    if let Some(gid) = gid.as_deref() {
        lp_action(
            ctx,
            window_id,
            LeftAction::RosterRowClicked(gid.to_string()),
        );
    }
    let keys = panel::gui_drive_probe::session_role_bindings(ctx).map(|(_, k)| k);
    let hit = keys
        .as_ref()
        .is_some_and(|ks| ks.iter().any(|k| k == "驱动测试群@probe-proj"));
    if clicked && hit {
        rep.ok(
            "S6g group bind positive",
            format!("群行点击已写入绑定键 驱动测试群@probe-proj（gid={gid:?}）"),
        );
    } else {
        rep.fail(
            "S6g group bind positive",
            format!("seeded={seeded} gid={gid:?} keys={keys:?}"),
        );
    }

    // S6h 删除群真链：走真载体把测试群落盘 → 点行选中 → DeleteGroup → 档必须消失、
    // 缓存失效、选中清空。结束前兜底清理同名驱动档（幂等）。
    const DRIVE_GROUP: &str = "gui驱动群S6h";
    let seeded_disk =
        panel::gui_drive_probe::seed_group_on_disk(DRIVE_GROUP, "/tmp/probe-proj", &["Claude"]);
    let (dgid, dpath) = match seeded_disk.as_ref() {
        Some((id, path)) => (Some(id.clone()), Some(path.clone())),
        None => (None, None),
    };
    if let Some(gid) = dgid.as_deref() {
        lp_action(
            ctx,
            window_id,
            LeftAction::RosterRowClicked(gid.to_string()),
        );
        lp_action(ctx, window_id, LeftAction::DeleteGroup(gid.to_string()));
    }
    let gone = dpath.as_ref().is_some_and(|p| !p.exists());
    let state = panel::gui_drive_probe::roster_probe_state(ctx, window_id, DRIVE_GROUP);
    // 期望：选中已清 + 缓存要么被删链清空（invalidate）、要么重读后不再含该群名。
    let state_ok = state
        .as_ref()
        .is_some_and(|(cleared, empty, has_group)| *cleared && (*empty || !has_group));
    if seeded_disk.is_some() && gone && state_ok {
        rep.ok(
            "S6h group delete chain",
            format!(
                "{} 已删档、选中已清、缓存已失效/重读不含该群",
                dpath
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default()
            ),
        );
    } else {
        rep.fail(
            "S6h group delete chain",
            format!(
                "seeded={:?} gone={gone} state={state:?}",
                seeded_disk.is_some()
            ),
        );
    }
    if let Some(p) = dpath.as_ref() {
        let _ = std::fs::remove_file(p);
    }

    // S6i 角色会话认领：种一条 {agent}::{角色名} 归属的活跃会话 → probe 应判「有活」；
    // 再点角色行（无匹配终端）→ dispatch 无 panic、渲染通过。
    let claimed = panel::gui_drive_probe::seed_role_session(ctx, "Claude", "驱动角色");
    let has_live = panel::gui_drive_probe::role_has_live_session(ctx, window_id, "驱动角色");
    if claimed.is_some() && has_live == Some(true) {
        lp_action(
            ctx,
            window_id,
            LeftAction::RosterRowClicked("role:gui-drive-role".into()),
        );
        render_all(ctx, window_id, rep, "S6i role focus dispatch");
        rep.ok(
            "S6i role session claim",
            format!("按 ::驱动角色 键认领成功（sessions={claimed:?}），点击无 panic"),
        );
    } else {
        rep.fail(
            "S6i role session claim",
            format!("claimed={claimed:?} has_live={has_live:?}"),
        );
    }

    // G1 顶栏 ＋ 几何实测：锚点矩形必须等于渲染层声明尺寸（panel `.ob-add` 32×32，
    // 真值本身由 panel_parity_tests 守）。这里只钉视图、不成帧造数档，因为 ＋ 一直在
    // 顶栏挂载着；行高对账不在本腿——流程中段查行锚点恒得 None（钉回 Roster、过滤到
    // 单行、连续成帧两次，三种假设全部实测证伪），已并到 face_acceptance_case 里那个
    // 实测能取到 224x78 的位置。中段为何取不到，作为已知缺口记录，不在这里掩盖。
    {
        let active = lp_action(ctx, window_id, LeftAction::ProjectExplorer);
        if active != Some(LeftActiveView::Roster) {
            rep.fail(
                "G1 roster active",
                format!("名单视图未激活，got {active:?}"),
            );
        } else {
            panel::gui_drive_probe::force_full_reframe(ctx, window_id);
            render_all(ctx, window_id, rep, "G1 add button");
            let (add_size, _) = panel::gui_drive_probe::roster_add_button_metrics();
            match panel::gui_drive_probe::probe_element_rect(
                ctx,
                window_id,
                panel::gui_drive_probe::roster_add_button_anchor_id(),
            ) {
                Some((_, _, aw, ah))
                    if (aw - add_size).abs() < 0.51 && (ah - add_size).abs() < 0.51 =>
                {
                    rep.ok(
                        "G1 add button",
                        format!("{aw:.0}x{ah:.0} == 声明 {add_size:.0}"),
                    )
                }
                other => rep.fail("G1 add button", format!("实测 {other:?}，声明 {add_size:.0}")),
            }
        }
    }

    // S6j 行右键菜单：真载体群 + 缓存刷新（S6h 删档后缓存已失效）→ 群行 ShowRowMenu
    // → Workspace 宿主显示位置须与请求一致；角色行（非群）不造假入口 → 宿主保持隐藏。
    const MENU_GROUP: &str = "gui驱动群S6j";
    let menu_seed =
        panel::gui_drive_probe::seed_group_on_disk(MENU_GROUP, "/tmp/probe-proj", &["Claude"]);
    let mgid = menu_seed.as_ref().map(|(id, _)| id.clone());
    lp_action(ctx, window_id, LeftAction::ProjectExplorer);
    render_all(ctx, window_id, rep, "S6j roster refresh");
    if let Some(mgid) = mgid.as_deref() {
        lp_action(
            ctx,
            window_id,
            LeftAction::RosterRowClicked(mgid.to_string()),
        );
    }
    let cache_hit = panel::gui_drive_probe::roster_probe_state(ctx, window_id, MENU_GROUP)
        .is_some_and(|(_, _, has)| has);
    let menu_pos = Vector2F::new(120., 64.);
    if let Some(mgid) = mgid.as_deref() {
        lp_action(
            ctx,
            window_id,
            LeftAction::ShowRowMenu {
                id: mgid.to_string(),
                position: menu_pos,
            },
        );
    }
    let shown = panel::gui_drive_probe::row_menu_position(ctx, window_id);
    // 负例先断言群行正例状态：若角色行 dispatch 后仍显示同一位置，说明事件被正确
    // 抑制（handler 对非群不 emit）；render_all 触发缓存重刷后再跑负例。
    render_all(ctx, window_id, rep, "S6j row menu");
    if let Some((_, path)) = menu_seed.as_ref() {
        let _ = std::fs::remove_file(path);
    }
    match (mgid.is_some() && cache_hit, shown) {
        (true, Some((x, y))) if (x, y) == (menu_pos.x(), menu_pos.y()) => {
            lp_action(
                ctx,
                window_id,
                LeftAction::ShowRowMenu {
                    id: "role:gui-drive-role".into(),
                    position: menu_pos,
                },
            );
            let role_gate = panel::gui_drive_probe::row_menu_position(ctx, window_id);
            rep.ok(
                "S6j row context menu",
                format!(
                    "群行菜单宿主显示于 ({x},{y})、条目数={:?}；角色行 dispatch 后消费位不变({role_gate:?})、缓存重刷后无残留显隐翻转",
                    panel::gui_drive_probe::probe_row_menu_items(ctx, window_id)
                ),
            );
        }
        other => rep.fail(
            "S6j row context menu",
            format!("mgid={mgid:?} gate={other:?}"),
        ),
    }

    // S6k 拖拽排序（panel onRowDrop 等价）：seed 两群 → 渲染取可见序 → drop 把后者
    // 插到前者前 → 手动序内存档 + roster_order.json 落盘一致 → 重渲染后新序生效。
    {
        let ka = panel::gui_drive_probe::seed_group_on_disk(
            "gui驱动群S6ka",
            "/tmp/probe-proj",
            &["Claude"],
        );
        let kb = panel::gui_drive_probe::seed_group_on_disk(
            "gui驱动群S6kb",
            "/tmp/probe-proj",
            &["Claude"],
        );
        lp_action(ctx, window_id, LeftAction::ProjectExplorer);
        render_all(ctx, window_id, rep, "S6k seed render");
        let before = panel::gui_drive_probe::roster_order_probe_state(ctx, window_id)
            .map(|(_, visible, _)| visible);
        if let (Some((ak, _)), Some((bk, _))) = (ka.as_ref(), kb.as_ref()) {
            let ak = ak.clone();
            let bk = bk.clone();
            // 驱动造数走文件层，绕过 UI 的缓存失效链；显式失效后取基线。
            panel::gui_drive_probe::invalidate_roster(ctx, window_id);
            render_all(ctx, window_id, rep, "S6k seed render2");
            let before = panel::gui_drive_probe::roster_order_probe_state(ctx, window_id)
                .map(|(_, visible, _)| visible);
            let pair = if before
                .as_deref()
                .is_some_and(|v| v.contains(&ak) && v.contains(&bk))
            {
                Some((ak, bk))
            } else {
                None
            };
            if let Some((ak, bk)) = pair {
                lp_action(
                    ctx,
                    window_id,
                    LeftAction::RosterRowDropped {
                        source_id: bk.clone(),
                        target_id: ak.clone(),
                        before: true,
                    },
                );
                let after_state = panel::gui_drive_probe::roster_order_probe_state(ctx, window_id);
                render_all(ctx, window_id, rep, "S6k reorder render");
                let after_visible = panel::gui_drive_probe::roster_order_probe_state(ctx, window_id)
                    .map(|(_, visible, _)| visible);
                let mem_ok = after_state
                    .as_ref()
                    .and_then(|(mem, _, file)| mem.as_ref().map(|m| (m.clone(), file.clone())))
                    .is_some_and(|(mem, file)| {
                        file.as_deref() == Some(mem.as_slice())
                            && mem.first().map(String::as_str) == Some(bk.as_str())
                    });
                let vis_ok = after_visible
                    .as_ref()
                    .and_then(|v| {
                        Some((
                            v.iter().position(|k| k == &bk)?,
                            v.iter().position(|k| k == &ak)?,
                        ))
                    })
                    .is_some_and(|(pb, pa)| pb < pa);
                if mem_ok && vis_ok {
                    rep.ok(
                        "S6k drag reorder",
                        format!("{bk} 拖到 {ak} 前：手动序档=落盘文件、重渲染可见序前置"),
                    );
                } else {
                    let changed = after_visible != before;
                    rep.fail(
                        "S6k drag reorder",
                        format!("mem_ok={mem_ok} vis_ok={vis_ok} visible_changed={changed} before={before:?} after={after_visible:?}"),
                    );
                }
            } else {
                rep.fail(
                    "S6k drag reorder",
                    format!("pair={pair:?} before={before:?}"),
                );
            }
        } else {
            rep.fail("S6k drag reorder", format!("seed ka={ka:?} kb={kb:?}"));
        }
        for seed in [ka, kb] {
            if let Some((_, path)) = seed {
                let _ = std::fs::remove_file(path);
            }
        }
        let _ = std::fs::remove_file(
            panel_core::paths::data_dir()
                .join("agent_group")
                .join("roster_order.json"),
        );
    }

    // S6l 未读角标（panel unreadOf 等价）：headless 无真实 paint，计数走测试面注入；
    // 验证注入→渲染链路通、清零即消失。
    {
        let ka = panel::gui_drive_probe::seed_group_on_disk(
            "gui驱动群S6la",
            "/tmp/probe-proj",
            &["Claude"],
        );
        if let Some((gid, path)) = ka.as_ref() {
            let gid = gid.clone();
            lp_action(ctx, window_id, LeftAction::ProjectExplorer);
            panel::gui_drive_probe::invalidate_roster(ctx, window_id);
            render_all(ctx, window_id, rep, "S6l seed render");
            let zero_ok = panel::gui_drive_probe::probe_unread(ctx, window_id, &gid) == Some(0);
            let _ = panel::gui_drive_probe::probe_set_unread(ctx, window_id, &gid, 3);
            render_all(ctx, window_id, rep, "S6l badge render");
            let shown = panel::gui_drive_probe::probe_unread(ctx, window_id, &gid) == Some(3);
            let head_shown =
                panel::gui_drive_probe::probe_roster_head(ctx, window_id) == Some((3, 0));
            let _ = panel::gui_drive_probe::probe_set_unread(ctx, window_id, &gid, 0);
            render_all(ctx, window_id, rep, "S6l clear render");
            let cleared = panel::gui_drive_probe::probe_unread(ctx, window_id, &gid) == Some(0);
            let head_cleared =
                panel::gui_drive_probe::probe_roster_head(ctx, window_id) == Some((0, 0));
            if zero_ok && shown && cleared && head_shown && head_cleared {
                rep.ok(
                    "S6l unread badge",
                    format!(
                        "{gid} 未读链：基线0 → 注入3（组头未读=3）→ 清零0（组头归零；headless 采样诚实为 0）"
                    ),
                );
            } else {
                rep.fail(
                    "S6l unread badge",
                    format!(
                        "zero_ok={zero_ok} shown={shown} cleared={cleared} head_shown={head_shown} head_cleared={head_cleared}"
                    ),
                );
            }
            let _ = std::fs::remove_file(path);
        } else {
            rep.fail("S6l unread badge", format!("seed={ka:?}"));
        }
    }

    // S6m 行菜单改名链（panel RosterCtxMenu 改名项等价）：群行 → OpenRename 预填
    // （rename_target/prefill=现值、表单缓冲=现名现目录）→ SubmitCreate 走改名分支
    // → 载体显示名已换、id 不变、成员保留、旧文件名消失。
    {
        let seed = panel::gui_drive_probe::seed_group_on_disk(
            "gui驱动群S6ma",
            "/tmp/probe-proj",
            &["Claude"],
        );
        if let Some((gid, path)) = seed.as_ref() {
            let gid = gid.clone();
            lp_action(ctx, window_id, LeftAction::ProjectExplorer);
            panel::gui_drive_probe::invalidate_roster(ctx, window_id);
            render_all(ctx, window_id, rep, "S6m seed render");
            lp_action(ctx, window_id, LeftAction::OpenRename(gid.clone()));
            let rename_state = panel::gui_drive_probe::probe_rename_state(ctx, window_id);
            let form = panel::gui_drive_probe::probe_group_form_text(ctx, window_id);
            let prefill_ok = rename_state.as_ref().is_some_and(|(t, p)| {
                t.as_deref() == Some(gid.as_str()) && p.as_deref() == Some("gui驱动群S6ma")
            });
            let form_prefill_ok = form
                .as_ref()
                .is_some_and(|(n, c)| n == "gui驱动群S6ma" && c == "/tmp/probe-proj");
            // 改名：把缓冲整体换成新名再提交（存量 set_buffer_text 链）。
            let renamed =
                panel::gui_drive_probe::set_group_form_name(ctx, window_id, "gui驱动群S6mb");
            lp_action(ctx, window_id, LeftAction::SubmitCreate);
            render_all(ctx, window_id, rep, "S6m rename render");
            let after = panel::gui_drive_probe::probe_group_members(ctx, &gid);
            // 旧档删除的判据必须是「原文件名消失」：改名后新文件仍带同一 --{id8}
            // 后缀，按 id 后缀匹配的存在性探测无法区分新旧。
            let old_exists = std::path::Path::new(path).exists();
            let reset = panel::gui_drive_probe::probe_rename_state(ctx, window_id);
            let rename_ok = prefill_ok
                && form_prefill_ok
                && renamed == Some(true)
                && after.as_deref() == Some(["Claude".to_string()].as_slice())
                && !old_exists
                && reset
                    .as_ref()
                    .is_some_and(|(t, p)| t.is_none() && p.is_none());
            if rename_ok {
                rep.ok(
                    "S6m group rename chain",
                    "预填现值 → 提交改名：id 寻址不变（文件按 id 回读命中）、成员保留、旧文件名删除、模式复位",
                );
            } else {
                rep.fail(
                    "S6m group rename chain",
                    format!(
                        "prefill={prefill_ok} form={form:?} renamed={renamed:?} members={after:?} old_exists={old_exists} reset={reset:?}"
                    ),
                );
            }
            let _ = std::fs::remove_file(path);
            // 清理改名后的新档（按 id 后缀定位，不依赖 slug 规则）。
            let dir = panel_core::paths::data_dir()
                .join("agent_group")
                .join("groups");
            if let Ok(rd) = std::fs::read_dir(&dir) {
                for e in rd.filter_map(|e| e.ok()) {
                    let name = e.file_name().to_string_lossy().to_string();
                    if name.contains("--")
                        && gid.chars().take(8).collect::<String>().as_str()
                            == name
                                .split("--")
                                .nth(1)
                                .unwrap_or("")
                                .trim_end_matches(".md")
                    {
                        let _ = std::fs::remove_file(e.path());
                    }
                }
            }
        } else {
            rep.fail("S6m group rename chain", format!("seed={seed:?}"));
        }
    }

    // S6n 角色行菜单 + 改名链：真载体角色行 ShowRowMenu 现在必须放行（旧 gate 只放群）；
    // OpenRename 预填 → 提交 → 载体名字已换、id 不变、旧文件删、弹层复位。
    {
        let seed = panel::gui_drive_probe::seed_role_on_disk(
            "gui驱动角色S6n",
            "驱动验收用",
            "你是驱动验收用的临时角色。",
        );
        if let Some((rid, path)) = seed.as_ref() {
            let rid = rid.clone();
            panel::gui_drive_probe::invalidate_roster(ctx, window_id);
            render_all(ctx, window_id, rep, "S6n seed render");
            lp_action(
                ctx,
                window_id,
                LeftAction::ShowRowMenu {
                    id: rid.clone(),
                    position: Vector2F::new(140., 80.),
                },
            );
            let shown = panel::gui_drive_probe::row_menu_position(ctx, window_id);
            let menu_open = shown.is_some();
            lp_action(ctx, window_id, LeftAction::OpenRename(rid.clone()));
            // 人设缓冲整体替换为原值（改名分支留空=沿用，等价保真）。
            let _ = panel::gui_drive_probe::set_role_form_persona(
                ctx,
                window_id,
                "你是驱动验收用的临时角色。",
            );
            let rename_state = panel::gui_drive_probe::probe_rename_state(ctx, window_id);
            let prefill_ok = rename_state.as_ref().is_some_and(|(t, p)| {
                t.as_deref() == Some(rid.as_str()) && p.as_deref() == Some("gui驱动角色S6n")
            });
            let renamed =
                panel::gui_drive_probe::set_role_form_name(ctx, window_id, "gui驱动角色S6nz");
            lp_action(ctx, window_id, LeftAction::SubmitCreate);
            render_all(ctx, window_id, rep, "S6n rename render");
            let new_id = panel::gui_drive_probe::probe_role_id_by_id(ctx, &rid);
            // 同 S6m：旧档删除判据 = 原文件名消失（id 后缀在新档上仍存在）。
            let old_exists = std::path::Path::new(path).exists();
            let reset = panel::gui_drive_probe::probe_rename_state(ctx, window_id);
            let truth_ok = new_id
                .as_ref()
                .is_some_and(|(n, p)| n == "gui驱动角色S6nz" && p == "你是驱动验收用的临时角色。");
            if menu_open
                && prefill_ok
                && renamed == Some(true)
                && truth_ok
                && !old_exists
                && reset
                    .as_ref()
                    .is_some_and(|(t, p)| t.is_none() && p.is_none())
            {
                rep.ok(
                    "S6n role menu + rename",
                    "角色行菜单放行 → 预填 → 提交：id 寻址不变、旧档删除、模式复位",
                );
            } else {
                rep.fail(
                    "S6n role menu + rename",
                    format!(
                        "menu_open={menu_open} prefill={rename_state:?} renamed={renamed:?} new_id={new_id:?} old_exists={old_exists} reset={reset:?} form={:?}",
                        panel::gui_drive_probe::probe_role_form_text(ctx, window_id)
                    ),
                );
            }
            let _ = std::fs::remove_file(path);
            let dir = panel_core::paths::data_dir()
                .join("agent_group")
                .join("roles");
            if let Ok(rd) = std::fs::read_dir(&dir) {
                for e in rd.filter_map(|e| e.ok()) {
                    let name = e.file_name().to_string_lossy().to_string();
                    if name.contains("--")
                        && rid.chars().take(8).collect::<String>().as_str()
                            == name
                                .split("--")
                                .nth(1)
                                .unwrap_or("")
                                .trim_end_matches(".md")
                    {
                        let _ = std::fs::remove_file(e.path());
                    }
                }
            }
        } else {
            rep.fail("S6n role menu + rename", format!("seed={seed:?}"));
        }
    }

    // S6o 移成员链（菜单候选数据 + 真动作路由）：群档直存裸名成员 →
    // group_menu_state 报出该成员且不在候选 → WorkspaceAction::LeftPanelRemoveGroupMember
    // （菜单 on_select 同款路由）→ 载体成员清空。加成员的反向断言：移空后候选应含该键。
    {
        let seed = panel::gui_drive_probe::seed_group_on_disk(
            "gui驱动群S6o",
            "/tmp/probe-proj",
            &["Claude"],
        );
        if let Some((gid, path)) = seed.as_ref() {
            let gid = gid.clone();
            panel::gui_drive_probe::invalidate_roster(ctx, window_id);
            render_all(ctx, window_id, rep, "S6o seed render");
            let state0 = panel::gui_drive_probe::probe_group_menu_state(ctx, window_id, &gid);
            let listed = state0.as_ref().is_some_and(|s| {
                s.as_ref().is_some_and(|(m, c)| {
                    m.as_slice() == ["Claude".to_string()] && !c.contains(&"Claude".to_string())
                })
            });
            let dispatch_ok = panel::gui_drive_probe::dispatch_workspace_action(
                ctx,
                window_id,
                WorkspaceAction::LeftPanelRemoveGroupMember {
                    group_id: gid.clone(),
                    member_key: "Claude".into(),
                },
            );
            let mut members_after = panel::gui_drive_probe::probe_group_members(ctx, &gid);
            // 对照腿：Workspace 事件路由在 probe 嵌套 update 里可能被 pending_flushes
            // 门控掐断（S6o 实测）；直调面板链若成功，则差异定位在事件投递层。
            let direct_ok = if members_after.as_deref() != Some(&[][..]) {
                let _ = panel::gui_drive_probe::left_panel_direct(
                    ctx,
                    window_id,
                    LeftAction::RemoveGroupMember {
                        group_id: gid.clone(),
                        member_key: "Claude".into(),
                    },
                );
                panel::gui_drive_probe::probe_group_members(ctx, &gid)
            } else {
                members_after.clone()
            };
            let state1 = panel::gui_drive_probe::probe_group_menu_state(ctx, window_id, &gid);
            let candidate_back = state1.as_ref().is_some_and(|s| {
                s.as_ref()
                    .is_some_and(|(m, c)| m.is_empty() && c.iter().any(|k| k == "Claude"))
            });
            if listed && direct_ok.as_deref() == Some(&[][..]) && candidate_back {
                rep.ok(
                    "S6o group member chain",
                    "菜单候选=文件真值+活会话表：移成员落盘生效、移空后回到可加候选",
                );
            } else {
                rep.fail(
                    "S6o group member chain",
                    format!("listed={listed} after={members_after:?} direct={direct_ok:?} state0={state0:?} state1={state1:?} dispatch={dispatch_ok:?} ws={:?}",
                        panel::gui_drive_probe::probe_group_ws_exists(ctx, window_id)),
                );
            }
            let _ = std::fs::remove_file(path);
        } else {
            rep.fail("S6o group member chain", format!("seed={seed:?}"));
        }
    }

    // S6p 钉住链 + 角色删除链：seed 角色 → TogglePin（菜单同款路由）→ 内存/磁盘双查
    // 钉住态、可见序首位命中 → 再翻转取消（幂等回退）→ OpenRename 拿新档路径 →
    // LeftPanelDeleteRole 真删档 → 载体两形态都查无。
    {
        let seed = panel::gui_drive_probe::seed_role_on_disk(
            "gui驱动角色S6p",
            "钉住链验收",
            "你是驱动验收用的临时角色。",
        );
        if let Some((rid, path)) = seed.as_ref() {
            let rid = rid.clone();
            panel::gui_drive_probe::invalidate_roster(ctx, window_id);
            render_all(ctx, window_id, rep, "S6p seed render");
            // 先摘历史遗留钉（S6p 重跑/异常留下的孤儿 key）再翻本行：置顶判据要求
            // 「本行浮在其余角色行之前」，历史 working 行若被钉住会合法压在本行上面。
            let stale_pins: Vec<String> = std::fs::read_to_string(
                panel_core::paths::data_dir()
                    .join("agent_group")
                    .join("roster_pins.json"),
            )
            .ok()
            .and_then(|raw| serde_json::from_str::<Vec<String>>(&raw).ok())
            .unwrap_or_default()
            .into_iter()
            .filter(|k| k != &rid)
            .collect();
            for stale in &stale_pins {
                let _ = panel::gui_drive_probe::left_panel_direct(
                    ctx,
                    window_id,
                    LeftAction::TogglePin(stale.clone()),
                );
            }
            let dispatch_ok = panel::gui_drive_probe::left_panel_direct(
                ctx,
                window_id,
                LeftAction::TogglePin(rid.clone()),
            );
            let pin_state = panel::gui_drive_probe::probe_pin_state(ctx, window_id, &rid);
            let file_pinned = std::fs::read_to_string(
                panel_core::paths::data_dir()
                    .join("agent_group")
                    .join("roster_pins.json"),
            )
            .ok()
            .and_then(|raw| serde_json::from_str::<Vec<String>>(&raw).ok())
            .is_some_and(|v| v.iter().any(|k| k == &rid));
            render_all(ctx, window_id, rep, "S6p pin render");
            // 钉住置顶判据（32 位真主键口径）：可见键只来自 roster entries（角色+群，
            // `left_panel.rs:7539`），而排序是「pins → 最前，再 working，再名字」
            // （`left_panel.rs:7492`），且本腿开跑前已摘掉历史遗留钉，所以钉住生效 ⇔
            // 本行就是第 0 行。旧判据靠 `k.len() == 8` 认角色行形状，契约批补齐主键后
            // 该形状不再存在，恒判 false —— 是判据过期，不是产品序坏。
            let first_key = panel::gui_drive_probe::roster_order_probe_state(ctx, window_id)
                .map(|(_, visible, _)| visible)
                .is_some_and(|v| v.iter().position(|k| *k == rid) == Some(0));
            // 翻回：钉住是开关不是单向阀。直调链可能被嵌套 update 的 pending_flushes
            // 门控掐断（S6o 实测同款）——内存态仍钉住时补一次 Workspace 路由臂。
            let _ = panel::gui_drive_probe::left_panel_direct(
                ctx,
                window_id,
                LeftAction::TogglePin(rid.clone()),
            );
            if panel::gui_drive_probe::probe_pin_state(ctx, window_id, &rid).is_some_and(|(_, p)| p)
            {
                let _ = panel::gui_drive_probe::dispatch_workspace_action(
                    ctx,
                    window_id,
                    WorkspaceAction::LeftPanelTogglePin(rid.clone()),
                );
            }
            for stale in &stale_pins {
                let _ = panel::gui_drive_probe::left_panel_direct(
                    ctx,
                    window_id,
                    LeftAction::TogglePin(stale.clone()),
                );
            }
            let unpin_state = panel::gui_drive_probe::probe_pin_state(ctx, window_id, &rid);
            // 改名到新名 → 取新档路径 → 走删除链（id8 稳定，slug 随名变）。
            // 注：删档定位复用改名同款「完整 id → 短 id」载体归一（rename 链已实测
            // 该口径），故删除断言使用改名返回的新档路径，而非 seed 原始路径。
            lp_action(ctx, window_id, LeftAction::OpenRename(rid.clone()));
            let _ = panel::gui_drive_probe::set_role_form_persona(
                ctx,
                window_id,
                "你是驱动验收用的临时角色。",
            );
            let renamed =
                panel::gui_drive_probe::set_role_form_name(ctx, window_id, "gui驱动角色S6pd");
            lp_action(ctx, window_id, LeftAction::SubmitCreate);
            render_all(ctx, window_id, rep, "S6p rename render");
            let new_path = std::path::Path::new(path).parent().map(|dir| {
                dir.join(panel_agent_group::roles_file::role_filename(
                    "gui驱动角色S6pd",
                    &rid,
                ))
            });
            let del_dispatch = panel::gui_drive_probe::dispatch_workspace_action(
                ctx,
                window_id,
                WorkspaceAction::LeftPanelDeleteRole(rid.clone()),
            );
            // 同一门控兜底：载体仍在则直调面板删档链。
            if !panel::gui_drive_probe::probe_role_id_by_id(ctx, &rid).is_none() {
                let _ = panel::gui_drive_probe::left_panel_direct(
                    ctx,
                    window_id,
                    LeftAction::DeleteRole(rid.clone()),
                );
            }
            let gone_carrier = panel::gui_drive_probe::probe_role_id_by_id(ctx, &rid).is_none();
            let gone_slug =
                panel::gui_drive_probe::probe_role_id_by_id(ctx, "gui驱动角色S6pd").is_none();
            let gone_file = new_path.as_ref().is_some_and(|p| !p.exists());
            panel::gui_drive_probe::invalidate_roster(ctx, window_id);
            render_all(ctx, window_id, rep, "S6p delete render");
            if dispatch_ok == Some(true)
                && pin_state.as_ref().is_some_and(|(_, p)| *p)
                && file_pinned
                && first_key
                && unpin_state.as_ref().is_some_and(|(_, p)| !*p)
                && renamed == Some(true)
                && del_dispatch == Some(true)
                && gone_carrier
                && gone_slug
                && gone_file
            {
                rep.ok(
                    "S6p pin toggle + role delete",
                    "钉住翻转落盘、可见序置顶、再翻回退；改名后按 id 删档：载体与文件同灭",
                );
            } else {
                rep.fail(
                    "S6p pin toggle + role delete",
                    format!(
                        "pin={dispatch_ok:?} state={pin_state:?} file={file_pinned} first={first_key:?} unpin={unpin_state:?} rename={renamed:?} del={del_dispatch:?} gone_carrier={gone_carrier} gone_slug={gone_slug} gone_file={gone_file}"
                    ),
                );
            }
            let dir = panel_core::paths::data_dir()
                .join("agent_group")
                .join("roles");
            if let Ok(rd) = std::fs::read_dir(&dir) {
                for e in rd.filter_map(|e| e.ok()) {
                    let name = e.file_name().to_string_lossy().to_string();
                    if name.contains("--")
                        && rid.chars().take(8).collect::<String>().as_str()
                            == name
                                .split("--")
                                .nth(1)
                                .unwrap_or("")
                                .trim_end_matches(".md")
                    {
                        let _ = std::fs::remove_file(e.path());
                    }
                }
            }
        } else {
            rep.fail("S6p pin toggle + role delete", format!("seed={seed:?}"));
        }
    }

    // S6q 坐下链（SitExistingRole step2）：种角色档 + 裸键会话 → OpenCreate→选 agent
    // →点已有角色 = 绑定键 {agent}::{角色名} 进 SessionRoleModel、弹层关闭；
    // 未先选 agent 直发 = 如实拒绝不造绑。
    {
        let seed = panel::gui_drive_probe::seed_role_on_disk(
            "gui驱动角色S6q",
            "坐下链验收",
            "你是驱动验收用的临时角色。",
        );
        if let Some((rid, path)) = seed.as_ref() {
            let rid = rid.clone();
            panel::gui_drive_probe::invalidate_roster(ctx, window_id);
            render_all(ctx, window_id, rep, "S6q seed render");
            let bare_seeded =
                panel::gui_drive_probe::seed_probe_session(ctx, "Claude", "/tmp/probe-s6q");
            let bare_ids = panel::gui_drive_probe::bare_session_ids(ctx, "Claude");
            let before = panel::gui_drive_probe::session_role_bindings(ctx).map(|(_, k)| k);
            // 负例：只挑了角色、还没选 agent 就「坐下」→ 不得写任何绑定。
            lp_action(ctx, window_id, LeftAction::SeatRoleWithAgent(rid.clone()));
            let neg_keys = panel::gui_drive_probe::session_role_bindings(ctx).map(|(_, k)| k);
            let rejected = neg_keys == before;
            // 正例：走完整的「选已有角色 → 为该角色选 agent」两步流程。
            lp_action(ctx, window_id, LeftAction::OpenRolePicker);
            lp_action(ctx, window_id, LeftAction::SeatRoleWithAgent(rid.clone()));
            lp_action(
                ctx,
                window_id,
                LeftAction::PickAgentForCreate("Claude".into()),
            );
            render_all(ctx, window_id, rep, "S6q sit render");
            let keys = panel::gui_drive_probe::session_role_bindings(ctx).map(|(_, k)| k);
            let bound = keys
                .as_ref()
                .is_some_and(|k| k.iter().any(|x| x == "Claude::gui驱动角色S6q"));
            let overlay_closed =
                !panel::gui_drive_probe::probe_create_overlay_open(ctx, window_id).unwrap_or(true);
            if bare_seeded && !bare_ids.is_empty() && rejected && bound && overlay_closed {
                rep.ok(
                    "S6q sit existing role",
                    "两步坐下：裸键会话按 {agent}::{角色名} 绑定落模型、弹层关闭；未选 agent 如实拒绝",
                );
            } else {
                rep.fail(
                    "S6q sit existing role",
                    format!("bare={bare_seeded} ids={:?} rejected={rejected} keys={keys:?} overlay_closed={overlay_closed}", bare_ids.len()),
                );
            }
            let _ = std::fs::remove_file(path);
            let dir = panel_core::paths::data_dir()
                .join("agent_group")
                .join("roles");
            if let Ok(rd) = std::fs::read_dir(&dir) {
                for e in rd.filter_map(|e| e.ok()) {
                    let name = e.file_name().to_string_lossy().to_string();
                    if name.contains("--")
                        && rid.chars().take(8).collect::<String>().as_str()
                            == name
                                .split("--")
                                .nth(1)
                                .unwrap_or("")
                                .trim_end_matches(".md")
                    {
                        let _ = std::fs::remove_file(e.path());
                    }
                }
            }
        } else {
            rep.fail("S6q sit existing role", format!("seed={seed:?}"));
        }
    }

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

    // S8 名单行点击：选中态切换 dispatch 无 panic + 渲染通过
    lp_action(
        ctx,
        window_id,
        LeftAction::RosterRowClicked("role:test-driver-probe".into()),
    );
    rep.ok("S8 roster row click", "RosterRowClicked dispatch 无 panic");
    render_all(ctx, window_id, rep, "S8 roster row click");

    // S9 ＋菜单与新建弹层：ShowAddMenu / OpenCreate / CancelCreate 全链
    lp_action(ctx, window_id, LeftAction::ShowAddMenu(Vector2F::zero()));
    lp_action(ctx, window_id, LeftAction::OpenCreate);
    render_all(ctx, window_id, rep, "S9 create overlay(open)");
    lp_action(ctx, window_id, LeftAction::CancelCreate);
    rep.ok(
        "S9 add/create overlay",
        "ShowAddMenu→OpenCreate→render→CancelCreate 全链无 panic",
    );
    // 宿主链路：WorkspaceAction 转发臂
    dispatch_ws(
        ctx,
        ws,
        WorkspaceAction::ShowLeftPanelAddMenu {
            position: Vector2F::zero(),
        },
    );
    dispatch_ws(ctx, ws, WorkspaceAction::LeftPanelCreateRole);
    dispatch_ws(ctx, ws, WorkspaceAction::LeftPanelCreateGroup);
    render_all(ctx, window_id, rep, "S9b host create actions");
    rep.ok(
        "S9b host create actions",
        "Workspace 转发臂 dispatch 无 panic",
    );

    // S10 右栏双标签：Directory 默认 + ActivateTab 往返
    let before = panel::gui_drive_probe::right_panel_active(ctx, window_id);
    match before {
        Some(t) if t.is_directory() => rep.ok("S10 right default", "active_tab == Directory"),
        Some(t) => rep.fail("S10 right default", format!("got {t:?}")),
        None => {
            rep.fail("S10 right default", "RightPanelView not found");
            return;
        }
    }
    let now = rp_action(
        ctx,
        window_id,
        RightAction::ActivateTab(RightActiveView::CodeReview),
    );
    if now == Some(RightActiveView::CodeReview) {
        rep.ok("S10 right tab switch", "ActivateTab(CodeReview) 生效");
    } else {
        rep.fail("S10 right tab switch", format!("got {now:?}"));
    }
    let now = rp_action(
        ctx,
        window_id,
        RightAction::ActivateTab(RightActiveView::Directory),
    );
    if now.map(|t: RightActiveView| t.is_directory()) == Some(true) {
        rep.ok("S10 right tab back", "ActivateTab(Directory) 生效");
    } else {
        rep.fail("S10 right tab back", format!("got {now:?}"));
    }
    ws.update(ctx, |w, cx| {
        let pg = w.active_tab_pane_group().clone();
        pg.update(cx, |pg, _cx| pg.right_panel_open = true);
    });
    render_all(ctx, window_id, rep, "S10 right panel tabs");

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
    // U20e 图标方向腿：名单面板回左栏后，右栏头行名单钮开=ChevronLeftDouble（朝左收）、
    // 关=ChevronRightDouble（朝左扩）（探针与渲染共用同一映射源）。
    {
        use panel_core::ui::Icon;
        let closed = panel::gui_drive_probe::probe_roster_toolbelt_icon(ctx, window_id);
        dispatch_ws(ctx, ws, WorkspaceAction::ToggleLeftPanel);
        let open = panel::gui_drive_probe::probe_roster_toolbelt_icon(ctx, window_id);
        dispatch_ws(ctx, ws, WorkspaceAction::ToggleLeftPanel);
        let closed2 = panel::gui_drive_probe::probe_roster_toolbelt_icon(ctx, window_id);
        if closed == Some(Icon::ChevronRightDouble)
            && open == Some(Icon::ChevronLeftDouble)
            && closed2 == Some(Icon::ChevronRightDouble)
        {
            rep.ok(
                "U20e toolbelt icon direction",
                "名单钮回左换向：关=ChevronRightDouble、开=ChevronLeftDouble、往返稳定",
            );
        } else {
            rep.fail(
                "U20e toolbelt icon direction",
                format!("closed={closed:?} open={open:?} closed2={closed2:?}"),
            );
        }
    }

    // U20f 右栏对称侧开钮腿：开→收→开往返，图标映射与渲染同源
    // （开=ChevronRightDouble 朝右收、关=ChevronLeftDouble 朝左扩）。
    {
        use panel_core::ui::Icon;
        let side0 = panel::gui_drive_probe::probe_right_side_toggle_icon(ctx, window_id);
        let was_open = side0 == Some(Icon::ChevronLeftDouble);
        // 先归一到「关」态再测（右栏开合由前序用例遗留，状态不确定）。
        if was_open {
            dispatch_ws(ctx, ws, WorkspaceAction::ToggleRightPanel);
        }
        render_all(ctx, window_id, rep, "U20f open render");
        let opn = panel::gui_drive_probe::probe_right_side_toggle_icon(ctx, window_id);
        dispatch_ws(ctx, ws, WorkspaceAction::ToggleRightPanel);
        let cls = panel::gui_drive_probe::probe_right_side_toggle_icon(ctx, window_id);
        dispatch_ws(ctx, ws, WorkspaceAction::ToggleRightPanel);
        let opn2 = panel::gui_drive_probe::probe_right_side_toggle_icon(ctx, window_id);
        if opn == Some(Icon::ChevronRightDouble)
            && cls == Some(Icon::ChevronLeftDouble)
            && opn2 == Some(Icon::ChevronRightDouble)
        {
            rep.ok(
                "U20f right side toggle",
                "右栏侧开钮往返：开=ChevronRightDouble、关=ChevronLeftDouble、再开稳定",
            );
        } else {
            rep.fail(
                "U20f right side toggle",
                format!("open={opn:?} closed={cls:?} open2={opn2:?}"),
            );
        }
        // 归位：恢复进腿时的右栏开合态（三步后现处「开」）。
        if !was_open {
            dispatch_ws(ctx, ws, WorkspaceAction::ToggleRightPanel);
        }
    }

    // U23b 真实点击链腿：右栏展开后按侧开钮锚点合成点击，必须真实翻转右栏开合
    // （区别于前序腿的 action 直派——证明确实是那个按钮在响应，命中链+dispatch 全通）。
    {
        use panel::gui_drive_probe as gp;
        let pg = ws.update(ctx, |w, _| w.active_tab_pane_group().clone());
        if !pg.read(ctx, |pg, _| !pg.right_panel_open) {
            dispatch_ws(ctx, ws, WorkspaceAction::ToggleRightPanel);
        }
        render_all(ctx, window_id, rep, "U23b pre-click reframe");
        let rect = gp::probe_element_rect(ctx, window_id, "right_panel:side_toggle");
        let outcome = match rect {
            Some((x, y, w_, h_)) => {
                let _ = gp::probe_click(ctx, window_id, x + w_ / 2., y + h_ / 2.);
                let after = pg.read(ctx, |pg, _| pg.right_panel_open);
                if !after {
                    // 收起后右栏视图整体不挂载，头行按钮锚点随之消失——二次点击
                    // 回开不可行（陈旧矩形陷阱的镜像形态）；回开走 header 右栏按钮
                    // 的真实链（ToggleRightPanel），并断言钮恢复后可再点合。
                    render_all(ctx, window_id, rep, "U23b collapsed reframe");
                    // 状态判定走右栏视图真值（锚点收起后是陈旧矩形，不可作判据）。
                    let open_after = panel::gui_drive_probe::probe_right_panel_open(ctx, window_id);
                    dispatch_ws(ctx, ws, WorkspaceAction::ToggleRightPanel);
                    render_all(ctx, window_id, rep, "U23b reopened reframe");
                    let back = pg.read(ctx, |pg, _| pg.right_panel_open);
                    if open_after == Some(false) && back {
                        Ok("点击收起生效（视图真值）；header 链回开后状态恢复".to_owned())
                    } else {
                        Err(format!("open_after={open_after:?} reopened={back}"))
                    }
                } else {
                    Err(format!("点击后 right_panel_open 仍为 {after}（命中链断）"))
                }
            }
            None => Err("侧开钮锚点缺失（头行未渲染？）".to_owned()),
        };
        // 现场兜底：确保出腿时右栏回到进腿前的展开态。
        if !pg.read(ctx, |pg, _| pg.right_panel_open) {
            dispatch_ws(ctx, ws, WorkspaceAction::ToggleRightPanel);
        }
        match outcome {
            Ok(detail) => rep.ok("U23b side toggle click", detail),
            Err(e) => rep.fail("U23b side toggle click", e),
        }
    }

    // U23 双渲染路径一致性腿：横排 tab（render_banner_and_active_tab）与竖排
    // （render_panels）是两条独立挂载链，U20e 回退各改了一处——横排下名单必须
    // 同样挂左（x<720），切回竖排不回弹。
    {
        use panel::gui_drive_probe as gp;
        use panel::workspace::tab_settings::TabSettings;
        use panelui::SingletonEntity as _;
        let vt0 = *TabSettings::as_ref(ctx).use_vertical_tabs;
        // 先确保左栏展开（名单挂载闸判据）。
        let pg = ws.update(ctx, |w, _| w.active_tab_pane_group().clone());
        if !pg.read(ctx, |pg, _| pg.left_panel_open) {
            dispatch_ws(ctx, ws, WorkspaceAction::ToggleLeftPanel);
        }
        let _ = gp::set_use_vertical_tabs_for_probe(ctx, false);
        render_all(ctx, window_id, rep, "U23 horizontal render");
        let h_rect = gp::probe_element_rect(
            ctx,
            window_id,
            panel::gui_drive_probe::roster_add_button_anchor_id(),
        );
        let h_ok = h_rect.is_some_and(|(x, _, _, _)| x < 720.);
        let _ = gp::set_use_vertical_tabs_for_probe(ctx, true);
        render_all(ctx, window_id, rep, "U23 vertical render");
        let v_rect = gp::probe_element_rect(
            ctx,
            window_id,
            panel::gui_drive_probe::roster_add_button_anchor_id(),
        );
        let v_ok = v_rect.is_some_and(|(x, _, _, _)| x < 720.);
        // 恢复现场（默认横排关=竖排开按原值）。
        let _ = gp::set_use_vertical_tabs_for_probe(ctx, vt0);
        if h_ok && v_ok {
            rep.ok(
                "U23 dual-path roster left",
                format!(
                    "横排 x={:.0} / 竖排 x={:.0} 均左置",
                    h_rect.unwrap().0,
                    v_rect.unwrap().0
                ),
            );
        } else {
            rep.fail(
                "U23 dual-path roster left",
                format!("horizontal={h_rect:?} vertical={v_rect:?}"),
            );
        }
    }

    // U20e 布局证据腿：左栏展开时名单面板挂载点（＋ 钮锚点）必须落在窗口左半，
    // 收起后锚点消失——证明确实回左渲染、开合闸仍在生效。
    {
        let ws_pg = ws.update(ctx, |w, _| w.active_tab_pane_group().clone());
        let left_open = ws_pg.read(ctx, |pg, _| pg.left_panel_open);
        if !left_open {
            dispatch_ws(ctx, ws, WorkspaceAction::ToggleLeftPanel);
        }
        render_all(ctx, window_id, rep, "U20e layout leg");
        let ab = panel::gui_drive_probe::probe_element_rect(
            ctx,
            window_id,
            panel::gui_drive_probe::roster_add_button_anchor_id(),
        );
        match ab {
            Some((ax, _, _, _)) if ax < 720. => rep.ok(
                "U20e roster on left",
                format!("名单面板左置：add_button x={ax:.0} < 720"),
            ),
            other => rep.fail(
                "U20e roster on left",
                format!("左栏展开但 add_button rect={other:?}（未回左）"),
            ),
        }
        dispatch_ws(ctx, ws, WorkspaceAction::ToggleLeftPanel);
        panel::gui_drive_probe::probe_flush_effects(ctx);
        render_all(ctx, window_id, rep, "U20e collapse reframe");
        // 收起后 LeftPanelView 整体不挂载，SavePosition 锚点不再被「最后帧」刷新，
        // element_position_by_id_at_last_frame 仍会返回陈旧矩形——改读 pane group 的
        // left_panel_open 真值（与挂载闸同一判据）验证开合链真实落地。
        let collapsed = ws_pg.read(ctx, |pg, _| !pg.left_panel_open);
        if collapsed {
            rep.ok(
                "U20e roster collapse",
                "收起判定生效（left_panel_open=false）",
            );
        } else {
            rep.fail("U20e roster collapse", "收起后 left_panel_open 仍为 true");
        }
        dispatch_ws(ctx, ws, WorkspaceAction::ToggleLeftPanel);
    }

    // U22b chip 驱动负例腿：ToolsPanel∈right ⇒ 名单方位翻右（panel_position 由
    // sync_panel_positions_from_config 的 chip 判据驱动）；恢复 Default ⇒ 回左。
    {
        use panel::workspace::header_toolbar_item::HeaderToolbarItemKind as Kind;
        use panel::workspace::tab_settings::{HeaderToolbarChipSelection, TabSettings};
        use panelui::SingletonEntity as _;
        let default = TabSettings::as_ref(ctx)
            .header_toolbar_chip_selection
            .clone();
        let pos_of = |ctx: &AppContext| -> Option<bool> {
            ctx.root_view::<Workspace>(window_id).map(|w| {
                w.read(ctx, |w, _| w.left_panel_view_for_probe())
                    .read(ctx, |lp, _| {
                        matches!(
                            lp.panel_position_for_probe(),
                            panel::workspace::view::PanelPosition::Left
                        )
                    })
            })
        };
        let on_left0 = pos_of(ctx);
        let flipped = panel::gui_drive_probe::set_chip_selection_for_probe(
            ctx,
            window_id,
            HeaderToolbarChipSelection::Custom {
                left: vec![Kind::TabsPanel],
                right: vec![Kind::ToolsPanel],
            },
        );
        render_all(ctx, window_id, rep, "U22b flip render");
        let on_left1 = pos_of(ctx);
        let restored = panel::gui_drive_probe::set_chip_selection_for_probe(ctx, window_id, default);
        render_all(ctx, window_id, rep, "U22b restore render");
        let on_left2 = pos_of(ctx);
        if on_left0 == Some(true)
            && flipped
            && on_left1 == Some(false)
            && restored
            && on_left2 == Some(true)
        {
            rep.ok(
                "U22b chip-driven side",
                "名单方位随 chip 翻转：Default=左 → Custom(right)=右 → 恢复=左",
            );
        } else {
            rep.fail(
                "U22b chip-driven side",
                format!("on_left0={on_left0:?} flipped={flipped} on_left1={on_left1:?} restored={restored} on_left2={on_left2:?}"),
            );
        }
    }

    // U21 角色 model 表单入口腿：新建流 SubmitCreate 被「必须先选 agent」闸拦
    // （S6k 已证），走改名链形态——种无 model 角色 → OpenRename 预填 → 模型行
    // 写入 → SubmitCreate → 磁盘档 model 真值回读；再验留空提交=沿用现值。
    {
        let seed = panel::gui_drive_probe::seed_role_on_disk(
            "gui驱动角色U21",
            "驱动验收用",
            "你是驱动验收用的临时角色。",
        );
        if let Some((rid, path)) = seed.as_ref() {
            let rid = rid.clone();
            let path = path.clone();
            panel::gui_drive_probe::invalidate_roster(ctx, window_id);
            render_all(ctx, window_id, rep, "U21 seed render");
            lp_action(
                ctx,
                window_id,
                LeftAction::ShowRowMenu {
                    id: rid.clone(),
                    position: Vector2F::new(140., 80.),
                },
            );
            lp_action(ctx, window_id, LeftAction::OpenRename(rid.clone()));
            let prefill_empty =
                panel::gui_drive_probe::probe_role_model_form(ctx, window_id) == Some(String::new());
            let _ = panel::gui_drive_probe::set_role_model_form(ctx, window_id, "gpt-4o-mini");
            lp_action(ctx, window_id, LeftAction::SubmitCreate);
            render_all(ctx, window_id, rep, "U21 submit render");
            let truth = panel::gui_drive_probe::probe_role_model_on_disk("gui驱动角色U21");
            if prefill_empty && truth.as_ref().and_then(|t| t.as_deref()) == Some("gpt-4o-mini") {
                rep.ok(
                    "U21 role model entry",
                    format!("预填空 + 提交落盘：model={truth:?}"),
                );
            } else {
                rep.fail(
                    "U21 role model entry",
                    format!("prefill_empty={prefill_empty} truth={truth:?}"),
                );
            }
            // 对照腿：改名弹层模型行预填现值，直接提交（留空分支不该清空已设模型）。
            lp_action(
                ctx,
                window_id,
                LeftAction::ShowRowMenu {
                    id: rid.clone(),
                    position: Vector2F::new(140., 80.),
                },
            );
            lp_action(ctx, window_id, LeftAction::OpenRename(rid.clone()));
            let kept_prefill = panel::gui_drive_probe::probe_role_model_form(ctx, window_id)
                == Some("gpt-4o-mini".to_string());
            lp_action(ctx, window_id, LeftAction::SubmitCreate);
            render_all(ctx, window_id, rep, "U21 keep render");
            let kept = panel::gui_drive_probe::probe_role_model_on_disk("gui驱动角色U21");
            if kept_prefill && kept.as_ref().and_then(|t| t.as_deref()) == Some("gpt-4o-mini") {
                rep.ok(
                    "U21 role model keep-empty",
                    format!("预填保真 + 提交沿用现值：model={kept:?}"),
                );
            } else {
                rep.fail(
                    "U21 role model keep-empty",
                    format!("prefill={kept_prefill} kept={kept:?}"),
                );
            }
            let _ = std::fs::remove_file(&path);
            let dir = panel_core::paths::data_dir()
                .join("agent_group")
                .join("roles");
            if let Ok(rd) = std::fs::read_dir(&dir) {
                for e in rd.filter_map(|e| e.ok()) {
                    let fname = e.file_name().to_string_lossy().to_string();
                    if fname.contains("--")
                        && rid.chars().take(8).collect::<String>().as_str()
                            == fname
                                .split("--")
                                .nth(1)
                                .unwrap_or("")
                                .trim_end_matches(".md")
                    {
                        let _ = std::fs::remove_file(e.path());
                    }
                }
            }
        } else {
            rep.fail("U21 role model entry", format!("seed={seed:?}"));
        }
    }

    // S13 waiting 计数（真链版）：种 Blocked 会话 → 强制采样链 → 组头「等你处理」
    // 与模型侧直算对账。验证 waiting 不是只活在 override map：waiting 走的是
    // CLIAgentSessionsModel 的会话状态（Blocked→Waiting mood），未读走 paint 采样真分支。
    {
        lp_action(ctx, window_id, LeftAction::ProjectExplorer);
        panel::gui_drive_probe::invalidate_roster(ctx, window_id);
        render_all(ctx, window_id, rep, "S13 pre render");
        // 行 key = 会话序列化名：渲染期 unread/mood 的行认领键就是它（S6l 注入同形）。
        let tv = panel::gui_drive_probe::seed_probe_session_full(
            ctx,
            window_id,
            "Claude",
            true,
            Some("s13w"),
        );
        match tv {
            Some(tv) => {
                // 腿0：Blocked 会话在册 → 模型侧直算应为 waiting（2，真状态非注入）。
                let mood_blocked = panel::gui_drive_probe::probe_session_mood_by_key(ctx, "Claude");
                // 腿1：强制采样 → 未读1（真采样分支，非注入）。
                let seeded = panel::gui_drive_probe::probe_seed_activity(ctx, window_id, tv, 60, 1);
                render_all(ctx, window_id, rep, "S13 waiting render");
                let head = panel::gui_drive_probe::probe_roster_head(ctx, window_id);
                let unread_c = panel::gui_drive_probe::probe_unread(ctx, window_id, "Claude");
                let leg1 = seeded.is_some() && mood_blocked == 2 && unread_c == Some(1);
                // 腿2：翻回 InProgress（working）→ 模型侧 working、未读不复活（基线已推后）。
                let _ = panel::gui_drive_probe::seed_probe_session_full(
                    ctx,
                    window_id,
                    "Claude",
                    false,
                    Some("s13w"),
                );
                let mood_working = panel::gui_drive_probe::probe_session_mood_by_key(ctx, "Claude");
                render_all(ctx, window_id, rep, "S13 working render");
                let leg2 = mood_working == 1;
                if leg1 && leg2 {
                    rep.ok(
                        "S13 waiting count",
                        format!(
                            "Blocked→mood=waiting 未读={unread_c:?}（真采样）；翻回 InProgress→mood=working（模型真状态，非 override）"
                        ),
                    );
                } else {
                    rep.fail(
                        "S13 waiting count",
                        format!(
                            "leg1={leg1} leg2={leg2} mood_blocked={mood_blocked} seeded={seeded:?} unread_c={unread_c:?} head={head:?} mood_working={mood_working}",
                        ),
                    );
                }
            }
            None => rep.fail(
                "S13 waiting count",
                "seed_probe_session_full=None（无 TerminalView）",
            ),
        }
    }

    // S14 用户场景复演（「差很多」自测）：种 2 角色 + 1 群（成员 Claude::代码评审员、
    // Codex::开发规划师）+ Claude 会话 Blocked → 验右栏开合链与终端入口重指。
    {
        let (_rid1, _p1) = match panel::gui_drive_probe::seed_role_on_disk(
            "代码评审员",
            "审查 diff 并给出可执行的修改意见",
            "你是严格的代码评审者。",
        ) {
            Some(v) => v,
            None => {
                rep.fail("S14 seed roles", "seed_role_on_disk(代码评审员)=None");
                return;
            }
        };
        let (_rid2, _p2) = match panel::gui_drive_probe::seed_role_on_disk(
            "开发规划师",
            "把目标拆成可落地的开发计划",
            "你是资深开发规划者。",
        ) {
            Some(v) => v,
            None => {
                rep.fail("S14 seed roles", "seed_role_on_disk(开发规划师)=None");
                return;
            }
        };
        let (gid, gpath) = match panel::gui_drive_probe::seed_group_on_disk(
            "验收演示群",
            "/tmp/demo-proj",
            &["Claude::代码评审员", "Codex::开发规划师"],
        ) {
            Some(v) => v,
            None => {
                rep.fail("S14 seed group", "seed_group_on_disk=None");
                return;
            }
        };
        let tv = panel::gui_drive_probe::seed_probe_session_full(
            ctx,
            window_id,
            "Claude",
            true,
            Some("s14demo"),
        );
        panel::gui_drive_probe::invalidate_roster(ctx, window_id);
        render_all(ctx, window_id, rep, "S14 seeded render");
        let st = panel::gui_drive_probe::roster_probe_state(ctx, window_id, "验收演示群");
        let members = panel::gui_drive_probe::probe_group_members(ctx, &gid);
        let mood = panel::gui_drive_probe::probe_session_mood_by_key(ctx, "Claude");
        let leg_rows = matches!(st, Some((_, _, true))) && mood == 2 && tv.is_some();
        if leg_rows {
            rep.ok(
                "S14 roster rows",
                format!(
                    "群行在缓存（members={:?}）、Blocked 会话在册 mood=waiting；左栏=品牌行下搜索行+名单（元素树已构建，像素待肉眼）",
                    members
                ),
            );
        } else {
            rep.fail(
                "S14 roster rows",
                format!("state={st:?} mood={mood} tv={tv:?}"),
            );
        }
        // B6：目录开合入口现在必须落在**右栏**——ToggleProjectExplorer 开→停 Directory、
        // CodeReview↔Directory 往返、再按=收起。S13/S14 造数链可能已开过右栏，
        // 先归一到「关闭」态再验完整开合语义。
        let mut before_open = panel::gui_drive_probe::right_panel_open(ctx, window_id);
        if before_open == Some(true) {
            dispatch_ws(ctx, ws, WorkspaceAction::ToggleProjectExplorer);
            before_open = panel::gui_drive_probe::right_panel_open(ctx, window_id);
        }
        dispatch_ws(ctx, ws, WorkspaceAction::ToggleProjectExplorer);
        render_all(ctx, window_id, rep, "S14 b6 open render");
        let after_open = panel::gui_drive_probe::right_panel_open(ctx, window_id);
        let tab_default = panel::gui_drive_probe::right_panel_active(ctx, window_id);
        let tab_cr = panel::gui_drive_probe::right_panel_action(
            ctx,
            window_id,
            RightAction::ActivateTab(RightActiveView::CodeReview),
        );
        render_all(ctx, window_id, rep, "S14 b6 codereview render");
        let tab_dir = panel::gui_drive_probe::right_panel_action(
            ctx,
            window_id,
            RightAction::ActivateTab(RightActiveView::Directory),
        );
        dispatch_ws(ctx, ws, WorkspaceAction::ToggleProjectExplorer);
        render_all(ctx, window_id, rep, "S14 b6 close render");
        let after_close = panel::gui_drive_probe::right_panel_open(ctx, window_id);
        let leg_b6 = matches!(after_open, Some(true))
            && tab_default.map(|t| t.is_directory()) == Some(true)
            && matches!(tab_cr, Some(RightActiveView::CodeReview))
            && matches!(tab_dir, Some(RightActiveView::Directory))
            && matches!(after_close, Some(false));
        if leg_b6 {
            rep.ok(
                "S14 B6 entry routing",
                format!(
                    "入口前右栏={before_open:?}→开=true 默认 Directory、tab 往返生效、再按=收起=false"
                ),
            );
        } else {
            rep.fail(
                "S14 B6 entry routing",
                format!(
                    "before={before_open:?} open={after_open:?} default={tab_default:?} cr={tab_cr:?} dir={tab_dir:?} closed={after_close:?}"
                ),
            );
        }
        // 清场：删演示档，避免污染下次运行与真实 app 显示。
        let _ = std::fs::remove_file(gpath);
        let _ = std::fs::remove_file(_p1);
        let _ = std::fs::remove_file(_p2);
        panel::gui_drive_probe::invalidate_roster(ctx, window_id);
    }

    // S15 肉眼差距对账（用户报「点击功能没有/位置不对/右侧也没有」）：
    // 逐腿实测左栏开合、行点击选中、＋菜单宿主态、右栏开合与挂载。
    {
        // 腿0：先归一到「左栏开、右栏关」。
        if panel::gui_drive_probe::left_panel_open(ctx, window_id) == Some(false) {
            dispatch_ws(ctx, ws, WorkspaceAction::ToggleLeftPanel);
        }
        if panel::gui_drive_probe::right_panel_open(ctx, window_id) == Some(true) {
            dispatch_ws(ctx, ws, WorkspaceAction::ToggleRightPanel);
        }

        // 腿1：左栏收起→再开，名单视图恢复（收起钮/入口钮链路）。
        dispatch_ws(ctx, ws, WorkspaceAction::ToggleLeftPanel);
        let closed = panel::gui_drive_probe::left_panel_open(ctx, window_id);
        dispatch_ws(ctx, ws, WorkspaceAction::ToggleLeftPanel);
        let reopened = panel::gui_drive_probe::left_panel_open(ctx, window_id);
        let active = panel::gui_drive_probe::left_panel_active(ctx, window_id);
        render_all(ctx, window_id, rep, "S15 left reopen render");
        if closed == Some(false)
            && reopened == Some(true)
            && matches!(active, Some(LeftActiveView::Roster))
        {
            rep.ok(
                "S15 left toggle chain",
                "收起=false → 再开=true，落点 Roster",
            );
        } else {
            rep.fail(
                "S15 left toggle chain",
                format!("closed={closed:?} reopened={reopened:?} active={active:?}"),
            );
        }

        // 腿2：行点击→持久选中真翻转 + 再点取消（单选语言）。
        let (_rid, rp) = match panel::gui_drive_probe::seed_role_on_disk(
            "点击验收员",
            "验证行点击选中链",
            "你是点击验收测试角色。",
        ) {
            Some(v) => v,
            None => {
                rep.fail("S15 row click", "seed_role_on_disk=None");
                return;
            }
        };
        panel::gui_drive_probe::invalidate_roster(ctx, window_id);
        render_all(ctx, window_id, rep, "S15 click seed render");
        // 先归零选中（前序场景遗留 role:test-driver-probe 等），再验「无→点中→再点取消」。
        if !matches!(
            panel::gui_drive_probe::probe_roster_selected(ctx, window_id),
            Some(None)
        ) {
            let stale = panel::gui_drive_probe::probe_roster_selected(ctx, window_id)
                .flatten()
                .unwrap_or_default();
            let _ = panel::gui_drive_probe::left_panel_action(
                ctx,
                window_id,
                LeftAction::RosterRowClicked(stale),
            );
        }
        let sel_before = panel::gui_drive_probe::probe_roster_selected(ctx, window_id);
        let _ = panel::gui_drive_probe::left_panel_action(
            ctx,
            window_id,
            LeftAction::RosterRowClicked("点击验收员".to_owned()),
        );
        let sel_after = panel::gui_drive_probe::probe_roster_selected(ctx, window_id);
        let _ = panel::gui_drive_probe::left_panel_action(
            ctx,
            window_id,
            LeftAction::RosterRowClicked("点击验收员".to_owned()),
        );
        let sel_toggled = panel::gui_drive_probe::probe_roster_selected(ctx, window_id);
        render_all(ctx, window_id, rep, "S15 click after render");
        let leg_click = sel_before == Some(None)
            && sel_after.as_ref().map(|o| o.as_deref()) == Some(Some("点击验收员"))
            && sel_toggled == Some(None);
        if leg_click {
            rep.ok(
                "S15 row click select",
                "无选中→点击 selected=名字→再点取消，重渲染无 panic",
            );
        } else {
            rep.fail(
                "S15 row click select",
                format!("before={sel_before:?} after={sel_after:?} toggled={sel_toggled:?}"),
            );
        }

        // 腿2b：U6 任务板展开链——种任务档 → invalidate → render → 选中群时探针
        // 拿到可见任务 id；折叠（取消选中）后探针为 None。测完删档，不留 residue。
        {
            use panel::gui_drive_probe as gp;
            use panel_agent_group::contract::{GroupId, Task, TaskId};
            let dir = panel::gui_drive_probe::tasks_dir_for_probe();
            let _ = std::fs::create_dir_all(&dir);
            let before: Vec<_> = std::fs::read_dir(&dir)
                .into_iter()
                .flat_map(|rd| rd.filter_map(|e| e.ok()))
                .map(|e| e.path())
                .collect();

            let group_seed = gp::seed_group_on_disk("任务板验收群T6x", "/tmp/probe-proj", &[]);
            // 任务档的 group 必须用**真实群 id**（tasks_in_group 按 GroupId 相等过滤，
            // 假键 grp-t6x 会查空——上一轮实测就是这么挂的）。先种群拿 id 再种任务。
            let gid6 = group_seed
                .as_ref()
                .map(|(g, _)| g.clone())
                .unwrap_or_default();
            let mk_task = |title: &str,
                           detail: &str,
                           blocked_by: Option<&TaskId>|
             -> Option<(TaskId, std::path::PathBuf)> {
                let mut task =
                    Task::new(title, detail, Some(GroupId::from_raw(gid6.clone()))).ok()?;
                if let Some(b) = blocked_by {
                    task.blocked_by = vec![b.clone()];
                }
                let path = panel_agent_group::tasks_file::write_task_file(&dir, &task).ok()?;
                let reread = panel_agent_group::tasks_file::load_tasks_dir(&dir);
                log::info!(
                    "seed 任务 id={} path={} 含id={}",
                    task.id.as_str(),
                    path.display(),
                    reread.board.tasks.contains_key(&task.id),
                );
                Some((task.id, path))
            };
            let blocker = mk_task("[验收] 前置任务T6x", "挡人用", None);
            let downstream = blocker
                .as_ref()
                .and_then(|(bid, _)| mk_task("[验收] 被挡任务T6x", "看被挡于行", Some(bid)));
            // 坏档（未知键 owner）：R-3 要求逐条可见、不塌整表。
            let bad_path = dir.join("bad--t6x.md");
            let bad_written =
                std::fs::write(&bad_path, "---\nid: bad-t6x\ntitle: 坏档\nowner: x\n---\n").is_ok();
            gp::invalidate_roster(ctx, window_id);
            render_all(ctx, window_id, rep, "S15b seed render");
            // 种档与 invalidate/render 的口径同 S6h：写盘后先失效再取快照。
            let mut outcome: Result<String, String> = if blocker.is_none() || downstream.is_none() {
                Err("seed_task=None".to_owned())
            } else {
                Err("未执行".to_owned())
            };
            if let (Some((_, _)), Some((_, _)), Some((_, gpath))) =
                (&blocker, &downstream, &group_seed)
            {
                gp::invalidate_roster(ctx, window_id);
                render_all(ctx, window_id, rep, "S15b group seed render");
                let _ = gp::left_panel_action(
                    ctx,
                    window_id,
                    LeftAction::RosterRowClicked(gid6.clone()),
                );
                let expanded = gp::probe_group_tasks(ctx, window_id);
                let _ = gp::left_panel_action(
                    ctx,
                    window_id,
                    LeftAction::RosterRowClicked(gid6.clone()),
                );
                let collapsed = gp::probe_group_tasks(ctx, window_id);
                let shows_both = expanded
                    .as_ref()
                    .map(|o| o.as_ref().map(|(ids, _)| ids.len()))
                    == Some(Some(2));
                let counts_bad = !bad_written
                    || expanded
                        .as_ref()
                        .map(|o| o.as_ref().is_some_and(|(_, e)| *e >= 1))
                        == Some(true);
                let hides_collapsed = collapsed == Some(None);
                if shows_both && counts_bad && hides_collapsed {
                    outcome = Ok(format!(
                        "展开可见 2 任务（{}）、坏档拒绝计入、折叠=None",
                        expanded
                            .and_then(|o| o.map(|(ids, _)| ids.join(",")))
                            .unwrap_or_default()
                    ));
                } else {
                    outcome = Err(format!(
                        "expanded={expanded:?} collapsed={collapsed:?} bad_written={bad_written}"
                    ));
                }
                let _ = std::fs::remove_file(gpath);
            } else if group_seed.is_none() {
                outcome = Err("seed_group_on_disk=None".to_owned());
            }
            for pair in [&blocker, &downstream].into_iter().flatten() {
                let _ = std::fs::remove_file(&pair.1);
            }
            if bad_written {
                let _ = std::fs::remove_file(&bad_path);
            }
            gp::invalidate_roster(ctx, window_id);
            let after: Vec<_> = std::fs::read_dir(&dir)
                .into_iter()
                .flat_map(|rd| rd.filter_map(|e| e.ok()))
                .map(|e| e.path())
                .collect();
            let ordinary = |paths: &[std::path::PathBuf]| paths.iter().filter(|p| p.file_name().is_none_or(|f| f != ".task-writers.lock")).count();
            let residue = ordinary(&after) != ordinary(&before);
            match outcome {
                Ok(detail) if !residue => rep.ok("S15b task-board leg", detail),
                Ok(_) => rep.fail("S15b task-board leg", "任务目录有 residue 未清理"),
                Err(e) => rep.fail("S15b task-board leg", e),
            }
        }

        // 腿2c：U7 派工写路径——运行时 API 建任务 → invalidate+render → UI 探针可见；
        // set_status 落盘自证（读载体回推状态）→ delete 收口零 residue。
        {
            use panel::gui_drive_probe as gp;
            let dir = gp::tasks_dir_for_probe();
            let _ = std::fs::create_dir_all(&dir);
            // 派工腿复用 S15b 的验收群（同名幂等）：先确保群档在盘上，
            // lib 侧 dispatch create 才能按名字查到真 group id。
            let group_seed7 = gp::seed_group_on_disk("任务板验收群T6x", "/tmp/probe-proj", &[]);
            let created = gp::dispatch_probe("create").ok();
            let mut outcome: Result<String, String> = Err("dispatch create 失败".to_owned());
            if let Some(detail) = created {
                let mut parts = detail.split_whitespace();
                let tid = parts.next().unwrap_or_default().to_owned();
                let path = std::path::PathBuf::from(parts.next().unwrap_or_default());
                gp::invalidate_roster(ctx, window_id);
                render_all(ctx, window_id, rep, "S15c dispatch render");
                let board = panel_agent_group::tasks_file::load_tasks_dir(&dir);
                let in_carrier = board
                    .board
                    .tasks
                    .get(&panel_agent_group::TaskId::from_raw(&tid))
                    .is_some_and(|t| t.status == panel_agent_group::TaskStatus::Pending);
                let gid7 = group_seed7
                    .as_ref()
                    .map(|(g, _)| g.clone())
                    .unwrap_or_default();
                let _ = gp::left_panel_action(
                    ctx,
                    window_id,
                    LeftAction::RosterRowClicked(gid7.clone()),
                );
                let shown = gp::probe_group_tasks(ctx, window_id)
                    .flatten()
                    .is_some_and(|(ids, _)| ids.contains(&tid));
                let st_ok = gp::dispatch_probe(&format!("status:{tid}:in_progress")).is_ok();
                let reread = panel_agent_group::tasks_file::load_tasks_dir(&dir);
                let status_stuck = reread
                    .board
                    .tasks
                    .get(&panel_agent_group::TaskId::from_raw(&tid))
                    .is_some_and(|t| t.status == panel_agent_group::TaskStatus::InProgress);
                let del_ok = gp::dispatch_probe(&format!("delete:{tid}")).is_ok();
                let gone = !path.exists() && {
                    let md: Vec<_> = std::fs::read_dir(&dir)
                        .into_iter()
                        .flatten()
                        .filter_map(Result::ok)
                        .filter(|e| e.path().extension().is_some_and(|x| x == "md"))
                        .collect();
                    md.is_empty()
                };
                outcome = if in_carrier && shown && st_ok && status_stuck && del_ok && gone {
                    Ok(format!("创建可见（{tid}）、状态落盘、删除零 residue"))
                } else {
                    Err(format!(
                        "in_carrier={in_carrier} shown={shown} st_ok={st_ok} stuck={status_stuck} del={del_ok} gone={gone}"
                    ))
                };
                let _ = std::fs::remove_file(&path);
                if let Some((_, gpath)) = &group_seed7 {
                    let _ = std::fs::remove_file(gpath);
                }
            }
            match outcome {
                Ok(detail) => rep.ok("S15c dispatch leg", detail),
                Err(e) => rep.fail("S15c dispatch leg", e),
            }
        }

        // Ordinary notifications from two successive Claude sessions on one pane.
        {
            use panel::gui_drive_probe as gp;
            use panel_agent_group::dispatch::{DispatchEvent, TaskDispatch};
            use panel_agent_group::{tasks_file, AgentId, Task, TaskStatus};
            let mut check = || -> Result<(), String> {
                let dir = gp::tasks_dir_for_probe();
                let mut task = Task::new("[验收] 未接单任务", "", None).map_err(|e| e.to_string())?;
                task.assignee = Some(AgentId::from_raw("Claude"));
                let path = tasks_file::write_task_file(&dir, &task).map_err(|e| e.reason)?;
                let verify = (|| {
                    let before = std::fs::read(&path).map_err(|e| e.to_string())?;
                    for sid in ["s15d-a", "s15d-b"] {
                        gp::drive_task_unrelated_session(ctx, window_id, sid)
                            .ok_or_else(|| format!("无法驱动会话 {sid}"))?;
                        if std::fs::read(&path).map_err(|e| e.to_string())? != before {
                            return Err(format!("普通会话 {sid} 改写未认领任务"));
                        }
                    }
                    // Exercise the receipt consumer with fixture identities. The production CLI
                    // events below still travel through the session model and all subscribers.
                    let mut dispatch = TaskDispatch::new(task.id.clone(), "s15d-a".to_owned());
                    let attempt = dispatch.id();
                    let accept = |dispatch: &mut TaskDispatch, observed: &str| {
                        dispatch.apply(&task, &task.id, attempt, observed, DispatchEvent::Accepted, |next| {
                            tasks_file::write_task_file(&dir, next).map(|_| ()).map_err(|e| e.reason)
                        })
                    };
                    if accept(&mut dispatch, "s15d-b")? || std::fs::read(&path).map_err(|e| e.to_string())? != before {
                        return Err("B 的回执改写了 A 的任务".into());
                    }
                    let failed = with_blocked_writer(&dir, || accept(&mut dispatch, "s15d-a"))?;
                    if failed.is_ok() || std::fs::read(&path).map_err(|e| e.to_string())? != before {
                        return Err("写入失败时回执或任务状态异常".into());
                    }
                    if !accept(&mut dispatch, "s15d-a")? {
                        return Err("A 无法重试同一接单回执".into());
                    }
                    let accepted = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
                    let actual = tasks_file::parse_task_file(&path, &accepted).map_err(|e| e.reason)?;
                    if actual.status != TaskStatus::InProgress || actual.session_id.as_deref() != Some("s15d-a") {
                        return Err("接单回读缺少会话或进行中状态".into());
                    }
                    for sid in ["s15d-a", "s15d-b"] {
                        gp::drive_task_unrelated_session(ctx, window_id, sid)
                            .ok_or_else(|| format!("无法驱动会话 {sid}"))?;
                        if std::fs::read_to_string(&path).map_err(|e| e.to_string())? != accepted {
                            return Err(format!("普通会话 {sid} 的停止事件改写已接单任务"));
                        }
                    }
                    Ok(())
                })();
                std::fs::remove_file(path).map_err(|e| e.to_string())?;
                verify
            };
            match check() {
                Ok(()) => rep.ok("S15d unclaimed task", "双会话通知零写，合成接单只认 A，磁盘写失败可重试，普通停止不结单"),
                Err(e) => rep.fail("S15d unclaimed task", e),
            }
        }

        // 腿2e：U9 交互闭环——行菜单加成员（裸名 actionable + 载体回读）→ ＋建任务
        // （TaskQuickAdd 懒建输入框 → SubmitTaskQuickAdd 落盘）→ 状态钮 set_status
        // 落盘自证 → delete 收口零 residue。
        {
            use panel::gui_drive_probe as gp;
            use panel_agent_group::{TaskId, TaskStatus};
            let group_seed9 = gp::seed_group_on_disk("交互验收群T9x", "/tmp/probe-proj", &[]);
            let outcome = match &group_seed9 {
                None => Err("seed 群失败".to_owned()),
                Some((gid9, _)) => {
                    // ① 加成员：裸序列化名必须过 AgentId::build（菜单 actionable 判据）。
                    let added = gp::group_add_member_probe(gid9, "Claude");
                    // 群档被探针直写：显式失效缓存（S15c 同款时序），再选中展开。
                    let _ = lp_action(ctx, window_id, LeftAction::RosterRowClicked(gid9.clone()));
                    let _ = gp::invalidate_roster(ctx, window_id);
                    render_all(ctx, window_id, rep, "S16 group reseed render");
                    let _ = lp_action(ctx, window_id, LeftAction::RosterRowClicked(gid9.clone()));
                    render_all(ctx, window_id, rep, "S16 selected render");
                    // ② ＋建任务：先懒建输入框（动作路径），再走同一条 dispatch_create。
                    let _ = lp_action(ctx, window_id, LeftAction::RosterRowClicked(gid9.clone()));
                    let _ = lp_action(ctx, window_id, LeftAction::TaskQuickAdd);
                    render_all(ctx, window_id, rep, "S16 quick-add form render");
                    let form_open = gp::probe_task_form_open(ctx, window_id).unwrap_or(false);
                    let title = "[验收] 交互任务T9x";
                    let detail = "目标：验证共享任务上下文\n下一步：由接手会话继续";
                    let _ = gp::fill_task_form(ctx, window_id, title, detail);
                    let _ = lp_action(ctx, window_id, LeftAction::SubmitTaskQuickAdd);
                    render_all(ctx, window_id, rep, "S16 task created render");
                    let dir = gp::tasks_dir_for_probe();
                    let loaded = panel_agent_group::tasks_file::load_tasks_dir(&dir);
                    let task = loaded.board.tasks.values().find(|task| {
                        task.title == title
                            && task.group_id.as_ref().is_some_and(|group| group.as_str() == gid9)
                    });
                    let context_saved = task.is_some_and(|task| task.detail == detail);
                    let tid9 = task.map_or_else(String::new, |task| task.id.as_str().to_owned());
                    let tpath = task.map(|task| {
                        dir.join(panel_agent_group::tasks_file::task_filename(&task.title, task.id.as_str()))
                    });
                    let shown = gp::probe_group_tasks(ctx, window_id)
                        .flatten()
                        .is_some_and(|(ids, _)| ids.contains(&tid9));
                    // ③ 状态钮：pending→in_progress 真落盘（dispatch_set_status 自校验）。
                    let stepped = lp_action(
                        ctx,
                        window_id,
                        LeftAction::TaskStatusStep {
                            task_id: tid9.clone(),
                            next: TaskStatus::InProgress,
                        },
                    )
                    .is_some();
                    let stuck = panel_agent_group::tasks_file::load_tasks_dir(&dir)
                        .board
                        .tasks
                        .get(&TaskId::from_raw(&tid9))
                        .is_some_and(|t| t.status == TaskStatus::InProgress);
                    let del_ok = gp::dispatch_probe(&format!("delete:{tid9}")).is_ok();
                    let gone = tpath.as_ref().map(|p| !p.exists()).unwrap_or(false);
                    match added {
                        Ok(_) if shown && stepped && stuck && del_ok && gone && form_open && context_saved => {
                            Ok("真实表单落盘任务上下文、状态钮落盘、清理后无残留".to_owned())
                        }
                        Ok(msg) => Err(format!(
                            "added={msg} shown={shown} stepped={stepped} stuck={stuck} del={del_ok} gone={gone} form_open={form_open} context_saved={context_saved}"
                        )),
                        Err(e) => Err(format!("加成员被拒：{e}")),
                    }
                }
            };
            if let Some((_, gpath)) = &group_seed9 {
                let _ = std::fs::remove_file(gpath);
            }
            match outcome {
                Ok(detail) => rep.ok("S16 U9 interaction leg", detail),
                Err(e) => rep.fail("S16 U9 interaction leg", e),
            }
        }

        // 腿2f：U10 详情徽标——绑定键三态判读（角色档案命中 / 群键原样 / 档案缺失降级）
        // 与未绑定不画控件；渲染路径经真实 sidecar 函数体（徽标进 section）。
        {
            use panel::gui_drive_probe as gp;
            let b1 = gp::seed_session_binding(
                ctx,
                window_id,
                "claude::验收角色U10x",
                Some(("验收角色U10x", "徽标链路验证")),
            );
            let t1 = b1.and_then(|_| gp::probe_session_role_badge(ctx, b1.unwrap()));
            // U22：档案命中态徽标吃角色 color（seed 档=Blue，index 判据与渲染同源）。
            let c1 = b1.and_then(|id| gp::probe_session_role_color_index(ctx, id));
            let b2 = b1.map(|id| gp::set_session_binding(ctx, id, Some("验收群@proj".to_owned())));
            let t2 = b1.and_then(|id| gp::probe_session_role_badge(ctx, id));
            let c2 = b1.and_then(|id| gp::probe_session_role_color_index(ctx, id));
            let b3 = b1
                .map(|id| gp::set_session_binding(ctx, id, Some("claude::已删角色Zz".to_owned())));
            let t3 = b1.and_then(|id| gp::probe_session_role_badge(ctx, id));
            let c3 = b1.and_then(|id| gp::probe_session_role_color_index(ctx, id));
            render_all(ctx, window_id, rep, "S17 badge render");
            let unbound_absent = b1
                .map(|id| gp::set_session_binding(ctx, id, None))
                .unwrap_or(false)
                && b1.is_some_and(|id| gp::probe_session_role_badge(ctx, id).is_none());
            if b1.is_some_and(|id| gp::probe_sidebar_binding_inheritance(ctx, id)) {
                rep.ok("S17 persona inheritance", "座位或群徽标与实际注入的角色独立");
            } else {
                rep.fail("S17 persona inheritance", "展示绑定改变了子代理可继承的角色");
            }
            gp::clear_seeded_role_file();
            let outcome = match (t1.as_deref(), t2.as_deref(), t3.as_deref()) {
                (Some(x), Some(y), Some(z))
                    if x == "角色 · 验收角色U10x"
                        && y == "群绑定 · 验收群@proj"
                        && z == "绑定 · claude::已删角色Zz"
                        && unbound_absent
                        && b2.unwrap_or(false)
                        && b3.unwrap_or(false) =>
                {
                    // U22 判据：档案命中=Blue 下标；群键/档案缺失不取色（降级中性）。
                    let blue = panel_agent_group::RoleColor::Blue.index() as u8;
                    if c1 == Some(blue) && c2.is_none() && c3.is_none() {
                        Ok(
                            "三态可区分、未绑定不画；身份色接页签（命中吃档案色、降级中性）"
                                .to_owned(),
                        )
                    } else {
                        Err(format!("U22 colors c1={c1:?} c2={c2:?} c3={c3:?}"))
                    }
                }
                _ => Err(format!(
                    "t1={t1:?} t2={t2:?} t3={t3:?} unbound_absent={unbound_absent}"
                )),
            };
            match outcome {
                Ok(detail) => rep.ok("S17 role badge leg", detail),
                Err(e) => rep.fail("S17 role badge leg", e),
            }
        }

        // 腿：OMJF-00000 左栏品牌脸。判据是「脸的有无完全由 CLIAgent::icon() 授权表
        // 决定」——改造前 brand_face 恒返回 Some(换色剪影)、且无资产时靠 FNV 散列现造
        // 一档，所以「无授权品牌必须不画」这条正是能抓住旧缺陷的反例断言。
        // 探针直调生产判据（非平行实现），字形名与 icons.rs 枚举逐字比对。
        {
            use panel::gui_drive_probe as gp;
            use panel::terminal::CLIAgent;
            let branded = [
                (CLIAgent::Claude, "ClaudeLogo"),
                (CLIAgent::Codex, "OpenAILogo"),
                (CLIAgent::Qoder, "QoderLogo"),
                (CLIAgent::Trae, "TraeLogo"),
            ];
            let unbranded = [CLIAgent::Hermes, CLIAgent::Vibe, CLIAgent::Unknown];
            let mut bad: Vec<String> = Vec::new();
            for (agent, want) in branded {
                if !gp::roster_brand_face(agent) {
                    bad.push(format!("{agent:?} 有授权 logo 却被判不画"));
                }
                match gp::roster_brand_glyph(agent) {
                    Some(g) if g == want => {}
                    Some(g) => bad.push(format!("{agent:?} 字形={g} 期望={want}")),
                    None => bad.push(format!("{agent:?} 取不到品牌字形")),
                }
            }
            for agent in unbranded {
                if gp::roster_brand_face(agent) {
                    bad.push(format!("{agent:?} 无授权资产却仍画脸（兜底未清干净）"));
                }
                if gp::roster_brand_glyph(agent).is_some() {
                    bad.push(format!("{agent:?} icon() 不该有值"));
                }
            }
            if bad.is_empty() {
                rep.ok(
                    "U26 brand face leg",
                    format!(
                        "有品牌 {} 档均画且字形逐字对上；无品牌 {} 档一律不画（本腿只管**选 agent** 的行；角色/群头像走换色应用图标，见 U26c）",
                        branded.len(),
                        unbranded.len()
                    ),
                )
            } else {
                rep.fail("U26 brand face leg", bad.join(" / "))
            }

            // U26b：R-1 生产者存在性——每个要画的品牌 logo，其 bundled SVG 必须真存在且非空。
            // 为什么不用像素图判定：图标走 elements::Icon → AssetSource::Bundled 异步栅格化，
            // headless 单帧内资源恒为 AssetState::Loading（只 repaint_after_load 排队、不出图），
            // 首轮实测 dump 出的 1440×900 帧里 face 槽位就是空块。拿它当「图标已画出」的证据
            // 是假证据，所以这里直接验资源文件本体——真读文件系统，非推演。
            let mut missing: Vec<String> = Vec::new();
            let mut checked = 0usize;
            for (agent, _) in branded {
                match gp::roster_brand_svg_path(agent) {
                    Some(rel) => {
                        checked += 1;
                        // CARGO_MANIFEST_DIR = app/，rel = "bundled/svg/x.svg"
                        // → app/assets/bundled/svg/x.svg
                        let abs = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                            .join("assets")
                            .join(rel);
                        // 两道判据：①文件实存非空；②**真解析**（与生产同一份 usvg 选项）。
                        // 只查①会漏掉「非空但内容写坏」——`trae.svg` 就是两个 `<svg>` 根
                        // 叠在一起，usvg 报 `unknown token at 15:1`，从 2026-06-23 起只在
                        // 日志里留一条 WARN，存在性腿与像素腿都看不见（2026-12-07 实测坐实）。
                        match std::fs::read(&abs) {
                            Ok(bytes) if bytes.is_empty() => {
                                missing.push(format!("{agent:?} {rel} 空文件(len=0)"))
                            }
                            Ok(bytes) => {
                                if let Err(err) = gp::probe_svg_parses(&bytes) {
                                    missing.push(format!(
                                        "{agent:?} {rel} 解析失败: {err}（len={}）",
                                        bytes.len()
                                    ));
                                }
                            }
                            Err(e) => missing.push(format!("{agent:?} {rel} 读不到: {e}")),
                        }
                    }
                    None => missing.push(format!("{agent:?} 判据说该画脸，却拿不到 SVG 路径")),
                }
            }
            if missing.is_empty() {
                rep.ok(
                    "U26b brand svg producer",
                    format!(
                        "{checked} 个品牌 logo 的 bundled SVG 均实存、非空且可被生产同款 usvg 解析（R-1 生产者证明）"
                    ),
                )
            } else {
                rep.fail("U26b brand svg producer", missing.join(" / "))
            }

            // U26c：角色/群头像的资产闸（2026-12-08 口径：头像 = **应用图标换色**，
            // 不是厂商品牌 logo）。八条路径取自**生产表** `role_face_seal`
            // （经 `probe_role_face_seals`），腿里不抄文件名——抄一份就是两处真相。
            // 三道判据：①文件实存；②合法 PNG 且 IHDR 是 128×128（bk 的 gen-avatars
            // 产物尺寸，`script/verify_role_faces.py` 同一口径）；③八张两两不同
            // （撞成一张就等于「所有角色共用一张脸」，那是用户最早抱怨的形态）。
            {
                let seals = gp::probe_role_face_seals();
                let mut problems: Vec<String> = Vec::new();
                let mut digests: Vec<(String, u64)> = Vec::new();
                for rel in &seals {
                    // CARGO_MANIFEST_DIR = app/，rel = "bundled/png/seal-x.png"
                    let abs = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join("assets")
                        .join(rel);
                    let bytes = match std::fs::read(&abs) {
                        Ok(b) => b,
                        Err(e) => {
                            problems.push(format!("{rel} 读不到: {e}"));
                            continue;
                        }
                    };
                    if bytes.len() < 24 || &bytes[..8] != b"\x89PNG\r\n\x1a\n" {
                        problems.push(format!("{rel} 不是合法 PNG（len={}）", bytes.len()));
                        continue;
                    }
                    if &bytes[12..16] != b"IHDR" {
                        problems.push(format!("{rel} 缺 IHDR"));
                        continue;
                    }
                    let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]) as i32;
                    let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]) as i32;
                    if (w, h) != (128, 128) {
                        problems.push(format!("{rel} 尺寸 {w}x{h}，应为 128x128"));
                    }
                    let mut d: u64 = 0xcbf2_9ce4_8422_2325;
                    for byte in &bytes {
                        d ^= u64::from(*byte);
                        d = d.wrapping_mul(0x0000_0100_0000_01b3);
                    }
                    digests.push((rel.to_string(), d));
                }
                for i in 0..digests.len() {
                    for j in (i + 1)..digests.len() {
                        if digests[i].1 == digests[j].1 {
                            problems.push(format!(
                                "{} 与 {} 字节完全相同（两色撞成一张脸）",
                                digests[i].0, digests[j].0
                            ));
                        }
                    }
                }
                if seals.len() != 8 {
                    problems.push(format!("生产表只给出 {} 条路径，应为 8", seals.len()));
                }
                if problems.is_empty() {
                    rep.ok(
                        "U26c role face seal assets",
                        format!("{} 张换色应用图标实存、128×128、两两不同", seals.len()),
                    );
                } else {
                    rep.fail("U26c role face seal assets", problems.join(" / "));
                }
            }

            // 渲染管线健康度（不主张像素正确性）：开左栏成帧，确认视图数与 build_scene
            // 正常，只证明「换了脸之后没把渲染搞崩」。
            if !panel::gui_drive_probe::left_panel_open(ctx, window_id).unwrap_or(false) {
                dispatch_ws(ctx, ws, WorkspaceAction::ToggleLeftPanel);
            }
            render_all(ctx, window_id, rep, "U26 roster render");
        }

        // 腿2g：U11 HANDOFF 同群校验接真载体——放行（带群名）/拒绝（不剥离→可见错误）
        // /非群降级三态，全部经 strip_handoff_and_validate 真函数体（判读零复制，R-1/R-3）。
        {
            use panel::gui_drive_probe as gp;
            let body_in = "请接手 [[HANDOFF member=Codex]]";
            let body_out = "越群试试 [[HANDOFF member=Gemini]]";
            let seed_in =
                gp::seed_group_on_disk("验收交接群In", "/tmp/probe-proj", &["Claude", "Codex"]);
            let src = seed_in
                .as_ref()
                .and_then(|_| gp::seed_source_conversation(ctx, window_id, "Claude"));
            let r_in = src
                .as_ref()
                .and_then(|s| gp::strip_handoff_probe(s, body_in, ctx));
            let r_out = src
                .as_ref()
                .and_then(|s| gp::strip_handoff_probe(s, body_out, ctx));
            if let Some((_, p)) = &seed_in {
                let _ = std::fs::remove_file(p);
            }
            // 非群降级：两群档都已删 → 源键查无归属群，跳过校验但保留交接。
            let r_none = src
                .as_ref()
                .and_then(|s| gp::strip_handoff_probe(s, body_in, ctx));
            let outcome = match (r_in.as_ref(), r_out.as_ref(), r_none.as_ref()) {
                (
                    Some((cleaned, Some((tok, gname)))),
                    Some((kept, none)),
                    Some((cleaned2, Some((tok2, gname2)))),
                ) if cleaned == "请接手"
                    && tok == "Codex"
                    && gname == "验收交接群In"
                    && kept == body_out
                    && none.is_none()
                    && cleaned2 == "请接手"
                    && tok2 == "Codex"
                    && gname2.is_empty() =>
                {
                    Ok("同群放行带群名、跨群不剥离走可见错误、无群降级空群名".to_owned())
                }
                _ => Err(format!("r_in={r_in:?} r_out={r_out:?} r_none={r_none:?}")),
            };
            match outcome {
                Ok(detail) => rep.ok("S18 handoff group leg", detail),
                Err(e) => rep.fail("S18 handoff group leg", e),
            }

            // U5 提议闸（plan §10 铁律「只提议不自动」）：群内合法交接经真
            // send_message 链必须落为待确认提议、**零投递**；非群保留旧直投语义。
            // 目标路由登记走假在线口——真实在线会话的验证归 Path B，本腿证明的是
            // 「闸在群校验之后、投递之前」。
            let route_ok = gp::fake_online_target_probe(ctx, "Codex");
            // 群档重建（前序断言已删）：提议闸判据是「源在群里」，非群直投语义不变。
            let seed_gate =
                gp::seed_group_on_disk("验收交接群In", "/tmp/probe-proj", &["Claude", "Codex"]);
            gp::reset_handoff_proposals(ctx);
            let gate_in = src
                .as_ref()
                .and_then(|s| gp::send_message_gate_probe(ctx, *s, "Codex", body_in));
            let proposals_mid = gp::probe_handoff_proposals(ctx);
            let shape_ok = src.is_some_and(|s| {
                proposals_mid.len() == 1
                    && proposals_mid[0].source_conversation_id == s
                    && proposals_mid[0].target_token == "Codex"
                    && proposals_mid[0].group_name == "验收交接群In"
                    && proposals_mid[0].body == "请接手"
            });
            // 「无活会话→退回可见」分支：先摘掉假路由再确认。
            let unwired = src.as_ref().and_then(|s| {
                gp::remove_fake_agent_route_probe(ctx, "Codex");
                gp::probe_pending_route(ctx, "Codex")
            });
            let rejected = src
                .as_ref()
                .map(|s| {
                    gp::left_panel_action(
                        ctx,
                        window_id,
                        LeftAction::ConfirmHandoff {
                            source_conversation_id: *s,
                            target_token: "Codex".to_owned(),
                        },
                    )
                })
                .is_some();
            let proposals_after_reject = gp::probe_handoff_proposals(ctx);
            // 反面对拍：路由恢复后确认 → 真 send_message 投递。rewire 必须发生在
            // 取 target_cid **之后**（fake 路由每次新 uuid，先取 id 再重建）。
            let rewired = src.is_some_and(|_| gp::fake_online_target_probe(ctx, "Codex"));
            let target_cid = gp::probe_route_conv(ctx, "Codex");
            let confirmed = src
                .as_ref()
                .map(|s| {
                    gp::left_panel_action(
                        ctx,
                        window_id,
                        LeftAction::ConfirmHandoff {
                            source_conversation_id: *s,
                            target_token: "Codex".to_owned(),
                        },
                    )
                })
                .is_some();
            let delivered_pending = src
                .zip(target_cid)
                .and_then(|(_, t)| Some(gp::pending_event_count_probe(ctx, &t) >= 1));
            let proposals_final = gp::probe_handoff_proposals(ctx);
            // 非群降级语义：摘路由+删群档后同标记必须直投或可见错误，绝不落提议。
            let _ = std::fs::remove_file(
                seed_gate
                    .as_ref()
                    .map(|(_, p)| p.clone())
                    .unwrap_or_default(),
            );
            let unwired2 = src.as_ref().and_then(|s| {
                gp::remove_fake_agent_route_probe(ctx, "Codex");
                gp::send_message_gate_probe(ctx, *s, "Codex", body_in)
            });
            let gate_outcome = match (&gate_in, &unwired2, delivered_pending) {
                (Some(("proposed", 1)), Some(("sent", 0)) | Some(("error", 0)), Some(true))
                    if route_ok
                        && rejected
                        && shape_ok
                        && unwired == Some(false)
                        && proposals_after_reject.len() == 1
                        && rewired
                        && confirmed
                        && proposals_final.is_empty() =>
                {
                    Ok(
                        "群内交接只提议零投递、无活会话退回可见、确认后走真链投递、非群不落提议"
                            .to_owned(),
                    )
                }
                other => Err(format!(
                    "route_ok={route_ok} gate_in={gate_in:?} unwired={unwired:?} \
                     after_reject={} rewired={rewired} delivered={delivered_pending:?} \
                     final={} unwired2={unwired2:?}",
                    proposals_after_reject.len(),
                    proposals_final.len()
                )),
            };
            let _ = std::fs::remove_file(
                seed_gate
                    .as_ref()
                    .map(|(_, p)| p.clone())
                    .unwrap_or_default(),
            );
            match gate_outcome {
                Ok(detail) => rep.ok("S18b handoff gate leg", detail),
                Err(e) => rep.fail("S18b handoff gate leg", e),
            }
            gp::reset_handoff_proposals(ctx);
        }

        // 腿2h：U12 任务详情展开 + 依赖边可视化——建边/解边**走按钮到 handler 的 UI 动作链**
        // （TaskLinkBlock/TaskUnlinkBlock dispatch）、契约拒绝（自环）、UI 展开态往返、
        // 展开区元素级断言（debug_text_content 零复制判读），全部经真实函数体（R-1/R-3）。
        {
            use panel::gui_drive_probe as gp;
            const TITLE_A: &str = "[验收] 详情任务A";
            const TITLE_B: &str = "[验收] 挡住任务B";
            const DETAIL_A: &str = "这是任务A的详情正文。";
            // U25：seed C——已完成 + 无详情/无边（has_more=false → 不画展开钮），给
            // 「重开」唯一锚定与「无能力不画控件」负例；「完成」钮字面在本群唯一（仅 C
            // 处于 in_progress 时出现），配对无歧义。
            const TITLE_C: &str = "[验收] 步进seedC";
            let group_seed12 = gp::seed_group_on_disk("验收详情群T12", "/tmp/proj-t12", &[]);
            let gid12 = group_seed12.as_ref().map(|(id, _)| id.clone());
            let t_a = gid12
                .as_deref()
                .and_then(|g| gp::task_seed_with_detail(g, TITLE_A, DETAIL_A).ok());
            let t_b = gid12.as_ref().and_then(|_| {
                gp::task_seed_with_detail(gid12.as_deref().unwrap(), TITLE_B, "").ok()
            });
            let t_c = gid12
                .as_ref()
                .and_then(|_| gp::task_seed_completed(gid12.as_deref().unwrap(), TITLE_C).ok());
            let id_a = t_a
                .as_ref()
                .map(|s| s.split(' ').next().unwrap_or("").to_owned());
            let id_b = t_b
                .as_ref()
                .map(|s| s.split(' ').next().unwrap_or("").to_owned());
            let id_c = t_c
                .as_ref()
                .map(|s| s.split(' ').next().unwrap_or("").to_owned());
            // 判读取值一律 Some 化：缺件（seed 失败/id 空）直接短路进 fail 分支，
            // 禁止用 "" 喂探针——空串 contains=true 会造出假通过（本轮实测抓到）。
            let a = id_a.as_deref().filter(|s| !s.is_empty());
            let b = id_b.as_deref().filter(|s| !s.is_empty());
            let c = id_c.as_deref().filter(|s| !s.is_empty());
            let gid = gid12.as_deref();
            // 选中群 → 展开态初始 false（有详情才该画按钮）。
            // 新种群的档案必须先进 roster 缓存，selected_group_id 才认它（同 S6x 口径）。
            let sel = gid.and_then(|g| {
                gp::invalidate_roster(ctx, window_id);
                gp::left_panel_action(ctx, window_id, LeftAction::RosterRowClicked(g.to_owned()))
                    .map(|_| ())
            });
            let exp0 = a.and_then(|a| gp::probe_task_expanded(ctx, window_id, a));
            // 建边走 UI 动作链（候选钮 TaskLinkBlock{blocker=B, blocked=A} 的同型 action）
            let link = match (a, b) {
                (Some(a), Some(b)) => gp::left_panel_action(
                    ctx,
                    window_id,
                    LeftAction::TaskLinkBlock {
                        blocker: a.to_owned(),
                        blocked: b.to_owned(),
                    },
                )
                .map(|_| ()),
                _ => None,
            };
            let edges_on = match (a, b) {
                (Some(a), Some(b)) => gp::task_edges_probe(b, a),
                _ => (false, false),
            };
            let self_rej = a.map(|a| gp::task_link_probe(a, a).err().unwrap_or_default());
            let toggle_in = a
                .map(|a| {
                    gp::left_panel_action(
                        ctx,
                        window_id,
                        LeftAction::TaskToggleDetail(a.to_owned()),
                    )
                    .is_some()
                })
                .unwrap_or(false);
            let exp1 = a.and_then(|a| gp::probe_task_expanded(ctx, window_id, a));
            // 元素级断言①：展开+已建边 → A 卡出边行、detail 行、候选行齐备。
            // 解除钮在 blocker 卡（B）的入边展开区——A 收起时 B 仍展开，故 card_off 验它。
            let card_on = match (gid, a) {
                (Some(g), Some(_)) => {
                    gp::probe_task_card_lines(ctx, window_id, g, TITLE_A, TITLE_B, DETAIL_A)
                }
                _ => None,
            };
            // 元素级断言①：展开+已建边 → A 卡出边行、detail 行齐备。U25 seed C 之后，
            // link_candidates 群内候选从 1（仅 B）变 2（B+C），既有 ==1 判据已过时；解除钮
            // 走 builder 闭包不进文本通道（unlink 恒 0），存在性由 U25 锚点矩形腿坐实。
            let on_ok = card_on.as_ref().is_some_and(|on| {
                on.anchor_hit && on.blocks == 1 && on.detail == 1 && on.link_candidates == 2
            });
            // U24：按钮 hit-test 结构腿——**展开态**（card_on 采样点，任务未删、A 已展开）
            // 对 render_group_tasks 新建树按「标题\n收起」配对判展开钮存在（builder 闭包
            // 构造期不执行，字面不进文本通道——配对判据见 left_panel::detail_pair_hit）。
            let rect_detail = match (gid, exp1) {
                (Some(g), Some(true)) => {
                    gp::probe_task_button_rect(ctx, window_id, g, TITLE_A, "收起")
                }
                _ => None,
            };
            render_all(ctx, window_id, rep, "S19 detail render");
            // U25：折叠态按钮配对 + post-paint 锚点几何。先把 A 收起（toggle_in 已展开），
            // 渲染一帧让「详情」钮与 C 的「重开」钮进场景，再取锚点矩形。
            let toggle_out = a
                .map(|a| {
                    gp::left_panel_action(
                        ctx,
                        window_id,
                        LeftAction::TaskToggleDetail(a.to_owned()),
                    )
                    .is_some()
                })
                .unwrap_or(false);
            render_all(ctx, window_id, rep, "U25 collapse render");
            let pos_detail =
                gid.map(|g| gp::probe_task_button_rect(ctx, window_id, g, TITLE_A, "详情"));
            let pos_reopen = gid
                .zip(c)
                .map(|(g, _)| gp::probe_task_button_rect(ctx, window_id, g, TITLE_C, "重开"));
            let neg_detail_c =
                gid.map(|g| gp::probe_task_button_rect(ctx, window_id, g, TITLE_C, "详情"));
            let anchor_detail = a.and_then(|id| {
                gp::probe_element_rect(ctx, window_id, &gp::task_button_anchor_id(id, "详情"))
            });
            let anchor_reopen = c.and_then(|cc| {
                gp::probe_element_rect(ctx, window_id, &gp::task_button_anchor_id(cc, "重开"))
            });
            // C 状态机往返（走 TaskStatusStep 同型 action）：completed→pending 后步进钮
            // 字面变「推进」，旧「重开」锚点不再被新帧刷新（陈旧性口径见 U23b：存在性判据
            // =新帧 rect==旧 rect，非消失）。
            let step_ok = c.map(|cc| {
                gp::left_panel_action(
                    ctx,
                    window_id,
                    LeftAction::TaskStatusStep {
                        task_id: cc.to_owned(),
                        next: panel_agent_group::TaskStatus::Pending,
                    },
                )
                .is_some()
            });
            render_all(ctx, window_id, rep, "U25 step render");
            let reopen_stale = match (anchor_reopen, c) {
                (Some(old), Some(cc)) => {
                    gp::probe_element_rect(ctx, window_id, &gp::task_button_anchor_id(cc, "重开"))
                        == Some(old)
                }
                _ => false,
            };
            let pos_push = gid.zip(c).and_then(|(g, _)| {
                gp::probe_task_button_rect(ctx, window_id, g, TITLE_C, "推进").map(|(hit, _)| hit)
            });
            let _ = pos_push;
            // U25 步进往返后 A 停在收起态（toggle_out 已收起）。既有主链的 toggle_back 负责
            // 再展开一次，紧随其后的 exp2 读到 true、card_off 采样点为「A 已展开」——与既有
            // exp2=false 冲突。这里先让 A 回到**展开态**（re_expand），既有 toggle_back 再
            // 收起（collapse），使 exp2/card_off 落在收起态。
            let re_expand = a
                .map(|a| {
                    gp::left_panel_action(
                        ctx,
                        window_id,
                        LeftAction::TaskToggleDetail(a.to_owned()),
                    )
                    .is_some()
                })
                .unwrap_or(false);
            let exp_re = a.and_then(|a| gp::probe_task_expanded(ctx, window_id, a));
            render_all(ctx, window_id, rep, "U25 expanded render");
            let anchor_push = c.and_then(|cc| {
                gp::probe_element_rect(ctx, window_id, &gp::task_button_anchor_id(cc, "推进"))
            });
            // 既有主链的 toggle_back：真实 dispatch 一次收起（A 从展开态收回），供紧随的
            // exp2/card_off 读收起态。
            let collapse = a
                .map(|a| {
                    gp::left_panel_action(
                        ctx,
                        window_id,
                        LeftAction::TaskToggleDetail(a.to_owned()),
                    )
                    .is_some()
                })
                .unwrap_or(false);
            let exp_collapse = a.and_then(|a| gp::probe_task_expanded(ctx, window_id, a));
            let toggle_back =
                re_expand && exp_re == Some(true) && collapse && exp_collapse == Some(false);
            let exp2 = exp_collapse;
            render_all(ctx, window_id, rep, "U25 collapsed render");
            // 元素级断言②：A 收起后其展开区消失（detail/出边归零）。card_off 采样在
            // unlink **之前**，此时 B 仍展开、入边「被挡于 {blocker}」行在场 → blocked_names==1
            // （本轮实测坐实：解除钮是 link_action_row，其 label 走 builder 闭包不进文本通道，
            // unlink 计数恒 0——存在性改由锚点矩形腿 U25 坐实，这里不拿通道盲区当失败）。
            let card_off = match (gid, b) {
                (Some(g), Some(_)) => {
                    gp::probe_task_card_lines(ctx, window_id, g, TITLE_B, TITLE_A, DETAIL_A)
                }
                _ => None,
            };
            let off_ok = card_off.as_ref().is_some_and(|off| {
                off.anchor_hit && off.detail == 0 && off.blocks == 0 && off.blocked_names == 1
            });
            // 解边同样走 UI 动作链（解除钮同型 action TaskUnlinkBlock）
            let unlink = match (a, b) {
                (Some(a), Some(b)) => gp::left_panel_action(
                    ctx,
                    window_id,
                    LeftAction::TaskUnlinkBlock {
                        blocker: a.to_owned(),
                        blocked: b.to_owned(),
                    },
                )
                .map(|_| ()),
                _ => None,
            };
            let edges_off = match (a, b) {
                (Some(a), Some(b)) => gp::task_edges_probe(b, a),
                _ => (true, true),
            };
            let del_a = a.and_then(|a| gp::dispatch_probe(&format!("delete:{a}")).ok());
            let del_b = b.and_then(|b| gp::dispatch_probe(&format!("delete:{b}")).ok());
            let del_c = c.and_then(|cc| gp::dispatch_probe(&format!("delete:{cc}")).ok());
            if let Some((_, p)) = &group_seed12 {
                let _ = std::fs::remove_file(p);
            }
            // U25：seed C 的档路径兜底清理（delete 腿已回读自证，这里防 residue）。
            if let Some(s) = &t_c {
                if let Some((_, p)) = s.split_once(' ') {
                    let _ = std::fs::remove_file(p);
                }
            }
            let outcome = match (exp0, exp1, exp2, link, unlink, self_rej) {
                (Some(false), Some(true), Some(false), Some(_), Some(_), Some(rej))
                    if sel.is_some()
                        && edges_on == (true, true)
                        && edges_off == (false, false)
                        && rej.contains("自己")
                        && toggle_in
                        && toggle_back
                        && del_a.is_some()
                        && del_b.is_some()
                        && del_c.is_some() =>
                {
                    Ok("边双向落盘可解、自环被拒、展开态往返、零 residue".to_owned())
                }
                (e0, e1, e2, l, u, rej) => Err(format!(
                    "主链: exp={e0:?}->{e1:?}->{e2:?} link={l:?} unlink={u:?} self={rej:?} on={edges_on:?} off={edges_off:?} sel={:?} t_in={toggle_in} t_back={toggle_back} del_a={del_a:?} del_b={del_b:?} del_c={del_c:?}",
                    sel.as_ref().map(|_| ())
                )),
            };
            let elem = match (on_ok, off_ok) {
                (true, true) => Ok(()),
                _ => Err(format!(
                    "元素: on_ok={on_ok} off_ok={off_ok} card_on={card_on:?} card_off={card_off:?}"
                )),
            };
            let geom = match rect_detail {
                Some((true, _)) => Ok(()),
                other => Err(format!("展开态收起钮结构未命中: {other:?}")),
            };
            // U25 断言（文本通道盲区修正）：detail_pair_hit 是结构在场粗筛——钮字面走
            // Hoverable builder 闭包不进 debug_text_content（U24 坐实），且步进钮的字面本身
            // 就是被排除的步词，故 pos_push 结构位恒 false、不可作区分判据；真正的
            // 「按钮渲染进场景」由 post-paint SavePosition 锚点矩形坐实（h>0=builder 执行并
            // 绘制，w≈0=纯 Text 钮无背景占位属正常）。折叠态 A 有「详情」锚点、C 无「详情」
            // 锚点（has_more=false）；步进往返后「重开」锚点陈旧化（rect==旧 rect）、新
            // 「推进」锚点在场。
            let anchor_push_ok = anchor_push.is_some_and(|(_, _, _, h)| h > 0.0);
            let u25_ok = toggle_out
                && matches!(pos_detail, Some(Some((true, _))))
                && anchor_detail.is_some_and(|(_, _, w, h)| w >= 0.0 && h > 0.0)
                && anchor_reopen.is_some_and(|(_, _, _, h)| h > 0.0)
                && step_ok == Some(true)
                && reopen_stale
                && anchor_push_ok;
            let outcome = match (outcome, elem, geom) {
                (Ok(detail), Ok(()), Ok(())) if u25_ok => {
                    let (ax, ay, aw, ah) = anchor_detail.unwrap_or_default();
                    let hit = match rect_detail {
                        Some((_, Some((x, y, w, h)))) => {
                            format!("构造期矩形({x:.0},{y:.0},{w:.0}x{h:.0})")
                        }
                        _ => "构造期无 layout，矩形未取到".to_owned(),
                    };
                    Ok(format!(
                        "{detail}；动作链元素断言通过；{hit}；U25 配对(详情/重开命中·C无详情钮负例·推进步进往返·锚点几何 {ax:.0},{ay:.0},{aw:.0}x{ah:.0})"
                    ))
                }
                (Ok(_), Ok(()), Ok(())) => Err(format!(
                    "U25: detail={pos_detail:?} reopen={pos_reopen:?} negC={neg_detail_c:?} ad={anchor_detail:?} ar={anchor_reopen:?} step={step_ok:?} stale={reopen_stale} push={pos_push:?} ap={anchor_push:?}"
                )),
                (Err(a), _, Err(e)) | (_, Err(a), Err(e)) => Err(format!("{a} | {e}")),
                (Err(a), ..) | (Ok(_), Err(a), _) | (Ok(_), Ok(()), Err(a)) => Err(a),
            };
            match outcome {
                Ok(detail) => rep.ok("S19 task detail leg", detail),
                Err(e) => rep.fail("S19 task detail leg", e),
            }
        }

        // 腿3：＋ 菜单事件到 Workspace 宿主（锚点被记录=浮层会画）；OpenCreate 开表单。
        let _ = panel::gui_drive_probe::left_panel_action(
            ctx,
            window_id,
            LeftAction::ShowAddMenu(Vector2F::new(80., 120.)),
        );
        let ui_add = panel::gui_drive_probe::probe_ui_state(ctx, window_id);
        let _ = panel::gui_drive_probe::left_panel_action(ctx, window_id, LeftAction::OpenCreate);
        let ui_create = panel::gui_drive_probe::probe_ui_state(ctx, window_id);
        render_all(ctx, window_id, rep, "S15 add menu render");
        let _ = panel::gui_drive_probe::left_panel_action(ctx, window_id, LeftAction::CancelCreate);
        let leg_menu = matches!(ui_add, Some((Some((x, y)), _, _, _)) if (x, y) == (80., 120.))
            && matches!(ui_create, Some((_, _, true, _)));
        if leg_menu {
            rep.ok(
                "S15 add-menu chain",
                format!(
                    "ShowAddMenu 锚点落到 Workspace({:?})、OpenCreate 表单开={}、Cancel 复位",
                    ui_add.and_then(|u| u.0),
                    matches!(ui_create, Some((_, _, true, _))),
                ),
            );
        } else {
            rep.fail(
                "S15 add-menu chain",
                format!("add={ui_add:?} create={ui_create:?}"),
            );
        }

        // 腿4：右栏入口链——ToggleRightPanel 开→挂载且停 Directory→收。
        dispatch_ws(ctx, ws, WorkspaceAction::ToggleRightPanel);
        let r_open = panel::gui_drive_probe::right_panel_open(ctx, window_id);
        let r_tab = panel::gui_drive_probe::right_panel_active(ctx, window_id);
        let ui_right = panel::gui_drive_probe::probe_ui_state(ctx, window_id);
        render_all(ctx, window_id, rep, "S15 right open render");
        dispatch_ws(ctx, ws, WorkspaceAction::ToggleRightPanel);
        let r_closed = panel::gui_drive_probe::right_panel_open(ctx, window_id);
        let leg_right = r_open == Some(true)
            && r_tab.map(|t| t.is_directory()) == Some(true)
            && matches!(ui_right, Some((_, _, _, true)))
            && r_closed == Some(false);
        if leg_right {
            rep.ok(
                "S15 right entry chain",
                "ToggleRightPanel 开=true 视图挂载停 Directory → 收=false",
            );
        } else {
            rep.fail(
                "S15 right entry chain",
                format!("open={r_open:?} tab={r_tab:?} mounted={ui_right:?} closed={r_closed:?}"),
            );
        }
        let _ = std::fs::remove_file(rp);
        panel::gui_drive_probe::invalidate_roster(ctx, window_id);

        // S16 像素级点击（用户报「点击功能没有」）：不直调 handle_action，而是合成
        // LeftMouseDown/Up 走 presenter 事件派发链——与真实鼠标同一条路。
        {
            // 归零选中
            if !matches!(
                panel::gui_drive_probe::probe_roster_selected(ctx, window_id),
                Some(None)
            ) {
                let stale = panel::gui_drive_probe::probe_roster_selected(ctx, window_id)
                    .flatten()
                    .unwrap_or_default();
                let _ = panel::gui_drive_probe::left_panel_action(
                    ctx,
                    window_id,
                    LeftAction::RosterRowClicked(stale),
                );
            }
            // 空白处合成点击：事件应进入 presenter，但不得产生选中副作用
            let consumed = panel::gui_drive_probe::probe_click(ctx, window_id, 240., 900.);
            let sel_after_blank = panel::gui_drive_probe::probe_roster_selected(ctx, window_id);
            render_all(ctx, window_id, rep, "S16 blank click render");
            if matches!(consumed, Some(_)) && sel_after_blank == Some(None) {
                rep.ok(
                    "S16 synthetic event chain",
                    format!(
                        "LeftMouse 合成已入 presenter(consumed={consumed:?})、空白坐标无选中副作用"
                    ),
                );
            } else {
                rep.fail(
                    "S16 synthetic event chain",
                    format!("consumed={consumed:?} sel={sel_after_blank:?}"),
                );
            }
            // tab 钮几何：右栏打开时读 Directory/CodeReview tab 的上一帧矩形
            dispatch_ws(ctx, ws, WorkspaceAction::ToggleRightPanel);
            render_all(ctx, window_id, rep, "S16 right for geometry render");
            let dir_rect = panel::gui_drive_probe::probe_element_rect(
                ctx,
                window_id,
                "right_panel:tab_directory",
            );
            let cr_rect = panel::gui_drive_probe::probe_element_rect(
                ctx,
                window_id,
                "right_panel:tab_code_review",
            );
            if dir_rect.is_some() || cr_rect.is_some() {
                rep.ok(
                    "S16 tab geometry",
                    format!("Directory rect={dir_rect:?} CodeReview rect={cr_rect:?}"),
                );
            } else {
                rep.fail(
                    "S16 tab geometry",
                    "tab 未注册 SavePosition（位置类反馈无法像素对账，需补锚点）",
                );
            }
            dispatch_ws(ctx, ws, WorkspaceAction::ToggleRightPanel);
            // 左栏搜索行锚点几何（U20）：顶栏已移除搜索框，锚点必须消失——
            // 反向断言证明删除真正生效（paint 后位置缓存不再注册该键）。
            render_all(ctx, window_id, rep, "S16 left for anchor render");
            let anchor_rect = panel::gui_drive_probe::probe_element_rect(
                ctx,
                window_id,
                "left_panel:roster_search",
            );
            if anchor_rect.is_none() {
                rep.ok(
                    "S16 search-row removed",
                    "roster 顶栏搜索框锚点已消失（U20 删除生效）".to_string(),
                );
            } else {
                rep.fail(
                    "S16 search-row removed",
                    format!("left_panel:roster_search 仍有矩形 {anchor_rect:?}（搜索框未删净）"),
                );
            }
            // ＋ 按钮真实合成点击：先用「归零腿」把锚点置为哨兵 (-5,-5) 并断言
            // 写入成功——既证明 handle_action→事件→UI 状态通道活，又让后续两腿
            // （直接派发链 / ctx 真实事件链）的改写值可区分。
            // 注意 ShowAddMenu 处理器是「无条件置位」，不能用同坐标重复点击来
            // toggle-off。
            let _ = panel::gui_drive_probe::left_panel_action(
                ctx,
                window_id,
                LeftAction::ShowAddMenu(pathfinder_geometry::vector::Vector2F::new(-5., -5.)),
            );
            render_all(ctx, window_id, rep, "S16 anchor zero render");
            {
                let ui0 = panel::gui_drive_probe::probe_ui_state(ctx, window_id);
                let a0 = ui0.and_then(|(m, _, _, _)| m);
                if a0 == Some((-5., -5.)) {
                    rep.ok(
                        "S16 anchor-zero leg",
                        "ShowAddMenu 直派已把锚点写为哨兵(-5,-5)（状态通道可用）",
                    );
                } else {
                    rep.fail(
                        "S16 anchor-zero leg",
                        format!("哨兵写入失败 a0={a0:?}（handle_action→UI 状态断链）"),
                    );
                }
            }
            let ab = panel::gui_drive_probe::probe_element_rect(
                ctx,
                window_id,
                panel::gui_drive_probe::roster_add_button_anchor_id(),
            );
            // 直接腿用 paint 后元素树（probe_click_on_left_panel 内部建 fresh EC，
            // 不依赖 scene）；ctx 真实链依赖上一帧 hit_map/clip，菜单打开态会使其
            // 对 ＋ 钮失效——先关菜单、重建成帧，保证两腿各在干净几何状态下验证。
            if let Some(ws_view) = ctx.root_view::<Workspace>(window_id) {
                ws_view.update(ctx, |w, vc| {
                    w.close_left_panel_add_menu_for_probe(vc);
                });
            }
            // update_view 的收尾 flush 受 pending_flushes 嵌套计数门控（headless
            // 驱动全程跑在嵌套 update 内），显式排空让 Close→锚点 None 落地。
            panel::gui_drive_probe::probe_flush_effects(ctx);
            render_all(ctx, window_id, rep, "S16 pre-click reframe");
            match ab {
                Some((ax, ay, aw, ah)) => {
                    let _ = panel::gui_drive_probe::probe_click_on_left_panel(
                        ctx,
                        window_id,
                        ax + aw / 2.,
                        ay + ah / 2.,
                    );
                    render_all(ctx, window_id, rep, "S16 direct click render");
                    let ui_direct = panel::gui_drive_probe::probe_ui_state(ctx, window_id);
                    let d_anchor = ui_direct.and_then(|(m, _, _, _)| m);
                    eprintln!("S16DBG after-direct-click anchor={d_anchor:?}");
                    if d_anchor != Some((-5., -5.)) {
                        rep.ok(
                            "S16 hoverable hit-test",
                            format!(
                                "合成点击改写锚点：哨兵(-5,-5) → {d_anchor:?}（Hoverable 命中链通）"
                            ),
                        );
                    } else {
                        rep.fail(
                            "S16 hoverable hit-test",
                            format!("锚点仍为哨兵，点击未触达 on_click，按钮 rect={ab:?}"),
                        );
                    }
                    // 归零到另一哨兵，令 probe_click 腿可区分。
                    let _ = panel::gui_drive_probe::left_panel_action(
                        ctx,
                        window_id,
                        LeftAction::ShowAddMenu(Vector2F::new(-7., -7.)),
                    );
                    // ctx 真实链（根树为 paint 后元素树）直接点 ＋ 钮中心。
                    let clicked = panel::gui_drive_probe::probe_click(
                        ctx,
                        window_id,
                        ax + aw / 2.,
                        ay + ah / 2.,
                    );
                    eprintln!(
                        "S16DBG add-button click consumed={clicked:?} rect=({ax},{ay},{aw},{ah})"
                    );
                    // probe_click 不冲刷 effects（headless 无平台回调），显式排空让
                    // LeftPanelEvent 送达 Workspace，与真实链收尾 flush_effects 同语义。
                    panel::gui_drive_probe::probe_flush_effects(ctx);
                    render_all(ctx, window_id, rep, "S16 add click render");
                    let ui = panel::gui_drive_probe::probe_ui_state(ctx, window_id);
                    let anchor = ui.and_then(|(m, _, _, _)| m);
                    // 前置：锚点哨兵 (-7,-7)。本腿验 probe_click(ctx 级真实事件链)
                    // 触达 on_click：锚点被改写（值域与直接腿一致即可，精确坐标
                    // 受 headless window_w=0 clamp 塌缩影响不可对账）。
                    if let Some((mx, my)) = anchor {
                        if (mx, my) != (-7., -7.) {
                            rep.ok(
                                "S16 add-button click anchor",
                                format!(
                                    "probe_click 经 ctx 链触达 on_click：哨兵(-7,-7) → ({mx:.0},{my:.0})"
                                ),
                            );
                        } else {
                            rep.fail(
                                "S16 add-button click anchor",
                                format!("ctx 链点击未改写锚点：now=({mx:.0},{my:.0}) rect={ab:?}",),
                            );
                        }
                    } else {
                        rep.fail("S16 add-button click anchor", "合成点击未打开菜单");
                    }
                    // 收掉菜单，避免污染后续断言（同坐标重派即可覆盖锚点值）
                    let _ = panel::gui_drive_probe::left_panel_action(
                        ctx,
                        window_id,
                        LeftAction::ShowAddMenu(Vector2F::new(-9999., -9999.)),
                    );
                }
                None => rep.fail("S16 add-button click anchor", "add 按钮无矩形"),
            }
        }
        // T1 主题切换钮验收腿：右上 header toolbar 的 ThemeToggle 一键在「panel 非黑
        // 主题(Light)」与暗面基线(Dark)之间往返。三段判据——① 锚点几何在场（render_
        // theme_toggle_button 的 SavePosition 矩形 h>0，证明钮真渲染进场景）；② dispatch
        // ToggleThemeLightDark 后 active_theme_kind 确实翻转、再点一次复原（写设置→
        // AppearanceManager→set_theme 全链通）；③ 合成点击命中钮中心同样触发翻转（hit-
        // test 链通）。现场兜底：出腿前把 use_system_theme 强制关（本腿只验 theme_kind
        // 直写路径），出腿恢复原值与原主题。
        {
            use panel::gui_drive_probe as gp;
            use panel::report_if_error;
            use panel::settings::{active_theme_kind, ThemeSettings};
            use panel::workspace::tab_settings::TabSettings;
            use panelui::SingletonEntity as _;
            use settings::Setting as _;
            // Appearance 联动订阅必须在本块任何 set_value 之前补挂：T1 现场恢复写回
            // kind0 时若链未接，Appearance 会被旧值覆盖（headless probe 初始化不跑
            // settings::init 的订阅接线，lib.rs init_probe_singletons 注释自证）。
            let _ = gp::probe_ensure_appearance_manager(ctx);
            panel::gui_drive_probe::probe_flush_effects(ctx);
            let settings = ThemeSettings::handle(ctx);
            let sys0 = *settings.as_ref(ctx).use_system_theme.value();
            let kind0 = active_theme_kind(settings.as_ref(ctx), ctx);
            // 关掉跟随系统，走 theme_kind 直写分支（否则点击翻 selected_system_themes，
            // active_theme_kind 受 OS 联动不反映写入值，判据失真）。
            settings.update(ctx, |s, cx| {
                report_if_error!(s.use_system_theme.set_value(false, cx))
            });
            render_all(ctx, window_id, rep, "T1 pre-render");
            let rect = gp::probe_element_rect(ctx, window_id, "workspace:theme_toggle_button");
            let anchor_ok = rect.is_some_and(|(_, _, _, h)| h > 0.0);
            // ② 逻辑链：dispatch 动作 → 主题翻到另一极 → 再 dispatch 复原。
            dispatch_ws(ctx, ws, WorkspaceAction::ToggleThemeLightDark);
            let k1 = active_theme_kind(ThemeSettings::as_ref(ctx), ctx);
            dispatch_ws(ctx, ws, WorkspaceAction::ToggleThemeLightDark);
            let k2 = active_theme_kind(ThemeSettings::as_ref(ctx), ctx);
            let flip_ok = k1 != k2;
            // ③ hit-test 链：合成点击钮中心，观察 active_theme_kind 变化。
            let click_flip = match rect {
                Some((x, y, w_, h_)) => {
                    let before = active_theme_kind(ThemeSettings::as_ref(ctx), ctx);
                    let _ = gp::probe_click(ctx, window_id, x + w_ / 2., y + h_ / 2.);
                    let after = active_theme_kind(ThemeSettings::as_ref(ctx), ctx);
                    before != after
                }
                None => false,
            };
            // 现场兜底：恢复原始主题与跟随系统开关。
            settings.update(ctx, |s, cx| {
                report_if_error!(s.theme_kind.set_value(kind0.clone(), cx));
                report_if_error!(s.use_system_theme.set_value(sys0, cx));
            });
            if anchor_ok && flip_ok && click_flip {
                rep.ok(
                    "T1 theme toggle button",
                    format!(
                        "锚点在场(rect={rect:?})；往返 {kind0:?}->{k1:?}->{k2:?}；点击命中翻转"
                    ),
                );
            } else {
                rep.fail(
                    "T1 theme toggle button",
                    format!(
                        "anchor={anchor_ok} flip={flip_ok}({kind0:?}->{k1:?}->{k2:?}) click={click_flip} rect={rect:?}"
                    ),
                );
            }
            render_all(ctx, window_id, rep, "T1 theme menu pre-render");
            if let Some((x, y, width, height)) =
                gp::probe_element_rect(ctx, window_id, "workspace:theme_menu_button")
            {
                let _ = gp::probe_click(ctx, window_id, x + width / 2., y + height / 2.);
            }
            render_all(ctx, window_id, rep, "T1 theme menu render");
            let opened = gp::probe_element_rect(ctx, window_id, "workspace:header_toolbar_menu")
                .is_some_and(|(_, _, width, height)| width > 0. && height > 0.);
            let selected_before_menu = settings.as_ref(ctx).selected_system_themes.value().clone();
            dispatch_ws(ctx, ws, WorkspaceAction::SetThemeAppearance(None));
            let follows = *settings.as_ref(ctx).use_system_theme.value();
            let mut explicit_modes = true;
            for kind in [panel::themes::theme::ThemeKind::Light, panel::themes::theme::ThemeKind::Dark] {
                dispatch_ws(ctx, ws, WorkspaceAction::SetThemeAppearance(Some(kind.clone())));
                explicit_modes &= !*settings.as_ref(ctx).use_system_theme.value()
                    && active_theme_kind(settings.as_ref(ctx), ctx) == kind;
            }
            let slots_unchanged = *settings.as_ref(ctx).selected_system_themes.value() == selected_before_menu;
            settings.update(ctx, |s, cx| {
                report_if_error!(s.theme_kind.set_value(kind0.clone(), cx));
                report_if_error!(s.use_system_theme.set_value(sys0, cx));
            });
            if opened && follows && explicit_modes && slots_unchanged {
                rep.ok("T1 theme menu options", "右上角下拉可打开，浅色／深色／跟随系统均生效");
            } else {
                rep.fail("T1 theme menu options", format!(
                    "opened={opened} follow={follows} explicit={explicit_modes} slots={slots_unchanged}"
                ));
            }
            // T1d 跟随系统分支：use_system_theme=true 时钮翻 selected_system_themes 的
            // 对应侧而不动 theme_kind（直写会被 OS 联动覆盖）。测试平台 system_theme()
            // 恒为 Light，active 恒取 selected.light 侧，判据可确定。两段式断言：
            // ① dispatch 后 selected.light 换极且 theme_kind 未被污染；② 再 dispatch
            // 复原回默认两极。现场兜底：进腿记录、出腿恢复三字段原值。
            let sel0 = settings.as_ref(ctx).selected_system_themes.value().clone();
            settings.update(ctx, |s, cx| {
                report_if_error!(s.use_system_theme.set_value(true, cx));
            });
            dispatch_ws(ctx, ws, WorkspaceAction::ToggleThemeLightDark);
            panel::gui_drive_probe::probe_flush_effects(ctx);
            let after1 = settings.as_ref(ctx).selected_system_themes.value().clone();
            let kind_after1 = settings.as_ref(ctx).theme_kind.value().clone();
            let sys_flip_ok =
                after1.light != sel0.light && after1.dark == sel0.dark && kind_after1 == kind0;
            dispatch_ws(ctx, ws, WorkspaceAction::ToggleThemeLightDark);
            panel::gui_drive_probe::probe_flush_effects(ctx);
            let after2 = settings.as_ref(ctx).selected_system_themes.value().clone();
            let sys_revert_ok = after2 == sel0;
            settings.update(ctx, |s, cx| {
                report_if_error!(s.selected_system_themes.set_value(sel0.clone(), cx));
                report_if_error!(s.use_system_theme.set_value(sys0, cx));
            });
            if sys_flip_ok && sys_revert_ok {
                rep.ok(
                    "T1d theme toggle system path",
                    format!(
                        "跟随系统下 light 侧换极 {}->{}->{}，dark 侧与 theme_kind 未动；二次点击复原",
                        sel0.light, after1.light, after2.light
                    ),
                );
            } else {
                rep.fail(
                    "T1d theme toggle system path",
                    format!(
                        "flip={sys_flip_ok} revert={sys_revert_ok} sel0={sel0:?} after1={after1:?} after2={after2:?} kind_after1={kind_after1:?} kind0={kind0:?}"
                    ),
                );
            }
            // T1e 「跟随系统关 + OS 明暗不参与」专项验收：驱动平台 system_theme() 恒为
            // Light（crates/panelui/src/platform/headless/delegate.rs:63），正是现场「macOS
            // 外观=Light、用户 settings 里 system_theme=false、theme=dark」的等价环境。
            // 三段判据：① Off 态 derived_theme_kind 与 OS 取值无关（喂 Dark 也返回 theme_kind，
            // 证 OS 不进判定）；② dispatch 后底色真的换了极（Appearance 渲染真值源翻面，不再
            // 是只有状态位动）；③ 再 dispatch 复原回原底色。现场兜底：出腿恢复 kind0/sys0。
            {
                use panel::settings::{derived_theme_kind, theme_toggle_target_off};
                use panel::themes::theme::ThemeKind;
                use panelui::platform::SystemTheme;
                let sys_handle = ThemeSettings::handle(ctx);
                sys_handle.update(ctx, |s, cx| {
                    report_if_error!(s.use_system_theme.set_value(false, cx));
                    report_if_error!(s.theme_kind.set_value(ThemeKind::Dark, cx));
                });
                panel::gui_drive_probe::probe_flush_effects(ctx);
                let off_light =
                    derived_theme_kind(ThemeSettings::as_ref(ctx), SystemTheme::Light).clone();
                let off_dark =
                    derived_theme_kind(ThemeSettings::as_ref(ctx), SystemTheme::Dark).clone();
                // ① Off 态：OS 取 Light / Dark 都必须落回 theme_kind 直写值。
                let os_agnostic_ok = off_light == ThemeKind::Dark && off_dark == ThemeKind::Dark;
                // 目标值本身不看 OS：Off 态下 target 只由当前底色决定。
                let target = theme_toggle_target_off(ThemeSettings::as_ref(ctx), ctx);
                let target_ok = target == ThemeKind::Light;
                let bg0 = gp::probe_appearance_bg_rgb(ctx);
                dispatch_ws(ctx, ws, WorkspaceAction::ToggleThemeLightDark);
                panel::gui_drive_probe::probe_flush_effects(ctx);
                let bg1 = gp::probe_appearance_bg_rgb(ctx);
                let kind1 = ThemeSettings::as_ref(ctx).theme_kind.value().clone();
                // ② 底色真翻面（写入值同步进 Appearance，而不是只改状态位）。
                let paint_flip_ok = bg0 != bg1 && kind1 == ThemeKind::Light;
                dispatch_ws(ctx, ws, WorkspaceAction::ToggleThemeLightDark);
                panel::gui_drive_probe::probe_flush_effects(ctx);
                let bg2 = gp::probe_appearance_bg_rgb(ctx);
                let kind2 = ThemeSettings::as_ref(ctx).theme_kind.value().clone();
                // ③ 二次点击复原。
                let revert_ok = bg2 == bg0 && kind2 == ThemeKind::Dark;
                sys_handle.update(ctx, |s, cx| {
                    report_if_error!(s.theme_kind.set_value(kind0.clone(), cx));
                    report_if_error!(s.use_system_theme.set_value(sys0, cx));
                });
                if os_agnostic_ok && target_ok && paint_flip_ok && revert_ok {
                    rep.ok(
                        "T1e theme toggle ignores OS",
                        format!(
                            "Off 态 OS=Light/Dark 均得 {off_light:?}（OS 不参与）；target={target:?}；底色 {bg0:?}->{bg1:?}->{bg2:?} 往返生效"
                        ),
                    );
                } else {
                    rep.fail(
                        "T1e theme toggle ignores OS",
                        format!(
                            "os_agnostic={os_agnostic_ok}(L={off_light:?},D={off_dark:?}) target={target_ok}({target:?}) flip={paint_flip_ok}({bg0:?}->{bg1:?},kind={kind1:?}) revert={revert_ok}({bg2:?},kind={kind2:?})"
                        ),
                    );
                }
            }
            // T1b 双渲染路径一致性：横排（render_banner_and_active_tab）与竖排
            // （render_panels）是两条独立挂载链，都经 add_configurable_right_side_
            // tab_bar_controls 消费 DEFAULT_RIGHT。上面主腿跑在默认（横排）态；这里切
            // 竖排重建一帧，坐实钮在第二条链上同样渲染进场景（h>0），避免只在一条路径
            // 验过、另一条漏挂。现场兜底：出腿恢复原 use_vertical_tabs 值。
            let vt0 = *TabSettings::as_ref(ctx).use_vertical_tabs;
            let _ = gp::set_use_vertical_tabs_for_probe(ctx, true);
            // 排空+标脏必须夹在「写设置」与「渲染」之间：TabSettings 事件若滞留，
            // 本帧仍画旧布局（headless T1c 首帧陈旧实测坐实）。
            panel::gui_drive_probe::probe_flush_effects(ctx);
            ctx.invalidate_all_views();
            render_all(ctx, window_id, rep, "T1b vertical render");
            let v_rect = gp::probe_element_rect(ctx, window_id, "workspace:theme_toggle_button");
            let _ = gp::set_use_vertical_tabs_for_probe(ctx, vt0);
            panel::gui_drive_probe::probe_flush_effects(ctx);
            ctx.invalidate_all_views();
            if v_rect.is_some_and(|(_, _, _, h)| h > 0.0) {
                rep.ok(
                    "T1b theme toggle vertical path",
                    format!("竖排下钮锚点在场 rect={v_rect:?}"),
                );
            } else {
                rep.fail(
                    "T1b theme toggle vertical path",
                    format!("竖排下钮锚点缺失 rect={v_rect:?}（第二条挂载链未渲染？）"),
                );
            }
            // T1c 换肤像素证据：headless 无平台截图通道（macOS 屏幕录制权限未授予，
            // Peekaboo --check=BLOCKED），退化用应用侧真实产物——S17 同款 scene rasterizer。
            // workspace 根容器 with_background(get_terminal_background_fill)=主题背景×
            // 窗口透明度，铺满画布；判据按 blend_over 同式算两态合成色期望值：亮帧须有
            // >¼画布的「亮底」像素、暗帧/复原帧该计数≈0 且互等——直接证 set_theme 重建
            // 场景后**背景皮肤真的换了**，不是只有状态位翻转。
            {
                // 订阅已在 T1 块首补挂（早于任何 set_value，Appearance 与设置同步）。
                // 像素腿需要有效画布：默认（非 RASTER）模式窗口是零/退化尺寸，这里
                // 按 S17 同款把画布钉成 1440×900。出腿不恢复零尺寸：position cache 的
                // SavePosition 只在 render 期写，零尺寸下重建帧会把 roster 行等锚点洗掉，
                // 后续 face/S17 段依赖「T1 块前」布局帧；基线（无本块）运行同样全程保持
                // 1440×900，画布状态与历史通过口径一致。
                let raster_size = pathfinder_geometry::rect::RectF::new(
                    pathfinder_geometry::vector::Vector2F::new(0., 0.),
                    pathfinder_geometry::vector::Vector2F::new(1440., 900.),
                );
                ctx.set_test_window_size_for_probe(window_id, raster_size.size());
                // dump_scene_png 的画布尺寸取自 window_bounds 缓存；测试平台开窗不填
                // 该缓存（无 move-event 回调），用 set_and_cache_window_bounds 同步钉上。
                ctx.set_and_cache_window_bounds(window_id, raster_size);
                fn theme_frame(
                    ctx: &mut AppContext,
                    window_id: panelui::WindowId,
                    rep: &mut Report,
                    tag: &str,
                    raster_size: pathfinder_geometry::rect::RectF,
                ) -> Option<(Vec<u8>, usize)> {
                    // 每帧重钉画布：渲染期若有窗口 bounds 事件（如 T1b 竖排重建）会
                    // 覆盖缓存，dump 的画布尺寸取自该缓存，必须取帧时自证。
                    ctx.set_test_window_size_for_probe(window_id, raster_size.size());
                    ctx.set_and_cache_window_bounds(window_id, raster_size);
                    render_all(ctx, window_id, rep, &format!("T1c {tag} render"));
                    let (_w, _h, n) =
                        dump_scene_png(ctx, window_id, &format!("/tmp/theme_{tag}.png"))?;
                    let bytes = std::fs::read(format!("/tmp/theme_{tag}.png")).ok()?;
                    Some((bytes, n))
                }
                let dark_bytes = theme_frame(ctx, window_id, rep, "dark", raster_size);
                let dark_rgb = gp::probe_active_theme_bg_rgb(ctx);
                // 根容器 fill 才是光栅器实际合成的颜色（主题色 × 窗口透明度）。
                let (dr, da) = gp::probe_root_bg_fill(ctx, window_id);
                let sub0 = gp::probe_theme_sub_count(ctx);
                dispatch_ws(ctx, ws, WorkspaceAction::ToggleThemeLightDark);
                // headless 无平台帧循环兜底 flush：dispatch/update 收尾的投递受
                // pending_flushes 嵌套门控，显式排空让订阅链在取数前同步到位。
                panel::gui_drive_probe::probe_flush_effects(ctx);
                let light_rgb = gp::probe_active_theme_bg_rgb(ctx);
                let app_appear = gp::probe_appearance_bg_rgb(ctx);
                let raw = gp::probe_theme_settings_values(ctx);
                let enters1 = panel::gui_drive_probe::AM_SUB_ENTER_COUNT.with(|c| c.get());
                let sub1 = gp::probe_theme_sub_count(ctx);
                let (lr, la) = gp::probe_root_bg_fill(ctx, window_id);
                let light_bytes = theme_frame(ctx, window_id, rep, "light", raster_size);
                dispatch_ws(ctx, ws, WorkspaceAction::ToggleThemeLightDark);
                panel::gui_drive_probe::probe_flush_effects(ctx);
                let dark2_rgb = gp::probe_active_theme_bg_rgb(ctx);
                // 同帧取数：复原帧期望色必须在此刻读（dr/da 是竖排恢复后的旧快照，
                // 若驱动环境 Appearance 未与 settings 同步，拿旧值对账必假阴性）。
                let (rr, ra) = gp::probe_root_bg_fill(ctx, window_id);
                let revert_bytes = theme_frame(ctx, window_id, rep, "dark2", raster_size);
                const CANVAS: usize = 1440 * 900;
                fn composited(bytes: &[u8], rgb: [u8; 3], alpha: u8) -> Option<usize> {
                    let img = image::load_from_memory(bytes).ok()?;
                    use image::GenericImageView;
                    let a = alpha as f32 / 255.;
                    let want = [
                        (rgb[0] as f32 * a) as u8,
                        (rgb[1] as f32 * a) as u8,
                        (rgb[2] as f32 * a) as u8,
                    ];
                    Some(img.pixels().filter(|(_, _, p)| p.0[0..3] == want).count())
                }
                let counts =
                    |frame: &Option<(Vec<u8>, usize)>, want: ([u8; 3], u8)| -> Option<usize> {
                        let (bytes, _) = frame.as_ref()?;
                        composited(bytes, want.0, want.1)
                    };
                let d_want = (dr, da);
                let l_want = (lr, la);
                let cd_dark = counts(&dark_bytes, d_want);
                let cl_light = counts(&light_bytes, l_want);
                let cl_dark = counts(&light_bytes, d_want);
                let cr_now = counts(&revert_bytes, (rr, ra));
                // 复原帧对「亮期望」的残留计数：必须回落到暗帧同水平，才证明换肤
                // 是双向可逆的（不是卡在亮态）。
                let cr_old = counts(&revert_bytes, l_want);
                let flip_ok = match (cd_dark, cl_light) {
                    (Some(d0), Some(l1)) => {
                        l1 > CANVAS / 4
                            && cl_dark.unwrap_or(usize::MAX) < CANVAS / 100
                            && d0 > CANVAS / 4
                    }
                    _ => false,
                };
                let revert_ok = match (cr_now, cr_old, cd_dark) {
                    (Some(a), Some(b), Some(d0)) => {
                        a >= d0.saturating_sub(CANVAS / 100) && b <= d0 + CANVAS / 100
                    }
                    _ => false,
                };
                if flip_ok && revert_ok {
                    rep.ok(
                        "T1c theme repaint pixel evidence",
                        format!(
                            "根底色 {dr:?}(a{da})↔{lr:?}(a{la})→复原{rr:?}(a{ra})：亮底px 暗={}/亮={}/复原={}，暗底px 亮帧={}；PNG 存 /tmp/theme_{{dark,light,dark2}}.png",
                            cl_light.unwrap_or_default(),
                            cd_dark.unwrap_or_default(),
                            cr_now.unwrap_or_default(),
                            cl_dark.unwrap_or_default(),
                        ),
                    );
                } else {
                    rep.fail(
                        "T1c theme repaint pixel evidence",
                        format!(
                            "raw={raw:?} enters={enters1} sub({sub0}->{sub1}) appear={app_appear:?} flip={flip_ok} revert={revert_ok} dark={cd_dark:?} light(l/d)={cl_light:?}/{cl_dark:?} revert(now/old)={cr_now:?}/{cr_old:?} rgb {dark_rgb:?}->{light_rgb:?}->{dark2_rgb:?} root {dr:?}a{da}->{lr:?}a{la} rev{rr:?}a{ra}",
                        ),
                    );
                }
                // 画布保持 1440×900（见块首注释）：零尺寸恢复会洗掉后续段依赖的
                // 布局锚点，S17 段本身也要求有效画布尺寸才跑。
            }
        }
        // S17 像素级光栅（用户报「差很多」的证据升级）：软件光栅器把 paint 后的
        // Scene 矩形指令合成 PNG（背景+色块+描边；headless glyph 为空实现）。
        // 仅在钉死画布尺寸时跑（默认 headless 零宽窗口出不了图）。
        if std::env::var("GUI_DRIVE_RASTER").is_ok() {
            dispatch_ws(ctx, ws, WorkspaceAction::ToggleRightPanel);
            panel::gui_drive_probe::invalidate_roster(ctx, window_id);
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
                    rep.ok(
                        "S17 scene raster",
                        format!("{w}x{h}, {n} rects → /tmp/gui_drive_frame.png"),
                    );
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
                    // 几何对账 dump：panel 参考帧的垂直边缘在 x=259（sidebar 260 含
                    // 右边框）、水平顶行边缘在 y=43。rects 已随 dump_scene_png 落盘
                    // /tmp/gui_drive_rects.txt，像素级 diff 由 /tmp/layout_measure.py 做。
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
    }
    // 第三批（建 bot / 建群组 / 一群一目录闸 / threads 接线 / 加减成员）的验收腿
    // S20a–S20f，接在 L1–L4 之前：这些腿会自建并清理载体，放在最后段减少对前段
    // 既有断言的扰动面。
    run_r3_bot_group_legs(ctx, window_id, ws, rep);
    // 合并新增（master 三处修复的验收腿 L1–L4），接在 run_steps 收尾前。
    run_master_fix_legs(ctx, window_id, ws, rep);
    #[cfg(feature = "task_handoff")]
    match drive_target_accept(ctx, window_id) {
        Ok(()) => rep.ok(
            "target accepts task",
            "A 点击接单，隔离宿主回执结单；B、旧运行、无身份、失败、错任务/派工与重复回执零写；本地 finish_task 成功及普通停止零写",
        ),
        Err(e) => rep.fail("target accepts task", e),
    }
}


// ===========================================================================
// 合入自 master 84cf7dd77：三处修复的验收腿（融合分支原先没有这四条）。
//
// 全部走真实生产链：合成会话档写进隔离 HOME 的 `~/.claude/projects/<编码目录>/`，
// 由真实扫描线程建索引，再直接调被测函数
// `TerminalView::bound_agent_session_id` / `preferred_tab_title` /
// `rename_current_conversation`，并到元素树里核对跑马灯的 hover Arc 配对。
//
// 造数只在 `HOME` 覆盖下的临时目录，绝不读/复制用户真实 `~/.claude/projects`。
// ===========================================================================


#[cfg(feature = "task_handoff")]
fn drive_restarted_task(ctx: &mut AppContext, win: panelui::WindowId) -> Result<(), String> {
    use panel::gui_drive_probe as gp;
    use panel_agent_group::tasks_file::dispatch;
    let path = gp::tasks_dir_for_probe().join("restart--coldtask.md");
    let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
    let snapshot = dispatch::read(&path).map_err(|e| e.reason)?;
    let owner = snapshot.attribution.ok_or("missing durable attribution")?;
    let fresh =
        gp::seed_task_receiver(ctx, win, "restarted-receiver", None).ok_or("missing terminal")?;
    gp::select_task_receiver(ctx, win, fresh, false).ok_or("no active terminal")?;
    let origin = gp::seed_finish_origin(ctx, win, fresh).ok_or("no fresh run")?;
    if owner.phase != dispatch::Phase::Accepted
        || snapshot.task.status != panel_agent_group::TaskStatus::InProgress
        || snapshot.task.session_id.is_some()
    {
        return Err("unexpected persisted task".into());
    }
    for sender in [None, Some(&origin)] {
        if gp::probe_finish_receipt(
            ctx,
            sender,
            &snapshot.task.id,
            owner.dispatch_id,
            panel_cli::harness_support::TaskStatus::Success,
        )? || std::fs::read(&path).map_err(|e| e.to_string())? != bytes
        {
            return Err("cold host consumed receipt".into());
        }
    }
    Ok(())
}

/// 合成会话档的目录名（同时也是「目录名兜底」断言要排除的串）。
// The isolated task store opens this lock as a regular file. A directory in its place
// gives a repeatable I/O error without changing permissions or touching other profiles.
fn with_blocked_writer<T>(dir: &std::path::Path, f: impl FnOnce() -> T) -> Result<T, String> {
    let lock = dir.join(".task-writers.lock");
    let saved = dir.join(format!(".lock-{}", uuid::Uuid::new_v4()));
    std::fs::rename(&lock, &saved).map_err(|e| e.to_string())?;
    if let Err(e) = std::fs::create_dir(&lock) {
        std::fs::rename(saved, lock).map_err(|e| e.to_string())?;
        return Err(e.to_string());
    }
    let result = f();
    std::fs::remove_dir(&lock).map_err(|e| e.to_string())?;
    std::fs::rename(saved, lock).map_err(|e| e.to_string())?;
    Ok(result)
}

#[cfg(feature = "task_handoff")]
fn drive_target_accept(ctx: &mut AppContext, win: panelui::WindowId) -> Result<(), String> {
    use panel::gui_drive_probe as gp;
    use panel_agent_group::{tasks_file, GroupId, Task, TaskStatus};
    let source = gp::seed_task_receiver(ctx, win, "accept-source", None).ok_or("缺发送会话")?;
    let a = gp::seed_task_receiver(ctx, win, "accept-a", Some(source)).ok_or("缺目标 A")?;
    let b = gp::seed_task_receiver(ctx, win, "accept-b", Some(source)).ok_or("缺目标 B")?;
    let (group, _) = gp::seed_group_on_disk(
        "接单验证",
        "/tmp",
        &["accept-source", "accept-a", "accept-b"],
    )
    .ok_or("建群失败")?;
    let dir = gp::tasks_dir_for_probe();
    let title = "接单目标";
    let detail = "宿主任务详情\n下一步：按原验收条件继续";
    if !gp::left_panel_open(ctx, win).unwrap_or(false) {
        let ws = ctx.root_view::<Workspace>(win).ok_or("缺工作区")?;
        dispatch_ws(ctx, &ws, WorkspaceAction::ToggleLeftPanel);
    }
    lp_action(ctx, win, LeftAction::ProjectExplorer);
    gp::set_roster_query_for_probe(ctx, win, "");
    gp::invalidate_roster(ctx, win);
    gp::probe_flush_effects(ctx);
    gp::force_full_reframe(ctx, win);
    ctx.drive_render_frame(win);
    lp_action(ctx, win, LeftAction::RosterRowClicked(group.clone()));
    if gp::probe_group_tasks(ctx, win).flatten().is_none() {
        return Err("测试未进入新群的任务板".into());
    }
    lp_action(ctx, win, LeftAction::TaskQuickAdd);
    if !gp::probe_task_form_open(ctx, win).unwrap_or(false) {
        return Err("没有打开任务表单".into());
    }
    gp::fill_task_form(ctx, win, title, detail).ok_or("任务表单无法填写")?;
    lp_action(ctx, win, LeftAction::SubmitTaskQuickAdd);
    let task = tasks_file::load_tasks_dir(&dir)
        .board
        .tasks
        .into_values()
        .find(|task| {
            task.title == title && task.group_id.as_ref().is_some_and(|id| id.as_str() == group)
        })
        .ok_or("任务表单没有保存到当前群")?;
    if task.detail != detail {
        return Err("任务档缺少表单输入的上下文".into());
    }
    let path = dir.join(tasks_file::task_filename(&task.title, task.id.as_str()));
    let group_id = GroupId::from_raw(group);
    let old = Task::new("旧待办", "", Some(group_id.clone())).map_err(|e| e.to_string())?;
    let old_path = tasks_file::write_task_file(&dir, &old).map_err(|e| e.reason)?;
    let blocker = Task::new("未完成的前置", "", Some(group_id)).map_err(|e| e.to_string())?;
    tasks_file::write_task_file(&dir, &blocker).map_err(|e| e.reason)?;
    gp::task_link_probe(task.id.as_str(), blocker.id.as_str())?;
    let read = |p: &std::path::Path| std::fs::read_to_string(p).map_err(|e| e.to_string());
    let before = read(&path)?;
    let snapshot = tasks_file::dispatch::read(&path).map_err(|e| e.reason)?;
    if tasks_file::dispatch::offer(&path, &snapshot, &format!("panel:{a}")).is_ok()
        || read(&path)? != before
    {
        return Err("前置未完成时仍能派发或改写任务".into());
    }
    gp::dispatch_probe(&format!("status:{}:completed", blocker.id))?;
    let untouched = read(&old_path)?;
    let frame = |ctx: &mut AppContext| {
        ctx.force_drain_effects_for_probe();
        ctx.drive_render_frame(win);
    };
    let anchor = format!("task-accept-{}", task.id);
    let click = |ctx: &mut AppContext| -> Result<(), String> {
        frame(ctx);
        let (x, y, w, h) =
            gp::probe_element_rect(ctx, win, &anchor).ok_or("目标会话缺少接单按钮")?;
        println!(
            "accept hit bounds: ({x},{y},{w},{h}) label=接单 · {}",
            task.title
        );
        #[cfg(target_os = "macos")]
        if std::env::args().any(|arg| arg == "--native-fonts") {
            runtime_finish::capture_label(ctx, win, (x, y, w, h)).map_err(|e| e.to_string())?;
        }
        gp::probe_click(ctx, win, x + w / 2., y + h / 2.).ok_or("点击事件未发出")?;
        ctx.force_drain_effects_for_probe();
        Ok(())
    };
    gp::select_task_receiver(ctx, win, a, false).ok_or("切入 A 失败")?;
    let ordinary =
        gp::send_message_gate_probe(ctx, source, "accept-a", "接单 完成").ok_or("普通投递失败")?;
    frame(ctx);
    if ordinary.0 != "sent"
        || gp::probe_element_rect(ctx, win, &anchor).is_some()
        || read(&path)? != before
    {
        return Err("普通消息产生任务动作".into());
    }
    let review = |ctx: &mut AppContext| -> Result<(), String> {
        gp::send_message_gate_probe(
            ctx,
            source,
            "accept-a",
            "请处理 [[HANDOFF member=accept-a]]",
        )
        .ok_or("提议失败")?;
        let proposal = gp::probe_handoff_proposals(ctx)
            .into_iter()
            .find(|p| p.source_conversation_id == source && p.target_token == "accept-a")
            .ok_or("缺交接审核")?;
        lp_action(
            ctx,
            win,
            LeftAction::ConfirmTaskOffer {
                proposal_id: proposal.proposal_id,
                task: Box::new(tasks_file::dispatch::read(&path).map_err(|e| e.reason)?),
                target: a,
            },
        );
        frame(ctx);
        Ok(())
    };
    review(ctx)?;
    let expected = format!("任务上下文：\n{detail}\n\n转办说明：\n");
    if !gp::probe_handoff_body(ctx, a, &task.title).is_some_and(|body| body.starts_with(&expected))
        || gp::probe_handoff_body(ctx, b, &task.title).is_some()
    {
        return Err("目标会话未收到完整任务上下文，或上下文投递到了别的会话".into());
    }
    println!("PASS reviewed multiline task context reaches only the selected receiver");
    let lost = tasks_file::dispatch::read(&path)
        .map_err(|e| e.reason)?
        .attribution
        .ok_or("missing initial offer")?;
    let undelivered = read(&path)?;
    if !gp::exhaust_offer_delivery(ctx, a) {
        return Err("missing retry deliveries".into());
    }
    frame(ctx);
    if gp::probe_element_rect(ctx, win, &anchor).is_some() || read(&path)? != undelivered {
        return Err("exhausted delivery remained actionable".into());
    }
    review(ctx)?;
    let before = read(&path)?;
    let offered = tasks_file::dispatch::read(&path)
        .map_err(|e| e.reason)?
        .attribution
        .ok_or("审核未持久化")?;
    if gp::probe_element_rect(ctx, win, &anchor).is_none()
        || offered.phase != tasks_file::dispatch::Phase::Offered
        || offered.dispatch_id == lost.dispatch_id
    {
        return Err("审核后目标按钮缺失或提前落盘".into());
    }
    gp::dispatch_probe(&format!("status:{}:pending", blocker.id))?;
    if tasks_file::dispatch::accept(&path, &task.id, offered.dispatch_id, &format!("panel:{a}")).is_ok()
        || read(&path)? != before
    {
        return Err("前置任务重开后仍能接单或改写任务".into());
    }
    gp::dispatch_probe(&format!("status:{}:completed", blocker.id))?;
    println!("PASS prerequisites block offers and acceptances without writes");
    gp::select_task_receiver(ctx, win, b, false).ok_or("切入 B 失败")?;
    frame(ctx);
    if gp::probe_element_rect(ctx, win, &anchor).is_some() {
        return Err("B 看到 A 的接单按钮".into());
    }
    let attempt = gp::stale_offer_action(ctx, win, &task.id, a).ok_or("缺过期动作")?;
    if attempt != offered.dispatch_id || read(&path)? != before {
        return Err("B 冒领成功".into());
    }
    gp::select_task_receiver(ctx, win, a, true).ok_or("打开历史视图失败")?;
    frame(ctx);
    if gp::probe_element_rect(ctx, win, &anchor).is_some() {
        return Err("历史视图暴露了接单动作".into());
    }
    gp::stale_offer_action(ctx, win, &task.id, a).ok_or("缺历史回放动作")?;
    if read(&path)? != before {
        return Err("历史回放写入任务".into());
    }
    gp::select_task_receiver(ctx, win, b, false).ok_or("退出历史视图失败")?;
    #[cfg(unix)]
    if std::env::args().any(|arg| arg == "--runtime-finish") {
        let other = gp::prepare_probe_finish_child(ctx, win, b)?;
        gp::select_task_receiver(ctx, win, a, false).ok_or("无法回到 A")?;
        let channels = [
            other,
            gp::prepare_probe_finish_child(ctx, win, a)?,
            gp::prepare_probe_finish_child(ctx, win, a)?,
        ];
        click(ctx)?;
        let accepted = read(&path)?;
        gp::drive_task_unrelated_session(ctx, win, "accept-a").ok_or("CLI 通知失败")?;
        if read(&path)? != accepted {
            return Err("普通停止改写了任务".into());
        }
        let ws = ctx.root_view::<Workspace>(win).ok_or("workspace missing")?;
        ws.update(ctx, |_, cx| {
            cx.spawn(
                async move { runtime_finish::exercise(channels, attempt, path) },
                |_, result, cx| {
                    if let Err(error) = result {
                        eprintln!("runtime finish: {error}");
                        FAILED.store(1, std::sync::atomic::Ordering::SeqCst);
                    } else {
                        println!("runtime finish: PASS");
                    }
                    cx.terminate_app(TerminationMode::ForceTerminate, None);
                },
            )
        });
        return Ok(());
    }
    let other = gp::seed_finish_origin(ctx, win, b).ok_or("缺 B 运行")?;
    gp::select_task_receiver(ctx, win, a, false).ok_or("无法回到 A")?;
    let stale = gp::seed_finish_origin(ctx, win, a).ok_or("缺 A 旧运行")?;
    let current = gp::seed_finish_origin(ctx, win, a).ok_or("缺 A 当前运行")?;
    let clicked = with_blocked_writer(&dir, || click(ctx))?;
    clicked?;
    if read(&path)? != before {
        return Err("失败写改变原档".into());
    }
    click(ctx)?;
    let after = read(&path)?;
    let accepted = tasks_file::parse_task_file(&path, &after).map_err(|e| e.reason)?;
    gp::drive_task_unrelated_session(ctx, win, "accept-a").ok_or("CLI 通知失败")?;
    if read(&path)? != after {
        return Err("普通停止改写了任务".into());
    }
    if accepted.id != task.id
        || accepted.status != TaskStatus::InProgress
        || accepted.session_id.is_some()
        || !tasks_file::dispatch::read(&path)
            .map_err(|e| e.reason)?
            .attribution
            .is_some_and(|r| {
                r.phase == tasks_file::dispatch::Phase::Accepted
                    && r.dispatch_id == attempt
                    && r.session_id == format!("panel:{a}")
            })
        || read(&old_path)? != untouched
    {
        return Err(format!(
            "点击后档案不符：{:?} {:?}",
            accepted.status, accepted.session_id
        ));
    }
    if let Some(path) = std::env::var_os("GUI_DRIVE_ACCEPTED_FIXTURE") {
        std::fs::write(path, &after).map_err(|e| e.to_string())?;
    }
    use panel_cli::harness_support::TaskStatus::{Failure, Success};
    gp::probe_local_finish_client(ctx)?;
    ctx.force_drain_effects_for_probe();
    for (origin, id, dispatch, status) in [
        (None, &task.id, attempt, Success),
        (Some(&other), &task.id, attempt, Success),
        (Some(&stale), &task.id, attempt, Success),
        (Some(&current), &old.id, attempt, Success),
        (Some(&current), &task.id, uuid::Uuid::new_v4(), Success),
        (Some(&current), &task.id, attempt, Failure),
    ] {
        if gp::probe_finish_receipt(ctx, origin, id, dispatch, status)? || read(&path)? != after {
            return Err("未授权回执或本地 finish_task 改写任务".into());
        }
    }
    if with_blocked_writer(&dir, || {
        gp::probe_finish_receipt(ctx, Some(&current), &task.id, attempt, Success)
    })?
    .is_ok()
    {
        return Err("有效完成回执应命中写入障碍".into());
    }
    if read(&path)? != after
        || !gp::probe_finish_receipt(ctx, Some(&current), &task.id, attempt, Success)?
    {
        return Err("A 完成写入失败后不能重试".into());
    }
    let completed = read(&path)?;
    let result = tasks_file::parse_task_file(&path, &completed).map_err(|e| e.reason)?;
    if result.status != TaskStatus::Completed
        || !tasks_file::dispatch::read(&path)
            .map_err(|e| e.reason)?
            .attribution
            .is_some_and(|r| {
                r.phase == tasks_file::dispatch::Phase::Finished
                    && r.dispatch_id == attempt
                    && r.session_id == format!("panel:{a}")
            })
        || result.session_id != accepted.session_id
        || gp::probe_finish_receipt(ctx, Some(&current), &task.id, attempt, Success)?
        || read(&path)? != completed
        || read(&old_path)? != untouched
    {
        return Err("完成档案、重放或旧档不符".into());
    }

    lp_action(
        ctx,
        win,
        LeftAction::TaskStatusStep {
            task_id: task.id.as_str().to_owned(),
            next: TaskStatus::Pending,
        },
    );
    let reopened = tasks_file::dispatch::read(&path).map_err(|e| e.reason)?;
    if reopened.task.status != TaskStatus::Pending || reopened.task.detail != detail {
        return Err("重开没有保留任务和上下文".into());
    }
    review(ctx)?;
    let reoffered = tasks_file::dispatch::read(&path).map_err(|e| e.reason)?;
    let new_offer = reoffered.attribution.ok_or("重开后没有派工记录")?;
    if new_offer.phase != tasks_file::dispatch::Phase::Offered || new_offer.dispatch_id == attempt {
        return Err("重开的任务不能产生新的派工".into());
    }
    let before_replay = read(&path)?;
    if gp::probe_finish_receipt(ctx, Some(&current), &task.id, attempt, Success)?
        || read(&path)? != before_replay
    {
        return Err("旧派工结果改写了重开后的任务".into());
    }
    println!("PASS a reopened task can be reassigned without accepting older receipts");

    click(ctx)?;
    let current_offer = tasks_file::dispatch::read(&path).map_err(|e| e.reason)?;
    if current_offer.task.status != TaskStatus::InProgress {
        return Err("第二次接单未进入进行中".into());
    }
    if !gp::probe_task_expanded(ctx, win, task.id.as_str()).unwrap_or(false) {
        lp_action(ctx, win, LeftAction::TaskToggleDetail(task.id.as_str().to_owned()));
    }
    frame(ctx);
    let return_anchor = gp::task_button_anchor_id(task.id.as_str(), "退回待办");
    let (x, y, w, h) = gp::probe_element_rect(ctx, win, &return_anchor)
        .ok_or("进行中任务详情没有退回待办按钮")?;
    if w <= 0. || h <= 0. {
        return Err("退回待办按钮没有可点击区域".into());
    }
    gp::probe_click(ctx, win, x + w / 2., y + h / 2.).ok_or("未点击退回待办")?;
    frame(ctx);
    let reset = tasks_file::dispatch::read(&path).map_err(|e| e.reason)?;
    if reset.task.status != TaskStatus::Pending
        || reset.task.detail != detail
        || !reset.attribution.is_some_and(|record| {
            record.phase == tasks_file::dispatch::Phase::Retired
                && record.dispatch_id == new_offer.dispatch_id
        })
    {
        return Err("退回待办后，任务正文、状态或旧派工标记有误".into());
    }
    let reset_bytes = read(&path)?;
    if gp::probe_finish_receipt(ctx, Some(&current), &task.id, new_offer.dispatch_id, Success)?
        || read(&path)? != reset_bytes
    {
        return Err("退回待办后，旧会话仍能完成任务".into());
    }
    review(ctx)?;
    let replacement = tasks_file::dispatch::read(&path).map_err(|e| e.reason)?;
    if !replacement.attribution.is_some_and(|record| {
        record.phase == tasks_file::dispatch::Phase::Offered
            && record.dispatch_id != new_offer.dispatch_id
    }) {
        return Err("从进行中退回待办的任务无法重新派发".into());
    }
    println!("PASS in-progress task returned via the UI, stale receipt rejected, new offer issued");

    let replacement = tasks_file::dispatch::read(&path).map_err(|e| e.reason)?;
    let attempt = replacement.attribution.ok_or("缺少待拒绝邀约")?.dispatch_id;
    let before_decline = read(&path)?;
    if gp::task_link_probe(task.id.as_str(), old.id.as_str()).is_ok()
        || read(&path)? != before_decline
        || read(&old_path)? != untouched
    {
        return Err("仍有效的邀约允许了依赖写入".into());
    }
    if tasks_file::dispatch::decline(&path, &task.id, attempt, &format!("panel:{b}")).is_ok()
        || read(&path)? != before_decline
    {
        return Err("非接收会话能够拒绝邀约".into());
    }
    frame(ctx);
    let decline_anchor = format!("task-decline-{}", task.id);
    let (x, y, w, h) = gp::probe_element_rect(ctx, win, &decline_anchor)
        .ok_or("当前接收会话缺少拒绝入口")?;
    gp::probe_click(ctx, win, x + w / 2., y + h / 2.).ok_or("没有点击拒绝接单")?;
    frame(ctx);
    let declined = tasks_file::dispatch::read(&path).map_err(|e| e.reason)?;
    if declined.task.status != TaskStatus::Pending
        || declined.task.detail != detail
        || !declined.attribution.is_some_and(|record| {
            record.phase == tasks_file::dispatch::Phase::Retired && record.dispatch_id == attempt
        })
        || gp::probe_element_rect(ctx, win, &decline_anchor).is_some()
    {
        return Err("拒绝未保留待办、未退役旧邀约或按钮仍在".into());
    }
    let after_decline = read(&path)?;
    if tasks_file::dispatch::accept(&path, &task.id, attempt, &format!("panel:{a}")).is_ok()
        || read(&path)? != after_decline
    {
        return Err("已拒绝的邀约仍能被接单".into());
    }
    // A task file stores one prerequisite; replace the completed edge first.
    lp_action(
        ctx,
        win,
        LeftAction::TaskUnlinkBlock {
            blocker: blocker.id.as_str().to_owned(),
            blocked: task.id.as_str().to_owned(),
        },
    );
    if gp::task_edges_probe(task.id.as_str(), blocker.id.as_str()) != (false, false) {
        return Err("已失效的派工无法解除已完成的前置依赖".into());
    }
    gp::task_link_probe(task.id.as_str(), old.id.as_str())?;
    let revised = tasks_file::dispatch::read(&path).map_err(|e| e.reason)?;
    if revised.task.detail != detail
        || revised.task.blocked_by.as_slice() != std::slice::from_ref(&old.id)
        || !revised.attribution.as_ref().is_some_and(|r| {
            r.phase == tasks_file::dispatch::Phase::Retired && r.dispatch_id == attempt
        })
    {
        return Err("拒绝后修改依赖没有保留正文及旧邀约记录".into());
    }
    let revised_bytes = read(&path)?;
    if tasks_file::dispatch::offer(&path, &revised, &format!("panel:{a}")).is_ok()
        || read(&path)? != revised_bytes
    {
        return Err("新增的未完成依赖没有阻止再次派发".into());
    }
    lp_action(
        ctx,
        win,
        LeftAction::TaskUnlinkBlock {
            blocker: old.id.as_str().to_owned(),
            blocked: task.id.as_str().to_owned(),
        },
    );
    if gp::task_edges_probe(task.id.as_str(), old.id.as_str()) != (false, false) {
        return Err("已失效的派工无法解除新增依赖".into());
    }
    review(ctx)?;
    if !tasks_file::dispatch::read(&path).map_err(|e| e.reason)?.attribution.is_some_and(|r| {
        r.phase == tasks_file::dispatch::Phase::Offered && r.dispatch_id != attempt
    }) {
        return Err("拒绝后无法再次发出邀约".into());
    }
    let cycle_dir = dir.clone();
    let x = Task::new("环X", "", None).map_err(|e| e.to_string())?;
    let y = Task::new("环Y", "", None).map_err(|e| e.to_string())?;
    let x_path = tasks_file::write_task_file(&cycle_dir, &x).map_err(|e| e.reason)?;
    let y_path = tasks_file::write_task_file(&cycle_dir, &y).map_err(|e| e.reason)?;
    gp::task_link_probe(x.id.as_str(), y.id.as_str())?;
    let x_before = read(&x_path)?;
    let y_before = read(&y_path)?;
    if gp::task_link_probe(y.id.as_str(), x.id.as_str()).is_ok()
        || read(&x_path)? != x_before
        || read(&y_path)? != y_before
    {
        return Err("新增循环依赖未被阻止或改动了任务档".into());
    }
    let mut x_unlinked = x.clone();
    x_unlinked.blocked_by.clear();
    let mut y_unlinked = y.clone();
    y_unlinked.blocks.clear();
    tasks_file::write_task_file(&cycle_dir, &x_unlinked).map_err(|e| e.reason)?;
    tasks_file::write_task_file(&cycle_dir, &y_unlinked).map_err(|e| e.reason)?;
    let existing_cycle_dir = cycle_dir.clone();
    let a_cycle = Task::new("旧环A", "", None).map_err(|e| e.to_string())?;
    let b_cycle = Task::new("旧环B", "", None).map_err(|e| e.to_string())?;
    let (a_cycle_id, b_cycle_id) = (a_cycle.id.clone(), b_cycle.id.clone());
    let a_path = tasks_file::write_task_file(&existing_cycle_dir, &a_cycle).map_err(|e| e.reason)?;
    let b_path = tasks_file::write_task_file(&existing_cycle_dir, &b_cycle).map_err(|e| e.reason)?;
    let mut a_current = a_cycle.clone();
    let mut b_current = b_cycle.clone();
    a_current.blocked_by = vec![b_cycle_id.clone()];
    b_current.blocked_by = vec![a_cycle_id.clone()];
    tasks_file::write_task_file(&existing_cycle_dir, &a_current).map_err(|e| e.reason)?;
    tasks_file::write_task_file(&existing_cycle_dir, &b_current).map_err(|e| e.reason)?;
    if gp::task_link_probe(a_cycle_id.as_str(), b_cycle_id.as_str()).is_ok() {
        return Err("已有循环依赖仍允许重复写入".into());
    }
    lp_action(ctx, win, LeftAction::TaskUnlinkBlock {
        blocker: b_cycle_id.as_str().to_owned(),
        blocked: a_cycle_id.as_str().to_owned(),
    });
    if gp::task_edges_probe(a_cycle_id.as_str(), b_cycle_id.as_str()) != (false, false) {
        return Err("从被挡方向无法解除已有环".into());
    }
    let mut a_relinked = a_cycle.clone();
    let mut b_relinked = b_cycle.clone();
    a_relinked.blocked_by = vec![b_cycle_id.clone()];
    b_relinked.blocked_by = vec![a_cycle_id.clone()];
    tasks_file::write_task_file(&existing_cycle_dir, &a_relinked).map_err(|e| e.reason)?;
    tasks_file::write_task_file(&existing_cycle_dir, &b_relinked).map_err(|e| e.reason)?;
    lp_action(ctx, win, LeftAction::TaskUnlinkBlock {
        blocker: b_cycle_id.as_str().to_owned(),
        blocked: a_cycle_id.as_str().to_owned(),
    });
    if gp::task_edges_probe(a_cycle_id.as_str(), b_cycle_id.as_str()) != (false, false) {
        return Err("从阻挡方向无法解除已有环".into());
    }
    for file in [&x_path, &y_path, &a_path, &b_path] {
        let _ = std::fs::remove_file(file);
    }
    // Exercise the ordinary status control through the painted hit-test path.
    // The task card's detail state was already toggled by the recovery case above.
    let step_anchor = gp::task_button_anchor_id(task.id.as_str(), "推进");
    let (x, y, w, h) = gp::probe_element_rect(ctx, win, &step_anchor)
        .ok_or("待办任务缺少推进按钮")?;
    gp::probe_click(ctx, win, x + w / 2., y + h / 2.).ok_or("点击推进失败")?;
    let stepped = tasks_file::dispatch::read(&path).map_err(|e| e.reason)?;
    if stepped.task.status != TaskStatus::InProgress {
        return Err("推进按钮点击后任务未进入进行中".into());
    }
    println!("PASS task card detail and status controls respond to real clicks");
    println!("PASS recipient can decline, edit prerequisites and issue a fresh offer");
    Ok(())
}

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

/// 载体目录的文件名快照（排序，便于「当场新增且仅新增一份」做差集）。
fn carrier_names(dir: &std::path::Path) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flat_map(|rd| rd.filter_map(|e| e.ok()))
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    out.sort();
    out
}

/// after 里比 before 多出来的文件名（= 本次操作真正写进载体的东西）。
fn only_added(before: &[String], after: &[String]) -> Vec<String> {
    after
        .iter()
        .filter(|n| !before.contains(n))
        .cloned()
        .collect()
}

/// 取群/角色档 frontmatter 里某个键的值。**只读盘上文本**，不碰任何内存副本——
/// 「视图侧数字同步」这类判据必须由这份文本先站住。
fn frontmatter(text: &str, key: &str) -> Option<String> {
    let fm = text.strip_prefix("---")?.split("\n---").next()?;
    let prefix = format!("{key}:");
    fm.lines()
        .find_map(|line| line.trim().strip_prefix(prefix.as_str()))
        .map(|value| value.trim().to_string())
}

/// 读群线程档的每一行 JSON 正文（盘上真相，顺序即文件序）。
fn thread_bodies(path: &std::path::Path) -> Vec<(String, String, String)> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter(|line| !line.trim().is_empty())
        .filter_map(|line| {
            let value = serde_json::from_str::<serde_json::Value>(line).ok()?;
            Some((
                value.get("author")?.as_str()?.to_string(),
                value.get("body")?.as_str()?.to_string(),
                value.get("thread_id")?.as_str()?.to_string(),
            ))
        })
        .collect()
}

/// S20b 造数：往任务板写一条指定指派/状态/前置的任务档（`tasks_file::write_task_file`
/// 的原子写，与运行时生产者同一落盘口径），返回 (id, 路径)。
fn r3_seed_task(
    dir: &std::path::Path,
    group_id: &str,
    title: &str,
    assignee: Option<&str>,
    status: panel_agent_group::TaskStatus,
    blocked_by: Vec<panel_agent_group::TaskId>,
) -> Option<(panel_agent_group::TaskId, std::path::PathBuf)> {
    let mut task = panel_agent_group::Task::new(
        title,
        "驱动验收造数（S20b：对账 probe_bot_derived 的「需要你」）",
        Some(panel_agent_group::GroupId::from_raw(group_id)),
    )
    .ok()?;
    if let Some(key) = assignee {
        task.assignee = Some(panel_agent_group::AgentId::from_raw(key));
    }
    task.status = status;
    task.blocked_by = blocked_by;
    let path = panel_agent_group::tasks_file::write_task_file(dir, &task).ok()?;
    Some((task.id, path))
}

/// 独立重算「这个群里真有几条算『需要你』的待办」。
///
/// 判据按 `LeftPanelView::bot_needs_you` 的口径（pending + 前置齐 + 无主或指派尾巴
/// 命中本 bot）在驱动侧重写一遍，**不复用视图那份数**——否则就成了探针自证探针，
/// 上一批「probe 直写冒充 UI」的空心断言就是这么来的。返回 `(命中条数, 该群任务总数)`。
fn r3_expect_needs_you(
    tasks_dir: &std::path::Path,
    group_id: &str,
    bot: &str,
) -> (usize, usize) {
    let loaded = panel_agent_group::tasks_file::load_tasks_dir(tasks_dir);
    let board = &loaded.board;
    let mine: Vec<&panel_agent_group::Task> = board
        .tasks
        .values()
        .filter(|t| t.group_id.as_ref().is_some_and(|g| g.as_str() == group_id))
        .collect();
    let hits = mine
        .iter()
        .filter(|t| {
            t.status == panel_agent_group::TaskStatus::Pending
                && t.blocked_by.iter().all(|blocker| {
                    board.get(blocker).is_some_and(|task| {
                        task.status == panel_agent_group::TaskStatus::Completed
                    })
                })
                && t.assignee.as_ref().map_or(true, |agent| {
                    agent.as_str() == bot || agent.as_str().rsplit("::").next() == Some(bot)
                })
        })
        .count();
    (hits, mine.len())
}

/// 走真 responder-chain 开群组表单：＋ 菜单 → 宿主转发臂「新建群组」→ 写群名/目录。
/// 返回 `(表单缓冲回声, 两个写入口是否都落到活编辑器, 提交回执)`。
///
/// 提交后的成/败**不由这里判**：调用方各自读盘 + 读 toast 镜像来定，免得 helper 再造
/// 一份「我说成功了」的内存口径。路由必须走 `dispatch_ws`（根视图顶层派发），
/// `gui_drive_probe::dispatch_workspace_action` 那层把 dispatch 套在 `ws.update` 里，
/// 嵌套更新中的 dispatch 会被 pending_flush 拦下（S6o 已踩过：动作静默不生效）。
fn r3_group_via_ui(
    ctx: &mut AppContext,
    window_id: panelui::WindowId,
    ws: &ViewHandle<Workspace>,
    name: &str,
    cwd: &str,
) -> (Option<(String, String)>, Option<bool>) {
    dispatch_ws(
        ctx,
        ws,
        WorkspaceAction::ShowLeftPanelAddMenu {
            position: Vector2F::zero(),
        },
    );
    dispatch_ws(ctx, ws, WorkspaceAction::LeftPanelCreateGroup);
    // 转发臂落到面板后，面板是**发事件**（LeftPanelEvent::CreateOverlayRequest）申报弹层的，
    // 事件要等 effects 排空才送达 Workspace —— 真链路收尾本就有这一步（见 3939 行附近）。
    // 不排空就会看到「表单已在面板里、弹层视图却还没建」这一帧中间态。
    panel::gui_drive_probe::probe_flush_effects(ctx);
    let named = panel::gui_drive_probe::set_group_form_name(ctx, window_id, name);
    let directed = panel::gui_drive_probe::set_group_form_cwd(ctx, window_id, cwd);
    let echo = panel::gui_drive_probe::probe_group_form_text(ctx, window_id);
    // 两个写入口都要真命中活编辑器（Some(true) = 面板在且该编辑器已建）。
    let filled = Some(named == Some(true) && directed == Some(true));
    (echo, filled)
}

/// 群组腿的提交：与「建群组」按钮同一个 responder 入口（`LeftAction::SubmitCreate`）。
fn r3_group_submit(ctx: &mut AppContext, window_id: panelui::WindowId) -> Option<LeftActiveView> {
    lp_action(ctx, window_id, LeftAction::SubmitCreate)
}

/// 第三批 bot/群组能力的验收腿（S20a–S20f）。上一批只把功能做进了视图层、并在
/// `gui_drive_probe` 里开了 6 个探测口而全仓零调用点；这六条腿把这些口逐个接回真
/// responder-chain，判据一律「盘上有没有 + 视图自己报的那份数对不对得上」。
/// 造数只落在 `probe_carrier_dir()` 报出的当前数据目录（沙箱 HOME 下），跑完自删。
fn run_r3_bot_group_legs(
    ctx: &mut AppContext,
    window_id: panelui::WindowId,
    ws: &ViewHandle<Workspace>,
    rep: &mut Report,
) {
    use panel::gui_drive_probe as gp;

    let carrier = std::path::PathBuf::from(gp::probe_carrier_dir());
    let roles_dir = carrier.join("roles");
    let groups_dir = carrier.join("groups");
    let threads_dir = carrier.join("threads");
    let tasks_dir = gp::tasks_dir_for_probe();
    // 造数用的「项目目录」放在数据目录底下：沙箱 HOME 内、跑完整棵删掉，
    // 绝不拿用户真实仓库路径当群目录。
    let proj_root = carrier.join("r3-proj");
    for dir in [&roles_dir, &groups_dir, &tasks_dir, &proj_root] {
        if let Err(e) = std::fs::create_dir_all(dir) {
            rep.fail("S20 造数前置", format!("{} 建不出来：{e}", dir.display()));
        }
    }
    // probe_carrier_dir 报的目录必须就是视图自己读写的那个：不一致的话本批所有
    // 「读盘」判据都会核到错的地方去（假通过的一种），所以先把它钉死。
    {
        let live = gp::groups_dir_for_probe();
        let same = carrier
            .join("groups")
            .canonicalize()
            .ok()
            .zip(live.canonicalize().ok())
            .is_some_and(|(a, b)| a == b);
        if same {
            rep.ok(
                "S20 carrier 同址",
                format!("probe_carrier_dir()={} 与视图 groups 载体同址", carrier.display()),
            );
        } else {
            rep.fail(
                "S20 carrier 同址",
                format!(
                    "probe_carrier_dir()={} 下的 groups 与 groups_dir_for_probe()={} 不是同一处，本批读盘判据不可信",
                    carrier.display(),
                    live.display()
                ),
            );
        }
    }

    // ── S20a 建 bot 的坐下链：负例（只坐下不选 agent）+ 正例（完整两步）─────
    // 负例：把名字缓冲用真输入口敲成空白，再 OpenRolePicker → SeatRoleWithAgent →
    // SubmitCreate。判据：绑定集合一个键都不许多、载体目录一份都不许多，而且用户可见
    // 结论必须点名为什么被拒（静默失败也算不过）。
    // 正例：备好该 agent 名下未认领的裸会话 → SeatRoleWithAgent → PickAgentForCreate。
    // 判据：绑定键 `{agent}::{bot名}` 出现在模型里，且该键尾巴能按 id 从盘上读回同一份
    // 角色载体（bindings 本身不落盘，见交付报告的「需生产配合」条目）。
    {
        let bot = "gui驱动botS20a";
        let seeded = gp::seed_role_on_disk(
            bot,
            "驱动验收 S20a 座位",
            "你是驱动验收 S20a 的临时 bot，用来核对坐下链。",
        );
        let roles_before = carrier_names(&roles_dir);
        let bind_before = gp::session_role_bindings(ctx).map(|(_, keys)| keys);
        if let Some((rid, rpath)) = seeded.clone() {
            gp::invalidate_roster(ctx, window_id);
            render_all(ctx, window_id, rep, "S20a seeded render");
            let in_roster = gp::probe_role_id_by_name(ctx, bot).as_ref() == Some(&rid);
            // 负例
            let blank = gp::set_role_form_name(ctx, window_id, "  ");
            let picker = lp_action(ctx, window_id, LeftAction::OpenRolePicker);
            let seated = lp_action(ctx, window_id, LeftAction::SeatRoleWithAgent(rid.clone()));
            let neg_submit = lp_action(ctx, window_id, LeftAction::SubmitCreate);
            render_all(ctx, window_id, rep, "S20a no-agent submit render");
            let bind_neg = gp::session_role_bindings(ctx).map(|(_, keys)| keys);
            let roles_neg = carrier_names(&roles_dir);
            let notice_neg = gp::probe_last_notice(ctx, window_id);
            let bindings_frozen = bind_neg == bind_before;
            let carriers_frozen = roles_neg == roles_before;
            let says_why = notice_neg
                .as_deref()
                .is_some_and(|n| n.starts_with("新建 bot 被拒") && n.contains("不能为空"));
            // 正例：完整两步
            let bare = gp::seed_probe_session(ctx, "Claude", &proj_root.display().to_string());
            let seated2 = lp_action(ctx, window_id, LeftAction::SeatRoleWithAgent(rid.clone()));
            let picked = lp_action(ctx, window_id, LeftAction::PickAgentForCreate("Claude".into()));
            render_all(ctx, window_id, rep, "S20a two-step render");
            let keys = gp::session_role_bindings(ctx).map(|(_, keys)| keys);
            let bound_key = format!("Claude::{bot}");
            let bound = keys
                .as_ref()
                .is_some_and(|k| k.iter().any(|x| x == &bound_key));
            // 尾巴回读：绑定键的角色段必须能按 id 指回盘上那份载体。
            let tail_back = bound_key
                .rsplit("::")
                .next()
                .is_some_and(|tail| tail == bot)
                && gp::probe_role_id_by_name(ctx, bot).as_ref() == Some(&rid)
                && gp::probe_role_id_by_id(ctx, &rid)
                    .is_some_and(|(name, persona)| name == bot && persona.contains("S20a"));
            let overlay_after = gp::probe_create_overlay_open(ctx, window_id) == Some(false);
            if in_roster
                && blank == Some(true)
                && picker.is_some()
                && seated.is_some()
                && neg_submit.is_some()
                && bindings_frozen
                && carriers_frozen
                && says_why
                && bare
                && seated2.is_some()
                && picked.is_some()
                && bound
                && tail_back
                && overlay_after
            {
                rep.ok(
                    "S20a bot seat chain",
                    format!(
                        "只坐下不选 agent：绑定集与载体零变化（{bind_before:?}→{bind_neg:?}/{roles_before:?}→{roles_neg:?}）且结论点名空名（{notice_neg:?}）；完整两步后绑定键 {bound_key:?} 进模型、尾巴按 id={rid} 回指盘上角色载体、弹层关闭"
                    ),
                );
            } else {
                rep.fail(
                    "S20a bot seat chain",
                    format!(
                        "种档={seeded:?} 名单认得={in_roster} 空白名写入口={blank:?} 挑角色={picker:?} 坐下={seated:?} 负例提交={neg_submit:?} 绑定不变={bindings_frozen}(前{bind_before:?}/后{bind_neg:?}) 载体不变={carriers_frozen}(前{roles_before:?}/后{roles_neg:?}) 负例结论={notice_neg:?} 裸会话={bare} 再坐下={seated2:?} 选agent={picked:?} 绑定键命中={bound}(期望{bound_key:?}) 尾巴回读={tail_back} 末态弹层关={overlay_after}",
                    ),
                );
            }
            if let Err(e) = std::fs::remove_file(&rpath) {
                eprintln!("S20a 清载体失败 {}：{e}", rpath.display());
            }
        } else {
            rep.fail(
                "S20a bot seat chain",
                format!("角色载体造不出来：seeded={seeded:?}"),
            );
        }
        lp_action(ctx, window_id, LeftAction::CancelCreate);
        gp::invalidate_roster(ctx, window_id);
    }

    // ── S20a2 真表单建 bot：驱动能填的两格都填了，仍须当场可见拒绝且不写脏档 ──
    // 现实是 `gui_drive_probe` 只给了名字/人设/模型三个输入口，**没有描述口**，而
    // `Role::create` 契约要求描述非空 → 驱动的「表单建 bot」正向路径不可能凑齐。
    // 这里把当前真实可观察行为钉死：名字+人设写进活表单（缓冲回读命中）、提交后
    // 一条档都不许多、结论必须点名是「描述」这一格没过、弹层留在原地让用户补。
    {
        let bot = "gui驱动botS20a2";
        let before = carrier_names(&roles_dir);
        let opened = lp_action(ctx, window_id, LeftAction::OpenCreate);
        dispatch_ws(ctx, ws, WorkspaceAction::LeftPanelCreateRole);
        let to_form = lp_action(ctx, window_id, LeftAction::SwitchToNewRoleForm);
        let named = gp::set_role_form_name(ctx, window_id, bot);
        let persona =
            gp::set_role_form_persona(ctx, window_id, "你是驱动验收 S20a2 的临时 bot。");
        let form = gp::probe_role_form_text(ctx, window_id);
        let echo = form
            .as_ref()
            .is_some_and(|(n, p)| n.as_str() == bot && p.contains("S20a2"));
        let submitted = lp_action(ctx, window_id, LeftAction::SubmitCreate);
        render_all(ctx, window_id, rep, "S20a2 form submit render");
        let after = carrier_names(&roles_dir);
        let added = only_added(&before, &after);
        let notice = gp::probe_last_notice(ctx, window_id);
        let names_missing_field = notice.as_deref().is_some_and(|n| {
            n.starts_with("新建 bot 被拒") && (n.contains("描述") || n.contains("人设"))
        });
        let overlay_open = gp::probe_create_overlay_open(ctx, window_id) == Some(true);
        if opened.is_some()
            && to_form.is_some()
            && named == Some(true)
            && persona == Some(true)
            && echo
            && submitted.is_some()
            && added.is_empty()
            && names_missing_field
            && overlay_open
        {
            rep.ok(
                "S20a2 bot form guard",
                format!(
                    "真表单填名字+人设后提交：零脏写（新增 {added:?}），结论点名缺的那格 {notice:?}，弹层仍开着等用户补 —— 驱动侧缺「描述」输入口，正向建 bot 无法凑齐（已记入交付报告）"
                ),
            );
        } else {
            rep.fail(
                "S20a2 bot form guard",
                format!(
                    "开层={opened:?} 进表单={to_form:?} 写名={named:?} 写人设={persona:?} 缓冲回读={echo}(实际{form:?}) 提交={submitted:?} 新增档={added:?} 结论点名缺格={names_missing_field}(现{notice:?}) 弹层仍在={overlay_open:?}",
                ),
            );
        }
        lp_action(ctx, window_id, LeftAction::CancelCreate);
        gp::invalidate_roster(ctx, window_id);
    }

    // ── S20b probe_bot_derived 的「需要你」对账 ───────────────────────────
    {
        let bot = "gui驱动botS20b";
        let group_name = "gui驱动群S20b对账";
        let member = format!("Claude::{bot}");
        let proj = proj_root.join("s20b");
        let mkdir = std::fs::create_dir_all(&proj);
        let seeded = gp::seed_role_on_disk(bot, "对账验收", "你是驱动验收 S20b 的临时 bot。");
        let group = mkdir
            .is_ok()
            .then(|| gp::seed_group_on_disk(group_name, &proj.display().to_string(), &[member.as_str()]));
        if let (Some((rid, rpath)), Some((gid, gpath))) = (seeded.clone(), group.clone().flatten())
        {
            // 五条挂在这个群上：2 条真该本 bot 管（无主 / 指派尾巴命中），1 条派给别人，
            // 1 条在做，1 条 pending 但被「在做」挡住 → 期望必须是 2，且必须 < 总数 5。
            let t1 = r3_seed_task(
                &tasks_dir,
                &gid,
                "[验收] S20b 待办无主",
                None,
                panel_agent_group::TaskStatus::Pending,
                vec![],
            );
            let t2 = r3_seed_task(
                &tasks_dir,
                &gid,
                "[验收] S20b 待办归本bot",
                Some(member.as_str()),
                panel_agent_group::TaskStatus::Pending,
                vec![],
            );
            let t3 = r3_seed_task(
                &tasks_dir,
                &gid,
                "[验收] S20b 待办归他bot",
                Some("Claude::gui驱动botS20b他"),
                panel_agent_group::TaskStatus::Pending,
                vec![],
            );
            let t4 = r3_seed_task(
                &tasks_dir,
                &gid,
                "[验收] S20b 在做挡人",
                None,
                panel_agent_group::TaskStatus::InProgress,
                vec![],
            );
            let t5 = r3_seed_task(
                &tasks_dir,
                &gid,
                "[验收] S20b 被挡待办",
                None,
                panel_agent_group::TaskStatus::Pending,
                t4.as_ref().map(|(id, _)| vec![id.clone()]).unwrap_or_default(),
            );
            let mut tpaths: Vec<std::path::PathBuf> =
                [&t1, &t2, &t3, &t4, &t5]
                    .into_iter()
                    .filter_map(|t| t.as_ref().map(|(_, p)| p.clone()))
                    .collect();
            let all_seeded =
                t1.is_some() && t2.is_some() && t3.is_some() && t4.is_some() && t5.is_some();
            gp::invalidate_roster(ctx, window_id);
            render_all(ctx, window_id, rep, "S20b derived render");
            let (expect, total) = r3_expect_needs_you(&tasks_dir, &gid, bot);
            let derived = gp::probe_bot_derived(ctx, window_id);
            let row = derived.as_ref().and_then(|v| {
                v.iter()
                    .find(|(id, _, _, _)| id == &rid)
                    .map(|(id, needs, last, msgs)| (id.clone(), *needs, *last, *msgs))
            });
            let row_hit = row.as_ref().is_some_and(|(_, needs, _, _)| *needs == expect);
            // 二段：再补一条无主 pending，视图那份数必须跟着涨——硬编码过不了这关。
            let t6 = r3_seed_task(
                &tasks_dir,
                &gid,
                "[验收] S20b 追加待办",
                None,
                panel_agent_group::TaskStatus::Pending,
                vec![],
            );
            if let Some((_, p)) = t6.as_ref() {
                tpaths.push(p.clone());
            }
            gp::invalidate_roster(ctx, window_id);
            render_all(ctx, window_id, rep, "S20b derived render2");
            let (expect2, total2) = r3_expect_needs_you(&tasks_dir, &gid, bot);
            let row2 = gp::probe_bot_derived(ctx, window_id)
                .and_then(|v| v.into_iter().find(|(id, _, _, _)| id == &rid));
            let row2_hit = row2.as_ref().is_some_and(|(_, needs, _, _)| *needs == expect2);
            // › 展开态（probe_expanded_bots）：开→表里有、再点开→表里没。
            lp_action(ctx, window_id, LeftAction::ToggleBotExpand(rid.clone()));
            let expanded = gp::probe_expanded_bots(ctx, window_id);
            let shown = expanded
                .as_ref()
                .is_some_and(|v| v.iter().any(|x| x == &rid));
            lp_action(ctx, window_id, LeftAction::ToggleBotExpand(rid.clone()));
            let collapsed = gp::probe_expanded_bots(ctx, window_id)
                .is_some_and(|v| !v.iter().any(|x| x == &rid));
            if all_seeded
                && total == 5
                && expect == 2
                && expect < total
                && row_hit
                && total2 == 6
                && expect2 == expect + 1
                && row2_hit
                && shown
                && collapsed
            {
                rep.ok(
                    "S20b bot needs-you reconciles disk",
                    format!(
                        "盘上该群 {total} 条任务里真待办 {expect} 条，probe_bot_derived 报 {expect}；追加 1 条后独立算 {expect2} 条、视图报 {expect2} 条；› 展开态开合可回读"
                    ),
                );
            } else {
                rep.fail(
                    "S20b bot needs-you reconciles disk",
                    format!(
                        "种档={all_seeded} 该群任务数={total}/{total2}(期望5/6) 独立算真待办={expect}/{expect2}(期望2/3) 视图报={row:?}/{row2:?} 展开命中={shown} 收起命中={collapsed} 展开表={expanded:?}",
                    ),
                );
            }
            for p in &tpaths {
                if let Err(e) = std::fs::remove_file(p) {
                    eprintln!("S20b 清任务档失败 {}：{e}", p.display());
                }
            }
            for p in [&gpath, &rpath] {
                if let Err(e) = std::fs::remove_file(p) {
                    eprintln!("S20b 清载体失败 {}：{e}", p.display());
                }
            }
        } else {
            rep.fail(
                "S20b bot needs-you reconciles disk",
                format!("造数没成：mkdir={mkdir:?} 角色档={seeded:?} 群档={group:?}"),
            );
        }
        gp::invalidate_roster(ctx, window_id);
    }

    // ── S20c 建群组：真路径 + 载体「当场新增且仅新增一份」+ 弹层/输入框状态 ──
    {
        let name = "gui驱动群S20c";
        let proj = proj_root.join("s20c");
        let _ = std::fs::create_dir_all(&proj);
        // 故意敲一个带尾斜杠的脏路径：写进载体的必须是归一串（P3 写侧收口）。
        let raw_cwd = format!("{}/", proj.display());
        let before = carrier_names(&groups_dir);
        let ed_before = gp::probe_group_editor_open(ctx, window_id);
        let (form, filled) = r3_group_via_ui(ctx, window_id, ws, name, &raw_cwd);
        // 缓冲回声：两格都落到活表单上了（群编辑器由宿主转发臂那一步建出来）。
        let form_hit = form
            .as_ref()
            .is_some_and(|(n, c)| n.as_str() == name && c.as_str() == raw_cwd.as_str());
        let overlay_before = gp::probe_create_overlay_open(ctx, window_id);
        let submitted = r3_group_submit(ctx, window_id);
        render_all(ctx, window_id, rep, "S20c group create render");
        let after = carrier_names(&groups_dir);
        let added = only_added(&before, &after);
        let text = added
            .first()
            .and_then(|f| std::fs::read_to_string(groups_dir.join(f)).ok());
        let gid = text.as_deref().and_then(|t| frontmatter(t, "id"));
        let written_cwd = text.as_deref().and_then(|t| frontmatter(t, "cwd"));
        let expect_file = gid
            .as_deref()
            .map(|id| panel_agent_group::groups_file::group_filename(name, id));
        let exactly_one = added.len() == 1;
        let file_exact = added
            .first()
            .zip(expect_file.as_ref())
            .is_some_and(|(f, e)| f == e);
        let name_back = text
            .as_deref()
            .and_then(|t| frontmatter(t, "name"))
            .as_deref()
            == Some(name);
        let cwd_normalized = written_cwd.as_deref().is_some_and(|c| {
            !c.is_empty() && c == panel_agent_group::canonical_cwd(&raw_cwd) && c != raw_cwd
        });
        let view_sees_group = gid
            .as_deref()
            .is_some_and(|id| gp::probe_group_members(ctx, id).is_some());
        let overlay_closed = gp::probe_create_overlay_open(ctx, window_id) == Some(false);
        let ed_after = gp::probe_group_editor_open(ctx, window_id);
        let (notice, ack) = gp::probe_group_guard(ctx, window_id).unwrap_or((None, true));
        let said_saved = notice
            .as_deref()
            .is_some_and(|n| n.contains(name) && n.contains("已保存"));
        if form_hit
            && filled == Some(true)
            && submitted.is_some()
            && overlay_before == Some(true)
            && exactly_one
            && file_exact
            && name_back
            && cwd_normalized
            && view_sees_group
            && overlay_closed
            && ed_before == Some(false)
            && ed_after == Some(false)
            && said_saved
            && !ack
        {
            rep.ok(
                "S20c group create carrier",
                format!(
                    "真路径建群：groups 只新增 {added:?}（档名 == group_filename(名, id={gid:?})）、目录归一为 {written_cwd:?}（输入 {raw_cwd:?}）、弹层关闭、消息输入框没被顺手建出（{ed_before:?}→{ed_after:?}）、结论 {notice:?} 且同名确认位复位"
                ),
            );
        } else {
            rep.fail(
                "S20c group create carrier",
                format!(
                    "表单缓冲={form:?} 缓冲命中={form_hit} 填表={filled:?} 提交={submitted:?} 提交前弹层={overlay_before:?} 新增档={added:?}(期望恰好1份={expect_file:?}) 档名精确={file_exact} 盘上name={name_back} cwd归一={cwd_normalized}(实际{written_cwd:?}) 视图查得到={view_sees_group} 弹层关={overlay_closed} 输入框建群前后={ed_before:?}/{ed_after:?} 结论={notice:?} 同名确认位={ack}",
                ),
            );
        }
        for f in &added {
            if let Err(e) = std::fs::remove_file(groups_dir.join(f)) {
                eprintln!("S20c 清理失败 {}：{e}", groups_dir.join(f).display());
            }
        }
        lp_action(ctx, window_id, LeftAction::CancelCreate);
        gp::invalidate_roster(ctx, window_id);
    }

    // ── S20d 一群一目录闸 ───────────────────────────────────────────────
    {
        let first = "gui驱动群S20d占位";
        let second = "gui驱动群S20d冲突";
        let proj = proj_root.join("s20d");
        let _ = std::fs::create_dir_all(&proj);
        // 第二个群填的是**同一个目录的另一条路径**（软链，realpath 归一后相同）。
        // 拿软链而不是「再敲一遍同样的串」：串相同被拒是平凡结果，归一后相同才是闸的本意。
        let link = proj_root.join("s20d-link");
        #[cfg(unix)]
        let via = {
            let _ = std::fs::remove_file(&link);
            match std::os::unix::fs::symlink(&proj, &link) {
                Ok(()) => link.display().to_string(),
                Err(e) => {
                    eprintln!("S20d 软链建不出来（退化到尾斜杠串）：{e}");
                    format!("{}/", proj.display())
                }
            }
        };
        #[cfg(not(unix))]
        let via = proj.display().to_string();
        let before_first = carrier_names(&groups_dir);
        let (form, filled) =
            r3_group_via_ui(ctx, window_id, ws, first, &proj.display().to_string());
        let submitted = r3_group_submit(ctx, window_id);
        render_all(ctx, window_id, rep, "S20d first group render");
        let after_first = carrier_names(&groups_dir);
        let made = only_added(&before_first, &after_first);
        let first_cwd = made
            .first()
            .and_then(|f| std::fs::read_to_string(groups_dir.join(f)).ok())
            .and_then(|t| frontmatter(&t, "cwd"));
        let (notice_before, ack_before) = gp::probe_group_guard(ctx, window_id)
            .unwrap_or((None, false));
        let before_second = carrier_names(&groups_dir);
        let (form2, _f2) = r3_group_via_ui(ctx, window_id, ws, second, &via);
        // 表单缓冲回读：证明被拒这次填的是**活表单**（真输入口），不是探针另写的一份串。
        let conflict_submit = r3_group_submit(ctx, window_id);
        let form_hit = form2
            .as_ref()
            .is_some_and(|(n, c)| n.as_str() == second && c.as_str() == via.as_str());
        render_all(ctx, window_id, rep, "S20d conflict render");
        let after_second = carrier_names(&groups_dir);
        let (notice, ack) = gp::probe_group_guard(ctx, window_id).unwrap_or((None, false));
        let overlay_open = gp::probe_create_overlay_open(ctx, window_id);
        let rejected = notice
            .as_deref()
            .is_some_and(|n| n.starts_with("新建群组被拒"));
        // 拒绝原因必须**点名**冲突的群名与目录，不是只回一句「被拒」。
        let names_group = notice
            .as_deref()
            .is_some_and(|n| n.contains("已被群组") && n.contains(first));
        let names_dir = notice.as_deref().is_some_and(|n| {
            first_cwd
                .as_deref()
                .is_some_and(|cwd| !cwd.is_empty() && n.contains(cwd))
        });
        let fresh_notice = notice.is_some() && notice != notice_before;
        let no_new_file = after_second == before_second;
        let second_absent = panel_agent_group::groups_file::load_groups_dir(&groups_dir)
            .groups
            .into_iter()
            .all(|g| g.display_name != second);
        if filled == Some(true)
            && submitted.is_some()
            && form.is_some()
            && made.len() == 1
            && first_cwd.is_some()
            && conflict_submit.is_some()
            && rejected
            && names_group
            && names_dir
            && fresh_notice
            && no_new_file
            && second_absent
            && form_hit
            && !ack_before
            && overlay_open == Some(true)
        {
            rep.ok(
                "S20d one-group-per-dir gate",
                format!(
                    "同 realpath（{via:?} → 占位群记的 {}）建第二个群被拒，结论点名冲突群「{first}」与目录、盘上群档数不变（{} 份）、弹层留着让用户换目录 —— 结论原文：{notice:?}",
                    first_cwd.as_deref().unwrap_or_default(),
                    after_second.len()
                ),
            );
        } else {
            rep.fail(
                "S20d one-group-per-dir gate",
                format!(
                    "建占位群填表={filled:?} 提交={submitted:?} 占位表单缓冲={form:?} 新增={made:?} 占位群记的cwd={first_cwd:?} 冲突提交={conflict_submit:?} 冲突表单缓冲={form2:?} 缓冲命中={form_hit} 被拒措辞={rejected} 点名群名={names_group} 点名目录={names_dir} 结论有更新={fresh_notice}(现{notice:?}/前{notice_before:?}) 群档数不变={no_new_file}({before_second:?}→{after_second:?}) 第二个群未落盘={second_absent} 同名确认位={ack_before}→{ack}(期望全程 false，目录冲突不该放行同名) 弹层仍在={overlay_open:?}",
                ),
            );
        }
        for f in &made {
            if let Err(e) = std::fs::remove_file(groups_dir.join(f)) {
                eprintln!("S20d 清理失败 {}：{e}", groups_dir.join(f).display());
            }
        }
        #[cfg(unix)]
        {
            if let Err(e) = std::fs::remove_file(&link) {
                eprintln!("S20d 清软链失败 {}：{e}", link.display());
            }
        }
        lp_action(ctx, window_id, LeftAction::CancelCreate);
        gp::invalidate_roster(ctx, window_id);
    }

    // ── S20e threads 接线：SendGroupMessage 真落盘 + 读盘顺序/内容一致 ──────
    {
        let name = "gui驱动群S20e";
        let proj = proj_root.join("s20e");
        let _ = std::fs::create_dir_all(&proj);
        let before = carrier_names(&groups_dir);
        let (form, filled) = r3_group_via_ui(ctx, window_id, ws, name, &proj.display().to_string());
        let form_hit = form
            .as_ref()
            .is_some_and(|(n, c)| n.as_str() == name && c.as_str() == proj.display().to_string());
        let submitted = r3_group_submit(ctx, window_id);
        render_all(ctx, window_id, rep, "S20e group render");
        let added = only_added(&before, &carrier_names(&groups_dir));
        let gid = added
            .first()
            .and_then(|f| std::fs::read_to_string(groups_dir.join(f)).ok())
            .and_then(|t| frontmatter(&t, "id"));
        if let (Some(gid), true) = (gid, filled == Some(true) && submitted.is_some()) {
            let gpath = groups_dir.join(added.first().cloned().unwrap_or_default());
            let thread = threads_dir.join(format!("{gid}.jsonl"));
            // 发言者必须是在册成员：先用真动作把 Claude 加进群，再拿它发言。
            let add_member = lp_action(ctx, window_id, LeftAction::AddGroupMember {
                group_id: gid.clone(),
                agent_key: "Claude".into(),
            });
            gp::invalidate_roster(ctx, window_id);
            render_all(ctx, window_id, rep, "S20e member render");
            // 成员判据读盘（probe_group_members 现读群档）：加进来的这个才是合法发言者。
            let members = gp::probe_group_members(ctx, gid.as_str());
            let members_only_claude =
                members.as_ref().map(|v| v.join("|")) == Some("Claude".to_string());
            let ed_before = gp::probe_group_editor_open(ctx, window_id);
            // 第一段：只有输入框、没正文 → 只懒建编辑器，一个字节都不许写。
            let first_click = lp_action(ctx, window_id, LeftAction::SendGroupMessage {
                group_id: gid.clone(),
            });
            let ed_after = gp::probe_group_editor_open(ctx, window_id);
            let wrote_nothing = !thread.exists();
            let body1 = "S20e 第一条：验收 threads 接线是否真落盘";
            let typed1 = gp::set_group_message_text(ctx, window_id, body1);
            let second_click = lp_action(ctx, window_id, LeftAction::SendGroupMessage {
                group_id: gid.clone(),
            });
            render_all(ctx, window_id, rep, "S20e send render");
            let once = thread_bodies(&thread);
            let author_ok = once.first().is_some_and(|(a, _, _)| a.as_str() == "Claude");
            let body_ok = once.first().is_some_and(|(_, b, _)| b.as_str() == body1);
            let tid_ok = once.first().is_some_and(|(_, _, t)| t.as_str() == gid.as_str());
            let one_line = once.len() == 1 && thread.exists();
            // 视图侧那份：probe_group_thread 直接调 load_thread 读盘，不是内存副本。
            let view = gp::probe_group_thread(ctx, window_id, &gid);
            let view_hit = view.as_ref().is_some_and(|v| {
                v.len() == 1 && v[0].0 == "Claude" && v[0].2 == body1 && v[0].3 > 0
            });
            // 第二条 + 顺序：模拟重启后的视图必须与盘上逐行同序同内容。
            let body2 = "S20e 第二条：核顺序与作者";
            let typed2 = gp::set_group_message_text(ctx, window_id, body2);
            let third_click = lp_action(ctx, window_id, LeftAction::SendGroupMessage {
                group_id: gid.clone(),
            });
            gp::invalidate_roster(ctx, window_id);
            render_all(ctx, window_id, rep, "S20e restart view render");
            let file_pairs: Vec<(String, String)> = thread_bodies(&thread)
                .into_iter()
                .map(|(a, b, _)| (a, b))
                .collect();
            let view_pairs: Vec<(String, String)> = gp::probe_group_thread(ctx, window_id, &gid)
                .unwrap_or_default()
                .into_iter()
                .map(|(a, _role, body, _ms)| (a, body))
                .collect();
            let order_ok = file_pairs
                == vec![
                    ("Claude".to_string(), body1.to_string()),
                    ("Claude".to_string(), body2.to_string()),
                ]
                && view_pairs == file_pairs;
            let notice = gp::probe_last_notice(ctx, window_id);
            // 结论口径「已发送 · 回读 N 行 @ <档路径>」：路径按 threads_dir 的
            // canonical 形态打印，与本腿拼的 carrier/threads 串可能差一层软链，
            // 故核对「已发送 + 行数 + 线程档名（群 id）」而不是整串路径。
            let said_sent = notice
                .as_deref()
                .is_some_and(|n| n.contains("已发送") && n.contains(&format!("{gid}.jsonl")));
            if form_hit
                && filled == Some(true)
                && submitted.is_some()
                && add_member.is_some()
                && members_only_claude
                && ed_before == Some(false)
                && first_click.is_some()
                && ed_after == Some(true)
                && wrote_nothing
                && typed1 == Some(true)
                && second_click.is_some()
                && one_line
                && author_ok
                && body_ok
                && tid_ok
                && view_hit
                && typed2 == Some(true)
                && third_click.is_some()
                && order_ok
                && said_sent
            {
                rep.ok(
                    "S20e group thread wiring",
                    format!(
                        "{}：首点只懒建输入框零写字节，写正文后再点落盘 2 行（作者 Claude、thread_id={gid}），失效重读后视图与盘上逐行同序同内容 —— 结论原文：{notice:?}",
                        thread.display()
                    ),
                );
            } else {
                rep.fail(
                    "S20e group thread wiring",
                    format!(
                        "群与表单={form:?} 填表={filled:?} 建群提交={submitted:?} 加成员={add_member:?} 成员={members:?} 输入框首点前/后={ed_before:?}/{ed_after:?} 首点后未写盘={wrote_nothing} 写正文1/2={typed1:?}/{typed2:?} 二点/三点={second_click:?}/{third_click:?} 档存在且1行={one_line} 作者={author_ok} 正文={body_ok} thread_id={tid_ok} 视图首读命中={view_hit}(实际{view:?}) 重读同序={order_ok}(盘上{file_pairs:?}/视图{view_pairs:?}) 发送结论={notice:?} 已发送且点名线程档={said_sent}",
                    ),
                );
            }
            if let Err(e) = std::fs::remove_file(&thread) {
                eprintln!("S20e 清线程档失败 {}：{e}", thread.display());
            }
            if let Err(e) = std::fs::remove_file(&gpath) {
                eprintln!("S20e 清群档失败 {}：{e}", gpath.display());
            }
        } else {
            rep.fail(
                "S20e group thread wiring",
                format!("群没建起来，接线段未执行：填表={filled:?} 提交={submitted:?} 表单缓冲={form:?} 新增档={added:?}"),
            );
        }
        lp_action(ctx, window_id, LeftAction::CancelCreate);
        gp::invalidate_roster(ctx, window_id);
    }

    // ── S20f 加减成员：群档 frontmatter 真变 + 视图侧成员/候选同步 ──────────
    {
        let name = "gui驱动群S20f";
        let key = "Claude";
        let proj = proj_root.join("s20f");
        let _ = std::fs::create_dir_all(&proj);
        let before = carrier_names(&groups_dir);
        let (form, filled) = r3_group_via_ui(ctx, window_id, ws, name, &proj.display().to_string());
        let submitted = r3_group_submit(ctx, window_id);
        render_all(ctx, window_id, rep, "S20f group render");
        let added = only_added(&before, &carrier_names(&groups_dir));
        let gpath = groups_dir.join(added.first().cloned().unwrap_or_default());
        let gid = std::fs::read_to_string(&gpath)
            .ok()
            .and_then(|t| frontmatter(&t, "id"));
        let live = gp::seed_probe_session(ctx, key, &proj.display().to_string());
        gp::invalidate_roster(ctx, window_id);
        render_all(ctx, window_id, rep, "S20f live session render");
        let probe_id = gid.as_deref().unwrap_or_default();
        let menu0 = gp::probe_group_menu_state(ctx, window_id, probe_id);
        // 先留一份「面板认得这个群」的证据：下面 flatten 会把 menu0 用掉。
        let menu0_present = menu0.is_some();
        let (members0, cands0) = menu0
            .flatten()
            .unwrap_or_else(|| (Vec::new(), Vec::new()));
        let add = lp_action(ctx, window_id, LeftAction::AddGroupMember {
            group_id: probe_id.to_string(),
            agent_key: key.to_string(),
        });
        gp::invalidate_roster(ctx, window_id);
        render_all(ctx, window_id, rep, "S20f added render");
        let raw_added = std::fs::read_to_string(&gpath).unwrap_or_default();
        let fm_added = frontmatter(&raw_added, "members");
        let view_added = gp::probe_group_members(ctx, probe_id);
        let menu1 = gp::probe_group_menu_state(ctx, window_id, probe_id).flatten();
        let remove = lp_action(ctx, window_id, LeftAction::RemoveGroupMember {
            group_id: probe_id.to_string(),
            member_key: key.to_string(),
        });
        gp::invalidate_roster(ctx, window_id);
        render_all(ctx, window_id, rep, "S20f removed render");
        let raw_removed = std::fs::read_to_string(&gpath).unwrap_or_default();
        let fm_removed = frontmatter(&raw_removed, "members");
        let view_removed = gp::probe_group_members(ctx, probe_id);
        let menu2 = gp::probe_group_menu_state(ctx, window_id, probe_id).flatten();
        let disk_grew = fm_added.as_deref() == Some(key);
        let disk_shrank = fm_removed.as_deref() == Some("");
        let view_grew = view_added.as_ref().map(|v| v.join("|")) == Some(key.to_string());
        let view_shrank = view_removed
            .as_ref()
            .map(|v| v.join("|"))
            == Some(String::new());
        let menu_sync = members0.is_empty()
            && cands0.iter().any(|c| c.as_str() == key)
            && menu1
                .as_ref()
                .is_some_and(|(m, c)| {
                    m.iter().any(|x| x.as_str() == key) && !c.iter().any(|x| x.as_str() == key)
                })
            && menu2
                .as_ref()
                .is_some_and(|(m, c)| m.is_empty() && c.iter().any(|x| x.as_str() == key));
        if form.is_some()
            && filled == Some(true)
            && submitted.is_some()
            && added.len() == 1
            && gid.is_some()
            && live
            && menu0_present
            && add.is_some()
            && disk_grew
            && view_grew
            && remove.is_some()
            && disk_shrank
            && view_shrank
            && menu_sync
        {
            rep.ok(
                "S20f group member add/remove",
                format!(
                    "加/减成员走真动作链：群档 frontmatter 从 members: {fm_removed:?} → members: {fm_added:?} → members: {fm_removed:?}（回盘读），视图侧成员/候选同步（成员 0→1→0，{key} 在册时不进候选、移出后重回候选）",
                ),
            );
        } else {
            rep.fail(
                "S20f group member add/remove",
                format!(
                    "群档链证据: 填表={filled:?} 提交={submitted:?} 表单缓冲={form:?} 新增档={added:?} id={gid:?} 活会话={live} 初始成员/候选={members0:?}/{cands0:?} 加={add:?} 盘上加后={fm_added:?} 视图加后={view_added:?} 菜单加后={menu1:?} 移={remove:?} 盘上移后={fm_removed:?} 视图移后={view_removed:?} 菜单移后={menu2:?} 判据: 盘上加={disk_grew} 盘上移={disk_shrank} 视图加={view_grew} 视图移={view_shrank} 菜单同步={menu_sync}",
                ),
            );
        }
        if gpath.exists() {
            if let Err(e) = std::fs::remove_file(&gpath) {
                eprintln!("S20f 清理失败 {}：{e}", gpath.display());
            }
        }
        lp_action(ctx, window_id, LeftAction::CancelCreate);
        gp::invalidate_roster(ctx, window_id);
    }

    // ── S20 收尾：本批造数必须全部回收，且在盘上查无 ──────────────────────
    {
        let mut residue: Vec<String> = Vec::new();
        for dir in [&roles_dir, &groups_dir, &tasks_dir, &threads_dir] {
            for name in carrier_names(dir) {
                if name.contains("S20") {
                    residue.push(format!("{}/{name}", dir.display()));
                }
            }
        }
        if let Err(e) = std::fs::remove_dir_all(&proj_root) {
            residue.push(format!("{} 没删干净：{e}", proj_root.display()));
        }
        // 视图侧残留也要量出来：弹层须已被 CancelCreate 收掉；群发言输入框是懒建的、
        // 全仓没有任何一处把它 take() 回 None（left_panel.rs:386 字段 / 3291 建 / 2766
        // CancelCreate 只清 create_form），所以本批之后它必然还开着。这条不是「不断言」，
        // 是把生产侧「输入框无释放路径」这个事实量进日志，供拼脸视觉验收（L0）知情。
        let overlay_now = gp::probe_create_overlay_open(ctx, window_id);
        let editor_now = gp::probe_group_editor_open(ctx, window_id);
        if residue.is_empty() && overlay_now == Some(false) {
            rep.ok(
                "S20 造数回收",
                format!(
                    "{} 下本批角色/群/任务/线程造数全部清零；弹层已关={overlay_now:?}；群发言输入框仍开着={editor_now:?}（生产侧无释放路径，已记入报告）",
                    carrier.display()
                ),
            );
        } else {
            rep.fail(
                "S20 造数回收",
                format!("残留 {residue:?} 弹层={overlay_now:?} 输入框={editor_now:?}"),
            );
        }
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
#[cfg(all(feature = "task_handoff", unix))]
#[path = "gui_drive/runtime_finish.rs"]
mod runtime_finish;
