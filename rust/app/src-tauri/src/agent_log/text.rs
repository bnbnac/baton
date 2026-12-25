use super::format::is_deceptive;
use unicode_width::UnicodeWidthChar;

/// Longest line kept in memory, in terminal cells.
const MAX_CELLS: usize = 64 * 1024;
const TAB: usize = 8;
/// Fills the second half of a wide character and the unused edge of a wrapped row.
const EMPTY: char = '\0';

/// Turns terminal bytes into the lines a reader would have seen. Only the current
/// line is kept, so edits within it (progress, readline) are applied and earlier
/// lines survive a screen clear.
pub(crate) struct TextLines {
    parser: vte::Parser,
    line: Line,
}
impl TextLines {
    pub fn new() -> Self {
        Self {
            parser: vte::Parser::new(),
            line: Line {
                start: Start::Unknown,
                ..Line::default()
            },
        }
    }
    pub fn push(&mut self, columns: u16, bytes: &[u8], out: &mut Vec<String>) {
        self.line.width = usize::from(columns.max(2));
        self.line.set_columns();
        self.parser.advance(
            &mut Screen {
                line: &mut self.line,
                out,
            },
            bytes,
        );
    }
    /// Emits the line that has not ended yet.
    pub fn finish(&mut self, out: &mut Vec<String>) {
        self.line.end(out, false);
        self.line.release(out);
        self.line.start = Start::Unknown;
    }
}
#[derive(Clone)]
struct Cell {
    ch: char,
    marks: String,
}
impl Cell {
    fn new(ch: char) -> Self {
        Self {
            ch,
            marks: String::new(),
        }
    }
}
/// Whether the screen column of the line's first cell is known. Recording
/// starts behind a prompt that was not recorded, so at first it is not, and
/// the place where the line wraps has to be told from what the shell sends.
#[derive(Default, Clone, Copy, PartialEq)]
enum Start {
    #[default]
    Known,
    Unknown,
    /// Unknown, and a carriage return came last.
    Returned,
    /// Unknown, and a space followed by an erase came last.
    Padded,
}
#[derive(Default)]
struct Line {
    start: Start,
    width: usize,
    // The width, or practically no limit while the start is unknown.
    columns: usize,
    cells: Vec<Cell>,
    cursor: usize,
    // First cell of the row the cursor is on; a wrapped line has several rows.
    row: usize,
    full_screen: bool,
    // A line that filled its last row before a line feed. Deleting back over a
    // wrap, bash sends that line feed and then moves up again to go on editing.
    held: Option<(Vec<Cell>, usize)>,
}
impl Line {
    fn set_columns(&mut self) {
        self.columns = if self.start == Start::Known {
            self.width
        } else {
            2 * MAX_CELLS
        };
    }
    fn know_start(&mut self) {
        self.start = Start::Known;
        self.set_columns();
    }
    /// The last cell only made the shell wrap; the text goes on in a new row.
    fn wrap_here(&mut self) {
        self.cells.pop();
        self.cursor = self.cells.len();
        self.row = self.cursor;
        self.know_start();
    }
    fn padded(&self) -> bool {
        self.cursor == self.cells.len() && self.cells.last().is_some_and(|c| c.ch == ' ')
    }
    /// Decides what a carriage return before the first line feed meant.
    fn settle_return(&mut self, out: &mut Vec<String>) {
        if self.start != Start::Returned {
            return;
        }
        if self.padded() {
            self.wrap_here();
        } else {
            // Unclear what it goes back to; a new line loses nothing.
            self.end(out, false);
            self.know_start();
        }
    }
    fn line_feed(&mut self, out: &mut Vec<String>) {
        self.know_start();
        self.release(out);
        if self.cells.len() - self.row.min(self.cells.len()) >= self.columns - 1 {
            self.held = Some((std::mem::take(&mut self.cells), self.row));
            self.cursor = 0;
            self.row = 0;
        } else {
            self.end(out, true);
        }
    }
    fn release(&mut self, out: &mut Vec<String>) {
        if let Some((cells, _)) = self.held.take() {
            out.push(text(cells));
        }
    }
    /// Goes back to the held line when nothing was written below it.
    fn resume(&mut self) -> bool {
        if !self.cells.is_empty() {
            return false;
        }
        let Some((cells, row)) = self.held.take() else {
            return false;
        };
        let column = self.column();
        self.cells = cells;
        self.row = row;
        self.go_to(column);
        true
    }
    fn end(&mut self, out: &mut Vec<String>, keep_empty: bool) {
        if keep_empty || !self.cells.is_empty() {
            self.release(out);
            out.push(text(std::mem::take(&mut self.cells)));
        }
        self.cursor = 0;
        self.row = 0;
    }
    fn row_end(&self) -> usize {
        self.row + self.columns
    }
    fn wide_at(&self, at: usize) -> bool {
        self.cells
            .get(at)
            .is_some_and(|c| c.ch.width().unwrap_or(0) == 2)
    }
    /// Blanks the halves that would remain of wide characters cut at `at`.
    fn split_at(&mut self, at: usize) {
        if at > 0 && at < self.cells.len() && self.wide_at(at - 1) {
            self.cells[at - 1] = Cell::new(' ');
            self.cells[at] = Cell::new(' ');
        }
    }
    fn print(&mut self, ch: char, out: &mut Vec<String>) {
        if is_deceptive(ch) {
            return;
        }
        self.release(out);
        self.settle_return(out);
        let width = ch.width().unwrap_or(0);
        if self.start == Start::Padded {
            self.start = Start::Unknown;
            if width == 2 {
                self.wrap_here();
            }
        }
        if width == 0 {
            let end = self.cursor.min(self.cells.len());
            if let Some(cell) = self.cells[..end].iter_mut().rev().find(|c| c.ch != EMPTY) {
                cell.marks.push(ch);
            }
            return;
        }
        if self.cursor + width > self.row_end() {
            self.pad(self.row_end(), EMPTY);
            self.row = self.row_end();
            self.cursor = self.row;
        }
        if self.cursor + width > MAX_CELLS {
            self.end(out, false);
        }
        self.pad(self.cursor, ' ');
        self.split_at(self.cursor);
        self.split_at(self.cursor + width);
        for (offset, ch) in [ch, EMPTY].into_iter().take(width).enumerate() {
            match self.cells.get_mut(self.cursor + offset) {
                Some(cell) => *cell = Cell::new(ch),
                None => self.cells.push(Cell::new(ch)),
            }
        }
        self.cursor += width;
    }
    fn pad(&mut self, to: usize, ch: char) {
        while self.cells.len() < to {
            self.cells.push(Cell::new(ch));
        }
    }
    /// After filling the last column a terminal keeps the cursor on it.
    fn column(&self) -> usize {
        (self.cursor - self.row).min(self.columns - 1)
    }
    fn go_to(&mut self, column: usize) {
        self.cursor = self.row + column.min(self.columns - 1);
    }
    /// Moves within the wrapped rows, or reports that the cursor left the line.
    fn move_rows(&mut self, up: bool, count: usize) -> bool {
        let distance = count.saturating_mul(self.columns);
        let column = self.column();
        if up && distance <= self.row {
            self.row -= distance;
        } else if !up && self.row.saturating_add(distance) < self.cells.len() {
            self.row += distance;
        } else {
            return false;
        }
        self.go_to(column);
        true
    }
    fn blank(&mut self, from: usize, to: usize) {
        let to = to.min(self.cells.len());
        if from >= to {
            return;
        }
        self.split_at(from);
        self.split_at(to);
        if to == self.cells.len() {
            self.cells.truncate(from);
        } else {
            self.cells[from..to].fill(Cell::new(' '));
        }
    }
    /// Bash fills the last column with a space and erases it when a wide
    /// character does not fit there; that space is not part of the text.
    fn drop_padding(&mut self) {
        if let Some(cell) = self.cells.get_mut(self.cursor - 1) {
            if cell.ch == ' ' {
                *cell = Cell::new(EMPTY);
            }
        }
    }
    fn shift(&mut self, insert: bool, count: usize) {
        let at = self.row + self.column();
        let end = self.row_end().min(self.cells.len());
        if at >= end {
            return;
        }
        let count = count.min(self.row_end() - at);
        self.split_at(at);
        let last_row = end == self.cells.len();
        if insert {
            self.cells
                .splice(at..at, vec![Cell::new(' '); count])
                .for_each(drop);
            let cut = self.row_end().min(end + count);
            self.split_at(cut);
            self.cells.drain(cut..end + count);
        } else {
            let cut = (at + count).min(end);
            self.split_at(cut);
            self.cells.drain(at..cut);
            if !last_row {
                let fill = end - (cut - at);
                self.cells
                    .splice(fill..fill, vec![Cell::new(' '); cut - at])
                    .for_each(drop);
            }
        }
        self.cursor = at;
    }
}
fn text(cells: Vec<Cell>) -> String {
    let mut text = String::with_capacity(cells.len());
    for cell in cells {
        if cell.ch != EMPTY {
            text.push(cell.ch);
            text.push_str(&cell.marks);
        }
    }
    text
}
struct Screen<'a> {
    line: &'a mut Line,
    out: &'a mut Vec<String>,
}
impl Screen<'_> {
    fn leave_line(&mut self) {
        self.line.end(self.out, false);
        self.line.release(self.out);
    }
    fn full_screen(&mut self, on: bool) {
        self.leave_line();
        if self.line.full_screen != on {
            self.line.full_screen = on;
            let mark = if on {
                "[전체 화면 시작]"
            } else {
                "[전체 화면 끝]"
            };
            self.out.push(mark.into());
        }
    }
}
impl vte::Perform for Screen<'_> {
    fn print(&mut self, ch: char) {
        self.line.print(ch, self.out);
    }
    fn execute(&mut self, byte: u8) {
        match byte {
            b'\n' | 0x0b | 0x0c => self.line.line_feed(self.out),
            b'\r' if self.line.start != Start::Known => self.line.start = Start::Returned,
            b'\r' => self.line.cursor = self.line.row,
            0x08 => self.line.go_to(self.line.column().saturating_sub(1)),
            b'\t' => self.line.go_to((self.line.column() / TAB + 1) * TAB),
            _ => {}
        }
    }
    fn esc_dispatch(&mut self, intermediates: &[u8], _: bool, byte: u8) {
        if intermediates.is_empty() && matches!(byte, b'D' | b'E' | b'M' | b'c') {
            self.leave_line();
        }
    }
    fn csi_dispatch(&mut self, params: &vte::Params, marks: &[u8], _: bool, action: char) {
        let first = params.iter().next().map_or(0, |p| p[0]);
        if marks == b"?" {
            if matches!(action, 'h' | 'l')
                && params.iter().any(|p| matches!(p[0], 47 | 1047 | 1049))
            {
                self.full_screen(action == 'h');
            }
            return;
        }
        if !marks.is_empty() {
            return;
        }
        let count = usize::from(first.max(1));
        if action != 'm' {
            self.line.settle_return(self.out);
        }
        if action == 'G' && self.line.start != Start::Known {
            self.leave_line();
            self.line.know_start();
        }
        let line = &mut *self.line;
        let at = line.row + line.column();
        match action {
            'C' => line.go_to(line.column() + count),
            'D' => line.go_to(line.column().saturating_sub(count)),
            'G' => line.go_to(count - 1),
            'K' => match first {
                0 if line.cursor == line.row_end() => line.drop_padding(),
                0 => {
                    line.blank(line.cursor, line.row_end());
                    if line.start == Start::Unknown && line.padded() {
                        line.start = Start::Padded;
                    }
                }
                1 => line.blank(line.row, at + 1),
                2 => line.blank(line.row, line.row_end()),
                _ => {}
            },
            'X' => line.blank(at, (at + count).min(line.row_end())),
            'P' => line.shift(false, count),
            '@' => line.shift(true, count),
            'J' if first == 0 => line.blank(line.cursor, usize::MAX),
            'A' | 'B' => {
                let resumed = action == 'A' && count == 1 && line.resume();
                if !resumed && !line.move_rows(action == 'A', count) {
                    self.leave_line();
                }
            }
            'H' | 'f' | 'E' | 'F' | 'd' | 'J' => self.leave_line(),
            _ => {}
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn lines(columns: u16, bytes: &[u8]) -> Vec<String> {
        let mut out = Vec::new();
        let mut text = at_line_start();
        text.push(columns, bytes, &mut out);
        text.finish(&mut out);
        out
    }
    fn at_line_start() -> TextLines {
        let mut text = TextLines::new();
        text.push(120, b"\r\n", &mut Vec::new());
        text
    }
    const A20: &str = "aaaaaaaaaaaaaaaaaaaa";
    fn cases() -> Vec<(&'static str, u16, Vec<u8>, Vec<String>)> {
        let case = |name, columns, input: &str, expected: &[&str]| {
            (
                name,
                columns,
                input.as_bytes().to_vec(),
                expected.iter().map(|s| s.to_string()).collect(),
            )
        };
        vec![
            case(
                "strips_colour_and_title",
                120,
                "\x1b]0;t\x07\x1b[31mred\x1b[0m\r\n",
                &["red"],
            ),
            case(
                "keeps_only_the_last_progress_state",
                120,
                "10%\r50%\r100%\r\n",
                &["100%"],
            ),
            case("erase_to_end_of_line", 120, "abcdef\r\x1b[Kxy\r\n", &["xy"]),
            case(
                "wrapped_command_keeps_its_beginning",
                20,
                &format!("{A20} \rbbbbb\r\n"),
                &[&format!("{A20}bbbbb")],
            ),
            case(
                "editing_moves_back_into_the_first_wrapped_row",
                20,
                &format!("{A20} \rbb\x1b[A\rX\x1b[B\r\n"),
                &[&format!("X{}bb", &A20[1..])],
            ),
            // The next three are what bash 5.1 sends, captured at 20 columns.
            case(
                "bash_deletes_back_over_the_wrap",
                20,
                &format!(
                    "$ echo xxxxxxxxxxxxx \r12\x08\x1b[K\r\x1b[K\x1b[A{0}\x1b[K\r\n\r\x1b[K\x1b[A{0}OK\r\n",
                    "\x1b[C".repeat(19)
                ),
                &["$ echo xxxxxxxxxxxxOK"],
            ),
            case(
                "bash_pads_before_a_wide_character",
                20,
                "$ echo 가나다라마바 \x1b[K사아자\r\n\x1b[?2004l\r가\r\n",
                &["$ echo 가나다라마바사아자", "가"],
            ),
            case(
                "bash_space_at_the_edge_is_kept",
                20,
                "$ echo xxxxxxxxxxxx yz\r\n",
                &["$ echo xxxxxxxxxxxx yz"],
            ),
            case(
                "full_rows_stay_separate_lines",
                5,
                "aaaaa\r\nbbbbb\r\n\r\nccccc\r\n",
                &["aaaaa", "bbbbb", "", "ccccc"],
            ),
            case(
                "wide_character_at_the_edge_leaves_no_gap",
                5,
                "가나다\r\n",
                &["가나다"],
            ),
            case(
                "backspace_removes_a_wide_character",
                120,
                "가나\x08\x08\x1b[K다\r\n",
                &["가다"],
            ),
            case(
                "decomposed_korean_is_kept",
                120,
                "\u{1112}\u{1161}\u{11ab}\r\n",
                &["\u{1112}\u{1161}\u{11ab}"],
            ),
            case(
                "insert_and_delete_in_the_middle",
                120,
                "abc\x1b[2D\x1b[1PX\r\n",
                &["aX"],
            ),
            case("insert_shifts_the_rest", 120, "ac\x08\x1b[@b\r\n", &["abc"]),
            case("tabs_keep_columns", 120, "a\tb\r\n\r\n", &["a       b", ""]),
            case(
                "clear_keeps_earlier_lines",
                120,
                "one\r\n\x1b[H\x1b[2J\x1b[3Jtwo\r\n",
                &["one", "two"],
            ),
            case(
                "erase_below_does_not_split_the_prompt",
                120,
                "$ \x1b[Jls\r\n",
                &["$ ls"],
            ),
            case(
                "full_screen_is_marked",
                120,
                "\x1b[?1049hvim\x1b[?1049l$ \r\n",
                &["[전체 화면 시작]", "vim", "[전체 화면 끝]", "$ "],
            ),
            (
                "invalid_utf8_becomes_replacement",
                120,
                b"a\xffb\r\n".to_vec(),
                vec!["a\u{fffd}b".into()],
            ),
            case("unfinished_line_is_kept", 120, "$ sleep", &["$ sleep"]),
        ]
    }
    #[test]
    fn terminal_bytes_become_readable_lines() {
        let mut failures = vec![];
        for (name, columns, input, expected) in cases() {
            let got = lines(columns, &input);
            if got != expected {
                failures.push(format!("{name}: {got:?} != {expected:?}"));
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }
    #[test]
    fn split_input_gives_the_same_text() {
        for (name, columns, input, expected) in cases() {
            let mut out = Vec::new();
            let mut text = at_line_start();
            for byte in &input {
                text.push(columns, &[*byte], &mut out);
            }
            text.finish(&mut out);
            assert_eq!(out, expected, "{name}");
        }
    }
    /// A handoff happens behind a prompt that was printed during user control,
    /// so the first line starts at a column nobody told us.
    #[test]
    fn a_segment_starting_behind_a_prompt_loses_nothing() {
        let cases: [(&str, &str, &[&str]); 7] = [
            (
                "typed over the edge",
                "abcdefghijklmnopqr \rstuvwx\r\nout\r\n",
                &["abcdefghijklmnopqrstuvwx", "out"],
            ),
            (
                "three rows",
                &format!("abcdefghijklmnopqr \r{A20} \rend\r\n"),
                &[&format!("abcdefghijklmnopqr{A20}end")],
            ),
            (
                "wide character over the edge",
                "echo 가나다라마바 \x1b[K사아자\r\n",
                &["echo 가나다라마바사아자"],
            ),
            (
                "pasted over the edge and corrected",
                "abcdefghijklmnopqrstuvwx\x08\x08\x1b[KYZ\r\n",
                &["abcdefghijklmnopqrstuvYZ"],
            ),
            (
                "deleted back to the edge",
                "abcdefghijklmnopqrs\r\x1b[KXY\r\n",
                &["abcdefghijklmnopqrs", "XY"],
            ),
            ("redrawn line", "abc\r$ abcd\r\n", &["abc", "$ abcd"]),
            ("short command", "ls\r\n\x1b[?2004l\ra\rb\r\n", &["ls", "b"]),
        ];
        let mut failures = vec![];
        for (name, input, expected) in cases {
            let mut out = Vec::new();
            let mut text = TextLines::new();
            // The second round starts after a finished segment or a gap.
            for round in 1..=2 {
                text.push(20, input.as_bytes(), &mut out);
                text.finish(&mut out);
                if out != expected {
                    failures.push(format!("{name} {round}: {out:?} != {expected:?}"));
                }
                out.clear();
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }
    #[test]
    fn output_cannot_start_a_new_line_or_reorder_text() {
        assert_eq!(
            lines(
                120,
                "x\u{2028}=== 1\u{2029}\u{202e}2\u{2066}3\r\n".as_bytes()
            ),
            ["x=== 123"]
        );
    }
    #[test]
    fn arbitrary_bytes_and_resizes_never_panic() {
        let tokens: [&[u8]; 20] = [
            b"\x1b[",
            b"A",
            b"B",
            b"C",
            b"D",
            b"G",
            b"K",
            b"1K",
            b"2K",
            b"X",
            b"3P",
            b"9@",
            b"J",
            b"\r",
            b"\x08",
            b"\t",
            "가".as_bytes(),
            b"ab",
            b"\n",
            b"\xff",
        ];
        let mut seed = 1_u64;
        let mut next = |n: u64| {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33) % n
        };
        let mut text = TextLines::new();
        let mut out = Vec::new();
        for _ in 0..200_000 {
            let columns = [2, 3, 5, 20][next(4) as usize];
            text.push(columns, tokens[next(20) as usize], &mut out);
            out.clear();
        }
    }
    #[test]
    fn very_long_line_is_split_at_64_kib() {
        let got: Vec<_> = lines(120, &vec![b'x'; 70000])
            .iter()
            .map(String::len)
            .collect();
        assert_eq!(got, [65536, 4464]);
    }
}
