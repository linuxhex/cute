//! 右侧面板：会话设置视图
//!
//! 显示当前会话的配置选项，包括模型选择、参数设置等。

use cute_core::ui::Icon;
use cuteui::elements::{
    ChildView, ConstrainedBox, Container, CrossAxisAlignment, Element, Empty, Flex,
    MainAxisAlignment, MainAxisSize, MouseStateHandle, ParentElement, Shrinkable, Text,
};
use cuteui::fonts::{Properties, Weight};
use cuteui::platform::Cursor;
use cuteui::ui_components::components::UiComponent;
use cuteui::{AppContext, Entity, SingletonEntity, TypedActionView, View, ViewContext, ViewHandle};

use crate::appearance::Appearance;
use crate::pane_group::pane::view::header::components::HEADER_EDGE_PADDING;
use crate::pane_group::pane::view::header::PANE_HEADER_HEIGHT;
use crate::ui_components::buttons::icon_button_with_color;
use crate::ui_components::icons;
use crate::workspace::WorkspaceAction;

/// 会话设置面板的操作
#[derive(Clone, Debug, PartialEq)]
pub enum ConversationSettingsAction {
    /// 关闭面板
    ClosePanel,
    /// 切换模型选择
    SelectModel(String),
    /// 切换参数预设
    SelectPreset(String),
}

/// 会话设置面板视图
pub struct ConversationSettingsView {
    close_button_mouse_state: MouseStateHandle,
}

impl ConversationSettingsView {
    pub fn new(_ctx: &mut ViewContext<Self>) -> Self {
        Self {
            close_button_mouse_state: Default::default(),
        }
    }

    /// 渲染头部
    fn render_header(&self, appearance: &Appearance, ctx: &AppContext) -> Box<dyn Element> {
        let theme = appearance.theme();
        let sub_text_color = theme.sub_text_color(theme.background());

        let title = Shrinkable::new(
            1.0,
            Text::new_inline(
                "会话设置".to_string(),
                appearance.ui_font_family(),
                14.,
            )
            .with_style(Properties::default().weight(Weight::Bold))
            .with_color(sub_text_color.into())
            .finish(),
        )
        .finish();

        let close_button = self.render_close_button(appearance, ctx);

        Container::new(
            ConstrainedBox::new(
                Flex::row()
                    .with_main_axis_alignment(MainAxisAlignment::SpaceBetween)
                    .with_cross_axis_alignment(CrossAxisAlignment::Center)
                    .with_child(title)
                    .with_child(close_button)
                    .finish(),
            )
            .with_height(PANE_HEADER_HEIGHT)
            .finish(),
        )
        .with_padding_left(16.)
        .with_padding_right(HEADER_EDGE_PADDING)
        .finish()
    }

    /// 渲染关闭按钮
    fn render_close_button(&self, appearance: &Appearance, _ctx: &AppContext) -> Box<dyn Element> {
        let ui_builder = appearance.ui_builder().clone();
        let tooltip = ui_builder
            .tool_tip("关闭面板".to_string())
            .build()
            .finish();

        let icon_color = appearance
            .theme()
            .sub_text_color(appearance.theme().background());

        icon_button_with_color(
            appearance,
            icons::Icon::X,
            false,
            self.close_button_mouse_state.clone(),
            icon_color,
        )
        .with_tooltip(move || tooltip)
        .build()
        .on_click(|ctx, _, _| {
            ctx.dispatch_typed_action(WorkspaceAction::ToggleRightPanel);
        })
        .with_cursor(Cursor::PointingHand)
        .finish()
    }

    /// 渲染模型选择部分
    fn render_model_section(&self, appearance: &Appearance) -> Box<dyn Element> {
        let theme = appearance.theme();
        let text_color = theme.main_text_color(theme.background());
        let sub_text_color = theme.sub_text_color(theme.background());

        let section_title = Container::new(
            Text::new_inline(
                "模型".to_string(),
                appearance.ui_font_family(),
                12.,
            )
            .with_style(Properties::default().weight(Weight::Semibold))
            .with_color(sub_text_color.into())
            .finish(),
        )
        .with_margin_bottom(8.)
        .finish();

        // 当前选中的模型（示例）
        let current_model = Container::new(
            Flex::row()
                .with_cross_axis_alignment(CrossAxisAlignment::Center)
                .with_child(
                    Text::new_inline(
                        "Claude Opus 5.5".to_string(),
                        appearance.ui_font_family(),
                        13.,
                    )
                    .with_color(text_color.into())
                    .finish(),
                )
                .finish(),
        )
        .with_padding_left(8.)
        .with_padding_right(8.)
        .with_padding_top(8.)
        .with_padding_bottom(8.)
        .with_background(theme.surface_2())
        .finish();

        Flex::column()
            .with_child(section_title)
            .with_child(current_model)
            .with_child(
                ConstrainedBox::new(Empty::new().finish())
                    .with_height(16.)
                    .finish(),
            )
            .finish()
    }

    /// 渲染参数设置
    fn render_parameters_section(&self, appearance: &Appearance) -> Box<dyn Element> {
        let theme = appearance.theme();
        let sub_text_color = theme.sub_text_color(theme.background());
        let text_color = theme.main_text_color(theme.background());

        let section_title = Container::new(
            Text::new_inline(
                "参数".to_string(),
                appearance.ui_font_family(),
                12.,
            )
            .with_style(Properties::default().weight(Weight::Semibold))
            .with_color(sub_text_color.into())
            .finish(),
        )
        .with_margin_bottom(8.)
        .finish();

        // Temperature 设置
        let temp_row = Flex::row()
            .with_main_axis_alignment(MainAxisAlignment::SpaceBetween)
            .with_cross_axis_alignment(CrossAxisAlignment::Center)
            .with_child(
                Text::new_inline(
                    "Temperature".to_string(),
                    appearance.ui_font_family(),
                    12.,
                )
                .with_color(text_color.into())
                .finish(),
            )
            .with_child(
                Text::new_inline(
                    "0.7".to_string(),
                    appearance.ui_font_family(),
                    12.,
                )
                .with_color(sub_text_color.into())
                .finish(),
            )
            .finish();

        // Max tokens 设置
        let tokens_row = Flex::row()
            .with_main_axis_alignment(MainAxisAlignment::SpaceBetween)
            .with_cross_axis_alignment(CrossAxisAlignment::Center)
            .with_child(
                Text::new_inline(
                    "Max Tokens".to_string(),
                    appearance.ui_font_family(),
                    12.,
                )
                .with_color(text_color.into())
                .finish(),
            )
            .with_child(
                Text::new_inline(
                    "4096".to_string(),
                    appearance.ui_font_family(),
                    12.,
                )
                .with_color(sub_text_color.into())
                .finish(),
            )
            .finish();

        Flex::column()
            .with_child(section_title)
            .with_child(
                Container::new(temp_row)
                    .with_padding_left(8.)
                    .with_padding_right(8.)
                    .with_padding_top(8.)
                    .with_padding_bottom(8.)
                    .with_margin_bottom(4.)
                    .finish(),
            )
            .with_child(
                Container::new(tokens_row)
                    .with_padding_left(8.)
                    .with_padding_right(8.)
                    .with_padding_top(8.)
                    .with_padding_bottom(8.)
                    .finish(),
            )
            .finish()
    }

    /// 渲染内容
    fn render_content(&self, appearance: &Appearance) -> Box<dyn Element> {
        let model_section = self.render_model_section(appearance);
        let params_section = self.render_parameters_section(appearance);

        Container::new(
            Flex::column()
                .with_child(model_section)
                .with_child(params_section)
                .finish(),
        )
        .with_padding_left(16.)
        .with_padding_right(16.)
        .with_padding_top(16.)
        .with_padding_bottom(16.)
        .finish()
    }
}

impl Entity for ConversationSettingsView {
    type Event = ();
}

impl TypedActionView for ConversationSettingsView {
    type Action = ConversationSettingsAction;

    fn handle_action(&mut self, action: &Self::Action, ctx: &mut ViewContext<Self>) {
        match action {
            ConversationSettingsAction::ClosePanel => {
                ctx.dispatch_typed_action(&WorkspaceAction::ToggleRightPanel);
            }
            ConversationSettingsAction::SelectModel(model) => {
                log::info!("Selected model: {}", model);
                ctx.notify();
            }
            ConversationSettingsAction::SelectPreset(preset) => {
                log::info!("Selected preset: {}", preset);
                ctx.notify();
            }
        }
    }
}

impl View for ConversationSettingsView {
    fn ui_name() -> &'static str {
        "ConversationSettingsView"
    }

    fn render(&self, app: &AppContext) -> Box<dyn Element> {
        let appearance = Appearance::as_ref(app);
        let header = self.render_header(appearance, app);
        let content = self.render_content(appearance);

        Flex::column()
            .with_child(header)
            .with_child(Shrinkable::new(1.0, content).finish())
            .finish()
    }
}
