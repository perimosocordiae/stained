use crate::color::Dice;
use crate::constants::{BOARD_COLS, BOARD_ROWS};
use crate::game::{GameState, Player};
use crate::tool::{ToolData, ToolType};
use crate::turn::{ActionType, TurnAction, TurnPhase};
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
        let me = game.current_player();
        match game.phase {
            TurnPhase::SelectTemplate => {
                let idx = ActionType::SelectTemplate(
                    rng.random_range(0..me.templates.len()),
                );
                TurnAction {
                    idx,
                    coords: None,
                    tool: None,
                }
            }
            TurnPhase::FirstDraft | TurnPhase::SecondDraft => {
                if let Some(&action) =
                    all_valid_drafts(game, me).choose(&mut rng)
                {
                    action
                } else if let Some(&action) =
                    all_valid_tools(game, me).choose(&mut rng)
                {
                    action
                } else {
                    TurnAction::pass()
                }
            }
            TurnPhase::GameOver => TurnAction::pass(),
        }
    }
}

fn push_valid_placements(
    player: &Player,
    idx: ActionType,
    die: Dice,
    out: &mut Vec<TurnAction>,
) {
    for row in 0..BOARD_ROWS {
        for col in 0..BOARD_COLS {
            if player.can_place_die((row, col), die).is_ok() {
                out.push(TurnAction {
                    idx,
                    coords: Some((row, col)),
                    tool: None,
                });
            }
        }
    }
}

fn all_valid_drafts(game: &GameState, player: &Player) -> Vec<TurnAction> {
    let mut valid_drafts = Vec::new();
    for (idx, &die) in game.draft_pool.iter().enumerate() {
        if die.face == 0 {
            for face in 1..=6 {
                let wild = Dice {
                    color: die.color,
                    face,
                };
                push_valid_placements(
                    player,
                    ActionType::DraftDie(idx, Some(face)),
                    wild,
                    &mut valid_drafts,
                );
            }
        } else {
            push_valid_placements(
                player,
                ActionType::DraftDie(idx, None),
                die,
                &mut valid_drafts,
            );
        }
    }
    valid_drafts
}

fn all_valid_tools(game: &GameState, player: &Player) -> Vec<TurnAction> {
    let mut options = Vec::new();
    for (idx, tool) in game.tools.iter().enumerate() {
        if player.can_use_tool(tool, game.phase).is_err() {
            continue;
        }
        let action_idx = ActionType::UseTool(idx);
        match tool.tool_type {
            ToolType::FlipDraftedDie => {
                for (draft_idx, die) in game.draft_pool.iter().enumerate() {
                    if die.face != 0 {
                        options.push(TurnAction {
                            idx: action_idx,
                            coords: None,
                            tool: Some(ToolData::FlipDraftedDie { draft_idx }),
                        });
                    }
                }
            }
            ToolType::RerollDraftedDie => {
                for draft_idx in 0..game.draft_pool.len() {
                    options.push(TurnAction {
                        idx: action_idx,
                        coords: None,
                        tool: Some(ToolData::RerollDraftedDie { draft_idx }),
                    });
                }
            }
            ToolType::BumpDraftedDie => {
                for (draft_idx, die) in game.draft_pool.iter().enumerate() {
                    if die.face == 0 {
                        continue;
                    }
                    if die.face < 6 {
                        options.push(TurnAction {
                            idx: action_idx,
                            coords: None,
                            tool: Some(ToolData::BumpDraftedDie {
                                draft_idx,
                                is_increment: true,
                            }),
                        });
                    }
                    if die.face > 1 {
                        options.push(TurnAction {
                            idx: action_idx,
                            coords: None,
                            tool: Some(ToolData::BumpDraftedDie {
                                draft_idx,
                                is_increment: false,
                            }),
                        });
                    }
                }
            }
            ToolType::RerollAllDiceInPool => {
                options.push(TurnAction {
                    idx: action_idx,
                    coords: None,
                    tool: Some(ToolData::RerollAllDiceInPool),
                });
            }
            ToolType::PlaceIgnoringAdjacency => {
                options.push(TurnAction {
                    idx: action_idx,
                    coords: None,
                    tool: Some(ToolData::PlaceIgnoringAdjacency),
                });
            }
            ToolType::SwapDraftedDieWithRoundTrack => {
                for draft_idx in 0..game.draft_pool.len() {
                    for (i, round_dice) in game.round_track.iter().enumerate() {
                        for j in 0..round_dice.len() {
                            options.push(TurnAction {
                                idx: action_idx,
                                coords: None,
                                tool: Some(
                                    ToolData::SwapDraftedDieWithRoundTrack {
                                        draft_idx,
                                        round_idx: (i, j),
                                    },
                                ),
                            });
                        }
                    }
                }
            }
            ToolType::SwapDraftedDieWithBag => {
                for draft_idx in 0..game.draft_pool.len() {
                    options.push(TurnAction {
                        idx: action_idx,
                        coords: None,
                        tool: Some(ToolData::SwapDraftedDieWithBag {
                            draft_idx,
                        }),
                    });
                }
            }
            ToolType::MoveDieIgnoringColor => {
                // TODO: Add MoveDieIgnoringColor tool options
            }
            ToolType::MoveDieIgnoringValue => {
                // TODO: Add MoveDieIgnoringValue tool options
            }
            ToolType::MoveExactlyTwoDice => {
                // TODO: Add MoveExactlyTwoDice tool options
            }
            ToolType::MoveUpToTwoDiceMatchingColor => {
                // TODO: Add MoveUpToTwoDiceMatchingColor tool options
            }
            ToolType::DraftTwoDice => {
                // TODO: Add DraftTwoDice tool options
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
