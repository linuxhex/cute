//! 后端 id → 品牌图标 的**唯一**映射表（验收条目 4）。
//!
//! ## 为什么要有这个模块（不是调配色，是换语义）
//! 左栏 agent 行原先一律画「随机色块 + 名字首字母」：颜色来自字符串哈希，
//! 与该 agent 实际跑在哪家 CLI **毫无关系**，所以观感上不如目录图标
//! （目录用的是真字形：`code/file_tree/view.rs:3119` 的 `Icon::Folder.to_cuteui_icon(...)`）。
//!
//! 而名册里已经有权威事实 `RosterAgent.backend_id`（来源 `AgentConfig.model`，已落盘），
//! 图标字体里也已经内置各家品牌 logo —— 于是图标可以**承载真实信息**：
//! 一眼看出这个 agent 走的是 Claude 还是 Codex / Trae / OpenBot。
//!
//! ## 三条约束
//! 1. 映射只在这里写一份，两个侧栏（agent 行、群 2×2 成员头像）共用，不许各写一张表。
//! 2. 只有目录里真实存在的 id 才允许出现在表里（有防漂移单测兜着）。
//!    拼错一个 key 的后果是"静默回退成色块"，看起来仍像在工作，正是本轮要消灭的形态。
//! 3. 没有对应 logo 的后端（如 grok / hermes / cline / aider 等）如实返回 `None`，
//!    由调用方回退首字母头像 —— 不硬凑一个不相干的图标冒充品牌。

use cute_core::ui::icons::Icon;
use pathfinder_color::ColorU;

/// 头像配色板的**唯一来源**（C5）。两个建/编辑 agent 对话框、以及任何要"给用户挑个头像色"
/// 的地方都引用这一份，禁止各处各写一张表 —— 那正是本轮要消灭的"同一事实两处定义"。
///
/// 落盘单位是 `AgentConfig.avatar_color: [u8;4]`；这里同时给出 index↔bytes 的换算，
/// 使"选色板第几格"与"存进配置的字节"只有一个口径。
pub fn avatar_palette() -> Vec<ColorU> {
    vec![
        ColorU::new(99, 102, 241, 255), // Indigo（与 AgentConfig::new 默认色一致 = index 0）
        ColorU::new(236, 72, 153, 255), // Pink
        ColorU::new(34, 197, 94, 255),  // Green
        ColorU::new(251, 146, 60, 255), // Orange
        ColorU::new(59, 130, 246, 255), // Blue
        ColorU::new(168, 85, 247, 255), // Purple
        ColorU::new(234, 179, 8, 255),  // Yellow
        ColorU::new(239, 68, 68, 255),  // Red
    ]
}

/// 色板 index → 落盘字节 `[u8;4]`。越界回落 index 0（默认色），绝不 panic。
pub fn palette_index_to_bytes(index: usize) -> [u8; 4] {
    let p = avatar_palette();
    let c = p.get(index).copied().unwrap_or(p[0]);
    [c.r, c.g, c.b, c.a]
}

/// 落盘字节 → 色板 index；不在色板里的自定义/旧值回落 0（保证选择器总有个选中态）。
pub fn palette_bytes_to_index(bytes: [u8; 4]) -> usize {
    avatar_palette()
        .iter()
        .position(|c| [c.r, c.g, c.b, c.a] == bytes)
        .unwrap_or(0)
}

/// 该 agent 所绑定的编码 CLI 的**权威 id** → 品牌图标；无对应 logo 时 `None`。
///
/// 大小写与历史别名都归一化处理：`AgentConfig.model` 存的是目录 id，
/// 但用户手改过的旧档可能写成 `Claude` / `cursor-agent` 这类变体。
pub fn harness_icon(backend_id: &str) -> Option<Icon> {
    let id = backend_id.trim().to_ascii_lowercase();
    Some(match id.as_str() {
        "claude" | "claude-code" | "claudecode" => Icon::ClaudeLogo,
        "codex" | "openai" | "chatgpt" => Icon::OpenAILogo,
        "cursor" | "cursor-agent" => Icon::CursorLogo,
        "gemini" => Icon::GeminiLogo,
        "opencode" => Icon::OpenCodeLogo,
        "qoder" => Icon::QoderLogo,
        "trae" => Icon::TraeLogo,
        "amp" => Icon::AmpLogo,
        "pi" => Icon::PiLogo,
        "openbot" => Icon::OpenBotLogo,
        "copilot" | "github-copilot" => Icon::CopilotLogo,
        // 目录里存在但字体没有对应 logo：如实回退，不硬凑。
        // （grok / hermes / cline / roo / aider / continue / codeium / tabnine / windsurf）
        // 注：字体另有 Droid/Goose/Auggie/Pi 等 logo，但目录里没有这些后端时**不预先写映射**——
        // 写了就是永不命中的死条目（会被下面的防漂移单测当场抓住）。
        _ => return None,
    })
}

/// 图标是否可用（调用方用来决定走品牌图标还是首字母回退）。
pub fn has_harness_icon(backend_id: &str) -> bool {
    harness_icon(backend_id).is_some()
}

/// 渲染一枚「后端身份」方形图块：有品牌 logo 用 logo，否则回退首字母色块。
///
/// **左栏 agent 行与右栏群头像 2×2 的小格共用这一个实现**（尺寸参数化）。
/// 各自写一份的话，圆角/底色/回退口径必然随时间漂移 —— 这正是本轮审计里
/// "同一事实两处定义"的形态，从一开始就不给它生出来的机会。
///
/// 字形渲染沿用仓内目录图标的现成写法（`code/file_tree/view.rs:3119`
/// `Icon::Folder.to_cuteui_icon(Fill::Solid(..))` + `ConstrainedBox` 定尺寸），
/// 不自造图标组件；外层尺寸必须用 `ConstrainedBox`（本框架 `Container` 没有
/// `with_width/with_height`）。
pub fn backend_tile(
    backend_id: &str,
    name: &str,
    color: pathfinder_color::ColorU,
    size: f32,
    appearance: &crate::appearance::Appearance,
) -> Box<dyn cuteui::elements::Element> {
    use cuteui::elements::{
        Align, ConstrainedBox, Container, CornerRadius, Element, Fill, Radius,
    };
    use cuteui::ui_components::components::{UiComponent, UiComponentStyles};
    use crate::ui_components::avatar::{Avatar, AvatarContent};

    let theme = appearance.theme();
    let radius = CornerRadius::with_all(Radius::Pixels(size * 0.26));

    if let Some(icon) = harness_icon(backend_id) {
        // 图块内字形约占 58%：22px 图标落在 38px 块上，与原品牌观感一致，
        // 小格（17px）也按同比例缩放，不会出现"小格里 logo 糊掉"。
        let glyph_side = size * 0.58;
        let glyph = ConstrainedBox::new(
            icon.to_cuteui_icon(cute_core::ui::theme::Fill::Solid(color))
                .finish(),
        )
        .with_width(glyph_side)
        .with_height(glyph_side)
        .finish();

        return ConstrainedBox::new(
            Container::new(Align::new(glyph).finish())
                .with_corner_radius(radius)
                .with_background(theme.surface_overlay_1())
                .finish(),
        )
        .with_width(size)
        .with_height(size)
        .finish();
    }

    // 无品牌可显示：首字母 + 该身份的权威色（不假装知道它是哪家 CLI）。
    Avatar::new(
        AvatarContent::DisplayName(name.to_string()),
        UiComponentStyles {
            height: Some(size),
            width: Some(size),
            border_radius: Some(radius),
            font_family_id: Some(appearance.ui_font_family()),
            background: Some(Fill::Solid(color)),
            font_color: Some(pathfinder_color::ColorU::white()),
            ..Default::default()
        },
    )
    .build()
    .finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// C5：色板 index↔字节换算自洽 + 默认色与 AgentConfig::new 对齐 + 越界/未知回落 0。
    #[test]
    fn palette_conversions_roundtrip_and_default_matches_config() {
        let p = avatar_palette();
        assert!(!p.is_empty());
        // 每一格 bytes→index 必须回到原 index（单一口径，选择器与落盘不漂移）。
        for i in 0..p.len() {
            let bytes = palette_index_to_bytes(i);
            assert_eq!(palette_bytes_to_index(bytes), i, "index {i} 往返应一致");
        }
        // index 0 必须等于 AgentConfig::new 的默认色（两处默认若漂移，新建 agent 颜色会"看着变了"）。
        let default_cfg = cute_agent_group::AgentConfig::new("x".to_string());
        assert_eq!(palette_index_to_bytes(0), default_cfg.avatar_color);
        // 越界与不在色板的自定义色都回落 0，不 panic。
        assert_eq!(palette_index_to_bytes(p.len() + 99), palette_index_to_bytes(0));
        assert_eq!(palette_bytes_to_index([1, 2, 3, 4]), 0);
    }

    #[test]
    fn known_backend_ids_map_to_brand_logos() {
        // 每个映射都必须给出**具体**的 logo，且互不相同（防止表被写成同一个图标交差）。
        let cases = [
            ("claude", Icon::ClaudeLogo),
            ("codex", Icon::OpenAILogo),
            ("cursor", Icon::CursorLogo),
            ("gemini", Icon::GeminiLogo),
            ("opencode", Icon::OpenCodeLogo),
            ("qoder", Icon::QoderLogo),
            ("trae", Icon::TraeLogo),
            ("amp", Icon::AmpLogo),
            ("pi", Icon::PiLogo),
            ("openbot", Icon::OpenBotLogo),
            ("copilot", Icon::CopilotLogo),
        ];
        let mut seen: Vec<Icon> = Vec::new();
        for (id, expected) in cases {
            assert_eq!(
                harness_icon(id),
                Some(expected),
                "后端 {id} 应映射到 {expected:?}"
            );
            assert!(!seen.contains(&expected), "{id} 与已有条目共用同一图标，表没写对");
            seen.push(expected);
        }
    }

    #[test]
    fn id_normalization_tolerates_case_and_legacy_aliases() {
        // 旧档 / 手改档里 `Claude`、`cursor-agent` 这类写法必须仍然认得出，
        // 否则会静默退回首字母头像（用户看到的就是"图标不对"）。
        assert_eq!(harness_icon("Claude"), Some(Icon::ClaudeLogo));
        assert_eq!(harness_icon("  CODEX  "), Some(Icon::OpenAILogo));
        assert_eq!(harness_icon("cursor-agent"), Some(Icon::CursorLogo));
        assert_eq!(harness_icon("github-copilot"), Some(Icon::CopilotLogo));
    }

    #[test]
    fn backends_without_logos_honestly_return_none() {
        // 这些 id 在目录里真实存在但字体无 logo：必须 None（调用方回退首字母），
        // 不许挑一个不相干的图标冒充 —— 那等于把品牌信息写成假的。
        for id in [
            "grok",
            "hermes",
            "cline",
            "roo",
            "aider",
            "continue",
            "codeium",
            "tabnine",
            "windsurf",
        ] {
            assert_eq!(harness_icon(id), None, "{id} 不该有品牌图标");
        }
        // codeium 曾被误映射成 CopilotLogo：它是另一家的产品，张冠李戴比回退色块更糟。
        assert_ne!(harness_icon("codeium"), Some(Icon::CopilotLogo));
        assert!(!has_harness_icon(""));
        assert!(!has_harness_icon("随便起的名字"));
    }

    /// 防漂移守卫：映射表里出现的 id 必须都在后端目录里真实存在。
    ///
    /// 这是条目 4 的关键一环 —— 若有人新增一个后端 id 却忘了配图标，这里不会失败
    /// （那是可接受的"回退首字母"）；但若有人**拼错**映射键，它会永远匹配不上、
    /// 静默退化成色块，看起来仍在干活。本用例把这种"表里的键不存在"钉死。
    #[test]
    fn mapped_ids_exist_in_the_real_catalog() {
        let catalog_ids: Vec<String> = cute_agent_group::agent_catalog()
            .into_iter()
            .map(|e| e.id)
            .collect();
        assert!(
            !catalog_ids.is_empty(),
            "目录探测失效时本测试会假通过，必须先确认它有数据"
        );

        // 与 harness_icon 中的键保持一致（新增映射时同时加到这里）
        let mapped = [
            "claude",
            "codex",
            "cursor",
            "gemini",
            "opencode",
            "qoder",
            "trae",
            "amp",
            "pi",
            "openbot",
            "copilot",
        ];
        for id in mapped {
            assert!(
                catalog_ids.iter().any(|c| c == id),
                "映射表里的 `{id}` 不在后端目录中：该条目永远不会命中，会静默退化成色块"
            );
        }
    }
}
