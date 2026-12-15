mod eval;
mod tools;

use crate::color::Dice;
use crate::constants::{BOARD_COLS, BOARD_ROWS};
use crate::game::{
    Board, GameState, PlacementRules, can_place_on_board, score_board,
};
use crate::turn::{TurnAction, TurnPhase};
use blau_api::AiLevel;
use eval::EvalCtx;
use rand::rngs::StdRng;
use rand::seq::IndexedRandom;
use rand::{Rng, RngExt, SeedableRng};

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
                    tools::all_valid_tools(game).choose(&mut rng)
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
                                let score = score_board(
                                    &board,
                                    player.tokens(),
                                    player.secret(),
                                    &game.objectives,
                                )
                                .total();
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
                    tools::all_valid_tools(game)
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

fn die_key(die: Dice) -> Option<usize> {
    (1..=6)
        .contains(&die.face)
        .then_some(die.color as usize * 6 + (die.face - 1) as usize)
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
    let mut seen_normal = [false; 30];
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
        } else if let Some(key) = die_key(die) {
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
    ctx: EvalCtx<'_>,
    die: Dice,
    rules: PlacementRules,
) -> Option<((usize, usize), f64)> {
    let mut best: Option<((usize, usize), f64)> = None;
    for r in 0..BOARD_ROWS {
        for c in 0..BOARD_COLS {
            if can_place_on_board(board, (r, c), die, rules).is_ok() {
                let mut next = *board;
                next[r][c].die = Some(die);
                let val = eval::eval_board(&next, ctx, false);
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
    ctx: EvalCtx<'_>,
    game: &GameState,
    rules: PlacementRules,
) -> Option<(TurnAction, f64)> {
    let mut best: Option<(TurnAction, f64)> = None;
    for (draft_idx, die, face) in unique_draft_options(game) {
        if let Some((coords, val)) =
            best_placement_for_die(board, ctx, die, rules)
            && best.is_none_or(|(_, bv)| val > bv)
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
    let ctx = EvalCtx::for_current(game, known_secret);
    let rules = game.placement_rules();
    let mut scored = Vec::new();
    for (draft_idx, die, face) in unique_draft_options(game) {
        for r in 0..BOARD_ROWS {
            for c in 0..BOARD_COLS {
                if can_place_on_board(player.board(), (r, c), die, rules)
                    .is_ok()
                {
                    let mut next = *player.board();
                    next[r][c].die = Some(die);
                    let val = eval::eval_board(&next, ctx, false);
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

fn choose_heuristic_action(game: &GameState) -> TurnAction {
    let player = game.current_player();
    let ctx = EvalCtx::for_current(game, true);
    let pass_val = eval::eval_board(player.board(), ctx, false);

    let (mut best_action, mut best_val) =
        best_draft_on_board(player.board(), ctx, game, game.placement_rules())
            .unwrap_or((TurnAction::Pass, pass_val));

    if pass_val > best_val + 0.5 {
        best_action = TurnAction::Pass;
        best_val = pass_val;
    }

    for (tool_action, tool_val) in tools::best_tool_candidates(game) {
        if tool_val > best_val {
            best_val = tool_val;
            best_action = tool_action;
        }
    }
    best_action
}

fn fast_rollout_action(sim: &GameState) -> TurnAction {
    match sim.phase {
        TurnPhase::SelectTemplate => choose_best_template(sim),
        TurnPhase::FirstDraft | TurnPhase::SecondDraft => {
            let player = sim.current_player();
            let ctx = EvalCtx::for_current(sim, true);
            let draft = best_draft_on_board(
                player.board(),
                ctx,
                sim,
                sim.placement_rules(),
            );
            let pass_val = eval::eval_board(player.board(), ctx, false);
            if let Some(tool_act) =
                tools::fast_rollout_tool(sim, pass_val, draft.map(|(_, v)| v))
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
        let sum: f64 = worlds
            .iter()
            .filter_map(|(world, seed)| {
                rollout_from_world(world, act, me, *seed)
            })
            .sum();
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
    let mut tool_cands = tools::best_tool_candidates(game);
    tool_cands.sort_by(|a, b| b.1.total_cmp(&a.1));

    let ctx = EvalCtx::for_current(game, true);
    let pass_1ply = eval::eval_board(game.current_player().board(), ctx, false);

    let mut candidates: Vec<TurnAction> =
        drafts.into_iter().map(|(a, _)| a).collect();
    if candidates.is_empty()
        || best_direct_1ply.is_none_or(|v| pass_1ply > v - 0.5)
    {
        candidates.push(TurnAction::Pass);
    }
    candidates.extend(tool_cands.into_iter().map(|(act, _)| act));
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::BoardCell;
    use crate::color::Color;
    use crate::objective::Objective;
    use crate::template::Slot;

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
        let game = play_full_game(&[0, 1, 2, 3]).unwrap();
        assert!(game.is_finished());
        assert_eq!(game.player_scores().len(), 4);
    }

    #[test]
    fn test_eval_penalizes_dead_cells() {
        let mut base = [[BoardCell::default(); BOARD_COLS]; BOARD_ROWS];
        base[0][1].slot = Slot::Color(Color::Red);
        let objectives = [
            Objective::ColorDiagonals(1),
            Objective::Pair12(2),
            Objective::Pair56(2),
        ];
        let ctx = EvalCtx {
            objectives: &objectives,
            rounds_completed: 0,
            secret: Some(Color::Yellow),
            tokens: 4,
        };

        let mut dead = base;
        dead[0][0].die = Some(Dice {
            color: Color::Red,
            face: 3,
        });
        let mut alive = base;
        alive[0][0].die = Some(Dice {
            color: Color::Blue,
            face: 3,
        });

        let v_dead = eval::eval_board(&dead, ctx, false);
        let v_alive = eval::eval_board(&alive, ctx, false);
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
