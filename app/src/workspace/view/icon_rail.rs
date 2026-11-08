//! Icon Rail - OpenBot 风格的最左侧图标栏
//!
//! 包含几个功能图标按钮，点击可切换显示不同的面板

use cuteui::elements::{
    ConstrainedBox, Container, CrossAxisAlignment, Element, Flex, Hoverable, MainAxisAlignment,
    MouseStateHandle, ParentElement, Radius, CornerRadius, Rect,
};
use cuteui::platform::Cursor;
use cuteui::{AppContext, Entity, SingletonEntity, TypedActionView, View, ViewContext};
use pathfinder_color::ColorU;
use pathfinder_geometry::rect::RectF;

use crate::appearance::Appearance;
use crate::workspace::action::WorkspaceAction;

/// Icon Rail 动作
#[derive(Clone, Debug)]
pub enum IconRailAction {
    /// 切换 Agent 侧边栏
    ToggleAgentSidebar,
    /// 打开设置
    OpenSettings,
}

/// Icon Rail 视图
pub struct IconRailView {
    pub toggle_sidebar_mouse_state: MouseStateHandle,
    pub settings_mouse_state: MouseStateHandle,
}

impl IconRailView {
    pub fn new() -> Self {
        Self {
            toggle_sidebar_mouse_state: MouseStateHandle::default(),
            settings_mouse_state: MouseStateHandle::default(),
        }
    }

    fn render_icon_button(
        &self,
        mouse_state: MouseStateHandle,
        icon: &str,
        tooltip: &str,
        action: IconRailAction,
        is_active: bool,
        app: &AppContext,
    ) -> Box<dyn Element> {
        let appearance = Appearance::as_ref(app);
        let theme = appearance.theme();

        let icon_clone = icon.to_string();
        let tooltip_clone = tooltip.to_string();

        Hoverable::new(mouse_state, move |state| {
            let is_hovered = state.is_hovered();
            let background = if is_active {
                theme.accent()
            } else if is_hovered {
                theme.surface_overlay_1()
            } else {
                theme.background()
            };

            ConstrainedBox::new(
                Container::new(
                    Flex::column()
                        .with_main_axis_alignment(MainAxisAlignment::Center)
                        .with_cross_axis_alignment(CrossAxisAlignment::Center)
                        .with_child(
                            cuteui::elements::Text::new_inline(
                                icon_clone.clone(),
                                appearance.ui_font_family(),
                                20.0,
                            )
                            .with_color(if is_active {
                                ColorU::white().into()
                            } else {
                                theme.main_text_color(theme.background()).into()
                            })
                            .finish(),
                        )
                        .finish(),
                )
                .with_corner_radius(CornerRadius::with_all(Radius::Pixels(8.0)))
                .with_background(background)
                .finish(),
            )
            .with_width(48.0)
            .with_height(48.0)
            .finish()
        })
        .on_click(move |ctx, _, _| {
            log::info!("Icon rail: clicked {}", tooltip_clone);
            ctx.dispatch_typed_action(action.clone());
        })
        .with_cursor(Cursor::PointingHand)
        .finish()
    }
}

impl View for IconRailView {
    fn ui_name() -> &'static str {
        "IconRailView"
    }

    fn render(&self, app: &AppContext) -> Box<dyn Element> {
        let appearance = Appearance::as_ref(app);
        let theme = appearance.theme();

        // 从 workspace 状态获取 agent_sidebar_open
        let agent_sidebar_open = false; // TODO: 从 workspace 状态获取

        let content = Flex::column()
            .with_main_axis_alignment(MainAxisAlignment::Start)
            .with_cross_axis_alignment(CrossAxisAlignment::Center)
            .with_spacing(8.0)
            .with_child(self.render_icon_button(
                self.toggle_sidebar_mouse_state.clone(),
                "🤖",
                "Agent 列表",
                IconRailAction::ToggleAgentSidebar,
                agent_sidebar_open,
                app,
            ))
            .with_child(self.render_icon_button(
                self.settings_mouse_state.clone(),
                "⚙️",
                "设置",
                IconRailAction::OpenSettings,
                false,
                app,
            ))
            .finish();

        ConstrainedBox::new(
            Container::new(content)
                .with_background(theme.background())
                .with_uniform_padding(8.0)
                .finish(),
        )
        .with_width(56.0)
        .finish()
    }
}

impl Entity for IconRailView {
    type Event = IconRailAction;
}

impl SingletonEntity for IconRailView {}

impl TypedActionView for IconRailView {
    type Action = IconRailAction;

    fn handle_action(&mut self, action: &Self::Action, ctx: &mut ViewContext<Self>) {
        match action {
            IconRailAction::ToggleAgentSidebar => {
                ctx.dispatch_global_action(
                    "root_view:workspace_action",
                    WorkspaceAction::ToggleAgentSidebar,
                );
            }
            IconRailAction::OpenSettings => {
                ctx.dispatch_global_action(
                    "root_view:workspace_action",
                    WorkspaceAction::OpenSettingsFile,
                );
            }
        }
        ctx.notify();
    }
}
