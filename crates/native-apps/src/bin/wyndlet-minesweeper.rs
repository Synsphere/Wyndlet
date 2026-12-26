//! Native 9×9 Minesweeper. The first revealed cell and its neighbours are safe.
//! State is held exclusively in this process; minimise never resets it.
use std::time::{SystemTime, UNIX_EPOCH};
use wyndlet_native_apps::{Canvas, Rgb};
use wyndlet_surface::{
    Input, Resolution,
    multiplex::{PRIMARY, serve_multi},
};

const SIDE: usize = 9;
const CELLS: usize = SIDE * SIDE;
const MINES: usize = 10;
const CELL: i32 = 25;
const LEFT: i32 = 126;
const TOP: i32 = 44;

#[derive(Clone, Copy, Default)]
struct Cell {
    mine: bool,
    revealed: bool,
    flagged: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Status {
    Ready,
    Playing,
    Won,
    Lost,
}
struct Game {
    cells: [Cell; CELLS],
    status: Status,
    rng: u64,
    keyboard_focus: bool,
    cursor: usize,
    wheel_remainder: i32,
}

fn neighbours(index: usize) -> impl Iterator<Item = usize> {
    let x = index % SIDE;
    let y = index / SIDE;
    (y.saturating_sub(1)..=(y + 1).min(SIDE - 1)).flat_map(move |row| {
        (x.saturating_sub(1)..=(x + 1).min(SIDE - 1)).filter_map(move |col| {
            let i = row * SIDE + col;
            (i != index).then_some(i)
        })
    })
}

impl Game {
    fn new(seed: u64) -> Self {
        Self {
            cells: [Cell::default(); CELLS],
            status: Status::Ready,
            rng: seed.max(1),
            keyboard_focus: false,
            cursor: 0,
            wheel_remainder: 0,
        }
    }
    fn restart(&mut self) {
        let keyboard_focus = self.keyboard_focus;
        *self = Self::new(self.rng.wrapping_add(1));
        self.keyboard_focus = keyboard_focus;
    }
    fn random(&mut self) -> u64 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        self.rng
    }
    fn place(&mut self, first: usize) {
        let mut available: Vec<_> = (0..CELLS)
            .filter(|&i| i != first && !neighbours(first).any(|n| n == i))
            .collect();
        for _ in 0..MINES {
            let choice = self.random() as usize % available.len();
            self.cells[available.swap_remove(choice)].mine = true;
        }
        self.status = Status::Playing;
    }
    fn adjacent(&self, i: usize) -> usize {
        neighbours(i).filter(|&n| self.cells[n].mine).count()
    }
    fn reveal(&mut self, i: usize) {
        if matches!(self.status, Status::Lost | Status::Won)
            || self.cells[i].flagged
            || self.cells[i].revealed
        {
            return;
        }
        if self.status == Status::Ready {
            self.place(i);
        }
        if self.cells[i].mine {
            self.cells[i].revealed = true;
            self.status = Status::Lost;
            return;
        }
        let mut pending = vec![i];
        self.cells[i].revealed = true;
        while let Some(j) = pending.pop() {
            if self.adjacent(j) == 0 {
                for n in neighbours(j) {
                    let cell = &mut self.cells[n];
                    if !cell.mine && !cell.flagged && !cell.revealed {
                        cell.revealed = true;
                        pending.push(n);
                    }
                }
            }
        }
        if self.cells.iter().all(|cell| cell.mine || cell.revealed) {
            self.status = Status::Won;
        }
    }
    fn toggle_flag(&mut self, i: usize) {
        if matches!(self.status, Status::Ready | Status::Playing) && !self.cells[i].revealed {
            self.cells[i].flagged = !self.cells[i].flagged;
        }
    }
    fn move_cursor(&mut self, x: i32, y: i32) {
        let col = (self.cursor % SIDE) as i32;
        let row = (self.cursor / SIDE) as i32;
        self.cursor = ((row + y).clamp(0, SIDE as i32 - 1) as usize) * SIDE
            + (col + x).clamp(0, SIDE as i32 - 1) as usize;
    }

    fn input(&mut self, event: Input) {
        match event {
            Input::Focus(focused) => {
                self.keyboard_focus = focused;
                self.wheel_remainder = 0;
                return;
            }
            Input::Key {
                usage,
                pressed: true,
                ..
            } if self.keyboard_focus => {
                match usage {
                    0x4f => self.move_cursor(1, 0),
                    0x50 => self.move_cursor(-1, 0),
                    0x51 => self.move_cursor(0, 1),
                    0x52 => self.move_cursor(0, -1),
                    0x28 | 0x2c => self.reveal(self.cursor),
                    _ => {}
                }
                return;
            }
            Input::Text(ch) if self.keyboard_focus => {
                match ch.to_ascii_lowercase() {
                    'f' => self.toggle_flag(self.cursor),
                    'n' => self.restart(),
                    _ => {}
                }
                return;
            }
            Input::Wheel(_, y) if self.keyboard_focus => {
                self.wheel_remainder += y;
                let lines = self.wheel_remainder / 120;
                self.wheel_remainder %= 120;
                self.move_cursor(0, -lines);
                return;
            }
            _ => {}
        }
        let (x, y, right) = match event {
            Input::Left(x, y) => (x, y, false),
            Input::Right(x, y) => (x, y, true),
            _ => return,
        };
        if !right && (368..468).contains(&x) && (12..38).contains(&y) {
            self.restart();
            return;
        }
        if !(LEFT..LEFT + CELL * SIDE as i32).contains(&x)
            || !(TOP..TOP + CELL * SIDE as i32).contains(&y)
        {
            return;
        }
        let index = ((y - TOP) / CELL) as usize * SIDE + ((x - LEFT) / CELL) as usize;
        if right {
            self.toggle_flag(index);
        } else {
            self.reveal(index);
        }
    }
    fn draw(&self, resolution: Resolution, pixels: &mut [u8]) {
        let mut c = Canvas::new(pixels, resolution);
        c.clear([17, 29, 42]);
        let text = [227, 237, 245];
        c.text(14, 15, "MINESWEEPER", 3, [132, 229, 215]);
        c.rect(368, 12, 100, 26, [45, 100, 110]);
        c.text(370, 18, "NEW GAME", 2, text);
        c.text(12, 60, "MINES", 2, text);
        c.text(12, 80, &MINES.to_string(), 4, [250, 202, 107]);
        c.text(12, 122, "FLAGS", 2, text);
        c.text(
            12,
            142,
            &self.cells.iter().filter(|c| c.flagged).count().to_string(),
            4,
            [250, 202, 107],
        );
        let (status, tint) = match self.status {
            Status::Ready => ("READY", [177, 210, 227]),
            Status::Playing => ("PLAY", [130, 225, 220]),
            Status::Won => ("YOU WIN", [125, 233, 147]),
            Status::Lost => ("BOOM!", [255, 130, 130]),
        };
        c.text(12, 220, status, 2, tint);
        c.text(362, 60, "LEFT", 2, text);
        c.text(362, 80, "REVEAL", 2, text);
        c.text(362, 119, "RIGHT", 2, text);
        c.text(362, 139, "FLAG", 2, text);
        c.text(362, 195, "9 X 9", 2, [156, 184, 207]);
        c.rect(368, 233, 100, 32, [45, 100, 110]);
        c.text(393, 241, "HELP", 2, text);
        const NUMBERS: [Rgb; 9] = [
            [0, 0, 0],
            [75, 180, 255],
            [115, 224, 150],
            [255, 145, 130],
            [185, 155, 255],
            [255, 196, 100],
            [100, 222, 221],
            [245, 245, 245],
            [255, 172, 219],
        ];
        for (i, cell) in self.cells.iter().enumerate() {
            let x = LEFT + (i % SIDE) as i32 * CELL;
            let y = TOP + (i / SIDE) as i32 * CELL;
            if cell.revealed || (self.status == Status::Lost && cell.mine) {
                c.rect(
                    x + 1,
                    y + 1,
                    CELL - 2,
                    CELL - 2,
                    if cell.mine {
                        [122, 44, 48]
                    } else {
                        [38, 51, 67]
                    },
                );
                if cell.mine {
                    c.ellipse(x + 12, y + 12, 7, 7, [255, 143, 139]);
                    c.rect(x + 3, y + 11, 19, 3, [255, 143, 139]);
                    c.rect(x + 11, y + 3, 3, 19, [255, 143, 139]);
                } else {
                    let n = self.adjacent(i);
                    if n > 0 {
                        c.text(x + 7, y + 6, &n.to_string(), 2, NUMBERS[n]);
                    }
                }
            } else {
                c.rect(x + 1, y + 1, CELL - 2, CELL - 2, [74, 100, 126]);
                c.rect(x + 1, y + 1, CELL - 2, 2, [131, 160, 179]);
                c.rect(x + 1, y + 1, 2, CELL - 2, [131, 160, 179]);
                if cell.flagged {
                    c.rect(x + 8, y + 5, 2, 15, [233, 239, 247]);
                    c.rect(x + 10, y + 5, 10, 8, [255, 125, 113]);
                    c.rect(x + 5, y + 19, 11, 2, [233, 239, 247]);
                }
            }
        }
        if self.keyboard_focus {
            let x = LEFT + (self.cursor % SIDE) as i32 * CELL;
            let y = TOP + (self.cursor / SIDE) as i32 * CELL;
            let gold = [255, 223, 96];
            c.rect(x, y, CELL, 3, gold);
            c.rect(x, y + CELL - 3, CELL, 3, gold);
            c.rect(x, y, 3, CELL, gold);
            c.rect(x + CELL - 3, y, 3, CELL, gold);
            c.rect(362, 49, 115, 143, [17, 29, 42]);
            c.text(362, 56, "KEY MODE", 2, gold);
            c.text(362, 79, "ARROWS", 2, text);
            c.text(362, 99, "SPACE", 2, text);
            c.text(362, 119, "F FLAG", 2, text);
            c.text(362, 139, "N NEW", 2, text);
            c.text(362, 159, "H HELP", 2, text);
            c.text(362, 179, "ESC EXIT", 2, text);
        }
    }
}

fn help(surface: u32, resolution: Resolution, pixels: &mut [u8]) {
    let mut c = Canvas::new(pixels, resolution);
    c.clear([17, 29, 42]);
    c.text(20, 18, "HOW TO PLAY", 4, [132, 229, 215]);
    c.text(342, 20, &format!("ID {}", surface), 2, [132, 229, 215]);
    let text = [227, 237, 245];
    for (y, line) in [
        (62, "LEFT CLICK TO REVEAL A CELL"),
        (90, "RIGHT CLICK TO FLAG A MINE"),
        (118, "NUMBERS COUNT NEARBY MINES"),
        (146, "YOUR FIRST REVEAL IS SAFE"),
        (174, "REVEAL ALL SAFE CELLS TO WIN"),
        (202, "NEW GAME RESETS THE BOARD"),
        (244, "CLOSE HELP TO RETURN TO PLAY"),
    ] {
        c.text(20, y, line, 2, text);
    }
}

fn main() -> std::io::Result<()> {
    let seed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(1, |t| t.as_nanos() as u64)
        ^ u64::from(std::process::id());
    let mut game = Game::new(seed);
    serve_multi(
        |surface| wyndlet_surface::metadata::Metadata {
            title: if surface == PRIMARY {
                "Minesweeper"
            } else {
                "Mine Help"
            }
            .into(),
            icon: [0x18, 0x5A, 0x3C, 0xFF, 0xFF, 0x3C, 0x5A, 0x18],
            limits: if surface == PRIMARY {
                [75, 155, 55, 155]
            } else {
                [90, 135, 80, 130]
            },
        },
        |surface, input, resolution, pixels| {
            if surface != PRIMARY {
                help(surface, resolution, pixels);
                return false;
            }
            let show_help = matches!(input, Input::Left(x, y) if (368..468).contains(&x) && (233..265).contains(&y))
                || (game.keyboard_focus && matches!(input, Input::Text('h' | 'H')));
            if !show_help {
                game.input(input);
            }
            game.draw(resolution, pixels);
            show_help
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn first_reveal_is_safe_and_places_exactly_ten_mines() {
        for first in 0..CELLS {
            let mut game = Game::new(42);
            game.reveal(first);
            assert!(game.cells[first].revealed);
            assert!(!game.cells[first].mine);
            assert_eq!(game.adjacent(first), 0);
            assert_eq!(game.cells.iter().filter(|c| c.mine).count(), MINES);
        }
    }
    #[test]
    fn flag_blocks_reveal_and_restart_clears_state() {
        let mut game = Game::new(3);
        game.toggle_flag(0);
        game.reveal(0);
        assert_eq!(game.status, Status::Ready);
        assert!(game.cells[0].flagged);
        game.toggle_flag(0);
        game.reveal(0);
        game.restart();
        assert_eq!(game.status, Status::Ready);
        assert!(
            game.cells
                .iter()
                .all(|c| !c.revealed && !c.flagged && !c.mine)
        );
    }
    #[test]
    fn keyboard_and_wheel_are_scoped_to_focus() {
        let mut game = Game::new(42);
        let right = Input::Key {
            usage: 0x4f,
            pressed: true,
            repeat: false,
        };
        game.input(right);
        assert_eq!(game.cursor, 0);
        game.input(Input::Focus(true));
        game.input(right);
        assert_eq!(game.cursor, 1);
        game.input(Input::Text('F'));
        assert!(game.cells[1].flagged);
        game.input(Input::Wheel(0, -60));
        assert_eq!(game.cursor, 1);
        game.input(Input::Wheel(0, -60));
        assert_eq!(game.cursor, 10);
        game.input(Input::Key {
            usage: 0x2c,
            pressed: true,
            repeat: false,
        });
        assert!(game.cells[10].revealed);
        game.input(Input::Text('n'));
        assert_eq!(game.status, Status::Ready);
        assert!(game.keyboard_focus);
        game.input(Input::Focus(false));
        game.input(right);
        game.input(Input::Text('f'));
        assert_eq!(game.cursor, 0);
        assert!(!game.cells[0].flagged);
    }
    #[test]
    fn all_safe_cells_win_and_mine_loses() {
        let mut game = Game::new(8);
        game.reveal(0);
        let mine = game.cells.iter().position(|c| c.mine).unwrap();
        game.reveal(mine);
        assert_eq!(game.status, Status::Lost);
        game.restart();
        game.reveal(0);
        for i in 0..CELLS {
            if !game.cells[i].mine {
                game.reveal(i);
            }
        }
        assert_eq!(game.status, Status::Won);
    }
}
