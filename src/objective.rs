use crate::board::BoardCell;
use crate::color::{Color, Dice};
use crate::constants::{BOARD_COLS, BOARD_ROWS, NUM_COLORS};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Objective {
    ColumnNumbers(i32),
    RowNumbers(i32),
    Numbers(i32),
    ColumnColors(i32),
    RowColors(i32),
    Colors(i32),
    Pair12(i32),
    Pair34(i32),
    Pair56(i32),
    ColorDiagonals(i32),
}

pub const ALL_OBJECTIVES: [Objective; 10] = [
    Objective::ColumnNumbers(4),
    Objective::RowNumbers(5),
    Objective::Numbers(5),
    Objective::ColumnColors(5),
    Objective::RowColors(6),
    Objective::Colors(4),
    Objective::Pair12(2),
    Objective::Pair34(2),
    Objective::Pair56(2),
    Objective::ColorDiagonals(1),
];

impl Objective {
    pub fn score(self, board: &[[BoardCell; BOARD_COLS]; BOARD_ROWS]) -> i32 {
        match self {
            Objective::ColumnNumbers(n) => {
                n * (0..BOARD_COLS)
                    .filter(|c| {
                        distinct_numbers(board.iter().map(|row| &row[*c]))
                    })
                    .count() as i32
            }
            Objective::RowNumbers(n) => {
                n * board
                    .iter()
                    .filter(|row| distinct_numbers(row.iter()))
                    .count() as i32
            }
            Objective::Numbers(n) => {
                n * count_numbers(board).into_iter().min().unwrap_or(0)
            }
            Objective::ColumnColors(n) => {
                n * (0..BOARD_COLS)
                    .filter(|c| {
                        distinct_colors(board.iter().map(|row| &row[*c]))
                    })
                    .count() as i32
            }
            Objective::RowColors(n) => {
                n * board
                    .iter()
                    .filter(|row| distinct_colors(row.iter()))
                    .count() as i32
            }
            Objective::Colors(n) => {
                n * count_colors(board).into_iter().min().unwrap_or(0)
            }
            Objective::Pair12(n) => {
                let counts = count_numbers(board);
                n * counts[0].min(counts[1])
            }
            Objective::Pair34(n) => {
                let counts = count_numbers(board);
                n * counts[2].min(counts[3])
            }
            Objective::Pair56(n) => {
                let counts = count_numbers(board);
                n * counts[4].min(counts[5])
            }
            Objective::ColorDiagonals(n) => n * color_diagonals(board),
        }
    }
}

fn distinct_numbers<'a>(cells: impl Iterator<Item = &'a BoardCell>) -> bool {
    let mut seen = [false; 6];
    for cell in cells {
        if let Some(Dice { face, .. }) = cell.die
            && (1..=6).contains(&face)
        {
            let idx = (face - 1) as usize;
            if seen[idx] {
                return false;
            }
            seen[idx] = true;
        } else {
            return false;
        }
    }
    true
}
fn distinct_colors<'a>(cells: impl Iterator<Item = &'a BoardCell>) -> bool {
    let mut seen = [false; NUM_COLORS];
    for cell in cells {
        if let Some(Dice { color, .. }) = cell.die {
            let idx = color as usize;
            if seen[idx] {
                return false;
            }
            seen[idx] = true;
        } else {
            return false;
        }
    }
    true
}

fn count_numbers(board: &[[BoardCell; BOARD_COLS]; BOARD_ROWS]) -> [i32; 6] {
    let mut counts = [0; 6];
    for cell in board.iter().flatten() {
        if let Some(Dice { face, .. }) = cell.die
            && (1..=6).contains(&face)
        {
            counts[(face - 1) as usize] += 1;
        }
    }
    counts
}
fn count_colors(
    board: &[[BoardCell; BOARD_COLS]; BOARD_ROWS],
) -> [i32; NUM_COLORS] {
    let mut counts = [0; NUM_COLORS];
    for cell in board.iter().flatten() {
        if let Some(Dice { color, .. }) = cell.die {
            counts[color as usize] += 1;
        }
    }
    counts
}

fn color_diagonals(board: &[[BoardCell; BOARD_COLS]; BOARD_ROWS]) -> i32 {
    let mut count = 0;
    for i in 0..BOARD_ROWS {
        for j in 0..BOARD_COLS {
            if let Some(d) = board[i][j].die
                && (
                    // Check upper-left and upper-right
                    (i > 0 && has_diag(&board[i - 1], j, d.color)) ||
                    // Check lower-left and lower-right
                    (i < BOARD_ROWS - 1 && has_diag(&board[i + 1], j, d.color))
                )
            {
                count += 1;
            }
        }
    }
    count
}

fn has_diag(row: &[BoardCell; BOARD_COLS], j: usize, color: Color) -> bool {
    (j > 0 && matches!(row[j - 1].die, Some(d) if d.color == color))
        || (j < BOARD_COLS - 1
            && matches!(row[j + 1].die, Some(d) if d.color == color))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_has_diag() {
        let empty = BoardCell::default();
        let red = BoardCell::with_die(Dice {
            color: Color::Red,
            face: 3,
        });
        let blue = BoardCell::with_die(Dice {
            color: Color::Blue,
            face: 4,
        });
        let row = [empty, red, blue, empty, empty];

        assert!(has_diag(&row, 0, Color::Red), "red @ 0 has diag");
        assert!(!has_diag(&row, 0, Color::Blue), "blue @ 0 no diag");
        assert!(!has_diag(&row, 1, Color::Red), "red @ 1 no diag");
        assert!(has_diag(&row, 1, Color::Blue), "blue @ 1 has diag");
        assert!(has_diag(&row, 2, Color::Red), "red @ 2 has diag");
        assert!(!has_diag(&row, 2, Color::Blue), "blue @ 2 no diag");
        assert!(!has_diag(&row, 3, Color::Red), "red @ 3 no diag");
        assert!(has_diag(&row, 3, Color::Blue), "blue @ 3 has diag");
    }

    #[test]
    fn test_color_diagonals() {
        let empty = BoardCell::default();
        let red = BoardCell::with_die(Dice {
            color: Color::Red,
            face: 3,
        });
        let blue = BoardCell::with_die(Dice {
            color: Color::Blue,
            face: 4,
        });
        // Board layout:
        // . R . . .
        // R . B . .
        // . B . R .
        // . . R . B
        let board = [
            [empty, red, empty, empty, empty],
            [red, empty, blue, empty, empty],
            [empty, blue, empty, red, empty],
            [empty, empty, red, empty, blue],
        ];

        assert_eq!(color_diagonals(&board), 6);
        assert_eq!(Objective::ColorDiagonals(2).score(&board), 12);
    }

    #[test]
    fn test_count_and_distinct_objectives() {
        let mut board = [[BoardCell::default(); BOARD_COLS]; BOARD_ROWS];
        // Fill row 0 with 5 distinct colors and faces 1..=5, plus a 6 in row 1.
        let colors = [
            Color::Red,
            Color::Yellow,
            Color::Green,
            Color::Blue,
            Color::Purple,
        ];
        for (c, &color) in colors.iter().enumerate() {
            board[0][c] = BoardCell::with_die(Dice {
                color,
                face: (c + 1) as u8,
            });
        }
        board[1][0] = BoardCell::with_die(Dice {
            color: Color::Blue,
            face: 6,
        });
        assert_eq!(Objective::RowColors(6).score(&board), 6);
        assert_eq!(Objective::RowNumbers(5).score(&board), 5);
        assert_eq!(Objective::Colors(4).score(&board), 4);
        assert_eq!(Objective::Numbers(5).score(&board), 5);
        assert_eq!(Objective::Pair12(2).score(&board), 2);
        assert_eq!(Objective::Pair34(2).score(&board), 2);
        assert_eq!(Objective::Pair56(2).score(&board), 2);

        // Out-of-range face values must not panic.
        board[2][0] = BoardCell::with_die(Dice {
            color: Color::Red,
            face: 0,
        });
        board[2][1] = BoardCell::with_die(Dice {
            color: Color::Red,
            face: 7,
        });
        assert_eq!(Objective::RowNumbers(5).score(&board), 5);
        assert_eq!(Objective::Numbers(5).score(&board), 5);
    }
}
