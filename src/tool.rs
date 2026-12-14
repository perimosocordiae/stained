use crate::turn::TurnPhase;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tool {
    pub tool_type: ToolType,
    pub cost: u8,
}
impl Tool {
    pub fn in_wrong_phase(&self, phase: TurnPhase) -> bool {
        self.tool_type.in_wrong_phase(phase)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToolType {
    // Tools that modify the draft pool.
    BumpDraftedDie, // +/- 1
    FlipDraftedDie, // 1 <-> 6, 2 <-> 5, 3 <-> 4
    RerollDraftedDie,
    SwapDraftedDieWithRoundTrack,
    SwapDraftedDieWithBag, // player chooses face after swapping
    RerollAllDiceInPool,   // only before second draft
    // Tools that move dice already on the board.
    MoveDieIgnoringColor,
    MoveDieIgnoringValue,
    MoveExactlyTwoDice,
    MoveUpToTwoDiceMatchingColor, // must match a color on the round track
    // Tools that break a rule.
    DraftTwoDice, // only before first draft, skips second draft
    PlaceIgnoringAdjacency,
}
impl ToolType {
    pub fn in_wrong_phase(self, phase: TurnPhase) -> bool {
        matches!(
            (phase, self),
            (TurnPhase::SelectTemplate, _)
                | (TurnPhase::GameOver, _)
                | (TurnPhase::FirstDraft, ToolType::RerollAllDiceInPool)
                | (TurnPhase::SecondDraft, ToolType::DraftTwoDice)
        )
    }
}

pub const ALL_TOOL_TYPES: [ToolType; 12] = [
    ToolType::BumpDraftedDie,
    ToolType::FlipDraftedDie,
    ToolType::RerollDraftedDie,
    ToolType::SwapDraftedDieWithRoundTrack,
    ToolType::SwapDraftedDieWithBag,
    ToolType::RerollAllDiceInPool,
    ToolType::MoveDieIgnoringColor,
    ToolType::MoveDieIgnoringValue,
    ToolType::MoveExactlyTwoDice,
    ToolType::MoveUpToTwoDiceMatchingColor,
    ToolType::DraftTwoDice,
    ToolType::PlaceIgnoringAdjacency,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoardMove {
    pub from: (usize, usize),
    pub to: (usize, usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToolData {
    BumpDraftedDie {
        draft_idx: usize,
        is_increment: bool,
    },
    FlipDraftedDie {
        draft_idx: usize,
    },
    RerollDraftedDie {
        draft_idx: usize,
    },
    SwapDraftedDieWithRoundTrack {
        draft_idx: usize,
        round_idx: (usize, usize),
    },
    SwapDraftedDieWithBag {
        draft_idx: usize,
    },
    RerollAllDiceInPool,
    MoveDieIgnoringColor(BoardMove),
    MoveDieIgnoringValue(BoardMove),
    MoveExactlyTwoDice([BoardMove; 2]),
    MoveUpToTwoDiceMatchingColor {
        first: BoardMove,
        #[serde(skip_serializing_if = "Option::is_none")]
        second: Option<BoardMove>,
    },
    DraftTwoDice,
    PlaceIgnoringAdjacency,
}
impl ToolData {
    pub fn tool_type(&self) -> ToolType {
        match self {
            Self::BumpDraftedDie { .. } => ToolType::BumpDraftedDie,
            Self::FlipDraftedDie { .. } => ToolType::FlipDraftedDie,
            Self::RerollDraftedDie { .. } => ToolType::RerollDraftedDie,
            Self::SwapDraftedDieWithRoundTrack { .. } => {
                ToolType::SwapDraftedDieWithRoundTrack
            }
            Self::SwapDraftedDieWithBag { .. } => {
                ToolType::SwapDraftedDieWithBag
            }
            Self::RerollAllDiceInPool => ToolType::RerollAllDiceInPool,
            Self::MoveDieIgnoringColor(_) => ToolType::MoveDieIgnoringColor,
            Self::MoveDieIgnoringValue(_) => ToolType::MoveDieIgnoringValue,
            Self::MoveExactlyTwoDice(_) => ToolType::MoveExactlyTwoDice,
            Self::MoveUpToTwoDiceMatchingColor { .. } => {
                ToolType::MoveUpToTwoDiceMatchingColor
            }
            Self::DraftTwoDice => ToolType::DraftTwoDice,
            Self::PlaceIgnoringAdjacency => ToolType::PlaceIgnoringAdjacency,
        }
    }
}
