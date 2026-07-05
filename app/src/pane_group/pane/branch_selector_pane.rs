use cuteui::{AppContext, ModelHandle, View, ViewContext, ViewHandle};

use super::branch_selector_view::{BranchSelectorView, BranchSelectorViewEvent};
use crate::app_state::LeafContents;
use crate::pane_group::pane::{DetachType, PaneId, ShareableLink, ShareableLinkError};
use crate::pane_group::{BackingView, PaneConfiguration, PaneContent, PaneGroup, PaneView};

pub struct BranchSelectorPane {
    view: ViewHandle<PaneView<BranchSelectorView>>,
    pane_configuration: ModelHandle<PaneConfiguration>,
}

impl BranchSelectorPane {
    pub fn new<V: View>(ctx: &mut ViewContext<V>) -> Self {
        let branch_selector_view = ctx.add_typed_action_view(BranchSelectorView::new);
        let pane_configuration = branch_selector_view.as_ref(ctx).pane_configuration();
        let pane_view = ctx.add_typed_action_view(|ctx| {
            let pane_id = PaneId::from_branch_selector_pane_ctx(ctx);
            PaneView::new(
                pane_id,
                branch_selector_view,
                (),
                pane_configuration.clone(),
                ctx,
            )
        });
        Self {
            view: pane_view,
            pane_configuration,
        }
    }

    pub fn branch_selector_view(&self, ctx: &AppContext) -> ViewHandle<BranchSelectorView> {
        self.view.as_ref(ctx).child(ctx)
    }
}

impl PaneContent for BranchSelectorPane {
    fn id(&self) -> PaneId {
        PaneId::from_branch_selector_pane_view(&self.view)
    }

    fn attach(
        &self,
        _group: &PaneGroup,
        focus_handle: crate::pane_group::focus_state::PaneFocusHandle,
        ctx: &mut ViewContext<PaneGroup>,
    ) {
        self.view
            .update(ctx, |view, ctx| view.set_focus_handle(focus_handle, ctx));

        let pane_id = self.id();
        let child = self.view.as_ref(ctx).child(ctx);
        ctx.subscribe_to_view(&child, move |pane_group, _, event, ctx| match event {
            BranchSelectorViewEvent::Pane(pane_event) => {
                pane_group.handle_pane_event(pane_id, pane_event, ctx);
            }
            BranchSelectorViewEvent::BranchSelected { index } => {
                pane_group.handle_branch_selected(pane_id, *index, ctx);
            }
            BranchSelectorViewEvent::CommitSelected { commit_index } => {
                pane_group.handle_commit_selected(pane_id, *commit_index, ctx);
            }
            BranchSelectorViewEvent::FileSelected { file_index } => {
                pane_group.handle_file_selected(pane_id, *file_index, ctx);
            }
            BranchSelectorViewEvent::CloseRequested => {
                pane_group.handle_pane_event(pane_id, &crate::pane_group::PaneEvent::Close, ctx);
            }
            BranchSelectorViewEvent::SwitchBranch { branch_name } => {
                pane_group.handle_switch_branch(branch_name.clone(), ctx);
            }
            BranchSelectorViewEvent::MergeBranch { branch_name } => {
                pane_group.handle_merge_branch(branch_name.clone(), ctx);
            }
            BranchSelectorViewEvent::DeleteBranch { branch_name } => {
                pane_group.handle_delete_branch(branch_name.clone(), ctx);
            }
            BranchSelectorViewEvent::OpenDiffRequested => {
                pane_group.handle_open_diff_for_selected_file(pane_id, ctx);
            }
            BranchSelectorViewEvent::CreateBranchFromCommit { base_ref } => {
                pane_group.handle_create_branch_from_commit(base_ref.clone(), ctx);
            }
            BranchSelectorViewEvent::ViewCommitDetails { commit_hash } => {
                pane_group.handle_view_commit_details(commit_hash.clone(), ctx);
            }
            BranchSelectorViewEvent::ResetToCommit { commit_hash } => {
                pane_group.handle_reset_to_commit(commit_hash.clone(), ctx);
            }
            BranchSelectorViewEvent::CherryPick { commit_hash } => {
                pane_group.handle_cherry_pick(commit_hash.clone(), ctx);
            }
            BranchSelectorViewEvent::OpenInEditor { file_path } => {
                pane_group.handle_open_in_editor(file_path.clone(), ctx);
            }
            BranchSelectorViewEvent::ViewFileHistory { file_path } => {
                pane_group.handle_view_file_history(file_path.clone(), ctx);
            }
            BranchSelectorViewEvent::ViewInBrowser { branch_name } => {
                pane_group.handle_view_in_browser(branch_name.clone(), ctx);
            }
        });
    }

    fn detach(
        &self,
        _group: &PaneGroup,
        _detach_type: DetachType,
        ctx: &mut ViewContext<PaneGroup>,
    ) {
        let child = self.view.as_ref(ctx).child(ctx);
        ctx.unsubscribe_to_view(&child);
    }

    fn snapshot(&self, _ctx: &AppContext) -> LeafContents {
        // Branch selector is not persisted
        LeafContents::Welcome {
            startup_directory: None,
        }
    }

    fn has_application_focus(&self, ctx: &mut ViewContext<PaneGroup>) -> bool {
        self.view.is_self_or_child_focused(ctx)
    }

    fn focus(&self, ctx: &mut ViewContext<PaneGroup>) {
        self.view
            .as_ref(ctx)
            .child(ctx)
            .update(ctx, BackingView::focus_contents)
    }

    fn shareable_link(
        &self,
        _ctx: &mut ViewContext<PaneGroup>,
    ) -> Result<ShareableLink, ShareableLinkError> {
        Ok(ShareableLink::Base)
    }

    fn pane_configuration(&self) -> ModelHandle<PaneConfiguration> {
        self.pane_configuration.clone()
    }

    fn is_pane_being_dragged(&self, ctx: &AppContext) -> bool {
        self.view.as_ref(ctx).is_being_dragged()
    }
}
