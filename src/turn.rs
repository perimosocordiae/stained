use crate::tool::ToolData;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TurnPhase {
    SelectTemplate,
    FirstDraft,
    SecondDraft,
    GameOver,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnState {
    pub used_tool: bool,
    pub drafts_remaining: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locked_draft_idx: Option<usize>,
    pub ignore_adjacency: bool,
}
impl Default for TurnState {
    fn default() -> Self {
        Self {
            used_tool: false,
            drafts_remaining: 1,
            locked_draft_idx: None,
            ignore_adjacency: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TurnAction {
    SelectTemplate(usize),
    DraftDie {
        draft_idx: usize,
        coords: (usize, usize),
        // Only used for wildcard dice (e.g., after SwapDraftedDieWithBag).
        #[serde(skip_serializing_if = "Option::is_none")]
        face: Option<u8>,
    },
    UseTool(ToolData),
    Pass,
}
