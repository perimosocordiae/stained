use crate::board::BoardCell;
use crate::color::{ALL_COLORS, Color, Dice};
use crate::constants::*;
use crate::objective::{ALL_OBJECTIVES, Objective};
use crate::template::{ALL_BOARD_TEMPLATES, BoardTemplate, Slot};
use crate::tool::{ALL_TOOL_TYPES, Tool, ToolData, ToolType};
use crate::turn::{ActionType, TurnAction, TurnPhase};
use rand::Rng;
use rand::prelude::SliceRandom;
use rand::seq::IndexedRandom;
use serde::{Deserialize, Serialize};

type DynError = Box<dyn std::error::Error + Send + Sync>;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GameState {
    pub players: Vec<Player>,
    start_player_idx: usize,
    pub curr_player_idx: usize,
    pub phase: TurnPhase,
    #[serde(skip)]
    dice_bag: Vec<Color>,
    pub draft_pool: Vec<Dice>,
    pub round_track: Vec<Vec<Dice>>,
    pub tools: [Tool; NUM_TOOLS],
    pub objectives: [Objective; NUM_OBJECTIVES],
}
impl GameState {
    pub fn init(num_players: usize) -> Result<Self, DynError> {
        if !(2..=MAX_PLAYERS).contains(&num_players) {
            return Err("Invalid number of players".into());
        }
        let mut dice_bag = Vec::with_capacity(DICE_PER_COLOR * NUM_COLORS);
        for _ in 0..DICE_PER_COLOR {
            dice_bag.extend_from_slice(ALL_COLORS.as_slice());
        }
        let mut rng = rand::rng();
        dice_bag.shuffle(&mut rng);

        let start_player_idx = rng.random_range(0..num_players);
        let player_templates: Vec<_> = ALL_BOARD_TEMPLATES
            .choose_multiple(&mut rng, num_players * 2)
            .collect();
        if player_templates.len() != num_players * 2 {
            return Err("Not enough templates for this many players".into());
        }
        let players = ALL_COLORS
            .choose_multiple(&mut rng, num_players)
            .zip(player_templates.as_chunks::<2>().0)
            .map(|(secret, templates)| Player {
                tokens: 0,
                board: [[BoardCell::default(); BOARD_COLS]; BOARD_ROWS],
                secret: *secret,
                templates: templates
                    .iter()
                    .flat_map(|x| x.iter().copied())
                    .collect(),
                active_tool: None,
            })
            .collect();

        let mut tool_types =
            ALL_TOOL_TYPES.choose_multiple(&mut rng, NUM_TOOLS);
        let tools = std::array::from_fn(|_| Tool {
            tool_type: *tool_types.next().unwrap(),
            cost: 1,
        });
        let mut objective_iter =
            ALL_OBJECTIVES.choose_multiple(&mut rng, NUM_OBJECTIVES);
        let objectives =
            std::array::from_fn(|_| *objective_iter.next().unwrap());

        Ok(Self {
            players,
            start_player_idx,
            curr_player_idx: start_player_idx,
            phase: TurnPhase::SelectTemplate,
            dice_bag,
            draft_pool: Vec::new(),
            round_track: Vec::new(),
            tools,
            objectives,
        })
    }
    pub fn is_finished(&self) -> bool {
        matches!(self.phase, TurnPhase::GameOver)
    }
    fn next_idx(&self, idx: usize) -> usize {
        (idx + 1) % self.players.len()
    }
    fn prev_idx(&self, idx: usize) -> usize {
        (idx + self.players.len() - 1) % self.players.len()
    }
    fn pool_size(&self) -> usize {
        2 * self.players.len() + 1
    }
    pub fn current_player(&self) -> &Player {
        &self.players[self.curr_player_idx]
    }
    pub fn take_turn(&mut self, action: &TurnAction) -> Result<bool, DynError> {
        match self.phase {
            TurnPhase::SelectTemplate => {
                if let ActionType::SelectTemplate(idx) = action.idx {
                    self.players[self.curr_player_idx].select_template(idx)?;
                } else {
                    return Err("Invalid action: must select a template".into());
                }
                self.curr_player_idx = self.next_idx(self.curr_player_idx);
                if self.curr_player_idx == self.start_player_idx {
                    self.start_round();
                }
            }
            TurnPhase::FirstDraft => {
                if self.handle_action(action)? {
                    let next = self.next_idx(self.curr_player_idx);
                    if next == self.start_player_idx {
                        self.phase = TurnPhase::SecondDraft;
                    } else {
                        self.curr_player_idx = next;
                    }
                }
            }
            TurnPhase::SecondDraft => {
                if self.handle_action(action)? {
                    if self.curr_player_idx == self.start_player_idx {
                        self.finish_round();
                        if self.round_track.len() >= NUM_ROUNDS {
                            self.phase = TurnPhase::GameOver;
                        } else {
                            self.start_round();
                        }
                    } else {
                        self.curr_player_idx =
                            self.prev_idx(self.curr_player_idx);
                    }
                }
            }
            TurnPhase::GameOver => return Err("Game is over".into()),
        }
        Ok(matches!(self.phase, TurnPhase::GameOver))
    }
    fn handle_action(&mut self, action: &TurnAction) -> Result<bool, DynError> {
        match action.idx {
            ActionType::SelectTemplate(_) => {
                Err("Invalid action: templates have already been selected"
                    .into())
            }
            ActionType::DraftDie(idx, face) => {
                self.handle_draft_die(idx, face, action.coords)
            }
            ActionType::UseTool(idx) => {
                let data =
                    action.tool.as_ref().ok_or("Tool action missing data")?;
                self.handle_tool(idx, data)
            }
        }
    }
    fn handle_draft_die(
        &mut self,
        idx: usize,
        face: Option<u8>,
        coords: Option<(usize, usize)>,
    ) -> Result<bool, DynError> {
        if let Some(coords) = coords {
            let mut die =
                *self.draft_pool.get(idx).ok_or("Invalid die index")?;
            match (face, die.face) {
                (Some(f), 0) => {
                    die.face = f;
                }
                (Some(_), _) => {
                    return Err(
                        "Cannot choose face for a non-wildcard die".into()
                    );
                }
                (None, 0) => {
                    return Err("Must choose face for a wildcard die".into());
                }
                (None, _) => { /* Use existing face */ }
            }
            self.players[self.curr_player_idx].place_die(coords, die)?;
            self.draft_pool.remove(idx);
        }
        // Resolve any unplaced wildcard dice so face == 0 never leaks across turns.
        if self.draft_pool.iter().any(|die| die.face == 0) {
            let mut rng = rand::rng();
            for die in &mut self.draft_pool {
                if die.face == 0 {
                    die.reroll(&mut rng);
                }
            }
        }
        self.players[self.curr_player_idx].active_tool = None;
        Ok(true)
    }
    fn handle_tool(
        &mut self,
        idx: usize,
        data: &ToolData,
    ) -> Result<bool, DynError> {
        let tool = *self.tools.get(idx).ok_or("Invalid tool index")?;
        self.players[self.curr_player_idx].can_use_tool(&tool, self.phase)?;
        if !data.matches_type(tool.tool_type) {
            return Err("Tool data does not match tool type".into());
        }
        let mut rng = rand::rng();
        match data {
            ToolData::RerollAllDiceInPool => {
                self.draft_pool
                    .iter_mut()
                    .for_each(|die| die.reroll(&mut rng));
            }
            ToolData::PlaceIgnoringAdjacency => {}
            ToolData::FlipDraftedDie { draft_idx } => {
                let die = self
                    .draft_pool
                    .get_mut(*draft_idx)
                    .ok_or("Invalid draft index")?;
                if die.face == 0 {
                    return Err("Cannot flip a wildcard die".into());
                }
                die.flip();
            }
            ToolData::RerollDraftedDie { draft_idx } => {
                self.draft_pool
                    .get_mut(*draft_idx)
                    .ok_or("Invalid draft index")?
                    .reroll(&mut rng);
            }
            ToolData::BumpDraftedDie {
                draft_idx,
                is_increment,
            } => {
                let die = self
                    .draft_pool
                    .get_mut(*draft_idx)
                    .ok_or("Invalid draft index")?;
                match (*is_increment, die.face) {
                    (_, 0) => {
                        return Err("Cannot bump a wildcard die".into());
                    }
                    (true, 6) => {
                        return Err("Cannot increment a die past 6".into());
                    }
                    (false, 1) => {
                        return Err("Cannot decrement a die below 1".into());
                    }
                    (true, _) => die.increment(),
                    (false, _) => die.decrement(),
                }
            }
            ToolData::SwapDraftedDieWithRoundTrack {
                draft_idx,
                round_idx,
            } => {
                let src = self
                    .round_track
                    .get_mut(round_idx.0)
                    .ok_or("Invalid round index")?
                    .get_mut(round_idx.1)
                    .ok_or("Invalid die index")?;
                let dst = self
                    .draft_pool
                    .get_mut(*draft_idx)
                    .ok_or("Invalid draft pool index")?;
                std::mem::swap(src, dst);
            }
            ToolData::SwapDraftedDieWithBag { draft_idx } => {
                let die = self
                    .draft_pool
                    .get_mut(*draft_idx)
                    .ok_or("Invalid draft pool index")?;
                self.dice_bag.push(die.color);
                let bag_idx = rng.random_range(0..self.dice_bag.len());
                die.color = self.dice_bag.swap_remove(bag_idx);
                die.face = 0; // Wildcard face; player will choose later
            }
            ToolData::MoveDieIgnoringColor { from } => {
                todo!("Implement tool: {:?} ({from:?})", tool.tool_type);
            }
            ToolData::MoveDieIgnoringValue { from } => {
                todo!("Implement tool: {:?} ({from:?})", tool.tool_type);
            }
            ToolData::MoveExactlyTwoDice { from, to } => {
                todo!(
                    "Implement tool: {:?} ({from:?}, {to:?})",
                    tool.tool_type
                );
            }
            ToolData::MoveUpToTwoDiceMatchingColor {
                from,
                to,
                round_idx,
            } => {
                todo!(
                    "Implement tool: {:?} ({from:?}, {to:?}, {round_idx:?})",
                    tool.tool_type
                );
            }
            ToolData::DraftTwoDice => {
                todo!("Implement tool: {:?}", tool.tool_type);
            }
        }
        self.players[self.curr_player_idx].active_tool = Some(tool.tool_type);
        self.players[self.curr_player_idx].tokens -= tool.cost;
        if tool.cost == 1 {
            self.tools[idx].cost = 2;
        }
        Ok(false)
    }
    fn start_round(&mut self) {
        let mut rng = rand::rng();
        self.draft_pool = self
            .dice_bag
            .split_off(self.dice_bag.len() - self.pool_size())
            .into_iter()
            .map(|color| Dice::roll(color, &mut rng))
            .collect();
        self.phase = TurnPhase::FirstDraft;
    }
    fn finish_round(&mut self) {
        // Any remaining dice in the draft pool are moved to the round track.
        self.round_track.push(std::mem::take(&mut self.draft_pool));
        self.start_player_idx = self.next_idx(self.start_player_idx);
        self.curr_player_idx = self.start_player_idx;
    }
    pub fn player_scores(&self) -> Vec<ScoreBreakdown> {
        self.players
            .iter()
            .map(|player| player.calculate_score(&self.objectives))
            .collect()
    }
    pub fn winner_idx(&self) -> Option<usize> {
        if !self.is_finished() || self.players.is_empty() {
            return None;
        }
        let n = self.players.len();
        let last_start = self.prev_idx(self.start_player_idx);
        self.players
            .iter()
            .enumerate()
            .max_by_key(|&(i, player)| {
                let s = player.calculate_score(&self.objectives);
                (
                    s.total(),
                    s.secret_color,
                    s.unused_tokens,
                    (i + n - last_start) % n,
                )
            })
            .map(|(i, _)| i)
    }
    pub fn redact_secrets(&mut self, exclude_idx: usize) {
        let Some(player) = self.players.get(exclude_idx) else {
            return;
        };
        let c = player.secret;
        for (i, player) in self.players.iter_mut().enumerate() {
            if i != exclude_idx {
                player.secret = c;
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Player {
    tokens: u8,
    board: [[BoardCell; BOARD_COLS]; BOARD_ROWS],
    secret: Color,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub templates: Vec<BoardTemplate>,
    active_tool: Option<ToolType>,
}
impl Player {
    fn select_template(&mut self, idx: usize) -> Result<(), DynError> {
        let template =
            self.templates.get(idx).ok_or("Invalid template index")?;
        self.tokens = template.value;
        for i in 0..BOARD_ROWS {
            for j in 0..BOARD_COLS {
                self.board[i][j].slot = template.slots[i][j];
            }
        }
        self.templates.clear();
        Ok(())
    }
    pub fn pretty_print(&self) {
        println!("Tokens: {}", self.tokens);
        for row in &self.board {
            for cell in row {
                print!("{} ", cell);
            }
            println!();
        }
    }

    pub fn can_place_die(
        &self,
        coords: (usize, usize),
        die: Dice,
    ) -> Result<(), &'static str> {
        let row = self.board.get(coords.0).ok_or("Invalid row")?;
        let cell = row.get(coords.1).ok_or("Invalid column")?;
        if cell.die.is_some() {
            return Err("Cell is already occupied");
        }
        if !(1..=6).contains(&die.face) {
            return Err("Die face must be between 1 and 6");
        }
        match cell.slot {
            Slot::Color(color) if color != die.color => {
                return Err("Die color does not match slot");
            }
            Slot::Face(face) if face != die.face => {
                return Err("Die face does not match slot");
            }
            _ => {}
        }
        // Check orthogonally adjacent cells.
        let mut has_ortho_nbr = false;
        for (r, c) in neighbor_coords(coords) {
            if let Some(nbr_die) = self.board[r][c].die {
                has_ortho_nbr = true;
                if die.color == nbr_die.color {
                    return Err("Die color matches orthogonally adjacent die");
                } else if die.face == nbr_die.face {
                    return Err("Die face matches orthogonally adjacent die");
                }
            }
        }
        // Check diagonally adjacent cells if we don't have any orthogonally adjacent dice.
        if !has_ortho_nbr
            && !diagonal_coords(coords)
                .any(|(r, c)| self.board[r][c].die.is_some())
        {
            if self.board.iter().flatten().any(|cell| cell.die.is_some()) {
                if !matches!(
                    self.active_tool,
                    Some(ToolType::PlaceIgnoringAdjacency)
                ) {
                    return Err("Die must be placed adjacent to another die");
                }
            } else if (1..BOARD_ROWS - 1).contains(&coords.0)
                && (1..BOARD_COLS - 1).contains(&coords.1)
            {
                return Err("First die must be placed on the edge");
            }
        }
        Ok(())
    }
    fn place_die(
        &mut self,
        coords: (usize, usize),
        die: Dice,
    ) -> Result<(), DynError> {
        self.can_place_die(coords, die)?;
        self.board[coords.0][coords.1].die = Some(die);
        Ok(())
    }
    pub fn can_use_tool(
        &self,
        tool: &Tool,
        phase: TurnPhase,
    ) -> Result<(), &'static str> {
        if self.active_tool.is_some() {
            return Err("Already used a tool this turn");
        }
        if tool.in_wrong_phase(phase) {
            return Err("Tool cannot be used in this phase");
        }
        if tool.cost > self.tokens {
            return Err("Insufficient tokens to use tool");
        }
        Ok(())
    }
    fn calculate_score(
        &self,
        objectives: &[Objective; NUM_OBJECTIVES],
    ) -> ScoreBreakdown {
        let mut score = ScoreBreakdown::default();
        // Score the objectives.
        for (i, obj) in objectives.iter().enumerate() {
            score.objectives[i] = obj.score(&self.board);
        }
        for cell in self.board.iter().flatten() {
            match cell.die {
                // One point for each pip matching our secret color
                Some(die) => {
                    if die.color == self.secret {
                        score.secret_color += die.face as i32;
                    }
                }
                // Minus one point for each slot without a die in it
                None => {
                    score.empty_slots -= 1;
                }
            }
        }
        // One point per unused token.
        score.unused_tokens = self.tokens as i32;
        score
    }
}

#[derive(Serialize, Deserialize, Default, Debug)]
pub struct ScoreBreakdown {
    pub objectives: [i32; NUM_OBJECTIVES],
    pub secret_color: i32,
    pub unused_tokens: i32,
    pub empty_slots: i32,
}
impl ScoreBreakdown {
    pub fn total(&self) -> i32 {
        self.objectives.iter().sum::<i32>()
            + self.secret_color
            + self.unused_tokens
            + self.empty_slots
    }
}

fn neighbor_coords(
    coords: (usize, usize),
) -> impl Iterator<Item = (usize, usize)> {
    let (r, c) = coords;
    [
        (r, c.wrapping_sub(1)),
        (r, c.wrapping_add(1)),
        (r.wrapping_sub(1), c),
        (r.wrapping_add(1), c),
    ]
    .into_iter()
    .filter(|(r, c)| *r < BOARD_ROWS && *c < BOARD_COLS)
}

fn diagonal_coords(
    coords: (usize, usize),
) -> impl Iterator<Item = (usize, usize)> {
    let (r, c) = coords;
    [
        (r.wrapping_sub(1), c.wrapping_sub(1)),
        (r.wrapping_sub(1), c.wrapping_add(1)),
        (r.wrapping_add(1), c.wrapping_sub(1)),
        (r.wrapping_add(1), c.wrapping_add(1)),
    ]
    .into_iter()
    .filter(|(r, c)| *r < BOARD_ROWS && *c < BOARD_COLS)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn started_game(num_players: usize) -> GameState {
        let mut game = GameState::init(num_players).unwrap();
        for _ in 0..num_players {
            game.take_turn(&TurnAction {
                idx: ActionType::SelectTemplate(0),
                coords: None,
                tool: None,
            })
            .unwrap();
        }
        game
    }

    #[test]
    fn test_tool_validation_type_and_phase() {
        let mut game = started_game(2);
        game.tools = [
            Tool {
                tool_type: ToolType::FlipDraftedDie,
                cost: 1,
            },
            Tool {
                tool_type: ToolType::RerollAllDiceInPool,
                cost: 1,
            },
            Tool {
                tool_type: ToolType::PlaceIgnoringAdjacency,
                cost: 1,
            },
        ];
        game.players[game.curr_player_idx].tokens = 5;

        // Mismatched ToolData (including unimplemented variants) must return Err.
        let res = game.take_turn(&TurnAction {
            idx: ActionType::UseTool(0),
            coords: None,
            tool: Some(ToolData::DraftTwoDice),
        });
        assert!(res.is_err());

        // RerollAllDiceInPool is forbidden in FirstDraft.
        assert_eq!(game.phase, TurnPhase::FirstDraft);
        let res = game.take_turn(&TurnAction {
            idx: ActionType::UseTool(1),
            coords: None,
            tool: Some(ToolData::RerollAllDiceInPool),
        });
        assert!(res.is_err());

        // Advance to SecondDraft; now RerollAllDiceInPool succeeds.
        game.take_turn(&TurnAction::pass()).unwrap();
        game.take_turn(&TurnAction::pass()).unwrap();
        assert_eq!(game.phase, TurnPhase::SecondDraft);
        game.players[game.curr_player_idx].tokens = 5;
        let res = game.take_turn(&TurnAction {
            idx: ActionType::UseTool(1),
            coords: None,
            tool: Some(ToolData::RerollAllDiceInPool),
        });
        assert!(res.is_ok());
    }

    #[test]
    fn test_swap_with_bag_empty_bag_and_wildcard_cleanup() {
        let mut game = started_game(2);
        game.tools[0] = Tool {
            tool_type: ToolType::SwapDraftedDieWithBag,
            cost: 1,
        };
        game.tools[1] = Tool {
            tool_type: ToolType::FlipDraftedDie,
            cost: 1,
        };
        game.tools[2] = Tool {
            tool_type: ToolType::BumpDraftedDie,
            cost: 1,
        };
        game.dice_bag.clear();
        let orig_color = game.draft_pool[0].color;
        let p = game.curr_player_idx;
        game.players[p].tokens = 5;

        // Swapping when the bag is empty returns the die to the bag and draws it back.
        let done = game
            .take_turn(&TurnAction {
                idx: ActionType::UseTool(0),
                coords: None,
                tool: Some(ToolData::SwapDraftedDieWithBag { draft_idx: 0 }),
            })
            .unwrap();
        assert!(!done);
        assert_eq!(game.draft_pool[0].color, orig_color);
        assert_eq!(game.draft_pool[0].face, 0);

        // Passing must roll any leftover wildcard die so face == 0 does not leak.
        game.take_turn(&TurnAction::pass()).unwrap();
        assert!((1..=6).contains(&game.draft_pool[0].face));

        // Flip and Bump must reject a wildcard die if present.
        game.draft_pool[0].face = 0;
        let p2 = game.curr_player_idx;
        game.players[p2].tokens = 5;
        assert!(
            game.take_turn(&TurnAction {
                idx: ActionType::UseTool(1),
                coords: None,
                tool: Some(ToolData::FlipDraftedDie { draft_idx: 0 }),
            })
            .is_err()
        );
        assert!(
            game.take_turn(&TurnAction {
                idx: ActionType::UseTool(2),
                coords: None,
                tool: Some(ToolData::BumpDraftedDie {
                    draft_idx: 0,
                    is_increment: true,
                }),
            })
            .is_err()
        );
    }

    #[test]
    fn test_place_ignoring_adjacency_first_die_edge() {
        let mut player = Player {
            tokens: 5,
            board: [[BoardCell::default(); BOARD_COLS]; BOARD_ROWS],
            secret: Color::Red,
            templates: Vec::new(),
            active_tool: Some(ToolType::PlaceIgnoringAdjacency),
        };
        let die = Dice {
            color: Color::Red,
            face: 3,
        };
        // First die must still be on the edge even with PlaceIgnoringAdjacency.
        assert!(player.can_place_die((1, 1), die).is_err());
        assert!(player.can_place_die((0, 0), die).is_ok());

        // Once a die is on the board, non-adjacent placement is allowed.
        player.place_die((0, 0), die).unwrap();
        assert!(player.can_place_die((3, 4), die).is_ok());
        player.active_tool = None;
        assert!(player.can_place_die((3, 4), die).is_err());
    }

    #[test]
    fn test_winner_tie_breaking() {
        let mut game = started_game(3);
        game.phase = TurnPhase::GameOver;
        game.objectives = [
            Objective::ColorDiagonals(1),
            Objective::Pair12(2),
            Objective::Pair56(2),
        ];
        // Clear boards and set identical base state.
        for player in &mut game.players {
            player.board = [[BoardCell::default(); BOARD_COLS]; BOARD_ROWS];
            player.tokens = 0;
            player.secret = Color::Red;
        }
        // Final round start player = prev_idx(start_player_idx).
        // Set start_player_idx = 1 so final round order was 0, 1, 2 (reverse: 2 > 1 > 0).
        game.start_player_idx = 1;

        // 1. All tied on total, secret, and tokens -> reverse final-round order wins (player 2).
        assert_eq!(game.winner_idx(), Some(2));

        // 2. Same total, more unused tokens beats reverse order.
        // Give player 0 one token (+1 total) and player 1 a non-secret 3-pip die (+1 total from filling slot, 0 secret).
        game.players[0].tokens = 1;
        game.players[1].board[0][0] = BoardCell::with_die(Dice {
            color: Color::Blue,
            face: 3,
        });
        game.players[2].board[0][0] = BoardCell::with_die(Dice {
            color: Color::Blue,
            face: 3,
        });
        assert_eq!(game.winner_idx(), Some(0));

        // 3. Same total, more secret_color points beats unused tokens.
        // Player 1: Red 3 on board (-19 empty + 3 secret = -16).
        // Player 0: 4 unused tokens (-20 empty + 4 tokens = -16).
        game.players[0].tokens = 4;
        game.players[1].board[0][0] = BoardCell::with_die(Dice {
            color: Color::Red,
            face: 3,
        });
        assert_eq!(game.winner_idx(), Some(1));
    }
}
