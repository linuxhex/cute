//! Agent configuration dialog - 新建 Agent 后的配置面板
//!
//! 参考 OpenBot 的设计，在用户选择 Cloud/Local 后显示此对话框，用于配置：
//! - Agent 名称
//! - 头像颜色（avatarSeed）
//! - 描述/角色

use cute_core::ui::color::blend::Blend;
use cute_core::ui::theme::color::internal_colors;
use cuteui::elements::{
    Align, Border, ConstrainedBox, Container, CornerRadius, CrossAxisAlignment, Dismiss,
    DropShadow, Element, Empty, Flex, Hoverable, MainAxisAlignment, MouseStateHandle,
    ParentElement, Radius, Shrinkable, Text,
};
use cuteui::fonts::{Properties, Weight};
use cuteui::keymap::FixedBinding;
use cuteui::platform::Cursor;
use cuteui::ui_components::components::UiComponent;
use cuteui::{AppContext, Entity, SingletonEntity, TypedActionView, View, ViewContext};
use pathfinder_color::ColorU;
use pathfinder_geometry::vector::vec2f;

use crate::appearance::Appearance;

// Dialog dimensions
const DIALOG_WIDTH: f32 = 480.;
const DIALOG_CORNER_RADIUS: f32 = 8.;

const HEADER_PADDING: f32 = 20.;
const BODY_PADDING_HORIZONTAL: f32 = 24.;
const BODY_PADDING_VERTICAL: f32 = 16.;

const AVATAR_SIZE: f32 = 64.;
const COLOR_DOT_SIZE: f32 = 32.;

const INPUT_HEIGHT: f32 = 40.;
const INPUT_CORNER_RADIUS: f32 = 6.;

const BUTTON_HEIGHT: f32 = 36.;
const BUTTON_CORNER_RADIUS: f32 = 6.;

/// 获取预设的头像颜色选项（类似 OpenBot 的品牌色）
fn get_avatar_colors() -> Vec<ColorU> {
    vec![
        ColorU::new(99, 102, 241, 255),   // Indigo
        ColorU::new(236, 72, 153, 255),   // Pink
        ColorU::new(34, 197, 94, 255),    // Green
        ColorU::new(251, 146, 60, 255),   // Orange
        ColorU::new(59, 130, 246, 255),   // Blue
        ColorU::new(168, 85, 247, 255),   // Purple
        ColorU::new(234, 179, 8, 255),    // Yellow
        ColorU::new(239, 68, 68, 255),    // Red
    ]
}

#[derive(Debug, Clone)]
pub enum AgentConfigDialogAction {
    Dismiss,
    UpdateName(String),
    UpdateDescription(String),
    SelectAvatarColor(usize),
    CreateAgent,
}

#[derive(Debug)]
pub enum AgentConfigDialogEvent {
    Created {
        name: String,
        description: String,
        avatar_color_index: usize,
    },
    Dismissed,
}

pub struct AgentConfigDialog {
    close_button_mouse_state: MouseStateHandle,
    dialog_mouse_state: MouseStateHandle,
    create_button_mouse_state: MouseStateHandle,
    color_mouse_states: Vec<MouseStateHandle>,
    
    name: String,
    description: String,
    selected_color_index: usize,
}

impl AgentConfigDialog {
    pub fn new(_ctx: &mut ViewContext<Self>) -> Self {
        Self {
            close_button_mouse_state: MouseStateHandle::default(),
            dialog_mouse_state: MouseStateHandle::default(),
            create_button_mouse_state: MouseStateHandle::default(),
            color_mouse_states: vec![MouseStateHandle::default(); get_avatar_colors().len()],
            
            name: String::new(),
            description: String::new(),
            selected_color_index: 0, // 默认第一个颜色
        }
    }

    fn render_header(&self, appearance: &Appearance) -> Box<dyn Element> {
        let theme = appearance.theme();
        let font_family = appearance.ui_font_family();
        let font_size = appearance.ui_font_size();

        let title = Text::new(
            "配置新 Agent".to_string(),
            font_family,
            16.0,
        )
        .with_style(Properties::default().weight(Weight::Bold))
        .with_color(theme.active_ui_text_color().into())
        .finish();

        let close_button = appearance
            .ui_builder()
            .close_button(16., self.close_button_mouse_state.clone())
            .build()
            .on_click(|ctx, _, _| {
                ctx.dispatch_typed_action(AgentConfigDialogAction::Dismiss);
            })
            .finish();

        Flex::row()
            .with_main_axis_alignment(MainAxisAlignment::SpaceBetween)
            .with_cross_axis_alignment(CrossAxisAlignment::Center)
            .with_child(title)
            .with_child(close_button)
            .finish()
    }

    fn render_avatar_preview(&self, appearance: &Appearance) -> Box<dyn Element> {
        let theme = appearance.theme();
        let font_family = appearance.ui_font_family();
        
        let initial = self.name.chars().next()
            .unwrap_or('A')
            .to_uppercase()
            .next()
            .unwrap_or('A');

        let avatar = Container::new(
            Text::new(
                initial.to_string(),
                font_family,
                24.0,
            )
            .with_style(Properties::default().weight(Weight::Bold))
            .with_color(ColorU::white().into())
            .finish(),
        )
        .with_corner_radius(CornerRadius::with_all(Radius::Percentage(50.)))
        .with_background(get_avatar_colors()[self.selected_color_index])
        .with_border(Border::all(2.0).with_border_color(theme.accent().into()))
        .finish();

        ConstrainedBox::new(avatar)
            .with_width(AVATAR_SIZE)
            .with_height(AVATAR_SIZE)
            .finish()
    }

    fn render_color_selector(&self, appearance: &Appearance) -> Box<dyn Element> {
        let theme = appearance.theme();
        let font_family = appearance.ui_font_family();

        let label = Text::new(
            "选择头像颜色",
            font_family,
            12.0,
        )
        .with_color(theme.sub_text_color(theme.background()).into())
        .finish();

        let colors_row = Flex::row()
            .with_spacing(8.0)
            .with_children(
                get_avatar_colors()
                    .iter()
                    .enumerate()
                    .map(|(index, color)| {
                        let is_selected = index == self.selected_color_index;
                        let mouse_state = self.color_mouse_states[index].clone();

                        Hoverable::new(
                            mouse_state,
                            move |state| {
                                let border_width = if is_selected || state.is_hovered() {
                                    3.0
                                } else {
                                    1.5
                                };

                                let mut container = Container::new(Empty::new().finish())
                                    .with_corner_radius(CornerRadius::with_all(Radius::Percentage(50.)))
                                    .with_background(*color)
                                    .with_border(
                                        Border::all(border_width).with_border_color(
                                            if is_selected {
                                                theme.accent().into()
                                            } else {
                                                theme.surface_overlay_1().into_solid()
                                            },
                                        ),
                                    );

                                ConstrainedBox::new(container.finish())
                                    .with_width(COLOR_DOT_SIZE)
                                    .with_height(COLOR_DOT_SIZE)
                                    .finish()
                            },
                        )
                        .on_click(move |ctx, _, _| {
                            ctx.dispatch_typed_action(AgentConfigDialogAction::SelectAvatarColor(index));
                        })
                        .with_cursor(Cursor::PointingHand)
                        .finish()
                    })
                    .collect::<Vec<_>>(),
            )
            .finish();

        Flex::column()
            .with_cross_axis_alignment(CrossAxisAlignment::Start)
            .with_spacing(6.0)
            .with_child(label)
            .with_child(colors_row)
            .finish()
    }

    fn render_input_field(
        &self,
        label: &str,
        value: &str,
        placeholder: &str,
        action_fn: impl Fn(String) -> AgentConfigDialogAction + 'static,
        appearance: &Appearance,
    ) -> Box<dyn Element> {
        let theme = appearance.theme();
        let font_family = appearance.ui_font_family();
        let font_size = appearance.ui_font_size();

        let label_text = Text::new(
            label.to_string(),
            font_family,
            12.0,
        )
        .with_color(theme.sub_text_color(theme.background()).into())
        .finish();

        let display_text = if value.is_empty() {
            placeholder.to_string()
        } else {
            value.to_string()
        };

        let is_placeholder = value.is_empty();

        let input_box = Container::new(
            Text::new(
                display_text,
                font_family,
                font_size,
            )
            .with_color(if is_placeholder {
                theme.sub_text_color(theme.background()).into()
            } else {
                theme.active_ui_text_color().into()
            })
            .finish(),
        )
        .with_corner_radius(CornerRadius::with_all(Radius::Pixels(INPUT_CORNER_RADIUS)))
        .with_background(theme.surface_overlay_1())
        .with_border(Border::all(1.0).with_border_color(
            if is_placeholder {
                theme.nonactive_ui_detail().into_solid()
            } else {
                theme.accent().into_solid()
            },
        ))
        .with_horizontal_padding(12.0)
        .with_vertical_padding(10.0)
        .finish();

        Flex::column()
            .with_cross_axis_alignment(CrossAxisAlignment::Start)
            .with_spacing(4.0)
            .with_child(label_text)
            .with_child(input_box)
            .finish()
    }

    fn render_create_button(&self, appearance: &Appearance) -> Box<dyn Element> {
        let theme = appearance.theme();
        let font_family = appearance.ui_font_family();

        let can_create = !self.name.trim().is_empty();

        Hoverable::new(
            self.create_button_mouse_state.clone(),
            move |state| {
                let background = if can_create {
                    if state.is_hovered() {
                        theme.accent().blend(&internal_colors::accent_overlay_1(theme))
                    } else {
                        theme.accent()
                    }
                } else {
                    theme.nonactive_ui_detail()
                };

                Container::new(
                    Text::new(
                        "创建 Agent",
                        font_family,
                        14.0,
                    )
                    .with_style(Properties::default().weight(Weight::Medium))
                    .with_color(if can_create {
                        ColorU::white().into()
                    } else {
                        theme.sub_text_color(theme.background()).into()
                    })
                    .finish(),
                )
                .with_corner_radius(CornerRadius::with_all(Radius::Pixels(BUTTON_CORNER_RADIUS)))
                .with_background(background)
                .finish()
            },
        )
        .on_click(move |ctx, _, _| {
            if can_create {
                ctx.dispatch_typed_action(AgentConfigDialogAction::CreateAgent);
            }
        })
        .with_cursor(Cursor::PointingHand)
        .finish()
    }

    fn render_modal(&self, appearance: &Appearance, app: &AppContext) -> Box<dyn Element> {
        let theme = appearance.theme();

        let header = Container::new(self.render_header(appearance))
            .with_padding_top(HEADER_PADDING)
            .with_padding_bottom(HEADER_PADDING)
            .with_padding_left(HEADER_PADDING)
            .with_padding_right(HEADER_PADDING)
            .finish();

        let body = Flex::column()
            .with_cross_axis_alignment(CrossAxisAlignment::Stretch)
            .with_spacing(16.0)
            .with_child(
                // Avatar preview + color selector
                Flex::row()
                    .with_cross_axis_alignment(CrossAxisAlignment::Center)
                    .with_spacing(16.0)
                    .with_child(self.render_avatar_preview(appearance))
                    .with_child(self.render_color_selector(appearance))
                    .finish(),
            )
            .with_child(
                self.render_input_field(
                    "Agent 名称",
                    &self.name,
                    "输入 Agent 名称...",
                    AgentConfigDialogAction::UpdateName,
                    appearance,
                ),
            )
            .with_child(
                self.render_input_field(
                    "描述（可选）",
                    &self.description,
                    "这个 Agent 的职责是什么？",
                    AgentConfigDialogAction::UpdateDescription,
                    appearance,
                ),
            )
            .with_child(
                Flex::row()
                    .with_main_axis_alignment(MainAxisAlignment::End)
                    .with_child(self.render_create_button(appearance))
                    .finish(),
            )
            .finish();

        let body_container = Container::new(body)
            .with_padding_left(BODY_PADDING_HORIZONTAL)
            .with_padding_right(BODY_PADDING_HORIZONTAL)
            .with_padding_bottom(BODY_PADDING_VERTICAL)
            .finish();

        let dialog_contents = Flex::column()
            .with_cross_axis_alignment(CrossAxisAlignment::Stretch)
            .with_child(header)
            .with_child(body_container)
            .finish();

        let dialog_background = theme.surface_1().blend(&internal_colors::fg_overlay_1(theme));
        let dialog_border = internal_colors::neutral_4(theme);

        let dialog = Container::new(dialog_contents)
            .with_corner_radius(CornerRadius::with_all(Radius::Pixels(DIALOG_CORNER_RADIUS)))
            .with_border(Border::all(1.0).with_border_color(dialog_border))
            .with_background(dialog_background)
            .with_drop_shadow(DropShadow {
                color: ColorU::new(0, 0, 0, 77),
                offset: vec2f(0., 7.),
                blur_radius: 7.,
                spread_radius: 0.,
            })
            .finish();

        let clickable_dialog =
            Hoverable::new(self.dialog_mouse_state.clone(), |_| dialog).on_click(|_, _, _| {});

        let constrained_dialog = ConstrainedBox::new(clickable_dialog.finish())
            .with_width(DIALOG_WIDTH)
            .finish();

        let dismiss_dialog = Dismiss::new(constrained_dialog)
            .prevent_interaction_with_other_elements()
            .on_dismiss(|ctx, _app| {
                ctx.dispatch_typed_action(AgentConfigDialogAction::Dismiss);
            })
            .finish();

        Container::new(Align::new(dismiss_dialog).finish())
            .with_background_color(ColorU::new(0, 0, 0, 179))
            .with_corner_radius(CornerRadius::with_all(Radius::Pixels(8.0)))
            .finish()
    }
}

#[allow(dead_code)]
pub fn init(app: &mut AppContext) {
    use cuteui::keymap::macros::*;

    app.register_fixed_bindings(vec![
        FixedBinding::new(
            "escape",
            AgentConfigDialogAction::Dismiss,
            id!("AgentConfigDialog"),
        ),
        FixedBinding::new(
            "enter",
            AgentConfigDialogAction::CreateAgent,
            id!("AgentConfigDialog"),
        ),
    ]);
}

impl Entity for AgentConfigDialog {
    type Event = AgentConfigDialogEvent;
}

impl SingletonEntity for AgentConfigDialog {}

impl TypedActionView for AgentConfigDialog {
    type Action = AgentConfigDialogAction;

    fn handle_action(&mut self, action: &Self::Action, ctx: &mut ViewContext<Self>) {
        match action {
            AgentConfigDialogAction::Dismiss => {
                ctx.emit(AgentConfigDialogEvent::Dismissed);
                ctx.notify();
            }
            AgentConfigDialogAction::UpdateName(name) => {
                self.name = name.clone();
                ctx.notify();
            }
            AgentConfigDialogAction::UpdateDescription(desc) => {
                self.description = desc.clone();
                ctx.notify();
            }
            AgentConfigDialogAction::SelectAvatarColor(index) => {
                self.selected_color_index = *index;
                ctx.notify();
            }
            AgentConfigDialogAction::CreateAgent => {
                if !self.name.trim().is_empty() {
                    ctx.emit(AgentConfigDialogEvent::Created {
                        name: self.name.clone(),
                        description: self.description.clone(),
                        avatar_color_index: self.selected_color_index,
                    });
                    ctx.notify();
                }
            }
        }
    }
}

impl View for AgentConfigDialog {
    fn ui_name() -> &'static str {
        "AgentConfigDialog"
    }

    fn render(&self, app: &AppContext) -> Box<dyn Element> {
        let appearance = Appearance::as_ref(app);
        self.render_modal(appearance, app)
    }
}
