//! 工作台面板：右侧常驻面板，集成待办、消息、对话三个分区。
//!
//! 设计目标：作为用户的个人工作中心，背后接 Obsidian 知识库（通过 MCP）。
//! 待办区读取 Obsidian vault 的 inbox.md，消息区复用 Cute 通知，对话区后续接专属 AI 对话。

use std::fs;
use std::path::PathBuf;

use cuteui::elements::{
    Border, ConstrainedBox, Container, CornerRadius, CrossAxisAlignment, Element, Empty, Flex,
    MouseStateHandle, ParentElement, Radius, Shrinkable, Text,
};
use cuteui::fonts::{Properties, Weight};
use cuteui::platform::Cursor;
use cuteui::ui_components::components::UiComponent;
use cuteui::{AppContext, Entity, SingletonEntity, View, ViewContext};

use crate::appearance::Appearance;
use crate::ui_components::buttons::icon_button;
use crate::ui_components::icons::Icon;
use crate::workspace::WorkspaceAction;

const HEADER_HEIGHT: f32 = 40.0;
const FONT_SIZE_TITLE: f32 = 16.0;
const FONT_SIZE_SECTION: f32 = 14.0;
const FONT_SIZE_BODY: f32 = 13.0;
const SECTION_PADDING: f32 = 12.0;

/// 工作台面板事件（暂无，预留）。
pub enum WorkbenchPanelEvent {}

/// 工作台面板视图：右侧常驻面板，含待办 / 消息 / 对话三个分区。
pub struct WorkbenchPanelView {
    close_button_state: MouseStateHandle,
}

impl Entity for WorkbenchPanelView {
    type Event = WorkbenchPanelEvent;
}

impl WorkbenchPanelView {
    pub fn new(_ctx: &mut ViewContext<Self>) -> Self {
        Self {
            close_button_state: Default::default(),
        }
    }

    /// 渲染顶部标题栏：「工作台」标题 + 关闭按钮。
    fn render_header(&self, appearance: &Appearance) -> Box<dyn Element> {
        let theme = appearance.theme();
        let font_color = theme.active_ui_text_color();

        let title = Text::new_inline("工作台", appearance.ui_font_family(), FONT_SIZE_TITLE)
            .with_style(Properties {
                weight: Weight::Semibold,
                ..Default::default()
            })
            .with_color(font_color.into_solid())
            .finish();

        let mut header = Flex::row()
            .with_cross_axis_alignment(CrossAxisAlignment::Center)
            .with_child(Container::new(title).with_padding_right(4.).finish())
            // 弹性占位，把关闭按钮推到最右
            .with_child(Shrinkable::new(1., Empty::new().finish()).finish());

        header.add_child(
            icon_button(
                appearance,
                Icon::X,
                false,
                self.close_button_state.clone(),
            )
            .build()
            .on_click(|ctx, _, _| {
                ctx.dispatch_typed_action(WorkspaceAction::ToggleWorkbenchPanel);
            })
            .with_cursor(Cursor::PointingHand)
            .finish(),
        );

        ConstrainedBox::new(
            Container::new(header.finish())
                .with_uniform_padding(SECTION_PADDING)
                .finish(),
        )
        .with_height(HEADER_HEIGHT)
        .finish()
    }

    /// 渲染待办区：读取 Obsidian vault 的 inbox.md，解析 `- [ ]` / `- [x]` 行。
    fn render_todos_section(&self, appearance: &Appearance) -> Box<dyn Element> {
        let theme = appearance.theme();
        let font_color = theme.active_ui_text_color();

        let section_title =
            Text::new_inline("📋 待办", appearance.ui_font_family(), FONT_SIZE_SECTION)
                .with_style(Properties {
                    weight: Weight::Semibold,
                    ..Default::default()
                })
                .with_color(font_color.into_solid())
                .finish();

        // 从 Obsidian vault 读取 inbox.md
        let vault_path = PathBuf::from("/Users/caomunian/Documents/Notes/inbox.md");
        let todos = if let Ok(content) = fs::read_to_string(&vault_path) {
            content
                .lines()
                .filter(|line| line.trim().starts_with("- ["))
                .take(8)
                .map(|line| {
                    let is_checked = line.contains("[x]");
                    let text = line
                        .trim()
                        .trim_start_matches("- [ ]")
                        .trim_start_matches("- [x]")
                        .trim();
                    (is_checked, text.to_string())
                })
                .collect::<Vec<_>>()
        } else {
            vec![(false, "（无法读取 inbox.md）".to_string())]
        };

        let mut col = Flex::column().with_cross_axis_alignment(CrossAxisAlignment::Start);
        col.add_child(section_title);

        if todos.is_empty() {
            let empty_hint =
                Text::new_inline("暂无待办", appearance.ui_font_family(), FONT_SIZE_BODY)
                    .with_color(theme.sub_text_color(theme.surface_1()).into_solid())
                    .finish();
            col.add_child(empty_hint);
        } else {
            for (is_checked, text) in todos {
                let checkbox = if is_checked { "☑" } else { "☐" };
                let item_text: &'static str =
                    Box::leak(format!("{} {}", checkbox, text).into_boxed_str());
                let item = Text::new_inline(item_text, appearance.ui_font_family(), FONT_SIZE_BODY)
                    .with_color(font_color.into_solid())
                    .finish();
                col.add_child(item);
            }
        }

        Container::new(col.finish())
            .with_padding_left(SECTION_PADDING)
            .with_padding_right(SECTION_PADDING)
            .with_padding_top(SECTION_PADDING / 2.)
            .with_padding_bottom(SECTION_PADDING / 2.)
            .finish()
    }

    /// 渲染消息区：后续复用 Cute 通知系统，当前先占位。
    fn render_messages_section(&self, appearance: &Appearance) -> Box<dyn Element> {
        let theme = appearance.theme();
        let font_color = theme.active_ui_text_color();

        let section_title =
            Text::new_inline("✉️ 消息", appearance.ui_font_family(), FONT_SIZE_SECTION)
                .with_style(Properties {
                    weight: Weight::Semibold,
                    ..Default::default()
                })
                .with_color(font_color.into_solid())
                .finish();

        let placeholder =
            Text::new_inline("暂无新消息", appearance.ui_font_family(), FONT_SIZE_BODY)
                .with_color(theme.sub_text_color(theme.surface_1()).into_solid())
                .finish();

        let mut col = Flex::column().with_cross_axis_alignment(CrossAxisAlignment::Start);
        col.add_child(section_title);
        col.add_child(placeholder);

        Container::new(col.finish())
            .with_padding_left(SECTION_PADDING)
            .with_padding_right(SECTION_PADDING)
            .with_padding_top(SECTION_PADDING / 2.)
            .with_padding_bottom(SECTION_PADDING / 2.)
            .finish()
    }

    /// 渲染对话区：后续接专属 AI 对话，当前先占位。
    fn render_chat_section(&self, appearance: &Appearance) -> Box<dyn Element> {
        let theme = appearance.theme();
        let font_color = theme.active_ui_text_color();

        let section_title =
            Text::new_inline("💬 对话", appearance.ui_font_family(), FONT_SIZE_SECTION)
                .with_style(Properties {
                    weight: Weight::Semibold,
                    ..Default::default()
                })
                .with_color(font_color.into_solid())
                .finish();

        let placeholder =
            Text::new_inline("对话区开发中", appearance.ui_font_family(), FONT_SIZE_BODY)
                .with_color(theme.sub_text_color(theme.surface_1()).into_solid())
                .finish();

        let mut col = Flex::column().with_cross_axis_alignment(CrossAxisAlignment::Start);
        col.add_child(section_title);
        col.add_child(placeholder);

        Container::new(col.finish())
            .with_padding_left(SECTION_PADDING)
            .with_padding_right(SECTION_PADDING)
            .with_padding_top(SECTION_PADDING / 2.)
            .with_padding_bottom(SECTION_PADDING / 2.)
            .finish()
    }
}

impl View for WorkbenchPanelView {
    fn ui_name() -> &'static str {
        "WorkbenchPanel"
    }

    fn render(&self, app: &AppContext) -> Box<dyn Element> {
        let appearance = Appearance::as_ref(app);
        let theme = appearance.theme();

        let header = self.render_header(appearance);
        let todos = self.render_todos_section(appearance);
        let messages = self.render_messages_section(appearance);
        let chat = self.render_chat_section(appearance);

        let mut panel = Flex::column();
        panel.add_child(header);
        panel.add_child(todos);
        panel.add_child(messages);
        panel.add_child(chat);

        Container::new(panel.finish())
            .with_background(theme.surface_1())
            .with_border(Border::left(1.0).with_border_fill(theme.outline()))
            .finish()
    }
}
