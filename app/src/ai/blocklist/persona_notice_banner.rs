//! 角色 persona 注入说明的 inline banner（U2c）。
//!
//! R-3「降级必须可见」：正文前置 / 无法注入 / 本地子路径能力不足，都必须在会话里
//! 留下一行可读说明，不能只进 `log::info!`。沿用 `TelemetryBanner` 的 rich-content
//! 形态：一条自带高度的 View，插在子 pane 的命令执行之前。

use panelui::elements::{
    ConstrainedBox, Container, CrossAxisAlignment, Flex, MainAxisAlignment, MainAxisSize,
    ParentElement, Shrinkable, Text,
};
use panelui::{AppContext, Element, Entity, SingletonEntity, View, ViewContext};

use crate::appearance::Appearance;
use crate::ui_components::icons::Icon;

/// 一行 persona 说明。无按钮、无关闭动作：它是会话事实记录，不是待办提示。
#[derive(Default, Debug, Clone)]
pub struct PersonaNoticeBanner {
    pub text: String,
}

impl PersonaNoticeBanner {
    pub fn new(text: String, _ctx: &mut ViewContext<Self>) -> Self {
        Self { text }
    }
}

impl View for PersonaNoticeBanner {
    fn ui_name() -> &'static str {
        "PersonaNoticeBanner"
    }

    fn render(&self, app: &AppContext) -> Box<dyn Element> {
        let appearance = Appearance::as_ref(app);
        let theme = appearance.theme();
        let icon = Container::new(
            ConstrainedBox::new(
                Icon::Info
                    .to_panelui_icon(theme.active_ui_text_color())
                    .finish(),
            )
            .with_height(16.)
            .with_width(16.)
            .finish(),
        )
        .with_margin_right(8.)
        .finish();
        let text = Shrinkable::new(
            1.,
            Text::new(
                self.text.clone(),
                appearance.ui_font_family(),
                appearance.monospace_font_size() - 2.,
            )
            .with_color(theme.active_ui_text_color().into_solid())
            .soft_wrap(true)
            .finish(),
        )
        .finish();
        Container::new(
            Flex::row()
                .with_cross_axis_alignment(CrossAxisAlignment::Start)
                .with_main_axis_alignment(MainAxisAlignment::Start)
                .with_main_axis_size(MainAxisSize::Max)
                .with_child(icon)
                .with_child(text)
                .finish(),
        )
        .with_background(theme.surface_1())
        .with_uniform_padding(10.)
        .finish()
    }
}

impl Entity for PersonaNoticeBanner {
    type Event = ();
}
