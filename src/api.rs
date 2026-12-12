use std::ops::RangeInclusive;

use blau_api::{GameAPI, PlayerInfo, Result};
use serde::{Deserialize, Serialize};

use crate::{
    agent::{Agent, create_agent},
    game::{GameState, ScoreBreakdown},
    turn::TurnAction,
};

/// View of the current game for a specific player.
#[derive(Serialize)]
struct PlayerView<'a> {
    game: GameState, // Redacted to avoid leaking secrets
    winner_id: Option<&'a str>,
}

/// Message sent when a player takes a move, for notifying other players.
#[derive(Serialize)]
struct ActionNotice<'a> {
    player_idx: usize,
    turn_action: &'a TurnAction,
    my_view: PlayerView<'a>,
}

/// Final data to store for viewing completed games.
#[derive(Serialize, Deserialize)]
struct FinalState {
    game: GameState,
    scores: Vec<ScoreBreakdown>,
}

pub struct StainedAPI {
    // Current game state
    state: GameState,
    // Player IDs in the same order as agents
    player_ids: Vec<String>,
    // None if human player
    agents: Vec<Option<Box<dyn Agent + Send>>>,
    // Indicates if the game is over
    game_over: bool,
}

impl StainedAPI {
    fn view(&self, player_idx: usize) -> Result<PlayerView<'_>> {
        let mut game = self.state.clone();
        let winner_id = if self.game_over {
            let scores = game.player_scores();
            let max_score = scores.iter().map(|s| s.total()).max().unwrap();
            let max_indices: Vec<usize> = scores
                .iter()
                .enumerate()
                .filter_map(|(idx, score)| {
                    if score.total() == max_score {
                        Some(idx)
                    } else {
                        None
                    }
                })
                .collect();
            // TODO: Handle ties properly
            Some(self.player_ids[max_indices[0]].as_str())
        } else {
            game.redact_secrets(player_idx);
            None
        };
        Ok(PlayerView { game, winner_id })
    }
    fn do_action(
        &mut self,
        action: &TurnAction,
        notice_cb: &mut dyn FnMut(&str, &str),
    ) -> Result<()> {
        let player_idx = self.state.curr_player_idx;
        // Take the action.
        self.game_over = self.state.take_turn(action)?;
        // Notify all human players of the action.
        for idx in self.human_player_idxs() {
            let notice = ActionNotice {
                player_idx,
                turn_action: action,
                my_view: self.view(idx)?,
            };
            notice_cb(
                self.player_ids[idx].as_str(),
                serde_json::to_string(&notice)?.as_str(),
            );
        }
        Ok(())
    }
    fn human_player_idxs(&self) -> impl Iterator<Item = usize> + '_ {
        self.agents.iter().enumerate().filter_map(|(idx, agent)| {
            if agent.is_none() { Some(idx) } else { None }
        })
    }
    fn process_agents(
        &mut self,
        notice_cb: &mut dyn FnMut(&str, &str),
    ) -> Result<()> {
        while !self.game_over
            && let Some(ai) = &self.agents[self.state.curr_player_idx]
        {
            let action = ai.choose_action(&self.state);
            self.do_action(&action, notice_cb)?;
        }
        Ok(())
    }
}
impl GameAPI for StainedAPI {
    fn player_count_range() -> RangeInclusive<usize> {
        2..=crate::constants::MAX_PLAYERS
    }

    fn init(players: &[PlayerInfo], _params: Option<&str>) -> Result<Self> {
        let state = GameState::init(players.len())?;
        let player_ids = players.iter().map(|p| p.id.clone()).collect();
        let agents =
            players.iter().map(|p| p.level.map(create_agent)).collect();
        Ok(Self {
            state,
            player_ids,
            agents,
            game_over: false,
        })
    }

    fn restore(player_ids: &[String], final_state: &str) -> Result<Self> {
        let fs: FinalState = serde_json::from_str(final_state)?;
        Ok(Self {
            state: fs.game,
            player_ids: player_ids.to_vec(),
            agents: vec![],
            game_over: true,
        })
    }

    fn start(
        &mut self,
        game_id: i64,
        notice_cb: &mut dyn FnMut(&str, &str),
    ) -> Result<()> {
        let msg = format!(r#"{{"action": "start", "game_id": {game_id}}}"#);
        for idx in self.human_player_idxs() {
            notice_cb(self.player_ids[idx].as_str(), &msg);
        }
        // Advance to wait for the next player action.
        self.process_agents(notice_cb)?;
        Ok(())
    }

    fn process_action(
        &mut self,
        action: &str,
        notice_cb: &mut dyn FnMut(&str, &str),
    ) -> Result<()> {
        if self.game_over {
            return Err("Game is over".into());
        }
        let action: TurnAction = serde_json::from_str(action)?;
        self.do_action(&action, notice_cb)?;
        // Advance to wait for the next player action.
        self.process_agents(notice_cb)?;
        Ok(())
    }

    fn is_game_over(&self) -> bool {
        self.game_over
    }

    fn final_state(&self) -> Result<String> {
        if !self.game_over {
            return Err("Game is not finished".into());
        }
        let fs = FinalState {
            game: self.state.clone(),
            scores: self.state.player_scores(),
        };
        Ok(serde_json::to_string(&fs)?)
    }

    fn player_view(&self, player_id: &str) -> Result<String> {
        let player_idx = self
            .player_ids
            .iter()
            .position(|id| id == player_id)
            .ok_or("Unknown player ID")?;
        serde_json::to_string(&self.view(player_idx)?).map_err(|e| e.into())
    }

    fn current_player_id(&self) -> &str {
        self.player_ids[self.state.curr_player_idx].as_str()
    }

    fn player_scores(&self) -> Vec<i32> {
        self.state
            .player_scores()
            .into_iter()
            .map(|s| s.total())
            .collect()
    }
}

#[test]
fn exercise_api() {
    let players = vec![PlayerInfo::human("foo"), PlayerInfo::human("bar")];
    let mut game: StainedAPI = GameAPI::init(&players, None).unwrap();
    game.start(1234, &mut |id, msg| {
        assert!(id == "foo" || id == "bar");
        assert_eq!(msg, "{\"action\": \"start\", \"game_id\": 1234}");
    })
    .unwrap();

    let view_json = game.player_view("foo").unwrap();
    assert!(view_json.starts_with("{"), "{view_json}");

    let mut num_notices = 0;
    game.process_action(
        "{\"idx\": {\"SelectTemplate\": 0}}",
        &mut |id, msg| {
            assert!(id == "foo" || id == "bar");
            assert!(msg.starts_with("{"), "{msg}");
            assert!(msg.contains("\"turn_action\""), "{msg}");
            num_notices += 1;
        },
    )
    .unwrap();
    // Should have notified both players of the action.
    assert_eq!(num_notices, 2);
}

#[test]
fn self_play() {
    let players =
        vec![PlayerInfo::ai("bot1", 1, 5), PlayerInfo::ai("bot2", 1, 5)];
    let mut game: StainedAPI = GameAPI::init(&players, None).unwrap();
    // Run until game over
    game.start(1234, &mut |_, _| {}).unwrap();
    assert!(game.is_game_over());
    // Smoke test the final_state method.
    let final_state = game.final_state().unwrap();
    assert!(final_state.starts_with("{"), "{final_state}");
    // Check that we can restore from the final state.
    let player_ids: Vec<String> =
        players.iter().map(|p| p.id.clone()).collect();
    let restored_game = match StainedAPI::restore(&player_ids, &final_state) {
        Ok(g) => g,
        Err(e) => {
            panic!("Failed to restore game: {e}\nfrom JSON={final_state}")
        }
    };
    assert!(restored_game.is_game_over());
}
