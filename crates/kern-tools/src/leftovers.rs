//! After an edit removes a name, finds where the project still uses it. Small models rename in one file and forget the
//! others, and nothing tells them until the tests run.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;

use crate::files;
use crate::workspace::Workspace;

/// Lines shown for one edit.
const SHOWN: usize = 6;
/// More names than this gone at once is a file being rewritten, not something renamed.
const NAMES: usize = 5;

/// Names that the code in this text defines.
fn defined(text: &str) -> BTreeSet<&str> {
    static DEFINITION: LazyLock<Regex> = LazyLock::new(|| {
        let words = "def|class|fn|struct|enum|trait|type|interface|function|func|const|static|mod|macro_rules!";
        // What may come before, such as `export default async` or `pub(crate) unsafe`, and Go's receivers after `func`.
        let pattern =
            format!(r"(?m)^[ \t]*(?:[a-z]+(?:\([a-z]+\))?[ \t]+){{0,4}}(?:{words})[ \t]+(?:\([^)\n]*\)[ \t]*)?(\w+)");
        Regex::new(&pattern).unwrap()
    });
    static CONSTANT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?m)^([A-Z][A-Z0-9_]{2,})\s*(?::[^=\n]+)?=[^=]").unwrap());
    let names = DEFINITION.captures_iter(text).chain(CONSTANT.captures_iter(text));
    // Short names appear everywhere without being the same thing.
    names.filter_map(|found| found.get(1)).map(|name| name.as_str()).filter(|name| name.len() > 2).collect()
}

/// What to tell the model after `file` went from one text to the other.
pub fn after_edit(workspace: &Workspace, file: &Path, before: &str, after: &str) -> Option<String> {
    let known = defined(after);
    let gone: Vec<&str> = defined(before).into_iter().filter(|name| !known.contains(name)).collect();
    if gone.is_empty() || gone.len() > NAMES {
        return None;
    }
    let pattern = format!(r"\b(?:{})\b", gone.join("|"));
    let found = files::search(workspace, &pattern, ".", SHOWN).ok()?;
    let lines: Vec<&str> = found.lines().filter(|line| !line.starts_with('[')).collect();
    if lines.is_empty() || found == "No matches found." {
        return None;
    }
    let name = workspace.relative(file);
    Some(format!("{name} no longer defines {}. These lines still use it:\n{}", gone.join(", "), found))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn definitions_are_found_in_many_languages() {
        let text = "def soma(a):\nclass Conta:\n  async def paga(self):\nexport default function abrir() {\n\
                    pub(crate) async fn fechar() {\nfunc (s *Server) Start() {\npub const LIMIT: u8 = 1;\n\
                    export const total = 1\nRATE = 8\nx = 1\nif RATE == 8:\nreturn soma(1)\n";
        let names: Vec<_> = defined(text).into_iter().collect();
        assert_eq!(names, ["Conta", "LIMIT", "RATE", "Start", "abrir", "fechar", "paga", "soma", "total"]);
    }

    #[test]
    fn a_rename_points_to_what_was_forgotten() {
        let folder = tempfile::tempdir().unwrap();
        let workspace = Workspace::new(folder.path()).unwrap();
        let file = workspace.root().join("bank.py");
        std::fs::write(&file, "class Account:\n    pass\n").unwrap();
        std::fs::write(workspace.root().join("app.py"), "from bank import Conta\n\nConta()\nContabil = 1\n").unwrap();
        let told = |before, after| after_edit(&workspace, &file, before, after);
        let text = told("class Conta:\n    pass\n", "class Account:\n    pass\n").unwrap();
        assert!(text.contains("app.py:1") && text.contains("app.py:3") && !text.contains("Contabil"), "{text}");
        assert_eq!(told("class Outra:\n", "class Account:\n"), None);
        assert_eq!(told("class Conta:\n    a = 1\n", "class Conta:\n    a = 2\n"), None);
    }
}
