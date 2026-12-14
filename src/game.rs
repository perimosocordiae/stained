use crate::board::BoardCell;
use crate::color::{ALL_COLORS, Color, Dice};
use crate::constants::*;
use crate::objective::{ALL_OBJECTIVES, Objective};
use crate::template::{ALL_BOARD_TEMPLATES, BoardTemplate, Slot};
use crate::tool::{ALL_TOOL_TYPES, BoardMove, Tool, ToolData};
use crate::turn::{TurnAction, TurnPhase, TurnState};
use rand::Rng;
use rand::prelude::SliceRandom;
use rand::seq::IndexedRandom;
use serde::{Deserialize, Serialize};

type DynError = Box<dyn std::error::Error + Send + Sync>;
pub type Board = [[BoardCell; BOARD_COLS]; BOARD_ROWS];

#[derive(Debug, Clone, Copy, Default)]
pub struct PlacementRules {
    pub ignore_color_slot: bool,
    pub ignore_face_slot: bool,
    pub ignore_adjacency: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GameState {
    pub players: Vec<Player>,
    start_player_idx: usize,
    pub curr_player_idx: usize,
    pub phase: TurnPhase,
    #[serde(default)]
    pub turn: TurnState,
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
                skip_second_draft: false,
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
            turn: TurnState::default(),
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
    pub fn placement_rules(&self) -> PlacementRules {
        PlacementRules {
            ignore_adjacency: self.turn.ignore_adjacency,
            ..Default::default()
        }
    }
    pub fn can_place_die(
        &self,
        coords: (usize, usize),
        die: Dice,
    ) -> Result<(), &'static str> {
        self.current_player()
            .can_place_die(coords, die, self.placement_rules())
    }
    pub fn can_use_tool(&self, tool: &Tool) -> Result<(), &'static str> {
        if self.turn.used_tool {
            return Err("Already used a tool this turn");
        }
        if tool.in_wrong_phase(self.phase) {
            return Err("Tool cannot be used in this phase");
        }
        if tool.cost > self.current_player().tokens {
            return Err("Insufficient tokens to use tool");
        }
        Ok(())
    }
    pub fn round_track_colors(&self) -> [bool; NUM_COLORS] {
        let mut colors = [false; NUM_COLORS];
        for die in self.round_track.iter().flatten() {
            colors[die.color as usize] = true;
        }
        colors
    }
    pub fn take_turn(&mut self, action: &TurnAction) -> Result<bool, DynError> {
        let mut rng = rand::rng();
        self.take_turn_with_rng(action, &mut rng)
    }
    pub fn take_turn_with_rng(
        &mut self,
        action: &TurnAction,
        rng: &mut impl Rng,
    ) -> Result<bool, DynError> {
        match self.phase {
            TurnPhase::SelectTemplate => {
                if let TurnAction::SelectTemplate(idx) = *action {
                    self.players[self.curr_player_idx].select_template(idx)?;
                    self.advance_turn(rng);
                } else {
                    return Err("Invalid action: must select a template".into());
                }
            }
            TurnPhase::FirstDraft | TurnPhase::SecondDraft => match *action {
                TurnAction::SelectTemplate(_) => {
                    return Err(
                        "Invalid action: templates have already been selected"
                            .into(),
                    );
                }
                TurnAction::DraftDie {
                    draft_idx,
                    coords,
                    face,
                } => {
                    self.handle_draft_die(draft_idx, coords, face)?;
                    if self.turn.drafts_remaining == 0 {
                        self.advance_turn(rng);
                    }
                }
                TurnAction::UseTool(data) => {
                    self.handle_tool(data, rng)?;
                }
                TurnAction::Pass => {
                    self.resolve_wildcards(rng);
                    self.advance_turn(rng);
                }
            },
            TurnPhase::GameOver => return Err("Game is over".into()),
        }
        Ok(self.is_finished())
    }
    fn handle_draft_die(
        &mut self,
        draft_idx: usize,
        coords: (usize, usize),
        face: Option<u8>,
    ) -> Result<(), DynError> {
        if let Some(locked_idx) = self.turn.locked_draft_idx
            && draft_idx != locked_idx
        {
            return Err("Must draft the die modified by the tool".into());
        }
        let mut die =
            *self.draft_pool.get(draft_idx).ok_or("Invalid die index")?;
        match (face, die.face) {
            (Some(f), 0) => {
                die.face = f;
            }
            (Some(_), _) => {
                return Err("Cannot choose face for a non-wildcard die".into());
            }
            (None, 0) => {
                return Err("Must choose face for a wildcard die".into());
            }
            (None, _) => {}
        }
        let rules = self.placement_rules();
        self.players[self.curr_player_idx].place_die(coords, die, rules)?;
        self.draft_pool.remove(draft_idx);
        self.turn.locked_draft_idx = None;
        self.turn.ignore_adjacency = false;
        self.turn.drafts_remaining -= 1;
        Ok(())
    }
    fn handle_tool(
        &mut self,
        data: ToolData,
        rng: &mut impl Rng,
    ) -> Result<(), DynError> {
        let idx = self
            .tools
            .iter()
            .position(|t| t.tool_type == data.tool_type())
            .ok_or("Tool is not available in this game")?;
        let tool = self.tools[idx];
        self.can_use_tool(&tool)?;
        match data {
            ToolData::RerollAllDiceInPool => {
                self.draft_pool.iter_mut().for_each(|die| die.reroll(rng));
            }
            ToolData::PlaceIgnoringAdjacency => {
                self.turn.ignore_adjacency = true;
            }
            ToolData::DraftTwoDice => {
                self.turn.drafts_remaining = 2;
                self.players[self.curr_player_idx].skip_second_draft = true;
            }
            ToolData::FlipDraftedDie { draft_idx } => {
                let die = self
                    .draft_pool
                    .get_mut(draft_idx)
                    .ok_or("Invalid draft index")?;
                if die.face == 0 {
                    return Err("Cannot flip a wildcard die".into());
                }
                die.flip();
                self.turn.locked_draft_idx = Some(draft_idx);
            }
            ToolData::RerollDraftedDie { draft_idx } => {
                self.draft_pool
                    .get_mut(draft_idx)
                    .ok_or("Invalid draft index")?
                    .reroll(rng);
                self.turn.locked_draft_idx = Some(draft_idx);
            }
            ToolData::BumpDraftedDie {
                draft_idx,
                is_increment,
            } => {
                let die = self
                    .draft_pool
                    .get_mut(draft_idx)
                    .ok_or("Invalid draft index")?;
                match (is_increment, die.face) {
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
                self.turn.locked_draft_idx = Some(draft_idx);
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
                    .get_mut(draft_idx)
                    .ok_or("Invalid draft pool index")?;
                std::mem::swap(src, dst);
                self.turn.locked_draft_idx = Some(draft_idx);
            }
            ToolData::SwapDraftedDieWithBag { draft_idx } => {
                let die = self
                    .draft_pool
                    .get_mut(draft_idx)
                    .ok_or("Invalid draft pool index")?;
                self.dice_bag.push(die.color);
                let bag_idx = rng.random_range(0..self.dice_bag.len());
                die.color = self.dice_bag.swap_remove(bag_idx);
                die.face = 0; // Wildcard face; player will choose later
                self.turn.locked_draft_idx = Some(draft_idx);
            }
            ToolData::MoveDieIgnoringColor(mv) => {
                self.players[self.curr_player_idx].move_die(
                    mv,
                    PlacementRules {
                        ignore_color_slot: true,
                        ..Default::default()
                    },
                )?;
            }
            ToolData::MoveDieIgnoringValue(mv) => {
                self.players[self.curr_player_idx].move_die(
                    mv,
                    PlacementRules {
                        ignore_face_slot: true,
                        ..Default::default()
                    },
                )?;
            }
            ToolData::MoveExactlyTwoDice(moves) => {
                self.players[self.curr_player_idx].move_two_dice(moves)?;
            }
            ToolData::MoveUpToTwoDiceMatchingColor { first, second } => {
                let round_colors = self.round_track_colors();
                self.players[self.curr_player_idx].move_matching_color_dice(
                    first,
                    second,
                    round_colors,
                )?;
            }
        }
        self.turn.used_tool = true;
        self.players[self.curr_player_idx].tokens -= tool.cost;
        if tool.cost == 1 {
            self.tools[idx].cost = 2;
        }
        Ok(())
    }
    fn resolve_wildcards(&mut self, rng: &mut impl Rng) {
        for die in &mut self.draft_pool {
            if die.face == 0 {
                die.reroll(rng);
            }
        }
    }
    fn advance_turn(&mut self, rng: &mut impl Rng) {
        self.turn = TurnState::default();
        match self.phase {
            TurnPhase::SelectTemplate => {
                self.curr_player_idx = self.next_idx(self.curr_player_idx);
                if self.curr_player_idx == self.start_player_idx {
                    self.start_round(rng);
                }
            }
            TurnPhase::FirstDraft => {
                let next = self.next_idx(self.curr_player_idx);
                if next == self.start_player_idx {
                    self.phase = TurnPhase::SecondDraft;
                    self.skip_finished_second_drafts(rng);
                } else {
                    self.curr_player_idx = next;
                }
            }
            TurnPhase::SecondDraft => {
                if self.curr_player_idx == self.start_player_idx {
                    self.end_round(rng);
                } else {
                    self.curr_player_idx = self.prev_idx(self.curr_player_idx);
                    self.skip_finished_second_drafts(rng);
                }
            }
            TurnPhase::GameOver => {}
        }
    }
    fn skip_finished_second_drafts(&mut self, rng: &mut impl Rng) {
        while self.players[self.curr_player_idx].skip_second_draft {
            self.players[self.curr_player_idx].skip_second_draft = false;
            if self.curr_player_idx == self.start_player_idx {
                self.end_round(rng);
                return;
            }
            self.curr_player_idx = self.prev_idx(self.curr_player_idx);
        }
    }
    fn start_round(&mut self, rng: &mut impl Rng) {
        self.draft_pool = self
            .dice_bag
            .split_off(self.dice_bag.len() - self.pool_size())
            .into_iter()
            .map(|color| Dice::roll(color, rng))
            .collect();
        self.phase = TurnPhase::FirstDraft;
    }
    fn end_round(&mut self, rng: &mut impl Rng) {
        self.finish_round();
        if self.round_track.len() >= NUM_ROUNDS {
            self.phase = TurnPhase::GameOver;
        } else {
            self.start_round(rng);
        }
    }
    fn finish_round(&mut self) {
        // Any remaining dice in the draft pool are moved to the round track.
        self.round_track.push(std::mem::take(&mut self.draft_pool));
        for player in &mut self.players {
            player.skip_second_draft = false;
        }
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
    /// Reconstructs hidden state (`dice_bag` and opponent secrets) randomly
    /// from public information only, for fair Monte Carlo rollouts.
    pub fn determinize(&mut self, me: usize, rng: &mut impl Rng) {
        let mut seen = [0usize; NUM_COLORS];
        for player in &self.players {
            for cell in player.board.iter().flatten() {
                if let Some(die) = cell.die {
                    seen[die.color as usize] += 1;
                }
            }
        }
        for die in &self.draft_pool {
            seen[die.color as usize] += 1;
        }
        for die in self.round_track.iter().flatten() {
            seen[die.color as usize] += 1;
        }
        self.dice_bag.clear();
        for color in ALL_COLORS {
            let rem = DICE_PER_COLOR.saturating_sub(seen[color as usize]);
            for _ in 0..rem {
                self.dice_bag.push(color);
            }
        }
        self.dice_bag.shuffle(rng);

        if let Some(my_player) = self.players.get(me) {
            let my_secret = my_player.secret;
            let mut other_colors: Vec<Color> =
                ALL_COLORS.into_iter().filter(|&c| c != my_secret).collect();
            other_colors.shuffle(rng);
            let mut ci = 0;
            for (i, player) in self.players.iter_mut().enumerate() {
                if i != me && ci < other_colors.len() {
                    player.secret = other_colors[ci];
                    ci += 1;
                }
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Player {
    tokens: u8,
    board: Board,
    secret: Color,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub templates: Vec<BoardTemplate>,
    #[serde(skip_serializing_if = "std::ops::Not::not", default)]
    skip_second_draft: bool,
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
    pub fn tokens(&self) -> u8 {
        self.tokens
    }
    pub fn board(&self) -> &Board {
        &self.board
    }
    pub fn secret(&self) -> Color {
        self.secret
    }
    pub fn skip_second_draft(&self) -> bool {
        self.skip_second_draft
    }
    pub fn score(
        &self,
        objectives: &[Objective; NUM_OBJECTIVES],
    ) -> ScoreBreakdown {
        self.calculate_score(objectives)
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
        rules: PlacementRules,
    ) -> Result<(), &'static str> {
        can_place_on_board(&self.board, coords, die, rules)
    }
    fn place_die(
        &mut self,
        coords: (usize, usize),
        die: Dice,
        rules: PlacementRules,
    ) -> Result<(), DynError> {
        can_place_on_board(&self.board, coords, die, rules)?;
        self.board[coords.0][coords.1].die = Some(die);
        Ok(())
    }
    fn move_die(
        &mut self,
        mv: BoardMove,
        rules: PlacementRules,
    ) -> Result<(), &'static str> {
        let mut board = self.board;
        apply_board_move(&mut board, mv, rules)?;
        self.board = board;
        Ok(())
    }
    fn move_two_dice(
        &mut self,
        moves: [BoardMove; 2],
    ) -> Result<(), &'static str> {
        if moves[1].from == moves[0].to {
            return Err("Cannot move the same die twice");
        }
        let mut board = self.board;
        apply_board_move(&mut board, moves[0], PlacementRules::default())?;
        apply_board_move(&mut board, moves[1], PlacementRules::default())?;
        self.board = board;
        Ok(())
    }
    fn move_matching_color_dice(
        &mut self,
        first: BoardMove,
        second: Option<BoardMove>,
        round_colors: [bool; NUM_COLORS],
    ) -> Result<(), &'static str> {
        let mut board = self.board;
        let die1 =
            apply_board_move(&mut board, first, PlacementRules::default())?;
        if !round_colors[die1.color as usize] {
            return Err("Color does not match any die on the round track");
        }
        if let Some(second) = second {
            if second.from == first.to {
                return Err("Cannot move the same die twice");
            }
            let die2 = apply_board_move(
                &mut board,
                second,
                PlacementRules::default(),
            )?;
            if die2.color != die1.color {
                return Err("Moved dice must have the same color");
            }
        }
        self.board = board;
        Ok(())
    }
    pub fn valid_moves(&self, rules: PlacementRules) -> Vec<BoardMove> {
        valid_moves_on_board(&self.board, rules, None, None)
    }
    pub fn valid_double_moves(&self) -> Vec<[BoardMove; 2]> {
        let mut out = Vec::new();
        let default_rules = PlacementRules::default();
        for first in
            valid_moves_on_board(&self.board, default_rules, None, None)
        {
            let mut board = self.board;
            apply_board_move(&mut board, first, default_rules).unwrap();
            for second in valid_moves_on_board(
                &board,
                default_rules,
                None,
                Some(first.to),
            ) {
                out.push([first, second]);
            }
        }
        out
    }
    pub fn valid_color_moves(
        &self,
        allowed_colors: [bool; NUM_COLORS],
    ) -> Vec<(BoardMove, Option<BoardMove>)> {
        let mut out = Vec::new();
        let default_rules = PlacementRules::default();
        for color in ALL_COLORS {
            if !allowed_colors[color as usize] {
                continue;
            }
            for first in valid_moves_on_board(
                &self.board,
                default_rules,
                Some(color),
                None,
            ) {
                out.push((first, None));
                let mut board = self.board;
                apply_board_move(&mut board, first, default_rules).unwrap();
                for second in valid_moves_on_board(
                    &board,
                    default_rules,
                    Some(color),
                    Some(first.to),
                ) {
                    out.push((first, Some(second)));
                }
            }
        }
        out
    }
    fn calculate_score(
        &self,
        objectives: &[Objective; NUM_OBJECTIVES],
    ) -> ScoreBreakdown {
        score_board(&self.board, self.tokens, self.secret, objectives)
    }
}

pub fn score_board(
    board: &Board,
    tokens: u8,
    secret: Color,
    objectives: &[Objective; NUM_OBJECTIVES],
) -> ScoreBreakdown {
    let mut score = ScoreBreakdown::default();
    for (i, obj) in objectives.iter().enumerate() {
        score.objectives[i] = obj.score(board);
    }
    for cell in board.iter().flatten() {
        match cell.die {
            // One point for each pip matching our secret color.
            Some(die) => {
                if die.color == secret {
                    score.secret_color += die.face as i32;
                }
            }
            // Minus one point for each slot without a die in it.
            None => {
                score.empty_slots -= 1;
            }
        }
    }
    score.unused_tokens = tokens as i32;
    score
}

pub fn can_place_on_board(
    board: &Board,
    coords: (usize, usize),
    die: Dice,
    rules: PlacementRules,
) -> Result<(), &'static str> {
    let row = board.get(coords.0).ok_or("Invalid row")?;
    let cell = row.get(coords.1).ok_or("Invalid column")?;
    if cell.die.is_some() {
        return Err("Cell is already occupied");
    }
    if !(1..=6).contains(&die.face) {
        return Err("Die face must be between 1 and 6");
    }
    match cell.slot {
        Slot::Color(color)
            if !rules.ignore_color_slot && color != die.color =>
        {
            return Err("Die color does not match slot");
        }
        Slot::Face(face) if !rules.ignore_face_slot && face != die.face => {
            return Err("Die face does not match slot");
        }
        _ => {}
    }
    // Check orthogonally adjacent cells.
    let mut has_ortho_nbr = false;
    for (r, c) in neighbor_coords(coords) {
        if let Some(nbr_die) = board[r][c].die {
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
        && !diagonal_coords(coords).any(|(r, c)| board[r][c].die.is_some())
    {
        if board.iter().flatten().any(|cell| cell.die.is_some()) {
            if !rules.ignore_adjacency {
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

pub fn apply_board_move(
    board: &mut Board,
    mv: BoardMove,
    rules: PlacementRules,
) -> Result<Dice, &'static str> {
    if mv.from == mv.to {
        return Err("Cannot move die to the same cell");
    }
    let from_row = board.get_mut(mv.from.0).ok_or("Invalid source row")?;
    let from_cell =
        from_row.get_mut(mv.from.1).ok_or("Invalid source column")?;
    let die = from_cell.die.take().ok_or("No die at source coordinates")?;
    can_place_on_board(board, mv.to, die, rules)?;
    board[mv.to.0][mv.to.1].die = Some(die);
    Ok(die)
}

pub(crate) fn valid_moves_on_board(
    board: &Board,
    rules: PlacementRules,
    color_filter: Option<Color>,
    exclude_from: Option<(usize, usize)>,
) -> Vec<BoardMove> {
    let mut moves = Vec::new();
    for fr in 0..BOARD_ROWS {
        for fc in 0..BOARD_COLS {
            let from = (fr, fc);
            if exclude_from == Some(from) {
                continue;
            }
            let Some(die) = board[fr][fc].die else {
                continue;
            };
            if let Some(color) = color_filter
                && die.color != color
            {
                continue;
            }
            let mut board_without = *board;
            board_without[fr][fc].die = None;
            for tr in 0..BOARD_ROWS {
                for tc in 0..BOARD_COLS {
                    let to = (tr, tc);
                    if to != from
                        && can_place_on_board(&board_without, to, die, rules)
                            .is_ok()
                    {
                        moves.push(BoardMove { from, to });
                    }
                }
            }
        }
    }
    moves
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

pub(crate) fn neighbor_coords(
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

pub(crate) fn diagonal_coords(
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
    use crate::tool::ToolType;

    fn started_game(num_players: usize) -> GameState {
        let mut game = GameState::init(num_players).unwrap();
        for _ in 0..num_players {
            game.take_turn(&TurnAction::SelectTemplate(0)).unwrap();
        }
        game
    }

    fn blank_board() -> Board {
        [[BoardCell::default(); BOARD_COLS]; BOARD_ROWS]
    }

    #[test]
    fn test_tool_availability_and_phase() {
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
                tool_type: ToolType::DraftTwoDice,
                cost: 1,
            },
        ];
        game.players[game.curr_player_idx].tokens = 5;

        // Tool not in game must fail.
        assert!(
            game.take_turn(&TurnAction::UseTool(
                ToolData::PlaceIgnoringAdjacency
            ))
            .is_err()
        );

        // RerollAllDiceInPool is forbidden in FirstDraft.
        assert_eq!(game.phase, TurnPhase::FirstDraft);
        assert!(
            game.take_turn(&TurnAction::UseTool(ToolData::RerollAllDiceInPool))
                .is_err()
        );

        // Advance to SecondDraft; RerollAllDiceInPool works, DraftTwoDice fails.
        game.take_turn(&TurnAction::Pass).unwrap();
        game.take_turn(&TurnAction::Pass).unwrap();
        assert_eq!(game.phase, TurnPhase::SecondDraft);
        game.players[game.curr_player_idx].tokens = 5;
        assert!(
            game.take_turn(&TurnAction::UseTool(ToolData::DraftTwoDice))
                .is_err()
        );
        game.take_turn(&TurnAction::UseTool(ToolData::RerollAllDiceInPool))
            .unwrap();
        assert_eq!(game.tools[1].cost, 2);
        assert!(game.turn.used_tool);

        // Cannot use a second tool in the same turn.
        assert!(
            game.take_turn(&TurnAction::UseTool(ToolData::FlipDraftedDie {
                draft_idx: 0,
            }))
            .is_err()
        );
    }

    #[test]
    fn test_die_locking_after_draft_modifier() {
        let mut game = started_game(2);
        game.tools[0] = Tool {
            tool_type: ToolType::FlipDraftedDie,
            cost: 1,
        };
        let p = game.curr_player_idx;
        game.players[p].board = blank_board();
        game.players[p].tokens = 5;
        game.draft_pool[0] = Dice {
            color: Color::Red,
            face: 2,
        };
        game.draft_pool[1] = Dice {
            color: Color::Blue,
            face: 4,
        };

        game.take_turn(&TurnAction::UseTool(ToolData::FlipDraftedDie {
            draft_idx: 0,
        }))
        .unwrap();
        assert_eq!(game.draft_pool[0].face, 5);
        assert_eq!(game.turn.locked_draft_idx, Some(0));

        // Drafting a different die must fail while locked to draft_idx 0.
        assert!(
            game.take_turn(&TurnAction::DraftDie {
                draft_idx: 1,
                coords: (0, 0),
                face: None,
            })
            .is_err()
        );

        // Drafting the locked die succeeds and ends the turn.
        game.take_turn(&TurnAction::DraftDie {
            draft_idx: 0,
            coords: (0, 0),
            face: None,
        })
        .unwrap();
        assert_eq!(
            game.players[p].board[0][0].die,
            Some(Dice {
                color: Color::Red,
                face: 5,
            })
        );
        assert_ne!(game.curr_player_idx, p);
        assert_eq!(game.turn.locked_draft_idx, None);
    }

    #[test]
    fn test_swap_with_bag_empty_bag_and_wildcard_cleanup() {
        let mut game = started_game(2);
        game.tools = [
            Tool {
                tool_type: ToolType::SwapDraftedDieWithBag,
                cost: 1,
            },
            Tool {
                tool_type: ToolType::FlipDraftedDie,
                cost: 1,
            },
            Tool {
                tool_type: ToolType::BumpDraftedDie,
                cost: 1,
            },
        ];
        game.dice_bag.clear();
        let orig_color = game.draft_pool[0].color;
        let p = game.curr_player_idx;
        game.players[p].tokens = 5;

        // Empty bag pushes the die back and draws it with wildcard face 0.
        game.take_turn(&TurnAction::UseTool(ToolData::SwapDraftedDieWithBag {
            draft_idx: 0,
        }))
        .unwrap();
        assert_eq!(game.draft_pool[0].color, orig_color);
        assert_eq!(game.draft_pool[0].face, 0);
        assert_eq!(game.turn.locked_draft_idx, Some(0));

        // Passing rolls the leftover wildcard die so face == 0 never leaks.
        game.take_turn(&TurnAction::Pass).unwrap();
        assert!((1..=6).contains(&game.draft_pool[0].face));

        // Defensive check: Flip/Bump reject a wildcard die.
        game.draft_pool[0].face = 0;
        let p2 = game.curr_player_idx;
        game.players[p2].tokens = 5;
        assert!(
            game.take_turn(&TurnAction::UseTool(ToolData::FlipDraftedDie {
                draft_idx: 0,
            }))
            .is_err()
        );
        assert!(
            game.take_turn(&TurnAction::UseTool(ToolData::BumpDraftedDie {
                draft_idx: 0,
                is_increment: true,
            }))
            .is_err()
        );
    }

    #[test]
    fn test_place_ignoring_adjacency_first_die_edge() {
        let mut player = Player {
            tokens: 5,
            board: blank_board(),
            secret: Color::Red,
            templates: Vec::new(),
            skip_second_draft: false,
        };
        let rules = PlacementRules {
            ignore_adjacency: true,
            ..Default::default()
        };
        let die = Dice {
            color: Color::Red,
            face: 3,
        };
        // First die must still be on the edge even with PlaceIgnoringAdjacency.
        assert!(player.can_place_die((1, 1), die, rules).is_err());
        assert!(player.can_place_die((0, 0), die, rules).is_ok());

        // Once a die is on the board, non-adjacent placement is allowed.
        player.place_die((0, 0), die, rules).unwrap();
        assert!(player.can_place_die((3, 4), die, rules).is_ok());
        assert!(
            player
                .can_place_die((3, 4), die, PlacementRules::default())
                .is_err()
        );
    }

    #[test]
    fn test_move_die_ignoring_color_and_value() {
        let mut game = started_game(2);
        game.tools = [
            Tool {
                tool_type: ToolType::MoveDieIgnoringColor,
                cost: 1,
            },
            Tool {
                tool_type: ToolType::MoveDieIgnoringValue,
                cost: 1,
            },
            Tool {
                tool_type: ToolType::FlipDraftedDie,
                cost: 1,
            },
        ];
        let p = game.curr_player_idx;
        let mut board = blank_board();
        board[0][0].die = Some(Dice {
            color: Color::Red,
            face: 3,
        });
        board[0][1].slot = Slot::Color(Color::Blue);
        board[1][0].slot = Slot::Face(6);
        board[0][2].die = Some(Dice {
            color: Color::Red,
            face: 5,
        });
        game.players[p].board = board;
        game.players[p].tokens = 5;

        // Moving Red 3 to (0, 1) ignores Blue slot, BUT fails orthogonal Red neighbor at (0, 2)!
        assert!(
            game.take_turn(&TurnAction::UseTool(
                ToolData::MoveDieIgnoringColor(BoardMove {
                    from: (0, 0),
                    to: (0, 1),
                })
            ))
            .is_err()
        );

        // Change (0, 2) to Yellow 5 -> now moving Red 3 to Blue slot (0, 1) succeeds!
        game.players[p].board[0][2].die = Some(Dice {
            color: Color::Yellow,
            face: 5,
        });
        game.take_turn(&TurnAction::UseTool(ToolData::MoveDieIgnoringColor(
            BoardMove {
                from: (0, 0),
                to: (0, 1),
            },
        )))
        .unwrap();
        assert_eq!(game.players[p].board[0][0].die, None);
        assert_eq!(
            game.players[p].board[0][1].die,
            Some(Dice {
                color: Color::Red,
                face: 3,
            })
        );

        // On next turn, test MoveDieIgnoringValue into Face(6) slot at (1, 0).
        game.take_turn(&TurnAction::Pass).unwrap();
        let p2 = game.curr_player_idx;
        game.players[p2].board = blank_board();
        game.players[p2].board[0][0].die = Some(Dice {
            color: Color::Green,
            face: 2,
        });
        game.players[p2].board[0][1].slot = Slot::Face(6);
        game.players[p2].tokens = 5;
        // Single die moved to edge slot ignoring value 6 succeeds; moving to interior fails edge check.
        assert!(
            game.take_turn(&TurnAction::UseTool(
                ToolData::MoveDieIgnoringValue(BoardMove {
                    from: (0, 0),
                    to: (1, 1),
                })
            ))
            .is_err()
        );
        game.take_turn(&TurnAction::UseTool(ToolData::MoveDieIgnoringValue(
            BoardMove {
                from: (0, 0),
                to: (0, 1),
            },
        )))
        .unwrap();
        assert_eq!(
            game.players[p2].board[0][1].die,
            Some(Dice {
                color: Color::Green,
                face: 2,
            })
        );
    }

    #[test]
    fn test_move_exactly_two_dice() {
        let mut game = started_game(2);
        game.tools[0] = Tool {
            tool_type: ToolType::MoveExactlyTwoDice,
            cost: 1,
        };
        let p = game.curr_player_idx;
        let mut board = blank_board();
        let r1 = Dice {
            color: Color::Red,
            face: 1,
        };
        let b2 = Dice {
            color: Color::Blue,
            face: 2,
        };
        let g3 = Dice {
            color: Color::Green,
            face: 3,
        };
        board[0][0].die = Some(r1);
        board[0][1].die = Some(b2);
        board[1][0].die = Some(g3);
        game.players[p].board = board;
        game.players[p].tokens = 5;

        // Moving the same die twice must fail and leave board unchanged.
        assert!(
            game.take_turn(&TurnAction::UseTool(ToolData::MoveExactlyTwoDice(
                [
                    BoardMove {
                        from: (0, 1),
                        to: (1, 1),
                    },
                    BoardMove {
                        from: (1, 1),
                        to: (2, 1),
                    },
                ]
            )))
            .is_err()
        );
        assert_eq!(game.players[p].board[0][1].die, Some(b2));
        assert_eq!(game.players[p].board[1][1].die, None);

        // Sequential move: move (0, 1) -> (1, 1), then move (1, 0) into vacated (0, 1).
        game.take_turn(&TurnAction::UseTool(ToolData::MoveExactlyTwoDice([
            BoardMove {
                from: (0, 1),
                to: (1, 1),
            },
            BoardMove {
                from: (1, 0),
                to: (0, 1),
            },
        ])))
        .unwrap();
        assert_eq!(game.players[p].board[1][1].die, Some(b2));
        assert_eq!(game.players[p].board[0][1].die, Some(g3));
        assert_eq!(game.players[p].board[1][0].die, None);
    }

    #[test]
    fn test_move_up_to_two_dice_matching_color() {
        let mut game = started_game(2);
        game.tools[0] = Tool {
            tool_type: ToolType::MoveUpToTwoDiceMatchingColor,
            cost: 1,
        };
        let p = game.curr_player_idx;
        let mut board = blank_board();
        let r1 = Dice {
            color: Color::Red,
            face: 1,
        };
        let r4 = Dice {
            color: Color::Red,
            face: 4,
        };
        let b2 = Dice {
            color: Color::Blue,
            face: 2,
        };
        board[0][0].die = Some(r1);
        board[0][1].die = Some(b2);
        board[1][1].die = Some(r4);
        game.players[p].board = board;
        game.players[p].tokens = 5;

        // Round 1: round track is empty -> must fail.
        assert!(
            game.take_turn(&TurnAction::UseTool(
                ToolData::MoveUpToTwoDiceMatchingColor {
                    first: BoardMove {
                        from: (0, 0),
                        to: (1, 0),
                    },
                    second: None,
                }
            ))
            .is_err()
        );

        // Put a Red die on the round track.
        game.round_track.push(vec![Dice {
            color: Color::Red,
            face: 6,
        }]);

        // Mismatched second die color (Blue) must fail atomically.
        assert!(
            game.take_turn(&TurnAction::UseTool(
                ToolData::MoveUpToTwoDiceMatchingColor {
                    first: BoardMove {
                        from: (0, 0),
                        to: (1, 0),
                    },
                    second: Some(BoardMove {
                        from: (0, 1),
                        to: (0, 2),
                    }),
                }
            ))
            .is_err()
        );
        assert_eq!(game.players[p].board[0][0].die, Some(r1));

        // Moving 2 Red dice succeeds!
        game.take_turn(&TurnAction::UseTool(
            ToolData::MoveUpToTwoDiceMatchingColor {
                first: BoardMove {
                    from: (1, 1),
                    to: (1, 2),
                },
                second: Some(BoardMove {
                    from: (0, 0),
                    to: (1, 0),
                }),
            },
        ))
        .unwrap();
        assert_eq!(game.players[p].board[1][2].die, Some(r4));
        assert_eq!(game.players[p].board[1][0].die, Some(r1));

        // Moving just 1 Red die (second: None) also succeeds on next player's turn.
        game.take_turn(&TurnAction::Pass).unwrap();
        let p2 = game.curr_player_idx;
        game.players[p2].board = blank_board();
        game.players[p2].board[0][0].die = Some(r1);
        game.players[p2].tokens = 5;
        game.take_turn(&TurnAction::UseTool(
            ToolData::MoveUpToTwoDiceMatchingColor {
                first: BoardMove {
                    from: (0, 0),
                    to: (0, 4),
                },
                second: None,
            },
        ))
        .unwrap();
        assert_eq!(game.players[p2].board[0][4].die, Some(r1));
    }

    #[test]
    fn test_draft_two_dice_and_skip_second_draft() {
        let mut game = started_game(2);
        game.tools[0] = Tool {
            tool_type: ToolType::DraftTwoDice,
            cost: 1,
        };
        let p0 = game.start_player_idx;
        let p1 = game.next_idx(p0);
        for player in &mut game.players {
            player.board = blank_board();
            player.tokens = 5;
        }
        game.draft_pool = vec![
            Dice {
                color: Color::Red,
                face: 1,
            },
            Dice {
                color: Color::Blue,
                face: 2,
            },
            Dice {
                color: Color::Green,
                face: 3,
            },
            Dice {
                color: Color::Yellow,
                face: 4,
            },
            Dice {
                color: Color::Purple,
                face: 5,
            },
        ];

        // P0 activates DraftTwoDice and drafts two dice in FirstDraft.
        assert_eq!(game.curr_player_idx, p0);
        game.take_turn(&TurnAction::UseTool(ToolData::DraftTwoDice))
            .unwrap();
        assert_eq!(game.turn.drafts_remaining, 2);

        game.take_turn(&TurnAction::DraftDie {
            draft_idx: 0,
            coords: (0, 0),
            face: None,
        })
        .unwrap();
        // Still P0's turn for their second draft!
        assert_eq!(game.curr_player_idx, p0);
        assert_eq!(game.turn.drafts_remaining, 1);

        game.take_turn(&TurnAction::DraftDie {
            draft_idx: 0,
            coords: (0, 1),
            face: None,
        })
        .unwrap();
        // Now P1's FirstDraft turn.
        assert_eq!(game.curr_player_idx, p1);
        assert_eq!(game.phase, TurnPhase::FirstDraft);

        // P1 also uses DraftTwoDice! Both players now skip SecondDraft -> round ends immediately!
        game.take_turn(&TurnAction::UseTool(ToolData::DraftTwoDice))
            .unwrap();
        game.take_turn(&TurnAction::DraftDie {
            draft_idx: 0,
            coords: (0, 0),
            face: None,
        })
        .unwrap();
        game.take_turn(&TurnAction::DraftDie {
            draft_idx: 0,
            coords: (0, 1),
            face: None,
        })
        .unwrap();

        // Round 1 ended immediately and Round 2 started with P1 as start player.
        assert_eq!(game.round_track.len(), 1);
        assert_eq!(game.round_track[0].len(), 1);
        assert_eq!(game.phase, TurnPhase::FirstDraft);
        assert_eq!(game.start_player_idx, p1);
        assert_eq!(game.curr_player_idx, p1);
        assert!(!game.players[p0].skip_second_draft);
        assert!(!game.players[p1].skip_second_draft);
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
        for player in &mut game.players {
            player.board = blank_board();
            player.tokens = 0;
            player.secret = Color::Red;
        }
        game.start_player_idx = 1;

        // 1. All tied -> reverse final-round order wins (player 2).
        assert_eq!(game.winner_idx(), Some(2));

        // 2. Same total, more unused tokens beats reverse order.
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
        game.players[0].tokens = 4;
        game.players[1].board[0][0] = BoardCell::with_die(Dice {
            color: Color::Red,
            face: 3,
        });
        assert_eq!(game.winner_idx(), Some(1));
    }

    #[test]
    fn test_turn_action_json_roundtrip() {
        let actions = [
            TurnAction::SelectTemplate(2),
            TurnAction::DraftDie {
                draft_idx: 1,
                coords: (2, 3),
                face: None,
            },
            TurnAction::DraftDie {
                draft_idx: 0,
                coords: (0, 0),
                face: Some(4),
            },
            TurnAction::UseTool(ToolData::MoveUpToTwoDiceMatchingColor {
                first: BoardMove {
                    from: (0, 0),
                    to: (0, 1),
                },
                second: None,
            }),
            TurnAction::Pass,
        ];
        for action in actions {
            let json = serde_json::to_string(&action).unwrap();
            let parsed: TurnAction = serde_json::from_str(&json).unwrap();
            assert_eq!(parsed, action, "roundtrip failed for {json}");
        }
    }
}
