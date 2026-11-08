//! Channel Settings - 频道/Agent 设置面板
//!
//! 显示选中 agent 的详细信息和配置选项

use cuteui::elements::{
    Container, CrossAxisAlignment, Element, Flex, Hoverable, MainAxisAlignment,
    MouseStateHandle, ParentElement, Radius, CornerRadius, Text,
};
use cuteui::platform::Cursor;
use cuteui::{AppContext, Entity, SingletonEntity, TypedActionView, View, ViewContext};

use crate::ai::agent_conversations_model::AgentConversationEntryId;
use crate::appearance::Appearance;

/// Channel Settings 动作
#[derive(Clone, Debug)]
pub enum ChannelSettingsAction {
    /// 关闭设置面板
    Close,
    /// 编辑频道名称
    EditName,
    /// 删除频道
    DeleteChannel,
}

/// Channel Settings 视图
pub struct ChannelSettingsView {
    pub selected_entry_id: Option<AgentConversationEntryId>,
    pub close_mouse_state: MouseStateHandle,
    pub edit_name_mouse_state: MouseStateHandle,
    pub delete_mouse_state: MouseStateHandle,
}

impl ChannelSettingsView {
    pub fn new() -> Self {
        Self {
            selected_entry_id: None,
            close_mouse_state: MouseStateHandle::default(),
            edit_name_mouse_state: MouseStateHandle::default(),
            delete_mouse_state: MouseStateHandle::default(),
        }
    }

    pub fn set_selected_entry(&mut self, entry_id: Option<AgentConversationEntryId>) {
        self.selected_entry_id = entry_id;
    }

    fn render_action_button(
        &self,
        mouse_state: MouseStateHandle,
        label: &str,
        action: ChannelSettingsAction,
        is_danger: bool,
        app: &AppContext,
    ) -> Box<dyn Element> {
        let appearance = Appearance::as_ref(app);
        let theme = appearance.theme();
        let font_family = appearance.ui_font_family();
        let font_size = appearance.ui_font_size();

        let label_clone = label.to_string();
        let label_clone2 = label.to_string();
        let action_clone = action.clone();

        Hoverable::new(mouse_state, move |state| {
            let is_hovered = state.is_hovered();
            let background = if is_hovered {
                if is_danger {
                    theme.accent()
                } else {
                    theme.surface_overlay_1()
                }
            } else {
                theme.surface_1()
            };

            let text_color = if is_danger && is_hovered {
                theme.accent()
            } else {
                theme.main_text_color(theme.background())
            };

            Container::new(
                Flex::row()
                    .with_main_axis_alignment(MainAxisAlignment::Center)
                    .with_cross_axis_alignment(CrossAxisAlignment::Center)
                    .with_child(
                        Text::new_inline(label_clone.clone(), font_family, font_size)
                            .with_color(text_color.into())
                            .finish(),
                    )
                    .finish(),
            )
            .with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.0)))
            .with_background(background)
            .with_uniform_padding(8.0)
            .finish()
        })
        .on_click(move |ctx, _, _| {
            log::info!("Channel settings: clicked {}", label_clone2);
            ctx.dispatch_typed_action(action_clone.clone());
        })
        .with_cursor(Cursor::PointingHand)
        .finish()
    }
}

impl View for ChannelSettingsView {
    fn ui_name() -> &'static str {
        "ChannelSettingsView"
    }

    fn render(&self, app: &AppContext) -> Box<dyn Element> {
        let appearance = Appearance::as_ref(app);
        let theme = appearance.theme();
        let font_family = appearance.ui_font_family();
        let font_size = appearance.ui_font_size();

        let entry_info = if let Some(entry_id) = &self.selected_entry_id {
            format!("频道 ID: {:?}", entry_id)
        } else {
            "未选中频道".to_string()
        };

        let content = Flex::column()
            .with_cross_axis_alignment(CrossAxisAlignment::Start)
            .with_spacing(16.0)
            .with_child(
                // 标题栏
                Flex::row()
                    .with_main_axis_alignment(MainAxisAlignment::SpaceBetween)
                    .with_cross_axis_alignment(CrossAxisAlignment::Center)
                    .with_child(
                        Text::new_inline("频道设置", font_family, font_size + 2.0)
                            .with_color(theme.main_text_color(theme.background()).into())
                            .finish(),
                    )
                    .with_child(
                        self.render_action_button(
                            self.close_mouse_state.clone(),
                            "✕",
                            ChannelSettingsAction::Close,
                            false,
                            app,
                        ),
                    )
                    .finish(),
            )
            .with_child(
                // 频道信息
                Container::new(
                    Flex::column()
                        .with_cross_axis_alignment(CrossAxisAlignment::Start)
                        .with_spacing(8.0)
                        .with_child(
                            Text::new_inline(entry_info.clone(), font_family, font_size - 1.0)
                                .with_color(theme.sub_text_color(theme.background()).into())
                                .finish(),
                        )
                        .finish(),
                )
                .with_background(theme.surface_1())
                .with_corner_radius(CornerRadius::with_all(Radius::Pixels(8.0)))
                .with_uniform_padding(12.0)
                .finish(),
            )
            .with_child(
                // 操作按钮
                Flex::column()
                    .with_cross_axis_alignment(CrossAxisAlignment::Stretch)
                    .with_spacing(8.0)
                    .with_child(
                        self.render_action_button(
                            self.edit_name_mouse_state.clone(),
                            "编辑名称",
                            ChannelSettingsAction::EditName,
                            false,
                            app,
                        ),
                    )
                    .with_child(
                        self.render_action_button(
                            self.delete_mouse_state.clone(),
                            "删除频道",
                            ChannelSettingsAction::DeleteChannel,
                            true,
                            app,
                        ),
                    )
                    .finish(),
            )
            .finish();

        Container::new(content)
            .with_background(theme.background())
            .with_uniform_padding(16.0)
            .finish()
    }
}

impl Entity for ChannelSettingsView {
    type Event = ChannelSettingsAction;
}

impl SingletonEntity for ChannelSettingsView {}

impl TypedActionView for ChannelSettingsView {
    type Action = ChannelSettingsAction;

    fn handle_action(&mut self, action: &Self::Action, ctx: &mut ViewContext<Self>) {
        match action {
            ChannelSettingsAction::Close => {
                log::info!("Channel settings: close requested");
                // TODO: 通知 workspace 关闭设置面板
            }
            ChannelSettingsAction::EditName => {
                log::info!("Channel settings: edit name requested");
                // TODO: 打开编辑名称对话框
            }
            ChannelSettingsAction::DeleteChannel => {
                log::info!("Channel settings: delete channel requested");
                // TODO: 打开删除确认对话框
            }
        }
        ctx.notify();
    }
}
