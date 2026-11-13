//! 创建 Agent 对话框
//!
//! 真正可输入的弹框：名称/描述/系统提示使用 EditorView + TextInput，
//! 确认时通过回调把数据交给 LeftPanel 持久化。

use cuteui::elements::{
    Border, ClippedScrollStateHandle, ClippedScrollable, ConstrainedBox, Container, CornerRadius,
    CrossAxisAlignment, Element, Empty, Fill, Flex, Hoverable, MainAxisAlignment, MainAxisSize,
    MouseStateHandle, ParentElement, Radius, ScrollbarWidth, Shrinkable, Text,
};
use cuteui::platform::Cursor;
use cuteui::ui_components::components::{UiComponent, UiComponentStyles};
use cuteui::ui_components::text_input::TextInput;
use cuteui::{AppContext, Entity, SingletonEntity, TypedActionView, View, ViewContext, ViewHandle};

use crate::appearance::Appearance;
use crate::editor::{Event as EditorEvent, EditorView, SingleLineEditorOptions, TextOptions};
use cute_agent_group::{agent_catalog, detect_local_agents, install_agent, AgentCatalogEntry};
use pathfinder_color::ColorU;

/// 注册对话框键盘绑定：Esc 关闭。
/// 必须在 `workspace/mod.rs` 的 init 链里**真正被调用**（不能像旧 `agent_config_dialog` 那样 init 被注释 → 绑定失效）。
/// 不绑 Enter：表单里多个 EditorView，Enter 应交输入框/IME，绑定到提交会造成打字时误触发。
pub fn init(app: &mut AppContext) {
    use cuteui::keymap::macros::*;
    use cuteui::keymap::FixedBinding;
    app.register_fixed_bindings([
        FixedBinding::new(
            "escape",
            CreateAgentDialogAction::Cancel,
            id!(CreateAgentDialogView::ui_name()),
        ),
        // 表单只做「名称」单输入，Enter 提交符合直觉；空名不提交（与按钮一致）。
        // 不绑多编辑器场景：这里只有一个有效输入框，Enter 误触发风险低。
        FixedBinding::new(
            "enter",
            CreateAgentDialogAction::Confirm,
            id!(CreateAgentDialogView::ui_name()),
        ),
    ]);
}

/// 创建 Agent 对话框动作
#[derive(Clone, Debug)]
pub enum CreateAgentDialogAction {
    /// 选择模型
    ModelSelected(String),
    /// 一键安装某个未安装的本地 agent CLI：N1 安全边界要求**先预览命令、再确认**，
    /// 本动作只做第一步（把待安装命令摊给用户看，不执行）。
    InstallBackend(String),
    /// 用户在预览后点「确认安装」，此时才真正后台执行安装命令。
    ConfirmInstall(String),
    /// 放弃本次安装预览。
    DismissInstall,
    /// 确认创建
    Confirm,
    /// 取消
    Cancel,
    /// C5：选择头像色板第 N 格。
    SelectColor(usize),
}

/// 创建结果（通过回调回传给 LeftPanel）
#[derive(Clone, Debug)]
pub struct CreateAgentData {
    pub name: String,
    pub description: Option<String>,
    pub model: String,
    pub system_prompt: String,
    /// C5：用户挑的头像色，落盘到 `AgentConfig.avatar_color`（单一色板来源，见 agent_icons）。
    pub avatar_color: [u8; 4],
}

/// 默认模型列表（本地未探测到任何 agent 时回退）
const FALLBACK_MODELS: &[&str] = &[
    "claude-3-sonnet",
    "claude-3-opus",
    "claude-3-haiku",
    "gpt-4-turbo",
    "gpt-4",
    "gpt-3.5-turbo",
    "gemini-1.5-pro",
];

/// 创建 Agent 对话框视图
pub struct CreateAgentDialogView {
    pub name_editor: ViewHandle<EditorView>,
    pub desc_editor: ViewHandle<EditorView>,
    pub prompt_editor: ViewHandle<EditorView>,
    pub available_models: Vec<String>,
    pub selected_model: String,
    /// 全量主流 agent 目录（已装=可选后端；未装=可一键下载）。每次打开/安装后刷新。
    pub backend_catalog: Vec<AgentCatalogEntry>,
    /// 后端选择器：顶部搜索框 + 就地可滚动列表（用户诉求：不能铺平不可滚，要可搜索可筛选）。
    pub backend_search_editor: ViewHandle<EditorView>,
    pub backend_search: String,
    pub backend_scroll_state: ClippedScrollStateHandle,
    /// 整个弹框字段区（名称/描述/后端/系统提示）的可滚动状态：
    /// 卡片限高=窗口高，字段区滚动、头部与按钮固定，保证「创建/取消」永远够得着。
    pub dialog_scroll_state: ClippedScrollStateHandle,
    /// 安装进行中 / 结果反馈（展示在"后端"区底部）。
    pub install_status: Option<String>,
    /// N1 安全边界：待用户确认的安装命令 `(内部 id, 展示名, 命令原文)`。
    /// `Some` 时后端区显示命令预览 +「确认/取消」，**此时绝不执行**；
    /// 只有 `ConfirmInstall` 才真正后台跑 `curl|bash`（外向且不可逆的操作必须显式确认）。
    pub pending_install: Option<(String, String, String)>,
    pub close_button_mouse_state: MouseStateHandle,
    pub create_button_mouse_state: MouseStateHandle,
    pub cancel_button_mouse_state: MouseStateHandle,
    /// 供 LeftPanel 在 Confirm 时读取
    pub pending_data: Option<CreateAgentData>,
    /// 编辑模式：非空表示正在编辑该 agent（Confirm 走更新而非新建），并据此切换标题/按钮文案。
    pub editing_id: Option<String>,
    /// X1（R-3：静默失败必须可见）：落库失败时由 LeftPanel 回填的错误文案。
    /// 非空时对话框**不关闭**，在按钮上方红字显示错误、保留已填内容供用户修正后重试。
    pub form_error: Option<String>,
    /// C5：当前选中的色板 index（默认 0 = Indigo，与 AgentConfig::new 默认色一致）。
    pub selected_color_index: usize,
    /// 色板每格一个鼠标态句柄（数量随色板，render 里画 hover 反馈）。
    pub color_mouse_states: Vec<MouseStateHandle>,
}

impl CreateAgentDialogView {
    pub fn new(ctx: &mut ViewContext<Self>) -> Self {
        let font_size = {
            let appearance = Appearance::as_ref(ctx);
            appearance.ui_font_size()
        };

        // 探测本地已安装的 agent，优先展示作为可选"后端模型"
        let backend_catalog: Vec<AgentCatalogEntry> = agent_catalog();
        let available_models: Vec<String> = {
            let installed: Vec<String> = backend_catalog
                .iter()
                .filter(|e| e.installed)
                .map(|e| e.id.clone())
                .collect();
            if installed.is_empty() {
                FALLBACK_MODELS.iter().map(|s| s.to_string()).collect()
            } else {
                installed
            }
        };
        let initial_model = available_models
            .first()
            .cloned()
            .unwrap_or_else(|| "claude-3-sonnet".to_string());

        let name_editor = ctx.add_typed_action_view(|ctx| {
            let appearance = Appearance::as_ref(ctx);
            let mut editor = EditorView::single_line(
                SingleLineEditorOptions {
                    text: TextOptions::ui_text(Some(font_size), appearance),
                    select_all_on_focus: true,
                    clear_selections_on_blur: true,
                    propagate_and_no_op_vertical_navigation_keys:
                        crate::editor::PropagateAndNoOpNavigationKeys::Always,
                    ..Default::default()
                },
                ctx,
            );
            editor.set_placeholder_text("输入 Agent 名称...", ctx);
            editor
        });

        let desc_editor = ctx.add_typed_action_view(|ctx| {
            let appearance = Appearance::as_ref(ctx);
            let mut editor = EditorView::single_line(
                SingleLineEditorOptions {
                    text: TextOptions::ui_text(Some(font_size), appearance),
                    propagate_and_no_op_vertical_navigation_keys:
                        crate::editor::PropagateAndNoOpNavigationKeys::Always,
                    ..Default::default()
                },
                ctx,
            );
            editor.set_placeholder_text("输入 Agent 描述（可选）...", ctx);
            editor
        });

        let prompt_editor = ctx.add_typed_action_view(|ctx| {
            let appearance = Appearance::as_ref(ctx);
            let mut editor = EditorView::single_line(
                SingleLineEditorOptions {
                    text: TextOptions::ui_text(Some(font_size), appearance),
                    propagate_and_no_op_vertical_navigation_keys:
                        crate::editor::PropagateAndNoOpNavigationKeys::Always,
                    ..Default::default()
                },
                ctx,
            );
            editor.set_placeholder_text("输入系统提示...", ctx);
            editor.set_buffer_text("你是一个有帮助的 AI 助手。", ctx);
            editor
        });

        // 后端选择器顶部搜索框：单行编辑，Edited 时刷新过滤词并 notify 重渲染列表。
        let backend_search_editor = ctx.add_typed_action_view(|ctx| {
            let appearance = Appearance::as_ref(ctx);
            let mut editor = EditorView::single_line(
                SingleLineEditorOptions {
                    text: TextOptions::ui_text(Some(font_size), appearance),
                    propagate_and_no_op_vertical_navigation_keys:
                        crate::editor::PropagateAndNoOpNavigationKeys::Always,
                    ..Default::default()
                },
                ctx,
            );
            editor.set_placeholder_text("搜索后端 / agent…", ctx);
            editor
        });
        let backend_search_handle = backend_search_editor.clone();
        ctx.subscribe_to_view(&backend_search_editor, move |me, _view, event, ctx| {
            if matches!(event, EditorEvent::Edited(_)) {
                me.backend_search = backend_search_handle.as_ref(ctx).buffer_text(ctx);
                ctx.notify();
            }
        });

        // 订阅编辑器事件：Edited 时把 buffer 文本暂存进 pending_data 便于读取，
        // 并 notify 让对话框重渲染——否则「创建」按钮的启用/禁用视觉在打字时不更新（陈旧态）。
        let name_handle = name_editor.clone();
        ctx.subscribe_to_view(&name_editor, move |me, _view, event, ctx| {
            if matches!(event, EditorEvent::Edited(_)) {
                let text = name_handle.as_ref(ctx).buffer_text(ctx);
                let mut data = me.pending_data.take().unwrap_or_else(default_data);
                data.name = text.clone();
                me.pending_data = Some(data);
                ctx.notify();
            }
        });
        let desc_handle = desc_editor.clone();
        ctx.subscribe_to_view(&desc_editor, move |me, _view, event, ctx| {
            if matches!(event, EditorEvent::Edited(_)) {
                let text = desc_handle.as_ref(ctx).buffer_text(ctx);
                let mut data = me.pending_data.take().unwrap_or_else(default_data);
                data.description = if text.trim().is_empty() {
                    None
                } else {
                    Some(text)
                };
                me.pending_data = Some(data);
            }
        });
        let prompt_handle = prompt_editor.clone();
        ctx.subscribe_to_view(&prompt_editor, move |me, _view, event, ctx| {
            if matches!(event, EditorEvent::Edited(_)) {
                let text = prompt_handle.as_ref(ctx).buffer_text(ctx);
                let mut data = me.pending_data.take().unwrap_or_else(default_data);
                data.system_prompt = text;
                me.pending_data = Some(data);
            }
        });

        Self {
            name_editor,
            desc_editor,
            prompt_editor,
            available_models: available_models.clone(),
            selected_model: initial_model.clone(),
            backend_catalog,
            backend_search_editor,
            backend_search: String::new(),
            backend_scroll_state: ClippedScrollStateHandle::default(),
            dialog_scroll_state: ClippedScrollStateHandle::default(),
            install_status: None,
            pending_install: None,
            close_button_mouse_state: MouseStateHandle::default(),
            create_button_mouse_state: MouseStateHandle::default(),
            cancel_button_mouse_state: MouseStateHandle::default(),
            pending_data: Some(CreateAgentData {
                name: String::new(),
                description: None,
                model: initial_model,
                system_prompt: "你是一个有帮助的 AI 助手。".to_string(),
                avatar_color: crate::workspace::view::agent_icons::palette_index_to_bytes(0),
            }),
            editing_id: None,
            form_error: None,
            selected_color_index: 0,
            color_mouse_states: vec![
                MouseStateHandle::default();
                crate::workspace::view::agent_icons::avatar_palette().len()
            ],
        }
    }

    /// X1：落库失败时由 LeftPanel 调用，把错误显示在对话框内（红字，不关闭）。
    pub fn show_error(&mut self, msg: String) {
        self.form_error = Some(msg);
    }

    /// 进入编辑模式：把已有 agent 的字段回填到表单编辑器，并记住 id（Confirm 走更新）。
    pub fn begin_edit(&mut self, cfg: cute_agent_group::AgentConfig, ctx: &mut ViewContext<Self>) {
        self.editing_id = Some(cfg.id.clone());
        self.name_editor.update(ctx, |e, ctx| {
            e.set_buffer_text(&cfg.name, ctx);
        });
        self.desc_editor.update(ctx, |e, ctx| {
            e.set_buffer_text(cfg.description.as_deref().unwrap_or(""), ctx);
        });
        self.prompt_editor.update(ctx, |e, ctx| {
            e.set_buffer_text(&cfg.system_prompt, ctx);
        });
        // 选中该 agent 已配置的 model/harness（若不在探测列表里，仍保留原值由 take_data 读回）。
        if !cfg.model.trim().is_empty() {
            self.selected_model = cfg.model.clone();
        }
        // C5：回填该 agent 已存的头像色到色板选中态（非色板内的旧值回落 index 0）。
        self.selected_color_index =
            crate::workspace::view::agent_icons::palette_bytes_to_index(cfg.avatar_color);
    }

    /// 关闭对话框时复位到「新建」态，避免下次点"新建"仍带着上一次的编辑 id。
    pub fn reset(&mut self, ctx: &mut ViewContext<Self>) {
        self.editing_id = None;
        self.name_editor.update(ctx, |e, ctx| e.set_buffer_text("", ctx));
        self.desc_editor.update(ctx, |e, ctx| e.set_buffer_text("", ctx));
        self.prompt_editor.update(ctx, |e, ctx| {
            e.set_buffer_text("你是一个有帮助的 AI 助手。", ctx);
        });
        // 清后端搜索态 + 安装反馈，重开回到干净的新建态（否则残留上次过滤词/安装结果）。
        self.backend_search = String::new();
        self.backend_search_editor.update(ctx, |e, ctx| e.set_buffer_text("", ctx));
        self.install_status = None;
        self.pending_install = None;
        self.form_error = None;
        self.selected_color_index = 0;
        self.pending_data = Some(default_data());
    }

    pub fn can_create(&self, ctx: &AppContext) -> bool {
        let name = self.name_editor.as_ref(ctx).buffer_text(ctx);
        !name.trim().is_empty()
    }

    /// 以程序方式填入名称（保留新增态、不进入编辑态）。
    /// 用于 headless 自测与将来「从某来源预填名称」的场景；等价于用户在名称输入框打字。
    pub fn set_name(&mut self, name: &str, ctx: &mut ViewContext<Self>) {
        self.name_editor.update(ctx, |editor, ctx| {
            editor.set_buffer_text(name, ctx);
        });
        if let Some(data) = self.pending_data.as_mut() {
            data.name = name.to_string();
        }
    }

    /// 取当前填写的数据
    pub fn take_data(&mut self, ctx: &AppContext) -> CreateAgentData {
        let name = self.name_editor.as_ref(ctx).buffer_text(ctx);
        let desc = self.desc_editor.as_ref(ctx).buffer_text(ctx);
        let prompt = self.prompt_editor.as_ref(ctx).buffer_text(ctx);
        CreateAgentData {
            name: name.trim().to_string(),
            description: if desc.trim().is_empty() {
                None
            } else {
                Some(desc.trim().to_string())
            },
            model: self.selected_model.clone(),
            system_prompt: if prompt.trim().is_empty() {
                "你是一个有帮助的 AI 助手。".to_string()
            } else {
                prompt
            },
            avatar_color: crate::workspace::view::agent_icons::palette_index_to_bytes(
                self.selected_color_index,
            ),
        }
    }

    fn render_header(&self, appearance: &Appearance) -> Box<dyn Element> {
        let theme = appearance.theme();
        let font_family = appearance.ui_font_family();
        let font_size = appearance.ui_font_size();

        Flex::row()
            .with_main_axis_alignment(MainAxisAlignment::SpaceBetween)
            .with_cross_axis_alignment(CrossAxisAlignment::Center)
            .with_child(
                Text::new_inline(
                    if self.editing_id.is_some() { "编辑 Agent" } else { "创建 Agent" },
                    font_family,
                    font_size + 4.0,
                )
                .with_color(theme.main_text_color(theme.background()).into())
                .finish(),
            )
            .with_child(
                Hoverable::new(self.close_button_mouse_state.clone(), move |_| {
                    Container::new(
                        Text::new_inline("✕", font_family, font_size + 2.0)
                            .with_color(theme.sub_text_color(theme.background()).into())
                            .finish(),
                    )
                    .with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.0)))
                    .with_horizontal_padding(8.0)
                    .with_vertical_padding(4.0)
                    .finish()
                })
                .on_click(|ctx, _, _| {
                    ctx.dispatch_typed_action(CreateAgentDialogAction::Cancel);
                })
                .with_cursor(Cursor::PointingHand)
                .finish(),
            )
            .finish()
    }

    fn render_label(text: &str, appearance: &Appearance) -> Box<dyn Element> {
        let theme = appearance.theme();
        let font_family = appearance.ui_font_family();
        let font_size = appearance.ui_font_size();
        Text::new(text.to_string(), font_family, font_size - 2.0)
            .with_color(theme.main_text_color(theme.background()).into())
            .finish()
    }

    fn input_style(appearance: &Appearance) -> UiComponentStyles {
        let theme = appearance.theme();
        UiComponentStyles::default()
            .set_background(theme.surface_overlay_1().into())
            .set_border_radius(CornerRadius::with_all(Radius::Pixels(8.0)))
            .set_border_width(1.0)
            .set_border_color(theme.sub_text_color(theme.background()).into())
            .set_height(38.0)
            .set_padding(cuteui::ui_components::components::Coords {
                left: 12.0,
                top: 0.0,
                right: 12.0,
                bottom: 0.0,
            })
    }

    fn render_name_input(&self, appearance: &Appearance) -> Box<dyn Element> {
        Flex::column()
            .with_cross_axis_alignment(CrossAxisAlignment::Start)
            .with_spacing(4.0)
            .with_child(Self::render_label("名称 *", appearance))
            .with_child(
                TextInput::new(self.name_editor.clone(), Self::input_style(appearance))
                    .build()
                    .finish(),
            )
            .finish()
    }

    fn render_description_input(&self, appearance: &Appearance) -> Box<dyn Element> {
        Flex::column()
            .with_cross_axis_alignment(CrossAxisAlignment::Start)
            .with_spacing(4.0)
            .with_child(Self::render_label("描述", appearance))
            .with_child(
                TextInput::new(self.desc_editor.clone(), Self::input_style(appearance))
                    .build()
                    .finish(),
            )
            .finish()
    }

    fn render_model_selector(&self, appearance: &Appearance) -> Box<dyn Element> {
        let theme = appearance.theme();
        let font_family = appearance.ui_font_family();
        let font_size = appearance.ui_font_size();

        // 后端目录：本机已探测到的 = 可直接选作该 agent 的运行后端；
        // 未安装的 = 提供"安装"按钮一键下载（curl|bash，后台执行不冻结 UI）。
        // 顶部搜索框过滤（名称/id/binary，大小写不敏感）；列表固定高 + 可滚动，不铺平撑爆弹框。
        let q = self.backend_search.trim().to_lowercase();
        let rows: Vec<Box<dyn Element>> = self
            .backend_catalog
            .iter()
            .filter(|e| {
                q.is_empty()
                    || e.display_name.to_lowercase().contains(&q)
                    || e.id.to_lowercase().contains(&q)
                    || e.binary.to_lowercase().contains(&q)
            })
            .map(|entry| {
                let is_selected = entry.installed && entry.id == self.selected_model;
                let display = if let Some(v) = &entry.version {
                    format!("{} · {}", entry.display_name, v)
                } else {
                    entry.display_name.clone()
                };

                if entry.installed {
                    let id = entry.id.clone();
                    Hoverable::new(MouseStateHandle::default(), move |_| {
                        let mut container = Container::new(
                            Flex::row()
                                .with_cross_axis_alignment(CrossAxisAlignment::Center)
                                .with_spacing(6.0)
                                .with_child(
                                    Text::new_inline(display.clone(), font_family, font_size)
                                        .with_color(theme.main_text_color(theme.background()).into())
                                        .finish(),
                                )
                                .finish(),
                        )
                        .with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.0)))
                        .with_horizontal_padding(12.0)
                        .with_vertical_padding(8.0);
                        if is_selected {
                            container = container.with_background(theme.accent());
                        }
                        container.finish()
                    })
                    .on_click(move |ctx, _, _| {
                        ctx.dispatch_typed_action(CreateAgentDialogAction::ModelSelected(
                            id.clone(),
                        ));
                    })
                    .with_cursor(Cursor::PointingHand)
                    .finish()
                } else {
                    // 未安装：展示名称 + "安装"按钮（有官方安装命令才可装）。
                    let id = entry.id.clone();
                    let installable = !entry.install_cmd.trim().is_empty();
                    let mut row = Flex::row()
                        .with_main_axis_alignment(MainAxisAlignment::SpaceBetween)
                        .with_cross_axis_alignment(CrossAxisAlignment::Center)
                        .with_child(
                            Text::new_inline(display.clone(), font_family, font_size)
                                .with_color(theme.sub_text_color(theme.background()).into())
                                .finish(),
                        );
                    if installable {
                        row = row.with_child(
                            Hoverable::new(MouseStateHandle::default(), move |_| {
                                Container::new(
                                    Text::new_inline("安装", font_family, font_size - 2.0)
                                        .with_color(ColorU::white().into())
                                        .finish(),
                                )
                                .with_corner_radius(CornerRadius::with_all(Radius::Pixels(5.0)))
                                .with_background(theme.accent())
                                .with_horizontal_padding(10.0)
                                .with_vertical_padding(3.0)
                                .finish()
                            })
                            .on_click(move |ctx, _, _| {
                                ctx.dispatch_typed_action(CreateAgentDialogAction::InstallBackend(
                                    id.clone(),
                                ));
                            })
                            .with_cursor(Cursor::PointingHand)
                            .finish(),
                        );
                    } else {
                        row = row.with_child(
                            Text::new_inline("未安装", font_family, font_size - 2.0)
                                .with_color(theme.sub_text_color(theme.background()).into())
                                .finish(),
                        );
                    }
                    Container::new(row.finish())
                        .with_horizontal_padding(12.0)
                        .with_vertical_padding(6.0)
                        .finish()
                }
            })
            .collect();

        // 可滚动的候选列表：固定高 240，超出滚动；候选行 Stretch 铺满宽度。
        let list = ClippedScrollable::vertical(
            self.backend_scroll_state.clone(),
            Flex::column()
                .with_cross_axis_alignment(CrossAxisAlignment::Stretch)
                .with_spacing(2.0)
                .with_children(rows)
                .finish(),
            ScrollbarWidth::Custom(4.0),
            theme.nonactive_ui_detail().into(),
            theme.active_ui_detail().into(),
            Fill::None,
        )
        .with_overlayed_scrollbar()
        .finish();

        let list_box = ConstrainedBox::new(
            Container::new(list)
                .with_corner_radius(CornerRadius::with_all(Radius::Pixels(8.0)))
                .with_background(theme.surface_overlay_1())
                .with_horizontal_padding(4.0)
                .with_vertical_padding(4.0)
                .finish(),
        )
        .with_height(240.0)
        .finish();

        let mut col = Flex::column()
            .with_cross_axis_alignment(CrossAxisAlignment::Start)
            .with_spacing(4.0)
            .with_child(Self::render_label("后端 Agent（本地探测，可搜索/安装）", appearance))
            .with_child(
                TextInput::new(self.backend_search_editor.clone(), Self::input_style(appearance))
                    .build()
                    .finish(),
            )
            .with_child(list_box);

        // 安装进度 / 结果反馈
        if let Some(status) = &self.install_status {
            col = col.with_child(
                Text::new_inline(status.clone(), font_family, font_size - 2.0)
                    .with_color(theme.sub_text_color(theme.background()).into())
                    .finish(),
            );
        }

        // N1 安全边界：安装命令预览 + 显式确认。`curl|bash` 会往本机装东西且不可逆，
        // 绝不允许"点一下安装"就直接执行 —— 先把命令原文摊出来，用户点「确认安装」才跑。
        if let Some((id, display, cmd)) = self.pending_install.clone() {
            let warn = Text::new_inline(
                format!("即将执行以下命令安装 {display}，请确认来源可信："),
                font_family,
                font_size - 2.0,
            )
            .with_color(theme.sub_text_color(theme.background()).into())
            .finish();
            let cmd_box = Container::new(
                Text::new_inline(cmd, font_family, font_size - 2.0)
                    .with_color(theme.main_text_color(theme.background()).into())
                    .finish(),
            )
            .with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.0)))
            .with_background(theme.surface_overlay_1())
            .with_horizontal_padding(10.0)
            .with_vertical_padding(8.0)
            .finish();

            let confirm_id = id.clone();
            let confirm_btn = Hoverable::new(MouseStateHandle::default(), move |_| {
                Container::new(
                    Text::new_inline("确认安装", font_family, font_size - 2.0)
                        .with_color(ColorU::white().into())
                        .finish(),
                )
                .with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.0)))
                .with_background(theme.accent())
                .with_horizontal_padding(12.0)
                .with_vertical_padding(5.0)
                .finish()
            })
            .on_click(move |ctx, _, _| {
                ctx.dispatch_typed_action(CreateAgentDialogAction::ConfirmInstall(confirm_id.clone()));
            })
            .with_cursor(Cursor::PointingHand)
            .finish();

            let cancel_btn = Hoverable::new(MouseStateHandle::default(), move |_| {
                Container::new(
                    Text::new_inline("取消", font_family, font_size - 2.0)
                        .with_color(theme.main_text_color(theme.background()).into())
                        .finish(),
                )
                .with_corner_radius(CornerRadius::with_all(Radius::Pixels(6.0)))
                .with_background(theme.surface_overlay_1())
                .with_horizontal_padding(12.0)
                .with_vertical_padding(5.0)
                .finish()
            })
            .on_click(|ctx, _, _| {
                ctx.dispatch_typed_action(CreateAgentDialogAction::DismissInstall);
            })
            .with_cursor(Cursor::PointingHand)
            .finish();

            let actions = Flex::row()
                .with_cross_axis_alignment(CrossAxisAlignment::Center)
                .with_spacing(10.0)
                .with_child(confirm_btn)
                .with_child(cancel_btn)
                .finish();

            col = col.with_child(
                Flex::column()
                    .with_cross_axis_alignment(CrossAxisAlignment::Start)
                    .with_spacing(6.0)
                    .with_child(warn)
                    .with_child(cmd_box)
                    .with_child(actions)
                    .finish(),
            );
        }

        col.finish()
    }

    /// C5：头像配色板。色板来自单一来源 `agent_icons::avatar_palette`，
    /// 点击某格派发 `SelectColor(index)`；`take_data` 按 index 换算成落盘字节写进
    /// `AgentConfig.avatar_color`——从此左栏头像色是用户选的，不再是字符串哈希猜的。
    fn render_color_picker(&self, appearance: &Appearance) -> Box<dyn Element> {
        let theme = appearance.theme();
        let palette = crate::workspace::view::agent_icons::avatar_palette();

        let swatches = Flex::row()
            .with_cross_axis_alignment(CrossAxisAlignment::Center)
            .with_spacing(10.0)
            .with_children(palette.iter().enumerate().map(|(index, color)| {
                let is_selected = index == self.selected_color_index;
                let mouse_state = self
                    .color_mouse_states
                    .get(index)
                    .cloned()
                    .unwrap_or_default();
                let border_width = if is_selected { 3.0 } else { 1.0 };
                Hoverable::new(mouse_state, move |state| {
                    let w = if is_selected || state.is_hovered() { 3.0 } else { border_width };
                    ConstrainedBox::new(
                        Container::new(Empty::new().finish())
                            .with_corner_radius(CornerRadius::with_all(Radius::Percentage(50.)))
                            .with_background(*color)
                            .with_border(Border::all(w).with_border_color(
                                if is_selected {
                                    theme.accent()
                                } else {
                                    theme.surface_overlay_2()
                                }
                                .into(),
                            ))
                            .finish(),
                    )
                    .with_width(24.0)
                    .with_height(24.0)
                    .finish()
                })
                .on_click(move |ctx, _, _| {
                    ctx.dispatch_typed_action(CreateAgentDialogAction::SelectColor(index));
                })
                .with_cursor(Cursor::PointingHand)
                .finish()
            }))
            .finish();

        Flex::column()
            .with_cross_axis_alignment(CrossAxisAlignment::Start)
            .with_spacing(6.0)
            .with_child(Self::render_label("头像颜色", appearance))
            .with_child(swatches)
            .finish()
    }

    fn render_system_prompt_input(&self, appearance: &Appearance) -> Box<dyn Element> {
        Flex::column()
            .with_cross_axis_alignment(CrossAxisAlignment::Start)
            .with_spacing(4.0)
            .with_child(Self::render_label("系统提示", appearance))
            .with_child(
                TextInput::new(self.prompt_editor.clone(), Self::input_style(appearance))
                    .build()
                    .finish(),
            )
            .finish()
    }

    fn render_buttons(&self, appearance: &Appearance, app: &AppContext) -> Box<dyn Element> {
        let theme = appearance.theme();
        let font_family = appearance.ui_font_family();
        let font_size = appearance.ui_font_size();

        let cancel_button = Hoverable::new(self.cancel_button_mouse_state.clone(), move |_| {
            Container::new(
                Text::new_inline("取消", font_family, font_size)
                    .with_color(theme.main_text_color(theme.background()).into())
                    .finish(),
            )
            .with_corner_radius(CornerRadius::with_all(Radius::Pixels(8.0)))
            .with_background(theme.surface_overlay_1())
            .with_horizontal_padding(16.0)
            .with_vertical_padding(10.0)
            .finish()
        })
        .on_click(|ctx, _, _| {
            ctx.dispatch_typed_action(CreateAgentDialogAction::Cancel);
        })
        .with_cursor(Cursor::PointingHand)
        .finish();

        let submit_label = if self.editing_id.is_some() { "保存" } else { "创建" }.to_string();
        // 视觉启用态：名字为空时按钮灰显（纯反馈）；点击仍始终派发，由 handle_action 实时判空。
        let name_filled = self.can_create(app);
        let editing_for_log = self.editing_id.clone();
        let create_button = Hoverable::new(self.create_button_mouse_state.clone(), move |_| {
            Container::new(
                Text::new_inline(submit_label.clone(), font_family, font_size)
                    .with_color(ColorU::white().into())
                    .finish(),
            )
            .with_corner_radius(CornerRadius::with_all(Radius::Pixels(8.0)))
            .with_background(if name_filled {
                theme.accent()
            } else {
                theme.surface_overlay_2()
            })
            .with_horizontal_padding(16.0)
            .with_vertical_padding(10.0)
            .finish()
        })
        .on_click(move |ctx, _, _| {
            // 关键：不能在此判断 can_create——按钮闭包在 render 时捕获，而打字不会重渲染本对话框，
            // 陈旧 false 会让点击永远不派发（真机复现：打开→打字→点创建，全程无 confirmed 日志）。
            // 改为始终派发，由 handle_action(Confirm) 用「实时 buffer_text」判空拦截。
            log::info!(
                "Create agent dialog: 创建 button CLICKED (editing={:?})",
                editing_for_log
            );
            ctx.dispatch_typed_action(CreateAgentDialogAction::Confirm);
        })
        .with_cursor(if name_filled {
            Cursor::PointingHand
        } else {
            Cursor::NotAllowed
        })
        .finish();

        let button_row = Flex::row()
            .with_main_axis_alignment(MainAxisAlignment::End)
            .with_cross_axis_alignment(CrossAxisAlignment::Center)
            .with_spacing(12.0)
            .with_child(cancel_button)
            .with_child(create_button)
            .finish();

        // X1（R-3）：落库失败时把错误红字显示在按钮上方，对话框保持打开、输入保留可重试。
        // 静默 log + 关框等于骗用户"没保存成功"，这里让失败可见。
        if let Some(err) = &self.form_error {
            let err_text = Text::new(err.clone(), font_family, font_size - 2.0)
                .with_color(theme.ui_error_color().into())
                .finish();
            return Flex::column()
                .with_main_axis_alignment(MainAxisAlignment::End)
                .with_cross_axis_alignment(CrossAxisAlignment::End)
                .with_spacing(8.0)
                .with_child(err_text)
                .with_child(button_row)
                .finish();
        }

        button_row
    }
}

fn default_data() -> CreateAgentData {
    CreateAgentData {
        name: String::new(),
        description: None,
        model: "claude-3-sonnet".to_string(),
        system_prompt: "你是一个有帮助的 AI 助手。".to_string(),
        avatar_color: crate::workspace::view::agent_icons::palette_index_to_bytes(0),
    }
}

impl View for CreateAgentDialogView {
    fn ui_name() -> &'static str {
        "CreateAgentDialogView"
    }

    fn render(&self, app: &AppContext) -> Box<dyn Element> {
        let appearance = Appearance::as_ref(app);
        let theme = appearance.theme();

        // 字段区（不含头部/按钮）：整体放进可滚动容器。
        let fields = Flex::column()
            .with_cross_axis_alignment(CrossAxisAlignment::Stretch)
            .with_spacing(16.0)
            .with_child(self.render_name_input(appearance))
            .with_child(self.render_description_input(appearance))
            .with_child(self.render_color_picker(appearance))
            .with_child(self.render_model_selector(appearance))
            .with_child(self.render_system_prompt_input(appearance))
            .finish();

        let fields_scroll = ClippedScrollable::vertical(
            self.dialog_scroll_state.clone(),
            fields,
            ScrollbarWidth::Custom(4.0),
            theme.nonactive_ui_detail().into(),
            theme.active_ui_detail().into(),
            Fill::None,
        )
        .with_overlayed_scrollbar()
        .finish();

        // 头部 + 可滚字段区 + 按钮固定。Shrinkable 让字段区吃掉头部/按钮之外的剩余高度。
        let content = Flex::column()
            .with_cross_axis_alignment(CrossAxisAlignment::Stretch)
            .with_spacing(16.0)
            .with_child(self.render_header(appearance))
            .with_child(Shrinkable::new(1.0, fields_scroll).finish())
            .with_child(self.render_buttons(appearance, app))
            .finish();

        // 卡片限高 = 当前窗口高 × 0.9（取不到则退 640），保证整卡不超窗口、按钮可达。
        let max_card_height = app
            .windows()
            .active_window()
            .and_then(|wid| app.window_bounds(&wid))
            .map(|r| r.height() * 0.9)
            .unwrap_or(640.0);

        // 规范模态（对齐 rewind_confirmation_dialog / git_dialog）：卡片定宽 440、限高、
        // 内部用窗口居中定位；根元素铺满窗口做半透明模糊遮罩 → 遮全窗、居中、可拦背后点击。
        let card = cuteui::elements::ConstrainedBox::new(
            Container::new(content)
                .with_corner_radius(CornerRadius::with_all(Radius::Pixels(12.0)))
                .with_background(theme.surface_1())
                .with_border(Border::all(1.0).with_border_fill(theme.surface_overlay_1()))
                .with_horizontal_padding(20.0)
                .with_vertical_padding(20.0)
                .finish(),
        )
        .with_width(440.)
        .with_max_height(max_card_height)
        .finish();

        let mut stack = cuteui::elements::Stack::new();
        stack.add_positioned_child(
            card,
            cuteui::elements::OffsetPositioning::offset_from_parent(
                pathfinder_geometry::vector::vec2f(0., 0.),
                cuteui::elements::ParentOffsetBounds::WindowByPosition,
                cuteui::elements::ParentAnchor::Center,
                cuteui::elements::ChildAnchor::Center,
            ),
        );

        // 铺满窗口 + 模糊背景 + 窗口圆角：既居中卡片又拦住背后点击（真·模态）。
        // Fill::blur 在 cute_core::ui::theme::Fill（不是 cuteui::elements::Fill）。
        cuteui::elements::Container::new(
            cuteui::elements::Align::new(stack.finish()).finish(),
        )
        .with_background_color(cute_core::ui::theme::Fill::blur().into())
        .with_corner_radius(app.windows().window_corner_radius())
        .finish()
    }
}

impl Entity for CreateAgentDialogView {
    type Event = CreateAgentDialogAction;
}

impl SingletonEntity for CreateAgentDialogView {}

impl TypedActionView for CreateAgentDialogView {
    type Action = CreateAgentDialogAction;

    fn handle_action(&mut self, action: &Self::Action, ctx: &mut ViewContext<Self>) {
        match action {
            CreateAgentDialogAction::ModelSelected(model) => {
                self.selected_model = model.clone();
                if let Some(data) = self.pending_data.as_mut() {
                    data.model = model.clone();
                }
                ctx.notify();
            }
            CreateAgentDialogAction::InstallBackend(id) => {
                // N1 安全边界：`curl|bash` 是外向且不可逆的操作，绝不在"点一下"时直接执行。
                // 第一步只把要跑的命令原文摊给用户预览，等 ConfirmInstall 才动。
                let entry = self.backend_catalog.iter().find(|e| &e.id == id);
                match entry {
                    Some(e) if !e.install_cmd.trim().is_empty() => {
                        // 预览：id + 展示名 + 命令原文一并摊出，确认时用同一个 id 执行。
                        self.pending_install =
                            Some((id.clone(), e.display_name.clone(), e.install_cmd.clone()));
                    }
                    Some(e) => {
                        self.install_status =
                            Some(format!("{} 暂无官方一键安装命令，请手动安装", e.display_name));
                        self.pending_install = None;
                    }
                    None => {
                        self.install_status = Some(format!("未知的后端: {id}"));
                        self.pending_install = None;
                    }
                }
                ctx.notify();
            }
            CreateAgentDialogAction::ConfirmInstall(id) => {
                // 用户已看过命令预览并确认 —— 这才后台执行（耗时/外向，不冻结渲染）。
                let id_owned = id.clone();
                self.pending_install = None;
                self.install_status = Some(format!("正在安装 {id_owned}…"));
                ctx.notify();
                let id_for_task = id_owned.clone();
                ctx.spawn(
                    async move { install_agent(&id_for_task) },
                    move |view, result, _ctx| {
                        view.install_status = Some(match result {
                            Ok(_) => format!("{id_owned} 安装完成"),
                            Err(e) => format!("{id_owned} 安装失败: {e}"),
                        });
                        // 安装后重新探测，目录里该项应翻转为"已安装"可选项。
                        view.backend_catalog = cute_agent_group::agent_catalog();
                        _ctx.notify();
                    },
                );
            }
            CreateAgentDialogAction::DismissInstall => {
                // 放弃预览：什么都不执行。
                self.pending_install = None;
                ctx.notify();
            }
            CreateAgentDialogAction::Confirm => {
                // Enter 键也可能触发本分支；名称空时回退（与「创建」按钮的 can_create 守卫一致），
                // 避免空名落库 / 误关弹框。
                if !self.can_create(ctx) {
                    log::info!("Create agent dialog: confirm ignored (empty name)");
                    return;
                }
                log::info!("Create agent dialog: confirmed");
                // 必须 emit：dispatch_typed_action 只进本视图 handle_action，
                // 父级 LeftPanelView 的 subscribe_to_view 收不到 → 之前点"创建"不落库。
                ctx.emit(CreateAgentDialogAction::Confirm);
            }
            CreateAgentDialogAction::Cancel => {
                log::info!("Create agent dialog: cancelled");
                // 同上：emit 才能通知父级关闭对话框（否则弹框点了关不掉）。
                ctx.emit(CreateAgentDialogAction::Cancel);
            }
            CreateAgentDialogAction::SelectColor(index) => {
                // C5：只记选择态；落盘发生在 Confirm 时由 take_data 换算成 avatar_color。
                self.selected_color_index = *index;
            }
        }
        ctx.notify();
    }
}
