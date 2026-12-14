use crate::color::Dice;
use crate::constants::{BOARD_COLS, BOARD_ROWS};
use crate::game::{GameState, PlacementRules};
use crate::tool::{ToolData, ToolType};
use crate::turn::{TurnAction, TurnPhase};
use blau_api::AiLevel;
use rand::Rng;
use rand::seq::IndexedRandom;

pub trait Agent {
    fn choose_action(&self, game: &GameState) -> TurnAction;
}

pub fn create_agent(_level: AiLevel) -> Box<dyn Agent + Send> {
    create_agent_by_index(0)
}

pub fn create_agent_by_index(_difficulty: usize) -> Box<dyn Agent + Send> {
    Box::<RandomAgent>::default()
}

#[derive(Default)]
struct RandomAgent;
impl Agent for RandomAgent {
    fn choose_action(&self, game: &GameState) -> TurnAction {
        let mut rng = rand::rng();
        match game.phase {
            TurnPhase::SelectTemplate => {
                let n = game.current_player().templates.len();
                TurnAction::SelectTemplate(rng.random_range(0..n))
            }
            TurnPhase::FirstDraft | TurnPhase::SecondDraft => {
                if let Some(&action) = all_valid_drafts(game).choose(&mut rng) {
                    action
                } else if let Some(&action) =
                    all_valid_tools(game).choose(&mut rng)
                {
                    action
                } else {
                    TurnAction::Pass
                }
            }
            TurnPhase::GameOver => TurnAction::Pass,
        }
    }
}

fn push_valid_placements(
    game: &GameState,
    draft_idx: usize,
    face: Option<u8>,
    die: Dice,
    out: &mut Vec<TurnAction>,
) {
    for row in 0..BOARD_ROWS {
        for col in 0..BOARD_COLS {
            if game.can_place_die((row, col), die).is_ok() {
                out.push(TurnAction::DraftDie {
                    draft_idx,
                    coords: (row, col),
                    face,
                });
            }
        }
    }
}

fn all_valid_drafts(game: &GameState) -> Vec<TurnAction> {
    let mut valid_drafts = Vec::new();
    let indices = match game.turn.locked_draft_idx {
        Some(idx) => idx..idx + 1,
        None => 0..game.draft_pool.len(),
    };
    for draft_idx in indices {
        let Some(&die) = game.draft_pool.get(draft_idx) else {
            continue;
        };
        if die.face == 0 {
            for face in 1..=6 {
                let wild = Dice {
                    color: die.color,
                    face,
                };
                push_valid_placements(
                    game,
                    draft_idx,
                    Some(face),
                    wild,
                    &mut valid_drafts,
                );
            }
        } else {
            push_valid_placements(
                game,
                draft_idx,
                None,
                die,
                &mut valid_drafts,
            );
        }
    }
    valid_drafts
}

fn all_valid_tools(game: &GameState) -> Vec<TurnAction> {
    let mut options = Vec::new();
    if game.turn.used_tool {
        return options;
    }
    let player = game.current_player();
    for tool in &game.tools {
        if game.can_use_tool(tool).is_err() {
            continue;
        }
        match tool.tool_type {
            ToolType::FlipDraftedDie => {
                for (draft_idx, die) in game.draft_pool.iter().enumerate() {
                    if die.face != 0 {
                        options.push(TurnAction::UseTool(
                            ToolData::FlipDraftedDie { draft_idx },
                        ));
                    }
                }
            }
            ToolType::RerollDraftedDie => {
                for draft_idx in 0..game.draft_pool.len() {
                    options.push(TurnAction::UseTool(
                        ToolData::RerollDraftedDie { draft_idx },
                    ));
                }
            }
            ToolType::BumpDraftedDie => {
                for (draft_idx, die) in game.draft_pool.iter().enumerate() {
                    if die.face == 0 {
                        continue;
                    }
                    if die.face < 6 {
                        options.push(TurnAction::UseTool(
                            ToolData::BumpDraftedDie {
                                draft_idx,
                                is_increment: true,
                            },
                        ));
                    }
                    if die.face > 1 {
                        options.push(TurnAction::UseTool(
                            ToolData::BumpDraftedDie {
                                draft_idx,
                                is_increment: false,
                            },
                        ));
                    }
                }
            }
            ToolType::RerollAllDiceInPool => {
                options
                    .push(TurnAction::UseTool(ToolData::RerollAllDiceInPool));
            }
            ToolType::PlaceIgnoringAdjacency => {
                options.push(TurnAction::UseTool(
                    ToolData::PlaceIgnoringAdjacency,
                ));
            }
            ToolType::DraftTwoDice => {
                options.push(TurnAction::UseTool(ToolData::DraftTwoDice));
            }
            ToolType::SwapDraftedDieWithRoundTrack => {
                for draft_idx in 0..game.draft_pool.len() {
                    for (i, round_dice) in game.round_track.iter().enumerate() {
                        for j in 0..round_dice.len() {
                            options.push(TurnAction::UseTool(
                                ToolData::SwapDraftedDieWithRoundTrack {
                                    draft_idx,
                                    round_idx: (i, j),
                                },
                            ));
                        }
                    }
                }
            }
            ToolType::SwapDraftedDieWithBag => {
                for draft_idx in 0..game.draft_pool.len() {
                    options.push(TurnAction::UseTool(
                        ToolData::SwapDraftedDieWithBag { draft_idx },
                    ));
                }
            }
            ToolType::MoveDieIgnoringColor => {
                let rules = PlacementRules {
                    ignore_color_slot: true,
                    ..Default::default()
                };
                for mv in player.valid_moves(rules) {
                    options.push(TurnAction::UseTool(
                        ToolData::MoveDieIgnoringColor(mv),
                    ));
                }
            }
            ToolType::MoveDieIgnoringValue => {
                let rules = PlacementRules {
                    ignore_face_slot: true,
                    ..Default::default()
                };
                for mv in player.valid_moves(rules) {
                    options.push(TurnAction::UseTool(
                        ToolData::MoveDieIgnoringValue(mv),
                    ));
                }
            }
            ToolType::MoveExactlyTwoDice => {
                for moves in player.valid_double_moves() {
                    options.push(TurnAction::UseTool(
                        ToolData::MoveExactlyTwoDice(moves),
                    ));
                }
            }
            ToolType::MoveUpToTwoDiceMatchingColor => {
                let colors = game.round_track_colors();
                for (first, second) in player.valid_color_moves(colors) {
                    options.push(TurnAction::UseTool(
                        ToolData::MoveUpToTwoDiceMatchingColor {
                            first,
                            second,
                        },
                    ));
                }
            }
        }
    }
    options
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_random_agent()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let mut game = GameState::init(2)?;
        let agent = create_agent_by_index(0);
        // Select templates
        game.take_turn(&agent.choose_action(&game))?;
        game.take_turn(&agent.choose_action(&game))?;
        // Play until game is finished
        while !game.is_finished() {
            game.take_turn(&agent.choose_action(&game))?;
        }
        // Check that we are in the GameOver phase
        assert!(matches!(game.phase, TurnPhase::GameOver));
        // Compute final scores
        let final_scores = game.player_scores();
        assert_eq!(final_scores.len(), 2, "{:?}", final_scores);
        Ok(())
    }
}
