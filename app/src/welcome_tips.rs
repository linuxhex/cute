use std::collections::HashSet;

use panelui::Entity;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use settings_value::SettingsValue;

#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize, JsonSchema, SettingsValue)]
pub enum Tip {
    Action(TipAction),
    Hint(TipHint),
}

#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize, JsonSchema, SettingsValue)]
pub enum TipAction {
    ThemePicker,
    SplitPane,
    PanelAI,
    AiCommandSearch,
    SaveNewLaunchConfig,
    CommandPalette,
    HistorySearch,
    CommandSearch,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize, JsonSchema, SettingsValue)]
pub enum TipHint {
    BlockSelect,
    BlockAction,
    CreateBlock,
}

pub enum TipsCompletedEvent {
    Changed,
}

#[derive(Clone, Default)]
pub struct TipsCompleted {
    features_used: HashSet<Tip>,
    #[allow(dead_code)]
    skipped_or_completed: bool,
}

impl TipsCompleted {
    pub fn new(features_used: HashSet<Tip>, skipped_or_completed: bool) -> Self {
        Self {
            features_used,
            skipped_or_completed,
        }
    }
}

impl Entity for TipsCompleted {
    type Event = TipsCompletedEvent;
}

pub fn mark_feature_used_and_write_to_user_defaults<C>(
    tip: Tip,
    tips_completed: &mut TipsCompleted,
    _ctx: &mut C,
) {
    tips_completed.features_used.insert(tip);
}
