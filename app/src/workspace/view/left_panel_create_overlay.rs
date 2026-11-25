use cuteui::{
    AppContext, Element, Entity, FocusContext, SingletonEntity, TypedActionView, UpdateView, View,
    ViewContext, ViewHandle,
};

use super::left_panel::{LeftPanelOverlayAction, LeftPanelView};
use crate::appearance::Appearance;

/// ＋ 新建弹层的全窗宿主视图。
///
/// 面板自身宽度容不下 520px 卡片，故把「遮罩 + 居中卡片」基座的渲染责任交给 Workspace 根 Stack
/// （存量全窗模态同款）。本视图不缓存任何 element（`Box<dyn Element>` 非 Clone/Send，无法存字段），
/// 每次由 Workspace 在 render 时通过 `build_base` 重建；卡片内部的字段编辑器是独立 `ChildView`，
/// 随各自视图重绘刷新。表单状态（kind/颜色/成员勾选）的真源始终在 LeftPanelView，这里只借它的
/// 只读构造器产出基座。
pub(crate) struct LeftPanelCreateOverlay {
    panel_view: ViewHandle<LeftPanelView>,
}

impl LeftPanelCreateOverlay {
    pub fn new(panel_view: ViewHandle<LeftPanelView>) -> Self {
        Self { panel_view }
    }

    /// 由 Workspace 根 Stack 调用：按当前表单状态重建全窗遮罩基座。
    pub fn build_base(&self, app: &AppContext) -> Box<dyn Element> {
        let appearance = Appearance::as_ref(app);
        self.panel_view
            .read(app, |lp, _app| lp.build_create_overlay(appearance))
    }
}

impl Entity for LeftPanelCreateOverlay {
    type Event = ();
}

impl View for LeftPanelCreateOverlay {
    fn ui_name() -> &'static str {
        "LeftPanelCreateOverlay"
    }

    fn render(&self, _app: &AppContext) -> Box<dyn Element> {
        cuteui::elements::Empty::new().finish()
    }

    /// 打开弹层即把焦点抢回本 overlay：子编辑器（角色名等）在构建时尚未聚焦，
    /// 若不主动聚焦，Esc 的固定绑定拿不到 `LeftPanelView` context（context 走 responder 祖先链，
    /// 需要 focus 落在 overlay 或其子树内）。聚焦 overlay 后，其 ChildView 子树里的编辑器可被
    /// 后续 `ctx.focus` 命中，同时 Escape 能沿祖先链解析到 CancelCreate。
    fn on_focus(&mut self, focus_ctx: &FocusContext, ctx: &mut ViewContext<Self>) {
        if focus_ctx.is_self_focused() {
            ctx.focus_self();
        }
    }
}

impl TypedActionView for LeftPanelCreateOverlay {
    type Action = LeftPanelOverlayAction;

    fn handle_action(&mut self, action: &Self::Action, ctx: &mut ViewContext<Self>) {
        match action {
            LeftPanelOverlayAction::CancelCreate => {
                // overlay 树内 dispatch 到这里，转投回面板的 handle_action。
                let panel = self.panel_view.clone();
                ctx.update_view(&panel, |lp: &mut LeftPanelView, ctx| {
                    lp.handle_action(
                        &super::left_panel::LeftPanelAction::CancelCreate,
                        ctx,
                    )
                });
            }
        }
    }
}
