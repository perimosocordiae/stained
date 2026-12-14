use crate::color::{Color, Dice};
use crate::constants::{
    BOARD_COLS, BOARD_ROWS, NUM_COLORS, NUM_OBJECTIVES, NUM_ROUNDS,
};
use crate::game::{Board, GameState};
use crate::objective::Objective;
use crate::template::{BoardTemplate, Slot};

struct CellMasks {
    color: [[u8; BOARD_COLS]; BOARD_ROWS],
    face: [[u8; BOARD_COLS]; BOARD_ROWS],
}

fn compute_cell_masks(board: &Board) -> CellMasks {
    let mut color = [[0u8; BOARD_COLS]; BOARD_ROWS];
    let mut face = [[0u8; BOARD_COLS]; BOARD_ROWS];

    for r in 0..BOARD_ROWS {
        for c in 0..BOARD_COLS {
            if board[r][c].die.is_some() {
                continue;
            }
            let mut cm: u8 = match board[r][c].slot {
                Slot::Color(col) => 1 << (col as u8),
                _ => (1 << NUM_COLORS) - 1,
            };
            let mut fm: u8 = match board[r][c].slot {
                Slot::Face(f) if (1..=6).contains(&f) => 1 << (f - 1),
                _ => (1 << 6) - 1,
            };
            let nbrs = [
                (r, c.wrapping_sub(1)),
                (r, c.wrapping_add(1)),
                (r.wrapping_sub(1), c),
                (r.wrapping_add(1), c),
            ];
            for (nr, nc) in nbrs {
                if nr < BOARD_ROWS
                    && nc < BOARD_COLS
                    && let Some(d) = board[nr][nc].die
                {
                    cm &= !(1 << (d.color as u8));
                    if (1..=6).contains(&d.face) {
                        fm &= !(1 << (d.face - 1));
                    }
                }
            }
            color[r][c] = cm;
            face[r][c] = fm;
        }
    }
    CellMasks { color, face }
}

pub fn eval_player(
    game: &GameState,
    player_idx: usize,
    known_secret: bool,
) -> f64 {
    let player = &game.players[player_idx];
    eval_board(
        player.board(),
        player.tokens(),
        if known_secret {
            Some(player.secret())
        } else {
            None
        },
        &game.objectives,
        game.round_track.len(),
        game.is_finished(),
    )
}

pub fn eval_board(
    board: &Board,
    tokens: u8,
    secret: Option<Color>,
    objectives: &[Objective; NUM_OBJECTIVES],
    rounds_completed: usize,
    is_terminal: bool,
) -> f64 {
    let mut filled = 0i32;
    let mut secret_pips = 0i32;
    let mut total_pips = 0i32;
    let mut num_counts = [0i32; 6];
    let mut color_counts = [0i32; NUM_COLORS];

    for row in board {
        for cell in row {
            if let Some(d) = cell.die {
                filled += 1;
                total_pips += d.face as i32;
                if secret == Some(d.color) {
                    secret_pips += d.face as i32;
                }
                if (1..=6).contains(&d.face) {
                    num_counts[(d.face - 1) as usize] += 1;
                }
                color_counts[d.color as usize] += 1;
            }
        }
    }

    let secret_val = if secret.is_some() {
        secret_pips as f64
    } else {
        0.2 * total_pips as f64
    };
    let empty_slots = (BOARD_ROWS * BOARD_COLS) as i32 - filled;

    if is_terminal {
        let obj_sum: i32 = objectives.iter().map(|o| o.score(board)).sum();
        return obj_sum as f64 + secret_val + tokens as f64
            - empty_slots as f64
            + 0.001 * secret_val
            + 0.0001 * tokens as f64;
    }

    let rounds_left_frac =
        NUM_ROUNDS.saturating_sub(rounds_completed) as f64 / NUM_ROUNDS as f64;
    let masks = compute_cell_masks(board);

    // Base score: filled slots, secret pips, and tokens (with option value).
    let mut score = -(empty_slots as f64)
        + secret_val
        + tokens as f64 * (1.0 + 0.35 * rounds_left_frac);

    // Penalize dead and tightly constrained empty cells.
    let late_tightness = 0.8 + 0.6 * (1.0 - rounds_left_frac);
    for r in 0..BOARD_ROWS {
        for c in 0..BOARD_COLS {
            if board[r][c].die.is_some() {
                continue;
            }
            let opts =
                masks.color[r][c].count_ones() * masks.face[r][c].count_ones();
            score += match opts {
                0 => -3.5,
                1 => -1.3 * late_tightness,
                2 => -0.65 * late_tightness,
                3..=4 => -0.25,
                5..=6 => -0.10,
                _ => 0.0,
            };
        }
    }

    // Score each public objective with live potential.
    for &obj in objectives {
        score += eval_objective(obj, board, &masks, &num_counts, &color_counts);
    }

    score
}

fn eval_objective(
    obj: Objective,
    board: &Board,
    masks: &CellMasks,
    num_counts: &[i32; 6],
    color_counts: &[i32; NUM_COLORS],
) -> f64 {
    match obj {
        Objective::RowColors(pts) => (0..BOARD_ROWS)
            .map(|r| {
                eval_line_colors(
                    (0..BOARD_COLS)
                        .map(|c| (board[r][c].die, masks.color[r][c])),
                    BOARD_COLS,
                    pts,
                )
            })
            .sum(),
        Objective::ColumnColors(pts) => (0..BOARD_COLS)
            .map(|c| {
                eval_line_colors(
                    (0..BOARD_ROWS)
                        .map(|r| (board[r][c].die, masks.color[r][c])),
                    BOARD_ROWS,
                    pts,
                )
            })
            .sum(),
        Objective::RowNumbers(pts) => (0..BOARD_ROWS)
            .map(|r| {
                eval_line_numbers(
                    (0..BOARD_COLS)
                        .map(|c| (board[r][c].die, masks.face[r][c])),
                    BOARD_COLS,
                    pts,
                )
            })
            .sum(),
        Objective::ColumnNumbers(pts) => (0..BOARD_COLS)
            .map(|c| {
                eval_line_numbers(
                    (0..BOARD_ROWS)
                        .map(|r| (board[r][c].die, masks.face[r][c])),
                    BOARD_ROWS,
                    pts,
                )
            })
            .sum(),
        Objective::Numbers(pts) => eval_sets(num_counts, pts),
        Objective::Colors(pts) => eval_sets(color_counts, pts),
        Objective::Pair12(pts) => eval_pair(num_counts[0], num_counts[1], pts),
        Objective::Pair34(pts) => eval_pair(num_counts[2], num_counts[3], pts),
        Objective::Pair56(pts) => eval_pair(num_counts[4], num_counts[5], pts),
        Objective::ColorDiagonals(pts) => {
            eval_color_diagonals(board, masks, pts)
        }
    }
}

fn eval_line_colors(
    cells: impl Iterator<Item = (Option<Dice>, u8)>,
    len: usize,
    pts: i32,
) -> f64 {
    let mut seen: u8 = 0;
    let mut filled = 0usize;
    let mut empty_masks = [0u8; BOARD_COLS];
    let mut empty_len = 0usize;

    for (die, cmask) in cells {
        if let Some(d) = die {
            let bit = 1 << (d.color as u8);
            if seen & bit != 0 {
                return 0.0;
            }
            seen |= bit;
            filled += 1;
        } else {
            empty_masks[empty_len] = cmask;
            empty_len += 1;
        }
    }
    eval_line_potential(seen, &empty_masks[..empty_len], filled, len, pts)
}

fn eval_line_numbers(
    cells: impl Iterator<Item = (Option<Dice>, u8)>,
    len: usize,
    pts: i32,
) -> f64 {
    let mut seen: u8 = 0;
    let mut filled = 0usize;
    let mut empty_masks = [0u8; BOARD_COLS];
    let mut empty_len = 0usize;

    for (die, fmask) in cells {
        if let Some(d) = die {
            if !(1..=6).contains(&d.face) {
                return 0.0;
            }
            let bit = 1 << (d.face - 1);
            if seen & bit != 0 {
                return 0.0;
            }
            seen |= bit;
            filled += 1;
        } else {
            empty_masks[empty_len] = fmask;
            empty_len += 1;
        }
    }
    eval_line_potential(seen, &empty_masks[..empty_len], filled, len, pts)
}

fn eval_line_potential(
    seen: u8,
    empty_masks: &[u8],
    filled: usize,
    len: usize,
    pts: i32,
) -> f64 {
    if filled == len {
        return pts as f64;
    }
    let mut forced_empty: u8 = 0;
    let mut union_avail: u8 = 0;
    for &mask in empty_masks {
        let avail = mask & !seen;
        if avail == 0 {
            return 0.0;
        }
        if avail.count_ones() == 1 {
            if forced_empty & avail != 0 {
                return 0.0;
            }
            forced_empty |= avail;
        }
        union_avail |= avail;
    }
    // Hall's condition sanity check: total distinct available values must cover all empty cells.
    if (union_avail.count_ones() as usize) < empty_masks.len() {
        return 0.0;
    }
    let frac = filled as f64 / len as f64;
    pts as f64 * (0.15 + 0.65 * frac * frac)
}

fn eval_sets(counts: &[i32], pts: i32) -> f64 {
    let k = counts.len() as f64;
    let min_c = counts.iter().copied().min().unwrap_or(0);
    let have_next = counts.iter().filter(|&&c| c > min_c).count() as f64 / k;
    let have_next2 =
        counts.iter().filter(|&&c| c > min_c + 1).count() as f64 / k;
    pts as f64
        * (min_c as f64
            + 0.35 * have_next
            + 0.35 * have_next * have_next
            + 0.12 * have_next2)
}

fn eval_pair(a: i32, b: i32, pts: i32) -> f64 {
    let pairs = a.min(b) as f64;
    let extra = (a - b).abs() as f64;
    let partial = if extra >= 1.0 {
        0.35 + 0.15 * (extra - 1.0).min(2.0)
    } else {
        0.0
    };
    pts as f64 * (pairs + partial)
}

fn eval_color_diagonals(board: &Board, masks: &CellMasks, pts: i32) -> f64 {
    let mut total = 0.0;
    for r in 0..BOARD_ROWS {
        for c in 0..BOARD_COLS {
            let Some(die) = board[r][c].die else {
                continue;
            };
            let diags = [
                (r.wrapping_sub(1), c.wrapping_sub(1)),
                (r.wrapping_sub(1), c.wrapping_add(1)),
                (r.wrapping_add(1), c.wrapping_sub(1)),
                (r.wrapping_add(1), c.wrapping_add(1)),
            ];
            let mut matched = false;
            let mut open_potential = false;
            let mut slot_potential = false;
            let cbit = 1 << (die.color as u8);
            for (dr, dc) in diags {
                if dr >= BOARD_ROWS || dc >= BOARD_COLS {
                    continue;
                }
                if let Some(other) = board[dr][dc].die {
                    if other.color == die.color {
                        matched = true;
                        break;
                    }
                } else if masks.color[dr][dc] & cbit != 0 {
                    open_potential = true;
                    if board[dr][dc].slot == Slot::Color(die.color) {
                        slot_potential = true;
                    }
                }
            }
            if matched {
                total += 1.0;
            } else if slot_potential {
                total += 0.35;
            } else if open_potential {
                total += 0.15;
            }
        }
    }
    total * pts as f64
}

pub fn eval_template(
    template: &BoardTemplate,
    secret: Color,
    objectives: &[Objective; NUM_OBJECTIVES],
) -> f64 {
    let mut score = 1.25 * template.value as f64;
    let mut constrained = 0i32;
    let mut color_slots = [0i32; NUM_COLORS];
    let mut face_slots = [0i32; 6];

    for row in &template.slots {
        for &slot in row {
            match slot {
                Slot::Any => {}
                Slot::Color(c) => {
                    constrained += 1;
                    color_slots[c as usize] += 1;
                    if c == secret {
                        score += 0.85;
                    } else {
                        score -= 0.15;
                    }
                }
                Slot::Face(f) => {
                    constrained += 1;
                    if (1..=6).contains(&f) {
                        face_slots[(f - 1) as usize] += 1;
                    }
                }
            }
        }
    }
    score -= 0.18 * constrained as f64;

    for &obj in objectives {
        match obj {
            Objective::RowColors(pts) => {
                for row in &template.slots {
                    if has_dup_slot_color(row.iter().copied()) {
                        score -= 0.5 * pts as f64;
                    }
                }
            }
            Objective::ColumnColors(pts) => {
                for c in 0..BOARD_COLS {
                    if has_dup_slot_color(
                        template.slots.iter().map(|row| row[c]),
                    ) {
                        score -= 0.5 * pts as f64;
                    }
                }
            }
            Objective::RowNumbers(pts) => {
                for row in &template.slots {
                    if has_dup_slot_face(row.iter().copied()) {
                        score -= 0.5 * pts as f64;
                    }
                }
            }
            Objective::ColumnNumbers(pts) => {
                for c in 0..BOARD_COLS {
                    if has_dup_slot_face(
                        template.slots.iter().map(|row| row[c]),
                    ) {
                        score -= 0.5 * pts as f64;
                    }
                }
            }
            Objective::ColorDiagonals(pts) => {
                for r in 0..BOARD_ROWS - 1 {
                    for c in 0..BOARD_COLS {
                        if let Slot::Color(col) = template.slots[r][c] {
                            if c > 0
                                && template.slots[r + 1][c - 1]
                                    == Slot::Color(col)
                            {
                                score += 0.7 * pts as f64;
                            }
                            if c + 1 < BOARD_COLS
                                && template.slots[r + 1][c + 1]
                                    == Slot::Color(col)
                            {
                                score += 0.7 * pts as f64;
                            }
                        }
                    }
                }
            }
            Objective::Pair12(pts) => {
                score +=
                    0.25 * pts as f64 * (face_slots[0] + face_slots[1]) as f64;
            }
            Objective::Pair34(pts) => {
                score +=
                    0.25 * pts as f64 * (face_slots[2] + face_slots[3]) as f64;
            }
            Objective::Pair56(pts) => {
                score +=
                    0.25 * pts as f64 * (face_slots[4] + face_slots[5]) as f64;
            }
            Objective::Numbers(pts) => {
                let distinct = face_slots.iter().filter(|&&c| c > 0).count();
                score += 0.2 * pts as f64 * distinct as f64;
            }
            Objective::Colors(pts) => {
                let distinct = color_slots.iter().filter(|&&c| c > 0).count();
                score += 0.2 * pts as f64 * distinct as f64;
            }
        }
    }

    score
}

fn has_dup_slot_color(slots: impl Iterator<Item = Slot>) -> bool {
    let mut seen = 0u8;
    for slot in slots {
        if let Slot::Color(col) = slot {
            let bit = 1 << (col as u8);
            if seen & bit != 0 {
                return true;
            }
            seen |= bit;
        }
    }
    false
}

fn has_dup_slot_face(slots: impl Iterator<Item = Slot>) -> bool {
    let mut seen = 0u8;
    for slot in slots {
        if let Slot::Face(f) = slot
            && (1..=6).contains(&f)
        {
            let bit = 1 << (f - 1);
            if seen & bit != 0 {
                return true;
            }
            seen |= bit;
        }
    }
    false
}
