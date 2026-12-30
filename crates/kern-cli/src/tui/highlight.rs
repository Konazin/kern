//! Colors for the code inside answers. It only tells words, texts, numbers and comments apart, which is what the eye
//! looks for; a real parser for each language would be larger than all of Kern.

use ratatui::style::Color;

use super::theme::{ACCENT, GREEN, MUTED, TEXT, YELLOW};

/// Of the languages that models write the most, together. A word that is only a name in one of them may be colored.
const WORDS: [&str; 115] = [
    "abstract",
    "and",
    "as",
    "assert",
    "async",
    "await",
    "bool",
    "boolean",
    "break",
    "case",
    "catch",
    "chan",
    "char",
    "class",
    "const",
    "continue",
    "crate",
    "def",
    "default",
    "defer",
    "del",
    "do",
    "done",
    "double",
    "dyn",
    "echo",
    "elif",
    "else",
    "end",
    "enum",
    "except",
    "export",
    "extends",
    "extern",
    "false",
    "False",
    "fi",
    "final",
    "finally",
    "float",
    "fn",
    "for",
    "foreach",
    "from",
    "func",
    "function",
    "global",
    "go",
    "if",
    "impl",
    "implements",
    "import",
    "in",
    "instanceof",
    "int",
    "interface",
    "is",
    "lambda",
    "let",
    "local",
    "long",
    "loop",
    "map",
    "match",
    "mod",
    "module",
    "move",
    "mut",
    "namespace",
    "new",
    "nil",
    "None",
    "nonlocal",
    "not",
    "null",
    "of",
    "or",
    "package",
    "pass",
    "private",
    "protected",
    "pub",
    "public",
    "raise",
    "range",
    "ref",
    "require",
    "return",
    "select",
    "self",
    "static",
    "str",
    "string",
    "struct",
    "super",
    "switch",
    "template",
    "then",
    "this",
    "throw",
    "throws",
    "trait",
    "true",
    "True",
    "try",
    "type",
    "typeof",
    "undefined",
    "unsafe",
    "use",
    "using",
    "var",
    "void",
    "while",
    "with",
];
const SQL: [&str; 32] = [
    "alter", "and", "as", "by", "create", "delete", "desc", "distinct", "drop", "from", "group", "having", "in",
    "index", "inner", "insert", "into", "join", "key", "left", "limit", "not", "null", "on", "or", "order", "primary",
    "select", "set", "table", "update", "where",
];

/// Colors one block of code, line by line, because a comment or a text may go on in the next one.
pub struct Highlighter {
    comment: &'static [&'static str],
    sql: bool,
    rust: bool,
    /// Nothing is colored: the language has none of this, or is not code.
    plain: bool,
    /// What closes the comment or the text that is still open, and its color.
    open: Option<(&'static str, Color)>,
}

impl Highlighter {
    /// The name that comes after the ```.
    pub fn new(language: &str) -> Self {
        let language = language.trim().to_lowercase();
        let comment: &[&str] = match language.as_str() {
            "py" | "python" | "sh" | "bash" | "shell" | "zsh" | "console" | "toml" | "yaml" | "yml" | "rb" | "ruby"
            | "ini" | "dockerfile" | "make" | "makefile" | "powershell" | "ps1" | "r" | "perl" => &["#"],
            "sql" | "lua" | "haskell" | "hs" => &["--"],
            "json" | "html" | "xml" | "css" | "scss" => &[],
            "php" => &["//", "#"],
            _ => &["//"],
        };
        let plain = matches!(language.as_str(), "" | "text" | "txt" | "diff" | "md" | "markdown" | "output" | "log");
        Self { comment, sql: language == "sql", rust: matches!(language.as_str(), "rust" | "rs"), plain, open: None }
    }

    /// The pieces of a line, in order.
    pub fn line<'a>(&mut self, line: &'a str) -> Vec<(&'a str, Color)> {
        let mut pieces: Vec<(&str, Color)> = Vec::new();
        if self.plain {
            return vec![(line, YELLOW)];
        }
        let mut rest = line;
        while !rest.is_empty() {
            let (size, color) = self.next(rest, pieces.last().map_or("", |(text, _)| text));
            pieces.push((&rest[..size], color));
            rest = &rest[size..];
        }
        pieces
    }

    fn next(&mut self, rest: &str, before: &str) -> (usize, Color) {
        if let Some((end, color)) = self.open {
            let Some(at) = rest.find(end) else { return (rest.len(), color) };
            self.open = None;
            return (at + end.len(), color);
        }
        // `$#`, `a#b` and the like are not comments in a shell.
        let alone = before.is_empty() || before.ends_with(char::is_whitespace);
        if self.comment.iter().any(|mark| rest.starts_with(mark) && (*mark != "#" || alone)) {
            return (rest.len(), MUTED);
        }
        let long: &[(&str, &'static str, Color)] = match self.comment {
            ["#"] => &[("\"\"\"", "\"\"\"", YELLOW), ("'''", "'''", YELLOW)],
            [] => &[("/*", "*/", MUTED), ("<!--", "-->", MUTED)],
            _ => &[("/*", "*/", MUTED), ("`", "`", YELLOW)],
        };
        if let Some(&(start, end, color)) = long.iter().find(|(start, ..)| rest.starts_with(start)) {
            self.open = Some((end, color));
            return (start.len(), color);
        }
        let first = rest.chars().next().unwrap_or(' ');
        if first == '"' || first == '\'' {
            // In Rust, `'a` is a lifetime, and only one letter goes between the two.
            let fits = |size: &usize| {
                !self.rust
                    || first == '"'
                    || *size < 4
                    || rest[1..].starts_with('\\')
                    || rest[..*size].chars().count() == 3
            };
            if let Some(size) = text(rest, first).filter(fits) {
                return (size, YELLOW);
            }
            return (1, TEXT);
        }
        let word = |letter: char| letter.is_alphanumeric() || letter == '_';
        if word(first) {
            let size = rest.find(|letter| !word(letter)).unwrap_or(rest.len());
            let name = &rest[..size];
            let known = if self.sql { SQL.contains(&&*name.to_lowercase()) } else { WORDS.contains(&name) };
            // `list.map` and `self.type` are names.
            let color = match first {
                _ if first.is_ascii_digit() => GREEN,
                _ if known && !before.ends_with('.') => ACCENT,
                _ => TEXT,
            };
            return (size, color);
        }
        // Up to where something else may start.
        let starts = |letter: char| word(letter) || "\"'`/#-<".contains(letter);
        let skip = first.len_utf8();
        (rest[skip..].find(starts).map_or(rest.len(), |at| at + skip), TEXT)
    }
}

/// The size of a text in quotes, when it ends in this line.
fn text(rest: &str, quote: char) -> Option<usize> {
    let mut escaped = false;
    for (at, letter) in rest.char_indices().skip(1) {
        match letter {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            _ if letter == quote => return Some(at + 1),
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only what is not in the common color.
    fn colored(language: &str, code: &'static str) -> Vec<(&'static str, Color)> {
        let mut highlighter = Highlighter::new(language);
        let pieces: Vec<_> = code.lines().flat_map(|line| highlighter.line(line)).collect();
        assert_eq!(pieces.iter().map(|(text, _)| *text).collect::<String>(), code.replace('\n', ""), "nothing is lost");
        pieces.into_iter().filter(|(_, color)| *color != TEXT).collect()
    }

    #[test]
    fn words_texts_numbers_and_comments_have_their_colors() {
        assert_eq!(
            colored("python", "def f(x):  # soma\n    return x + 10 if x else \"a # b\""),
            [
                ("def", ACCENT),
                ("# soma", MUTED),
                ("return", ACCENT),
                ("10", GREEN),
                ("if", ACCENT),
                ("else", ACCENT),
                ("\"a # b\"", YELLOW)
            ]
        );
        assert_eq!(colored("rust", "fn a<'b>(x: &'b str) // oi"), [("fn", ACCENT), ("str", ACCENT), ("// oi", MUTED)]);
        assert_eq!(colored("sql", "SELECT nome -- tudo"), [("SELECT", ACCENT), ("-- tudo", MUTED)]);
        assert_eq!(colored("bash", "a=$#; b.map x#y"), []);
        assert_eq!(colored("", "return 1"), [("return 1", YELLOW)]);
    }

    #[test]
    fn a_comment_or_a_text_goes_on_in_the_next_line() {
        assert_eq!(
            colored("js", "/* um\nreturn */ let\n`a\n${1}` 2"),
            [
                ("/*", MUTED),
                (" um", MUTED),
                ("return */", MUTED),
                ("let", ACCENT),
                ("`", YELLOW),
                ("a", YELLOW),
                ("${1}`", YELLOW),
                ("2", GREEN)
            ]
        );
        assert_eq!(colored("py", "\"\"\"if\"\"\" é").len(), 2);
    }
}
