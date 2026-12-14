mod eval;

use crate::color::{ALL_COLORS, Color, Dice};
use crate::constants::{BOARD_COLS, BOARD_ROWS, NUM_OBJECTIVES};
use crate::game::{
    Board, GameState, PlacementRules, apply_board_move, can_place_on_board,
};
use crate::objective::Objective;
use crate::tool::{BoardMove, ToolData, ToolType};
use crate::turn::{TurnAction, TurnPhase};
use blau_api::AiLevel;
use rand::rngs::StdRng;
use rand::seq::IndexedRandom;
use rand::{Rng, SeedableRng};

pub trait Agent {
    fn choose_action(&self, game: &GameState) -> TurnAction;
}

const NUM_AGENT_TIERS: usize = 4;

pub fn create_agent(level: AiLevel) -> Box<dyn Agent + Send> {
    create_agent_by_index(level.to_index(NUM_AGENT_TIERS))
}

pub fn create_agent_by_index(difficulty: usize) -> Box<dyn Agent + Send> {
    match difficulty {
        0 => Box::<RandomAgent>::default(),
        1 => Box::<GreedyAgent>::default(),
        2 => Box::<HeuristicAgent>::default(),
        _ => Box::<RolloutAgent>::default(),
    }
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

#[derive(Default)]
struct GreedyAgent;
impl Agent for GreedyAgent {
    fn choose_action(&self, game: &GameState) -> TurnAction {
        match game.phase {
            TurnPhase::SelectTemplate => {
                let templates = &game.current_player().templates;
                let idx = templates
                    .iter()
                    .enumerate()
                    .max_by_key(|(_, t)| t.value)
                    .map(|(i, _)| i)
                    .unwrap_or(0);
                TurnAction::SelectTemplate(idx)
            }
            TurnPhase::FirstDraft | TurnPhase::SecondDraft => {
                let player = game.current_player();
                let mut best_action = None;
                let mut best_score = i32::MIN;
                let rules = game.placement_rules();
                for (draft_idx, die, face) in unique_draft_options(game) {
                    for row in 0..BOARD_ROWS {
                        for col in 0..BOARD_COLS {
                            if can_place_on_board(
                                player.board(),
                                (row, col),
                                die,
                                rules,
                            )
                            .is_ok()
                            {
                                let mut board = *player.board();
                                board[row][col].die = Some(die);
                                let score = exact_board_score(
                                    &board,
                                    player.tokens(),
                                    player.secret(),
                                    &game.objectives,
                                );
                                if score > best_score {
                                    best_score = score;
                                    best_action = Some(TurnAction::DraftDie {
                                        draft_idx,
                                        coords: (row, col),
                                        face,
                                    });
                                }
                            }
                        }
                    }
                }
                if let Some(action) = best_action {
                    action
                } else {
                    let mut rng = rand::rng();
                    all_valid_tools(game)
                        .choose(&mut rng)
                        .copied()
                        .unwrap_or(TurnAction::Pass)
                }
            }
            TurnPhase::GameOver => TurnAction::Pass,
        }
    }
}

#[derive(Default)]
struct HeuristicAgent;
impl Agent for HeuristicAgent {
    fn choose_action(&self, game: &GameState) -> TurnAction {
        match game.phase {
            TurnPhase::SelectTemplate => choose_best_template(game),
            TurnPhase::FirstDraft | TurnPhase::SecondDraft => {
                choose_heuristic_action(game)
            }
            TurnPhase::GameOver => TurnAction::Pass,
        }
    }
}

#[derive(Default)]
struct RolloutAgent;
impl Agent for RolloutAgent {
    fn choose_action(&self, game: &GameState) -> TurnAction {
        match game.phase {
            TurnPhase::SelectTemplate => choose_rollout_template(game),
            TurnPhase::FirstDraft | TurnPhase::SecondDraft => {
                choose_rollout_action(game)
            }
            TurnPhase::GameOver => TurnAction::Pass,
        }
    }
}

fn exact_board_score(
    board: &Board,
    tokens: u8,
    secret: Color,
    objectives: &[Objective; NUM_OBJECTIVES],
) -> i32 {
    let mut score: i32 = objectives.iter().map(|o| o.score(board)).sum();
    for cell in board.iter().flatten() {
        match cell.die {
            Some(die) if die.color == secret => score += die.face as i32,
            Some(_) => {}
            None => score -= 1,
        }
    }
    score + tokens as i32
}

fn choose_best_template(game: &GameState) -> TurnAction {
    let player = game.current_player();
    let idx = player
        .templates
        .iter()
        .enumerate()
        .max_by(|(_, a), (_, b)| {
            let sa = eval::eval_template(a, player.secret(), &game.objectives);
            let sb = eval::eval_template(b, player.secret(), &game.objectives);
            sa.total_cmp(&sb)
        })
        .map(|(i, _)| i)
        .unwrap_or(0);
    TurnAction::SelectTemplate(idx)
}

/// Yields unique `(draft_idx, die, face_override)` choices from the draft pool,
/// respecting `locked_draft_idx` and deduplicating identical `(color, face)` dice.
fn unique_draft_options(game: &GameState) -> Vec<(usize, Dice, Option<u8>)> {
    let mut options = Vec::new();
    let mut seen_normal = [false; 30]; // 5 colors * 6 faces
    let mut seen_wild = [false; 5];

    let indices = match game.turn.locked_draft_idx {
        Some(idx) => idx..idx + 1,
        None => 0..game.draft_pool.len(),
    };
    for draft_idx in indices {
        let Some(&die) = game.draft_pool.get(draft_idx) else {
            continue;
        };
        if die.face == 0 {
            let ci = die.color as usize;
            if seen_wild[ci] {
                continue;
            }
            seen_wild[ci] = true;
            for face in 1..=6 {
                options.push((
                    draft_idx,
                    Dice {
                        color: die.color,
                        face,
                    },
                    Some(face),
                ));
            }
        } else if (1..=6).contains(&die.face) {
            let key = die.color as usize * 6 + (die.face - 1) as usize;
            if seen_normal[key] {
                continue;
            }
            seen_normal[key] = true;
            options.push((draft_idx, die, None));
        }
    }
    options
}

fn best_placement_for_die(
    board: &Board,
    tokens: u8,
    secret: Option<Color>,
    objectives: &[Objective; NUM_OBJECTIVES],
    rounds_completed: usize,
    die: Dice,
    rules: PlacementRules,
) -> Option<((usize, usize), f64)> {
    let mut best: Option<((usize, usize), f64)> = None;
    for r in 0..BOARD_ROWS {
        for c in 0..BOARD_COLS {
            if can_place_on_board(board, (r, c), die, rules).is_ok() {
                let mut next = *board;
                next[r][c].die = Some(die);
                let val = eval::eval_board(
                    &next,
                    tokens,
                    secret,
                    objectives,
                    rounds_completed,
                    false,
                );
                if best.is_none_or(|(_, bv)| val > bv) {
                    best = Some(((r, c), val));
                }
            }
        }
    }
    best
}

fn best_draft_on_board(
    board: &Board,
    tokens: u8,
    secret: Option<Color>,
    game: &GameState,
    rules: PlacementRules,
) -> Option<(TurnAction, f64)> {
    let rounds_completed = game.round_track.len();
    let mut best: Option<(TurnAction, f64)> = None;
    for (draft_idx, die, face) in unique_draft_options(game) {
        if let Some((coords, val)) = best_placement_for_die(
            board,
            tokens,
            secret,
            &game.objectives,
            rounds_completed,
            die,
            rules,
        ) && best.is_none_or(|(_, bv)| val > bv)
        {
            best = Some((
                TurnAction::DraftDie {
                    draft_idx,
                    coords,
                    face,
                },
                val,
            ));
        }
    }
    best
}

fn scored_direct_drafts(
    game: &GameState,
    known_secret: bool,
) -> Vec<(TurnAction, f64)> {
    let player = game.current_player();
    let secret = if known_secret {
        Some(player.secret())
    } else {
        None
    };
    let rules = game.placement_rules();
    let rounds_completed = game.round_track.len();
    let mut scored = Vec::new();
    for (draft_idx, die, face) in unique_draft_options(game) {
        for r in 0..BOARD_ROWS {
            for c in 0..BOARD_COLS {
                if can_place_on_board(player.board(), (r, c), die, rules)
                    .is_ok()
                {
                    let mut next = *player.board();
                    next[r][c].die = Some(die);
                    let val = eval::eval_board(
                        &next,
                        player.tokens(),
                        secret,
                        &game.objectives,
                        rounds_completed,
                        false,
                    );
                    scored.push((
                        TurnAction::DraftDie {
                            draft_idx,
                            coords: (r, c),
                            face,
                        },
                        val,
                    ));
                }
            }
        }
    }
    scored
}

fn best_tool_candidates(game: &GameState) -> Vec<(TurnAction, f64)> {
    let mut candidates = Vec::new();
    if game.turn.used_tool {
        return candidates;
    }
    let player = game.current_player();
    let secret = Some(player.secret());
    let rounds_completed = game.round_track.len();
    let default_rules = PlacementRules::default();

    for tool in &game.tools {
        if game.can_use_tool(tool).is_err() {
            continue;
        }
        let rem_tokens = player.tokens() - tool.cost;
        let pass_val = eval::eval_board(
            player.board(),
            rem_tokens,
            secret,
            &game.objectives,
            rounds_completed,
            false,
        );

        match tool.tool_type {
            ToolType::FlipDraftedDie => {
                let mut seen = [false; 30];
                let mut best: Option<(TurnAction, f64)> = None;
                for (draft_idx, &die) in game.draft_pool.iter().enumerate() {
                    if !(1..=6).contains(&die.face) {
                        continue;
                    }
                    let key = die.color as usize * 6 + (die.face - 1) as usize;
                    if seen[key] {
                        continue;
                    }
                    seen[key] = true;
                    let mut flipped = die;
                    flipped.flip();
                    if let Some((_, val)) = best_placement_for_die(
                        player.board(),
                        rem_tokens,
                        secret,
                        &game.objectives,
                        rounds_completed,
                        flipped,
                        default_rules,
                    ) && best.is_none_or(|(_, bv)| val > bv)
                    {
                        best = Some((
                            TurnAction::UseTool(ToolData::FlipDraftedDie {
                                draft_idx,
                            }),
                            val,
                        ));
                    }
                }
                if let Some(c) = best {
                    candidates.push(c);
                }
            }
            ToolType::BumpDraftedDie => {
                let mut seen = [false; 30];
                let mut best: Option<(TurnAction, f64)> = None;
                for (draft_idx, &die) in game.draft_pool.iter().enumerate() {
                    if !(1..=6).contains(&die.face) {
                        continue;
                    }
                    let key = die.color as usize * 6 + (die.face - 1) as usize;
                    if seen[key] {
                        continue;
                    }
                    seen[key] = true;
                    for is_increment in [true, false] {
                        if (is_increment && die.face >= 6)
                            || (!is_increment && die.face <= 1)
                        {
                            continue;
                        }
                        let mut bumped = die;
                        if is_increment {
                            bumped.increment();
                        } else {
                            bumped.decrement();
                        }
                        if let Some((_, val)) = best_placement_for_die(
                            player.board(),
                            rem_tokens,
                            secret,
                            &game.objectives,
                            rounds_completed,
                            bumped,
                            default_rules,
                        ) && best.is_none_or(|(_, bv)| val > bv)
                        {
                            best = Some((
                                TurnAction::UseTool(ToolData::BumpDraftedDie {
                                    draft_idx,
                                    is_increment,
                                }),
                                val,
                            ));
                        }
                    }
                }
                if let Some(c) = best {
                    candidates.push(c);
                }
            }
            ToolType::SwapDraftedDieWithRoundTrack => {
                if game.draft_pool.is_empty() || game.round_track.is_empty() {
                    continue;
                }
                // Swap out the pool die least valuable to us.
                let worst_draft_idx = worst_pool_die_idx(
                    game,
                    player.board(),
                    player.tokens(),
                    secret,
                    rounds_completed,
                );

                let mut seen = [false; 30];
                let mut best: Option<(TurnAction, f64)> = None;
                for (r_idx, round_dice) in game.round_track.iter().enumerate() {
                    for (d_idx, &die) in round_dice.iter().enumerate() {
                        if !(1..=6).contains(&die.face) {
                            continue;
                        }
                        let key =
                            die.color as usize * 6 + (die.face - 1) as usize;
                        if seen[key] {
                            continue;
                        }
                        seen[key] = true;
                        if let Some((_, val)) = best_placement_for_die(
                            player.board(),
                            rem_tokens,
                            secret,
                            &game.objectives,
                            rounds_completed,
                            die,
                            default_rules,
                        ) && best.is_none_or(|(_, bv)| val > bv)
                        {
                            best = Some((
                                TurnAction::UseTool(
                                    ToolData::SwapDraftedDieWithRoundTrack {
                                        draft_idx: worst_draft_idx,
                                        round_idx: (r_idx, d_idx),
                                    },
                                ),
                                val,
                            ));
                        }
                    }
                }
                if let Some(c) = best {
                    candidates.push(c);
                }
            }
            ToolType::PlaceIgnoringAdjacency => {
                let rules = PlacementRules {
                    ignore_adjacency: true,
                    ..Default::default()
                };
                if let Some((_, val)) = best_draft_on_board(
                    player.board(),
                    rem_tokens,
                    secret,
                    game,
                    rules,
                ) {
                    candidates.push((
                        TurnAction::UseTool(ToolData::PlaceIgnoringAdjacency),
                        val,
                    ));
                }
            }
            ToolType::RerollDraftedDie => {
                // Exact expected value over faces 1..=6 for each distinct color in pool.
                let mut seen_color = [false; 5];
                let mut best: Option<(TurnAction, f64)> = None;
                for (draft_idx, &die) in game.draft_pool.iter().enumerate() {
                    if seen_color[die.color as usize] {
                        continue;
                    }
                    seen_color[die.color as usize] = true;
                    let mut ev = 0.0;
                    for face in 1..=6 {
                        let v = best_placement_for_die(
                            player.board(),
                            rem_tokens,
                            secret,
                            &game.objectives,
                            rounds_completed,
                            Dice {
                                color: die.color,
                                face,
                            },
                            default_rules,
                        )
                        .map_or(pass_val, |(_, v)| v.max(pass_val));
                        ev += v;
                    }
                    ev /= 6.0;
                    if best.is_none_or(|(_, bv)| ev > bv) {
                        best = Some((
                            TurnAction::UseTool(ToolData::RerollDraftedDie {
                                draft_idx,
                            }),
                            ev,
                        ));
                    }
                }
                if let Some(c) = best {
                    candidates.push(c);
                }
            }
            ToolType::SwapDraftedDieWithBag => {
                if game.draft_pool.is_empty() {
                    continue;
                }
                let worst_draft_idx = worst_pool_die_idx(
                    game,
                    player.board(),
                    player.tokens(),
                    secret,
                    rounds_completed,
                );
                // Exact expected value over the 5 colors, choosing the best face 1..=6 per color.
                let mut ev = 0.0;
                for color in ALL_COLORS {
                    let mut best_for_color = pass_val;
                    for face in 1..=6 {
                        if let Some((_, v)) = best_placement_for_die(
                            player.board(),
                            rem_tokens,
                            secret,
                            &game.objectives,
                            rounds_completed,
                            Dice { color, face },
                            default_rules,
                        ) && v > best_for_color
                        {
                            best_for_color = v;
                        }
                    }
                    ev += best_for_color;
                }
                ev /= ALL_COLORS.len() as f64;
                candidates.push((
                    TurnAction::UseTool(ToolData::SwapDraftedDieWithBag {
                        draft_idx: worst_draft_idx,
                    }),
                    ev,
                ));
            }
            ToolType::RerollAllDiceInPool => {
                if game.draft_pool.is_empty() {
                    continue;
                }
                let mut rng = rand::rng();
                let samples = 6;
                let mut ev = 0.0;
                for _ in 0..samples {
                    let mut sample_best = pass_val;
                    for die in &game.draft_pool {
                        let rolled = Dice::roll(die.color, &mut rng);
                        if let Some((_, v)) = best_placement_for_die(
                            player.board(),
                            rem_tokens,
                            secret,
                            &game.objectives,
                            rounds_completed,
                            rolled,
                            default_rules,
                        ) && v > sample_best
                        {
                            sample_best = v;
                        }
                    }
                    ev += sample_best;
                }
                ev /= samples as f64;
                candidates.push((
                    TurnAction::UseTool(ToolData::RerollAllDiceInPool),
                    ev,
                ));
            }
            ToolType::MoveDieIgnoringColor | ToolType::MoveDieIgnoringValue => {
                let ignore_color =
                    tool.tool_type == ToolType::MoveDieIgnoringColor;
                let move_rules = PlacementRules {
                    ignore_color_slot: ignore_color,
                    ignore_face_slot: !ignore_color,
                    ignore_adjacency: false,
                };
                let mut scored_moves: Vec<(BoardMove, Board, f64)> = player
                    .valid_moves(move_rules)
                    .into_iter()
                    .map(|mv| {
                        let mut b = *player.board();
                        apply_board_move(&mut b, mv, move_rules).unwrap();
                        let v = eval::eval_board(
                            &b,
                            rem_tokens,
                            secret,
                            &game.objectives,
                            rounds_completed,
                            false,
                        );
                        (mv, b, v)
                    })
                    .collect();
                scored_moves.sort_by(|a, b| b.2.total_cmp(&a.2));
                scored_moves.truncate(12);
                let mut best: Option<(TurnAction, f64)> = None;
                for (mv, board, base_v) in scored_moves {
                    let v = best_draft_on_board(
                        &board,
                        rem_tokens,
                        secret,
                        game,
                        default_rules,
                    )
                    .map_or(base_v, |(_, dv)| dv.max(base_v));
                    if best.is_none_or(|(_, bv)| v > bv) {
                        let data = if ignore_color {
                            ToolData::MoveDieIgnoringColor(mv)
                        } else {
                            ToolData::MoveDieIgnoringValue(mv)
                        };
                        best = Some((TurnAction::UseTool(data), v));
                    }
                }
                if let Some(c) = best {
                    candidates.push(c);
                }
            }
            ToolType::MoveExactlyTwoDice => {
                let mut first_moves: Vec<(BoardMove, Board, f64)> = player
                    .valid_moves(default_rules)
                    .into_iter()
                    .map(|mv| {
                        let mut b = *player.board();
                        apply_board_move(&mut b, mv, default_rules).unwrap();
                        let v = eval::eval_board(
                            &b,
                            rem_tokens,
                            secret,
                            &game.objectives,
                            rounds_completed,
                            false,
                        );
                        (mv, b, v)
                    })
                    .collect();
                first_moves.sort_by(|a, b| b.2.total_cmp(&a.2));
                first_moves.truncate(10);

                let mut second_boards: Vec<([BoardMove; 2], Board, f64)> =
                    Vec::new();
                for (m1, b1, _) in first_moves {
                    for fr in 0..BOARD_ROWS {
                        for fc in 0..BOARD_COLS {
                            let from = (fr, fc);
                            if from == m1.to {
                                continue;
                            }
                            let Some(die) = b1[fr][fc].die else {
                                continue;
                            };
                            let mut b_without = b1;
                            b_without[fr][fc].die = None;
                            for tr in 0..BOARD_ROWS {
                                for tc in 0..BOARD_COLS {
                                    let to = (tr, tc);
                                    if to == from
                                        || can_place_on_board(
                                            &b_without,
                                            to,
                                            die,
                                            default_rules,
                                        )
                                        .is_err()
                                    {
                                        continue;
                                    }
                                    let mut b2 = b_without;
                                    b2[tr][tc].die = Some(die);
                                    let v = eval::eval_board(
                                        &b2,
                                        rem_tokens,
                                        secret,
                                        &game.objectives,
                                        rounds_completed,
                                        false,
                                    );
                                    second_boards.push((
                                        [m1, BoardMove { from, to }],
                                        b2,
                                        v,
                                    ));
                                }
                            }
                        }
                    }
                }
                second_boards.sort_by(|a, b| b.2.total_cmp(&a.2));
                second_boards.truncate(8);

                let mut best: Option<(TurnAction, f64)> = None;
                for (moves, board, base_v) in second_boards {
                    let v = best_draft_on_board(
                        &board,
                        rem_tokens,
                        secret,
                        game,
                        default_rules,
                    )
                    .map_or(base_v, |(_, dv)| dv.max(base_v));
                    if best.is_none_or(|(_, bv)| v > bv) {
                        best = Some((
                            TurnAction::UseTool(ToolData::MoveExactlyTwoDice(
                                moves,
                            )),
                            v,
                        ));
                    }
                }
                if let Some(c) = best {
                    candidates.push(c);
                }
            }
            ToolType::MoveUpToTwoDiceMatchingColor => {
                let colors = game.round_track_colors();
                let mut scored: Vec<(
                    BoardMove,
                    Option<BoardMove>,
                    Board,
                    f64,
                )> = player
                    .valid_color_moves(colors)
                    .into_iter()
                    .map(|(first, second)| {
                        let mut b = *player.board();
                        apply_board_move(&mut b, first, default_rules).unwrap();
                        if let Some(s) = second {
                            apply_board_move(&mut b, s, default_rules).unwrap();
                        }
                        let v = eval::eval_board(
                            &b,
                            rem_tokens,
                            secret,
                            &game.objectives,
                            rounds_completed,
                            false,
                        );
                        (first, second, b, v)
                    })
                    .collect();
                scored.sort_by(|a, b| b.3.total_cmp(&a.3));
                scored.truncate(8);

                let mut best: Option<(TurnAction, f64)> = None;
                for (first, second, board, base_v) in scored {
                    let v = best_draft_on_board(
                        &board,
                        rem_tokens,
                        secret,
                        game,
                        default_rules,
                    )
                    .map_or(base_v, |(_, dv)| dv.max(base_v));
                    if best.is_none_or(|(_, bv)| v > bv) {
                        best = Some((
                            TurnAction::UseTool(
                                ToolData::MoveUpToTwoDiceMatchingColor {
                                    first,
                                    second,
                                },
                            ),
                            v,
                        ));
                    }
                }
                if let Some(c) = best {
                    candidates.push(c);
                }
            }
            ToolType::DraftTwoDice => {
                // Compare round-end value of DraftTwoDice vs normal play.
                let me = game.curr_player_idx;
                let mut sim_two = game.clone();
                if sim_two
                    .take_turn(&TurnAction::UseTool(ToolData::DraftTwoDice))
                    .is_ok()
                {
                    simulate_rest_of_round(&mut sim_two, me);
                    let two_val = eval::eval_player(&sim_two, me, true);

                    let mut sim_norm = game.clone();
                    let norm_action = best_draft_on_board(
                        player.board(),
                        player.tokens(),
                        secret,
                        game,
                        default_rules,
                    )
                    .map_or(TurnAction::Pass, |(a, _)| a);
                    if sim_norm.take_turn(&norm_action).is_ok() {
                        simulate_rest_of_round(&mut sim_norm, me);
                        let norm_val = eval::eval_player(&sim_norm, me, true);
                        // Convert delta into single-step scale relative to best direct draft.
                        let direct_val = best_draft_on_board(
                            player.board(),
                            player.tokens(),
                            secret,
                            game,
                            default_rules,
                        )
                        .map_or(pass_val, |(_, v)| v);
                        candidates.push((
                            TurnAction::UseTool(ToolData::DraftTwoDice),
                            direct_val + (two_val - norm_val),
                        ));
                    }
                }
            }
        }
    }
    candidates
}

fn choose_heuristic_action(game: &GameState) -> TurnAction {
    let player = game.current_player();
    let pass_val = eval::eval_board(
        player.board(),
        player.tokens(),
        Some(player.secret()),
        &game.objectives,
        game.round_track.len(),
        false,
    );

    let (mut best_action, mut best_val) = best_draft_on_board(
        player.board(),
        player.tokens(),
        Some(player.secret()),
        game,
        game.placement_rules(),
    )
    .unwrap_or((TurnAction::Pass, pass_val));

    // Only consider passing over a valid draft if passing somehow scores higher (rare, e.g. dead-cell avoidance).
    if pass_val > best_val + 0.5 {
        best_action = TurnAction::Pass;
        best_val = pass_val;
    }

    for (tool_action, tool_val) in best_tool_candidates(game) {
        if tool_val > best_val {
            best_val = tool_val;
            best_action = tool_action;
        }
    }
    best_action
}

fn worst_pool_die_idx(
    game: &GameState,
    board: &Board,
    tokens: u8,
    secret: Option<Color>,
    rounds_completed: usize,
) -> usize {
    let default_rules = PlacementRules::default();
    (0..game.draft_pool.len())
        .min_by(|&a, &b| {
            let va = best_placement_for_die(
                board,
                tokens,
                secret,
                &game.objectives,
                rounds_completed,
                game.draft_pool[a],
                default_rules,
            )
            .map_or(f64::NEG_INFINITY, |(_, v)| v);
            let vb = best_placement_for_die(
                board,
                tokens,
                secret,
                &game.objectives,
                rounds_completed,
                game.draft_pool[b],
                default_rules,
            )
            .map_or(f64::NEG_INFINITY, |(_, v)| v);
            va.total_cmp(&vb)
        })
        .unwrap_or(0)
}

fn simulate_rest_of_round(sim: &mut GameState, me: usize) {
    let start_rounds = sim.round_track.len();
    let mut safety = 32;
    while !sim.is_finished()
        && sim.round_track.len() == start_rounds
        && safety > 0
    {
        safety -= 1;
        let p = sim.curr_player_idx;
        let player = sim.current_player();
        let secret = if p == me { Some(player.secret()) } else { None };
        let action = best_draft_on_board(
            player.board(),
            player.tokens(),
            secret,
            sim,
            sim.placement_rules(),
        )
        .map_or(TurnAction::Pass, |(a, _)| a);
        if sim.take_turn(&action).is_err() {
            let _ = sim.take_turn(&TurnAction::Pass);
        }
    }
}

fn fast_rollout_tool(
    game: &GameState,
    pass_val: f64,
    best_draft_val: Option<f64>,
) -> Option<TurnAction> {
    if game.turn.used_tool {
        return None;
    }
    let player = game.current_player();
    if player.tokens() == 0 {
        return None;
    }
    let stuck = best_draft_val.is_none();
    let late = game.round_track.len() >= 7;
    if !stuck && !late {
        return None;
    }
    let secret = Some(player.secret());
    let rounds_completed = game.round_track.len();
    let default_rules = PlacementRules::default();
    let mut best_val = best_draft_val.unwrap_or(pass_val);
    let mut best_action = None;

    for tool in &game.tools {
        if game.can_use_tool(tool).is_err() {
            continue;
        }
        let rem_tokens = player.tokens() - tool.cost;
        match tool.tool_type {
            ToolType::PlaceIgnoringAdjacency => {
                let rules = PlacementRules {
                    ignore_adjacency: true,
                    ..Default::default()
                };
                if let Some((_, v)) = best_draft_on_board(
                    player.board(),
                    rem_tokens,
                    secret,
                    game,
                    rules,
                ) && v > best_val
                {
                    best_val = v;
                    best_action = Some(TurnAction::UseTool(
                        ToolData::PlaceIgnoringAdjacency,
                    ));
                }
            }
            ToolType::FlipDraftedDie => {
                let mut seen = [false; 30];
                for (draft_idx, &die) in game.draft_pool.iter().enumerate() {
                    if !(1..=6).contains(&die.face) {
                        continue;
                    }
                    let key = die.color as usize * 6 + (die.face - 1) as usize;
                    if seen[key] {
                        continue;
                    }
                    seen[key] = true;
                    let mut flipped = die;
                    flipped.flip();
                    if let Some((_, v)) = best_placement_for_die(
                        player.board(),
                        rem_tokens,
                        secret,
                        &game.objectives,
                        rounds_completed,
                        flipped,
                        default_rules,
                    ) && v > best_val
                    {
                        best_val = v;
                        best_action = Some(TurnAction::UseTool(
                            ToolData::FlipDraftedDie { draft_idx },
                        ));
                    }
                }
            }
            ToolType::BumpDraftedDie => {
                let mut seen = [false; 30];
                for (draft_idx, &die) in game.draft_pool.iter().enumerate() {
                    if !(1..=6).contains(&die.face) {
                        continue;
                    }
                    let key = die.color as usize * 6 + (die.face - 1) as usize;
                    if seen[key] {
                        continue;
                    }
                    seen[key] = true;
                    for is_increment in [true, false] {
                        if (is_increment && die.face >= 6)
                            || (!is_increment && die.face <= 1)
                        {
                            continue;
                        }
                        let mut bumped = die;
                        if is_increment {
                            bumped.increment();
                        } else {
                            bumped.decrement();
                        }
                        if let Some((_, v)) = best_placement_for_die(
                            player.board(),
                            rem_tokens,
                            secret,
                            &game.objectives,
                            rounds_completed,
                            bumped,
                            default_rules,
                        ) && v > best_val
                        {
                            best_val = v;
                            best_action = Some(TurnAction::UseTool(
                                ToolData::BumpDraftedDie {
                                    draft_idx,
                                    is_increment,
                                },
                            ));
                        }
                    }
                }
            }
            ToolType::SwapDraftedDieWithRoundTrack
                if !game.draft_pool.is_empty()
                    && !game.round_track.is_empty() =>
            {
                let mut seen = [false; 30];
                for (r_idx, round_dice) in game.round_track.iter().enumerate() {
                    for (d_idx, &die) in round_dice.iter().enumerate() {
                        if !(1..=6).contains(&die.face) {
                            continue;
                        }
                        let key =
                            die.color as usize * 6 + (die.face - 1) as usize;
                        if seen[key] {
                            continue;
                        }
                        seen[key] = true;
                        if let Some((_, v)) = best_placement_for_die(
                            player.board(),
                            rem_tokens,
                            secret,
                            &game.objectives,
                            rounds_completed,
                            die,
                            default_rules,
                        ) && v > best_val
                        {
                            best_val = v;
                            best_action = Some(TurnAction::UseTool(
                                ToolData::SwapDraftedDieWithRoundTrack {
                                    draft_idx: 0,
                                    round_idx: (r_idx, d_idx),
                                },
                            ));
                        }
                    }
                }
            }
            ToolType::SwapDraftedDieWithBag
                if stuck && !game.draft_pool.is_empty() =>
            {
                best_action.get_or_insert(TurnAction::UseTool(
                    ToolData::SwapDraftedDieWithBag { draft_idx: 0 },
                ));
            }
            ToolType::RerollDraftedDie
                if stuck && !game.draft_pool.is_empty() =>
            {
                best_action.get_or_insert(TurnAction::UseTool(
                    ToolData::RerollDraftedDie { draft_idx: 0 },
                ));
            }
            _ => {}
        }
    }
    best_action
}

fn fast_rollout_action(sim: &GameState) -> TurnAction {
    match sim.phase {
        TurnPhase::SelectTemplate => choose_best_template(sim),
        TurnPhase::FirstDraft | TurnPhase::SecondDraft => {
            let player = sim.current_player();
            let secret = Some(player.secret());
            let draft = best_draft_on_board(
                player.board(),
                player.tokens(),
                secret,
                sim,
                sim.placement_rules(),
            );
            let pass_val = eval::eval_board(
                player.board(),
                player.tokens(),
                secret,
                &sim.objectives,
                sim.round_track.len(),
                false,
            );
            if let Some(tool_act) =
                fast_rollout_tool(sim, pass_val, draft.map(|(_, v)| v))
            {
                return tool_act;
            }
            draft.map_or(TurnAction::Pass, |(a, _)| a)
        }
        TurnPhase::GameOver => TurnAction::Pass,
    }
}

fn rollout_utility(sim: &GameState, me: usize) -> f64 {
    let scores = sim.player_scores();
    let my_score = scores[me].total() as f64;
    let max_opp = scores
        .iter()
        .enumerate()
        .filter(|&(i, _)| i != me)
        .map(|(_, s)| s.total() as f64)
        .fold(f64::NEG_INFINITY, f64::max);
    let win_bonus = if sim.winner_idx() == Some(me) {
        6.0
    } else {
        0.0
    };
    if max_opp.is_finite() {
        my_score + 0.5 * (my_score - max_opp) + win_bonus
    } else {
        my_score
    }
}

fn rollout_from_world(
    world: &GameState,
    first_action: TurnAction,
    me: usize,
    world_seed: u64,
) -> Option<f64> {
    let mut sim = world.clone();
    let mut action_rng = StdRng::seed_from_u64(world_seed ^ 0xA5A5_A5A5_A5A5);
    sim.take_turn_with_rng(&first_action, &mut action_rng)
        .ok()?;

    let mut curr_round = sim.round_track.len();
    let mut round_rng = StdRng::seed_from_u64(
        world_seed ^ (curr_round as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15),
    );
    let mut safety = 200;
    while !sim.is_finished() && safety > 0 {
        safety -= 1;
        if sim.round_track.len() != curr_round {
            curr_round = sim.round_track.len();
            round_rng = StdRng::seed_from_u64(
                world_seed
                    ^ (curr_round as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15),
            );
        }
        let act = fast_rollout_action(&sim);
        if sim.take_turn_with_rng(&act, &mut round_rng).is_err() {
            let _ = sim.take_turn_with_rng(&TurnAction::Pass, &mut round_rng);
        }
    }
    Some(rollout_utility(&sim, me))
}

fn make_crn_worlds(
    game: &GameState,
    me: usize,
    count: usize,
    rng: &mut impl Rng,
) -> Vec<(GameState, u64)> {
    (0..count)
        .map(|_| {
            let seed: u64 = rng.random();
            let mut world = game.clone();
            let mut det_rng = StdRng::seed_from_u64(seed);
            world.determinize(me, &mut det_rng);
            (world, seed)
        })
        .collect()
}

fn choose_rollout_template(game: &GameState) -> TurnAction {
    let me = game.curr_player_idx;
    let n = game.current_player().templates.len();
    if n <= 1 {
        return TurnAction::SelectTemplate(0);
    }
    let mut rng = rand::rng();
    let worlds = make_crn_worlds(game, me, 8, &mut rng);
    let mut best_idx = 0;
    let mut best_sum = f64::NEG_INFINITY;
    for idx in 0..n {
        let act = TurnAction::SelectTemplate(idx);
        let mut sum = 0.0;
        for (world, seed) in &worlds {
            if let Some(u) = rollout_from_world(world, act, me, *seed) {
                sum += u;
            }
        }
        if sum > best_sum {
            best_sum = sum;
            best_idx = idx;
        }
    }
    TurnAction::SelectTemplate(best_idx)
}

fn select_diverse_drafts(
    game: &GameState,
    limit: usize,
) -> Vec<(TurnAction, f64)> {
    let mut all = scored_direct_drafts(game, true);
    all.sort_by(|a, b| b.1.total_cmp(&a.1));
    let mut selected = Vec::with_capacity(limit);
    let mut per_die_count = vec![0usize; game.draft_pool.len()];
    for &(action, val) in &all {
        if let TurnAction::DraftDie { draft_idx, .. } = action
            && per_die_count[draft_idx] < 2
        {
            per_die_count[draft_idx] += 1;
            selected.push((action, val));
        }
    }
    for &(action, val) in &all {
        if selected.len() >= limit {
            break;
        }
        if !selected.iter().any(|&(a, _)| a == action) {
            selected.push((action, val));
        }
    }
    selected.sort_by(|a, b| b.1.total_cmp(&a.1));
    selected.truncate(limit);
    selected
}

fn choose_rollout_action(game: &GameState) -> TurnAction {
    let me = game.curr_player_idx;

    let drafts = select_diverse_drafts(game, 8);
    let best_direct_1ply = drafts.first().map(|&(_, v)| v);
    let mut tools = best_tool_candidates(game);
    tools.sort_by(|a, b| b.1.total_cmp(&a.1));

    let player = game.current_player();
    let pass_1ply = eval::eval_board(
        player.board(),
        player.tokens(),
        Some(player.secret()),
        &game.objectives,
        game.round_track.len(),
        false,
    );

    let mut candidates: Vec<TurnAction> =
        drafts.into_iter().map(|(a, _)| a).collect();
    if candidates.is_empty()
        || best_direct_1ply.is_none_or(|v| pass_1ply > v - 0.5)
    {
        candidates.push(TurnAction::Pass);
    }
    for (tool_act, _) in tools {
        candidates.push(tool_act);
    }
    if candidates.len() <= 1 {
        return candidates.first().copied().unwrap_or(TurnAction::Pass);
    }

    let mut rng = rand::rng();
    // Stage 1: evaluate all candidates on 4 paired CRN worlds.
    let stage1_worlds = make_crn_worlds(game, me, 4, &mut rng);
    let mut scored: Vec<(TurnAction, f64)> = candidates
        .into_iter()
        .filter_map(|act| {
            let mut sum = 0.0;
            let mut ok = 0;
            for (world, seed) in &stage1_worlds {
                if let Some(u) = rollout_from_world(world, act, me, *seed) {
                    sum += u;
                    ok += 1;
                }
            }
            (ok > 0).then_some((act, sum))
        })
        .collect();

    if scored.is_empty() {
        return TurnAction::Pass;
    }
    scored.sort_by(|a, b| b.1.total_cmp(&a.1));
    scored.truncate(3);

    // Stage 2: refine top 3 contenders on 8 more paired CRN worlds (12 total).
    if scored.len() > 1 {
        let stage2_worlds = make_crn_worlds(game, me, 8, &mut rng);
        for (act, sum) in &mut scored {
            for (world, seed) in &stage2_worlds {
                if let Some(u) = rollout_from_world(world, *act, me, *seed) {
                    *sum += u;
                }
            }
        }
        scored.sort_by(|a, b| b.1.total_cmp(&a.1));
    }

    scored[0].0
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

    fn play_full_game(
        levels: &[usize],
    ) -> Result<GameState, Box<dyn std::error::Error + Send + Sync>> {
        let mut game = GameState::init(levels.len())?;
        let agents: Vec<_> = levels
            .iter()
            .map(|&lvl| create_agent_by_index(lvl))
            .collect();
        while !game.is_finished() {
            let mut view = game.clone();
            view.redact_secrets(game.curr_player_idx);
            let action = agents[game.curr_player_idx].choose_action(&view);
            game.take_turn(&action)?;
        }
        Ok(game)
    }

    #[test]
    fn test_all_agent_tiers_complete_games() {
        for tier in 0..NUM_AGENT_TIERS {
            let game = play_full_game(&[tier, tier]).unwrap();
            assert!(game.is_finished());
            assert_eq!(game.player_scores().len(), 2);
        }
        // Mixed 4-player game with all tiers at once.
        let game = play_full_game(&[0, 1, 2, 3]).unwrap();
        assert!(game.is_finished());
        assert_eq!(game.player_scores().len(), 4);
    }

    #[test]
    fn test_eval_penalizes_dead_cells() {
        use crate::board::BoardCell;
        use crate::template::Slot;

        let mut base = [[BoardCell::default(); BOARD_COLS]; BOARD_ROWS];
        base[0][1].slot = Slot::Color(Color::Red);
        let objectives = [
            Objective::ColorDiagonals(1),
            Objective::Pair12(2),
            Objective::Pair56(2),
        ];

        // Placing Red at (0, 0) makes adjacent Red slot (0, 1) unfillable (dead).
        let mut dead = base;
        dead[0][0].die = Some(Dice {
            color: Color::Red,
            face: 3,
        });
        // Placing Blue at (0, 0) keeps (0, 1) alive.
        let mut alive = base;
        alive[0][0].die = Some(Dice {
            color: Color::Blue,
            face: 3,
        });

        let v_dead = eval::eval_board(
            &dead,
            4,
            Some(Color::Yellow),
            &objectives,
            0,
            false,
        );
        let v_alive = eval::eval_board(
            &alive,
            4,
            Some(Color::Yellow),
            &objectives,
            0,
            false,
        );
        assert!(
            v_alive > v_dead + 2.0,
            "alive ({v_alive}) should strongly beat dead ({v_dead})"
        );
    }

    #[test]
    fn test_ai_level_mapping() {
        let low = create_agent(AiLevel::new(0, 5));
        let high = create_agent(AiLevel::new(5, 5));
        let mut game = GameState::init(2).unwrap();
        while !game.is_finished() {
            let action = if game.curr_player_idx == 0 {
                low.choose_action(&game)
            } else {
                high.choose_action(&game)
            };
            game.take_turn(&action).unwrap();
        }
        assert!(game.is_finished());
    }
}
