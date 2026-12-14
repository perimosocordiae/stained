use super::eval::{self, EvalCtx};
use super::{best_draft_on_board, best_placement_for_die, die_key};
use crate::color::{ALL_COLORS, Dice};
use crate::game::{
    Board, GameState, PlacementRules, apply_board_move, valid_moves_on_board,
};
use crate::tool::{BoardMove, ToolData, ToolType};
use crate::turn::TurnAction;

/// Evaluates the best action for each affordable, phase-valid tool in `game.tools`.
pub(super) fn best_tool_candidates(game: &GameState) -> Vec<(TurnAction, f64)> {
    let mut candidates = Vec::new();
    if game.turn.used_tool {
        return candidates;
    }
    let player = game.current_player();
    let base_ctx = EvalCtx::for_current(game, true);

    for tool in &game.tools {
        if game.can_use_tool(tool).is_err() {
            continue;
        }
        let ctx = base_ctx.with_tokens(player.tokens() - tool.cost);
        let candidate = match tool.tool_type {
            ToolType::FlipDraftedDie => eval_flip(game, player.board(), ctx),
            ToolType::BumpDraftedDie => eval_bump(game, player.board(), ctx),
            ToolType::SwapDraftedDieWithRoundTrack => {
                eval_swap_round_track(game, player.board(), base_ctx, ctx)
            }
            ToolType::PlaceIgnoringAdjacency => {
                eval_place_ignoring_adj(game, player.board(), ctx)
            }
            ToolType::RerollDraftedDie => {
                eval_reroll_die(game, player.board(), ctx)
            }
            ToolType::SwapDraftedDieWithBag => {
                eval_swap_bag(game, player.board(), base_ctx, ctx)
            }
            ToolType::RerollAllDiceInPool => {
                eval_reroll_pool(game, player.board(), ctx)
            }
            ToolType::MoveDieIgnoringColor => {
                eval_single_move(game, player.board(), ctx, true)
            }
            ToolType::MoveDieIgnoringValue => {
                eval_single_move(game, player.board(), ctx, false)
            }
            ToolType::MoveExactlyTwoDice => {
                eval_double_move(game, player.board(), ctx)
            }
            ToolType::MoveUpToTwoDiceMatchingColor => {
                eval_color_move(game, player.board(), ctx)
            }
            ToolType::DraftTwoDice => eval_draft_two(game, base_ctx, ctx),
        };
        if let Some(c) = candidate {
            candidates.push(c);
        }
    }
    candidates
}

/// Fast tool selection for Monte Carlo rollouts: only checks cheap draft-modifier
/// tools when stuck (no valid drafts) or in late rounds (rounds 8-10).
pub(super) fn fast_rollout_tool(
    game: &GameState,
    pass_val: f64,
    best_draft_val: Option<f64>,
) -> Option<TurnAction> {
    if game.turn.used_tool {
        return None;
    }
    let player = game.current_player();
    let stuck = best_draft_val.is_none();
    if player.tokens() == 0 || (!stuck && game.round_track.len() < 7) {
        return None;
    }

    let base_ctx = EvalCtx::for_current(game, true);
    let mut best_val = best_draft_val.unwrap_or(pass_val);
    let mut best_action = None;

    for tool in &game.tools {
        if game.can_use_tool(tool).is_err() {
            continue;
        }
        let ctx = base_ctx.with_tokens(player.tokens() - tool.cost);
        let candidate = match tool.tool_type {
            ToolType::PlaceIgnoringAdjacency => {
                eval_place_ignoring_adj(game, player.board(), ctx)
            }
            ToolType::FlipDraftedDie => eval_flip(game, player.board(), ctx),
            ToolType::BumpDraftedDie => eval_bump(game, player.board(), ctx),
            ToolType::SwapDraftedDieWithRoundTrack => {
                eval_swap_round_track_fast(game, player.board(), ctx)
            }
            ToolType::SwapDraftedDieWithBag
                if stuck && !game.draft_pool.is_empty() =>
            {
                best_action.get_or_insert(TurnAction::UseTool(
                    ToolData::SwapDraftedDieWithBag { draft_idx: 0 },
                ));
                None
            }
            ToolType::RerollDraftedDie
                if stuck && !game.draft_pool.is_empty() =>
            {
                best_action.get_or_insert(TurnAction::UseTool(
                    ToolData::RerollDraftedDie { draft_idx: 0 },
                ));
                None
            }
            _ => None,
        };
        if let Some((act, val)) = candidate
            && val > best_val
        {
            best_val = val;
            best_action = Some(act);
        }
    }
    best_action
}

fn eval_flip(
    game: &GameState,
    board: &Board,
    ctx: EvalCtx<'_>,
) -> Option<(TurnAction, f64)> {
    let mut seen = [false; 30];
    let mut best: Option<(TurnAction, f64)> = None;
    for (draft_idx, &die) in game.draft_pool.iter().enumerate() {
        let Some(key) = die_key(die) else { continue };
        if seen[key] {
            continue;
        }
        seen[key] = true;
        let mut flipped = die;
        flipped.flip();
        if let Some((_, val)) = best_placement_for_die(
            board,
            ctx,
            flipped,
            PlacementRules::default(),
        ) && best.is_none_or(|(_, bv)| val > bv)
        {
            best = Some((
                TurnAction::UseTool(ToolData::FlipDraftedDie { draft_idx }),
                val,
            ));
        }
    }
    best
}

fn eval_bump(
    game: &GameState,
    board: &Board,
    ctx: EvalCtx<'_>,
) -> Option<(TurnAction, f64)> {
    let mut seen = [false; 30];
    let mut best: Option<(TurnAction, f64)> = None;
    for (draft_idx, &die) in game.draft_pool.iter().enumerate() {
        let Some(key) = die_key(die) else { continue };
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
                board,
                ctx,
                bumped,
                PlacementRules::default(),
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
    best
}

fn eval_swap_round_track_with_draft_idx(
    game: &GameState,
    board: &Board,
    ctx: EvalCtx<'_>,
    draft_idx: usize,
) -> Option<(TurnAction, f64)> {
    if game.draft_pool.is_empty() || game.round_track.is_empty() {
        return None;
    }
    let mut seen = [false; 30];
    let mut best: Option<(TurnAction, f64)> = None;
    for (r_idx, round_dice) in game.round_track.iter().enumerate() {
        for (d_idx, &die) in round_dice.iter().enumerate() {
            let Some(key) = die_key(die) else { continue };
            if seen[key] {
                continue;
            }
            seen[key] = true;
            if let Some((_, val)) = best_placement_for_die(
                board,
                ctx,
                die,
                PlacementRules::default(),
            ) && best.is_none_or(|(_, bv)| val > bv)
            {
                best = Some((
                    TurnAction::UseTool(
                        ToolData::SwapDraftedDieWithRoundTrack {
                            draft_idx,
                            round_idx: (r_idx, d_idx),
                        },
                    ),
                    val,
                ));
            }
        }
    }
    best
}

fn eval_swap_round_track(
    game: &GameState,
    board: &Board,
    base_ctx: EvalCtx<'_>,
    ctx: EvalCtx<'_>,
) -> Option<(TurnAction, f64)> {
    if game.draft_pool.is_empty() || game.round_track.is_empty() {
        return None;
    }
    let draft_idx = worst_pool_die_idx(game, board, base_ctx);
    eval_swap_round_track_with_draft_idx(game, board, ctx, draft_idx)
}

fn eval_swap_round_track_fast(
    game: &GameState,
    board: &Board,
    ctx: EvalCtx<'_>,
) -> Option<(TurnAction, f64)> {
    eval_swap_round_track_with_draft_idx(game, board, ctx, 0)
}

fn eval_place_ignoring_adj(
    game: &GameState,
    board: &Board,
    ctx: EvalCtx<'_>,
) -> Option<(TurnAction, f64)> {
    let rules = PlacementRules {
        ignore_adjacency: true,
        ..Default::default()
    };
    best_draft_on_board(board, ctx, game, rules).map(|(_, val)| {
        (TurnAction::UseTool(ToolData::PlaceIgnoringAdjacency), val)
    })
}

fn eval_reroll_die(
    game: &GameState,
    board: &Board,
    ctx: EvalCtx<'_>,
) -> Option<(TurnAction, f64)> {
    let pass_val = eval::eval_board(board, ctx, false);
    let rules = PlacementRules::default();
    let mut seen_color = [false; 5];
    let mut best: Option<(TurnAction, f64)> = None;
    for (draft_idx, &die) in game.draft_pool.iter().enumerate() {
        if seen_color[die.color as usize] {
            continue;
        }
        seen_color[die.color as usize] = true;
        let ev: f64 = (1..=6)
            .map(|face| {
                let d = Dice {
                    color: die.color,
                    face,
                };
                best_placement_for_die(board, ctx, d, rules)
                    .map_or(pass_val, |(_, v)| v.max(pass_val))
            })
            .sum::<f64>()
            / 6.0;
        if best.is_none_or(|(_, bv)| ev > bv) {
            best = Some((
                TurnAction::UseTool(ToolData::RerollDraftedDie { draft_idx }),
                ev,
            ));
        }
    }
    best
}

fn eval_swap_bag(
    game: &GameState,
    board: &Board,
    base_ctx: EvalCtx<'_>,
    ctx: EvalCtx<'_>,
) -> Option<(TurnAction, f64)> {
    if game.draft_pool.is_empty() {
        return None;
    }
    let draft_idx = worst_pool_die_idx(game, board, base_ctx);
    let pass_val = eval::eval_board(board, ctx, false);
    let rules = PlacementRules::default();
    let ev: f64 = ALL_COLORS
        .into_iter()
        .map(|color| {
            (1..=6)
                .filter_map(|face| {
                    best_placement_for_die(
                        board,
                        ctx,
                        Dice { color, face },
                        rules,
                    )
                    .map(|(_, v)| v)
                })
                .fold(pass_val, f64::max)
        })
        .sum::<f64>()
        / ALL_COLORS.len() as f64;
    Some((
        TurnAction::UseTool(ToolData::SwapDraftedDieWithBag { draft_idx }),
        ev,
    ))
}

fn eval_reroll_pool(
    game: &GameState,
    board: &Board,
    ctx: EvalCtx<'_>,
) -> Option<(TurnAction, f64)> {
    if game.draft_pool.is_empty() {
        return None;
    }
    let pass_val = eval::eval_board(board, ctx, false);
    let rules = PlacementRules::default();
    let mut rng = rand::rng();
    let samples = 6;
    let mut ev = 0.0;
    for _ in 0..samples {
        let mut sample_best = pass_val;
        for die in &game.draft_pool {
            let rolled = Dice::roll(die.color, &mut rng);
            if let Some((_, v)) =
                best_placement_for_die(board, ctx, rolled, rules)
                && v > sample_best
            {
                sample_best = v;
            }
        }
        ev += sample_best;
    }
    Some((
        TurnAction::UseTool(ToolData::RerollAllDiceInPool),
        ev / samples as f64,
    ))
}

fn eval_single_move(
    game: &GameState,
    board: &Board,
    ctx: EvalCtx<'_>,
    ignore_color: bool,
) -> Option<(TurnAction, f64)> {
    let move_rules = PlacementRules {
        ignore_color_slot: ignore_color,
        ignore_face_slot: !ignore_color,
        ignore_adjacency: false,
    };
    let mut scored: Vec<(BoardMove, Board, f64)> =
        valid_moves_on_board(board, move_rules, None, None)
            .into_iter()
            .map(|mv| {
                let mut b = *board;
                apply_board_move(&mut b, mv, move_rules).unwrap();
                let v = eval::eval_board(&b, ctx, false);
                (mv, b, v)
            })
            .collect();
    scored.sort_by(|a, b| b.2.total_cmp(&a.2));
    scored.truncate(12);

    best_moved_board_with_draft(game, ctx, scored).map(|(mv, v)| {
        let data = if ignore_color {
            ToolData::MoveDieIgnoringColor(mv)
        } else {
            ToolData::MoveDieIgnoringValue(mv)
        };
        (TurnAction::UseTool(data), v)
    })
}

fn eval_double_move(
    game: &GameState,
    board: &Board,
    ctx: EvalCtx<'_>,
) -> Option<(TurnAction, f64)> {
    let rules = PlacementRules::default();
    let mut first_moves: Vec<(BoardMove, Board, f64)> =
        valid_moves_on_board(board, rules, None, None)
            .into_iter()
            .map(|mv| {
                let mut b = *board;
                apply_board_move(&mut b, mv, rules).unwrap();
                let v = eval::eval_board(&b, ctx, false);
                (mv, b, v)
            })
            .collect();
    first_moves.sort_by(|a, b| b.2.total_cmp(&a.2));
    first_moves.truncate(10);

    let mut second_boards: Vec<([BoardMove; 2], Board, f64)> = Vec::new();
    for (m1, b1, _) in first_moves {
        for m2 in valid_moves_on_board(&b1, rules, None, Some(m1.to)) {
            let mut b2 = b1;
            apply_board_move(&mut b2, m2, rules).unwrap();
            let v = eval::eval_board(&b2, ctx, false);
            second_boards.push(([m1, m2], b2, v));
        }
    }
    second_boards.sort_by(|a, b| b.2.total_cmp(&a.2));
    second_boards.truncate(8);

    best_moved_board_with_draft(game, ctx, second_boards).map(|(moves, v)| {
        (TurnAction::UseTool(ToolData::MoveExactlyTwoDice(moves)), v)
    })
}

fn eval_color_move(
    game: &GameState,
    board: &Board,
    ctx: EvalCtx<'_>,
) -> Option<(TurnAction, f64)> {
    let rules = PlacementRules::default();
    let colors = game.round_track_colors();
    let mut scored: Vec<((BoardMove, Option<BoardMove>), Board, f64)> = game
        .current_player()
        .valid_color_moves(colors)
        .into_iter()
        .map(|(first, second)| {
            let mut b = *board;
            apply_board_move(&mut b, first, rules).unwrap();
            if let Some(s) = second {
                apply_board_move(&mut b, s, rules).unwrap();
            }
            let v = eval::eval_board(&b, ctx, false);
            ((first, second), b, v)
        })
        .collect();
    scored.sort_by(|a, b| b.2.total_cmp(&a.2));
    scored.truncate(8);

    best_moved_board_with_draft(game, ctx, scored).map(
        |((first, second), v)| {
            (
                TurnAction::UseTool(ToolData::MoveUpToTwoDiceMatchingColor {
                    first,
                    second,
                }),
                v,
            )
        },
    )
}

fn best_moved_board_with_draft<T>(
    game: &GameState,
    ctx: EvalCtx<'_>,
    boards: Vec<(T, Board, f64)>,
) -> Option<(T, f64)> {
    let rules = PlacementRules::default();
    let mut best: Option<(T, f64)> = None;
    for (payload, board, base_v) in boards {
        let v = best_draft_on_board(&board, ctx, game, rules)
            .map_or(base_v, |(_, dv)| dv.max(base_v));
        if best.as_ref().is_none_or(|&(_, bv)| v > bv) {
            best = Some((payload, v));
        }
    }
    best
}

fn eval_draft_two(
    game: &GameState,
    base_ctx: EvalCtx<'_>,
    ctx: EvalCtx<'_>,
) -> Option<(TurnAction, f64)> {
    let me = game.curr_player_idx;
    let player = game.current_player();
    let rules = PlacementRules::default();

    let mut sim_two = game.clone();
    sim_two
        .take_turn(&TurnAction::UseTool(ToolData::DraftTwoDice))
        .ok()?;
    simulate_rest_of_round(&mut sim_two, me);
    let two_val = eval::eval_player(&sim_two, me, true);

    let best_direct =
        best_draft_on_board(player.board(), base_ctx, game, rules);
    let norm_action = best_direct.map_or(TurnAction::Pass, |(a, _)| a);
    let mut sim_norm = game.clone();
    sim_norm.take_turn(&norm_action).ok()?;
    simulate_rest_of_round(&mut sim_norm, me);
    let norm_val = eval::eval_player(&sim_norm, me, true);

    let direct_val = best_direct.map_or_else(
        || eval::eval_board(player.board(), ctx, false),
        |(_, v)| v,
    );
    Some((
        TurnAction::UseTool(ToolData::DraftTwoDice),
        direct_val + (two_val - norm_val),
    ))
}

fn simulate_rest_of_round(sim: &mut GameState, me: usize) {
    let start_rounds = sim.round_track.len();
    let mut safety = 32;
    while !sim.is_finished()
        && sim.round_track.len() == start_rounds
        && safety > 0
    {
        safety -= 1;
        let ctx = EvalCtx::for_current(sim, sim.curr_player_idx == me);
        let action = best_draft_on_board(
            sim.current_player().board(),
            ctx,
            sim,
            sim.placement_rules(),
        )
        .map_or(TurnAction::Pass, |(a, _)| a);
        if sim.take_turn(&action).is_err() {
            let _ = sim.take_turn(&TurnAction::Pass);
        }
    }
}

fn worst_pool_die_idx(
    game: &GameState,
    board: &Board,
    ctx: EvalCtx<'_>,
) -> usize {
    let rules = PlacementRules::default();
    (0..game.draft_pool.len())
        .min_by(|&a, &b| {
            let va =
                best_placement_for_die(board, ctx, game.draft_pool[a], rules)
                    .map_or(f64::NEG_INFINITY, |(_, v)| v);
            let vb =
                best_placement_for_die(board, ctx, game.draft_pool[b], rules)
                    .map_or(f64::NEG_INFINITY, |(_, v)| v);
            va.total_cmp(&vb)
        })
        .unwrap_or(0)
}

pub(super) fn all_valid_tools(game: &GameState) -> Vec<TurnAction> {
    let mut options = Vec::new();
    if game.turn.used_tool {
        return options;
    }
    let player = game.current_player();
    for tool in &game.tools {
        if game.can_use_tool(tool).is_err() {
            continue;
        }
        push_tool_options(game, player, tool.tool_type, &mut options);
    }
    options
}

fn push_tool_options(
    game: &GameState,
    player: &crate::game::Player,
    tool_type: ToolType,
    options: &mut Vec<TurnAction>,
) {
    match tool_type {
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
                options.push(TurnAction::UseTool(ToolData::RerollDraftedDie {
                    draft_idx,
                }));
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
            options.push(TurnAction::UseTool(ToolData::RerollAllDiceInPool));
        }
        ToolType::PlaceIgnoringAdjacency => {
            options.push(TurnAction::UseTool(ToolData::PlaceIgnoringAdjacency));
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
                    ToolData::MoveUpToTwoDiceMatchingColor { first, second },
                ));
            }
        }
    }
}
