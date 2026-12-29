//! The box where the person writes.

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

#[derive(Debug, Default)]
pub struct Editor {
    text: String,
    /// Byte position in `text`, always between two letters.
    cursor: usize,
    sent: Vec<String>,
    /// Which sent message is being shown, when walking back with the arrows.
    recalled: Option<usize>,
}

impl Editor {
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn insert(&mut self, text: &str) {
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        self.text.insert_str(self.cursor, &text);
        self.cursor += text.len();
    }

    pub fn clear(&mut self) {
        self.set(String::new());
        self.recalled = None;
    }

    fn set(&mut self, text: String) {
        self.cursor = text.len();
        self.text = text;
    }

    /// Messages of other days, the newest last, for the arrow up.
    pub fn remember(&mut self, messages: impl Iterator<Item = String>) {
        self.sent = messages.filter(|text| !text.is_empty()).collect();
        self.sent.dedup();
    }

    /// Takes the message and remembers it.
    pub fn send(&mut self) -> String {
        let text = self.text.trim().to_string();
        self.clear();
        if self.sent.last() != Some(&text) {
            self.sent.push(text.clone());
        }
        text
    }

    fn before(&self) -> usize {
        self.text[..self.cursor].graphemes(true).next_back().map_or(0, str::len)
    }

    fn after(&self) -> usize {
        self.text[self.cursor..].graphemes(true).next().map_or(0, str::len)
    }

    pub fn left(&mut self) {
        self.cursor -= self.before();
    }

    pub fn right(&mut self) {
        self.cursor += self.after();
    }

    pub fn word_left(&mut self) {
        self.cursor = self.word_start();
    }

    pub fn word_right(&mut self) {
        let rest = &self.text[self.cursor..];
        let word = rest.trim_start();
        self.cursor += rest.len() - word.len() + word.find(char::is_whitespace).unwrap_or(word.len());
    }

    /// Where the word before the cursor starts.
    fn word_start(&self) -> usize {
        let head = self.text[..self.cursor].trim_end();
        head.rfind(char::is_whitespace).map_or(0, |at| at + head[at..].chars().next().map_or(0, char::len_utf8))
    }

    pub fn backspace(&mut self) {
        let end = self.cursor;
        self.left();
        self.text.drain(self.cursor..end);
    }

    pub fn delete(&mut self) {
        self.text.drain(self.cursor..self.cursor + self.after());
    }

    pub fn delete_word(&mut self) {
        let start = self.word_start();
        self.text.drain(start..self.cursor);
        self.cursor = start;
    }

    pub fn home(&mut self) {
        self.cursor = self.text[..self.cursor].rfind('\n').map_or(0, |at| at + 1);
    }

    pub fn end(&mut self) {
        self.cursor += self.text[self.cursor..].find('\n').unwrap_or(self.text.len() - self.cursor);
    }

    /// Goes up one line, or to the previous sent message when already on the first.
    pub fn up(&mut self) {
        let column = self.column();
        self.home();
        if self.cursor > 0 {
            self.cursor -= 1;
            self.home();
            self.go_to(column);
        } else {
            let index = self.recalled.unwrap_or(self.sent.len());
            // Never throws away something the person is writing.
            if index > 0 && (self.recalled.is_some() || self.is_empty()) {
                self.recalled = Some(index - 1);
                self.set(self.sent[index - 1].clone());
            }
        }
    }

    pub fn down(&mut self) {
        let column = self.column();
        self.end();
        if self.cursor < self.text.len() {
            self.cursor += 1;
            self.go_to(column);
        } else if let Some(index) = self.recalled {
            self.recalled = (index + 1 < self.sent.len()).then_some(index + 1);
            self.set(self.recalled.map(|i| self.sent[i].clone()).unwrap_or_default());
        }
    }

    fn column(&self) -> usize {
        self.text[..self.cursor].rsplit('\n').next().unwrap_or_default().graphemes(true).count()
    }

    fn go_to(&mut self, column: usize) {
        let line = self.text[self.cursor..].split('\n').next().unwrap_or_default();
        self.cursor += line.graphemes(true).take(column).map(str::len).sum::<usize>();
    }

    /// The text broken into rows, and the cursor's row and column.
    pub fn rows(&self, width: usize) -> (Vec<String>, (usize, usize)) {
        let (rows, places) = self.places(width);
        let cursor =
            places.iter().find(|(at, ..)| *at == self.cursor).map_or((0, 0), |&(_, row, column)| (row, column));
        (rows, cursor)
    }

    /// Moves the cursor to a clicked place, or to the end of the row when the click is after it.
    pub fn click(&mut self, width: usize, row: usize, column: usize) {
        let (_, places) = self.places(width);
        let nearest = places.iter().rfind(|(_, r, c)| *r < row || (*r == row && *c <= column));
        self.cursor = nearest.map_or(self.cursor, |(at, ..)| *at);
    }

    /// Rows, and the row and column of each place where the cursor can be.
    fn places(&self, width: usize) -> (Vec<String>, Vec<(usize, usize, usize)>) {
        let width = width.max(1);
        let mut rows = vec![String::new()];
        let mut places: Vec<(usize, usize, usize)> = Vec::new();
        // Where the word being written starts: its place, and its byte in the row.
        let mut word = (0, 0);
        for (at, letter) in self.text.grapheme_indices(true) {
            let shown = if letter == "\t" { "    " } else { letter };
            let used = rows[rows.len() - 1].width();
            let space = letter.chars().all(char::is_whitespace);
            // A space never starts a row: it stays after the last word, even past the edge.
            if !space && used + shown.width() > width && used > 0 {
                let (first, byte) = if word.1 > 0 { word } else { (places.len(), rows[rows.len() - 1].len()) };
                let last = rows.len() - 1;
                let moved = rows[last].split_off(byte);
                let before = rows[last].width();
                for place in &mut places[first..] {
                    *place = (place.0, last + 1, place.2 - before);
                }
                rows.push(moved);
                word = (first, 0);
            }
            let row = rows.len() - 1;
            places.push((at, row, rows[row].width().min(width)));
            if letter == "\n" {
                rows.push(String::new());
                word = (places.len(), 0);
            } else {
                rows[row].push_str(shown);
                if space {
                    word = (places.len(), rows[row].len());
                }
            }
        }
        if rows[rows.len() - 1].width() >= width {
            rows.push(String::new()); // room for the cursor itself
        }
        let row = rows.len() - 1;
        places.push((self.text.len(), row, rows[row].width()));
        (rows, places)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cursor_walks_by_words() {
        let mut editor = Editor::default();
        editor.insert("abre  ação\nfim");
        let mut steps = Vec::new();
        for walk in [Editor::word_left, Editor::word_left, Editor::word_left, Editor::word_left] {
            walk(&mut editor);
            steps.push(editor.cursor);
        }
        for walk in [Editor::word_right, Editor::word_right, Editor::word_right, Editor::word_right] {
            walk(&mut editor);
            steps.push(editor.cursor);
        }
        assert_eq!(steps, [13, 6, 0, 0, 4, 12, 16, 16]);
    }

    fn with(text: &str) -> Editor {
        let mut editor = Editor::default();
        editor.insert(text);
        editor
    }

    #[test]
    fn accents_and_emoji_are_one_letter() {
        let mut editor = with("ação 👩‍💻");
        editor.backspace();
        assert_eq!(editor.text(), "ação ");
        editor.delete_word();
        assert_eq!(editor.text(), "");
        let mut editor = with("né");
        editor.left();
        editor.delete();
        assert_eq!(editor.text(), "n");
    }

    #[test]
    fn arrows_move_between_lines_and_then_through_sent_messages() {
        let mut editor = with("primeira");
        assert_eq!(editor.send(), "primeira");
        editor.insert("abc\nde");
        editor.up();
        editor.insert("X");
        assert_eq!(editor.text(), "abXc\nde");
        editor.up();
        assert_eq!(editor.text(), "abXc\nde", "a draft is never replaced");
        editor.clear();
        editor.up();
        assert_eq!(editor.text(), "primeira");
        editor.down();
        assert_eq!(editor.text(), "");
    }

    #[test]
    fn rows_follow_the_width_and_the_cursor() {
        let mut editor = with("abcde");
        assert_eq!(editor.rows(3), (vec!["abc".into(), "de".into()], (1, 2)));
        assert_eq!(with("abc").rows(3).1, (1, 0));
        editor.home();
        assert_eq!(editor.rows(3).1, (0, 0));
    }

    #[test]
    fn a_word_that_does_not_fit_goes_down_whole() {
        let mut editor = with("eu quero isso aqui");
        assert_eq!(editor.rows(10), (vec!["eu quero ".into(), "isso aqui".into()], (1, 9)));
        // Longer than a row, it has to break somewhere.
        assert_eq!(with("um abcdefghijkl").rows(6).0, ["um ", "abcdef", "ghijkl", ""]);
        assert_eq!(with("ação 日本語 é").rows(7).0, ["ação ", "日本語 ", "é"]);
        // A space at the edge waits there, and the next word starts the row below.
        assert_eq!(with("abcd ef").rows(4).0, ["abcd ", "ef"]);
        editor.click(10, 1, 1);
        editor.insert("|");
        assert_eq!(editor.text(), "eu quero i|sso aqui");
    }

    #[test]
    fn a_click_puts_the_cursor_under_the_mouse() {
        let mut editor = with("abc\nde");
        for (row, column, text) in [(0, 1, "a|bc\nde"), (0, 9, "abc|\nde"), (1, 1, "abc\nd|e"), (5, 0, "abc\nde|")] {
            editor.click(10, row, column);
            editor.insert("|");
            assert_eq!(editor.text(), text);
            editor.backspace();
        }
    }
}
