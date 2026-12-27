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
const SEARCHED: usize = 60;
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
    let found = files::search(workspace, &pattern, ".", SEARCHED).ok()?;
    let name = workspace.relative(file);
    // Each line is `file:number: text`.
    let parts = |line: &str| line.splitn(3, ':').nth(2).map(str::to_string).unwrap_or_default();
    let moved = found.lines().any(|line| defined(&parts(line)).iter().any(|name| gone.contains(name)));
    let module = Regex::new(&format!(r"\b{}\b", regex::escape(file.file_stem()?.to_str()?))).ok()?;
    let imports = |text: &str| ["import", "use ", "require", "include"].iter().any(|word| text.contains(word));
    let here = |line: &str| line.starts_with(&format!("{name}:"));
    let has_import = found.lines().any(|line| here(line) && imports(&parts(line)));
    // After a move, who uses it from its new place is right.
    let wrong = |line: &&str| {
        let text = parts(line);
        !moved || (imports(&text) && module.is_match(&text)) || (here(line) && !has_import)
    };
    let lines: Vec<&str> =
        found.lines().filter(|line| line.contains(':') && !line.starts_with('[')).filter(wrong).collect();
    if lines.is_empty() {
        return None;
    }
    let shown = lines.iter().take(SHOWN).copied().collect::<Vec<_>>().join("\n");
    let more = if lines.len() > SHOWN { "\n[more lines exist]" } else { "" };
    let still = if moved { "still look for it there" } else { "still use it" };
    Some(format!("{name} no longer defines {}. These lines {still}:\n{shown}{more}", gone.join(", ")))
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

    #[test]
    fn a_moved_name_only_points_to_who_looks_in_the_old_place() {
        let folder = tempfile::tempdir().unwrap();
        let workspace = Workspace::new(folder.path()).unwrap();
        let write = |name: &str, text: &str| std::fs::write(workspace.root().join(name), text).unwrap();
        let before = "def slug(text):\n    return text\n\nprint(slug('a'))\n";
        let after = "from slugs import slug\n\nprint(slug('a'))\n";
        write("slugs.py", "def slug(text):\n    return text\n");
        write("shop.py", after);
        write("other.py", "from slugs import slug\nslug('b')\n");
        let told = |after| after_edit(&workspace, &workspace.root().join("shop.py"), before, after);
        assert_eq!(told(after), None);
        write("catalog.py", "from shop import slug\nslug('c')\n");
        let text = told(after).unwrap();
        assert!(text.contains("catalog.py:1") && !text.contains("slugs.py:") && !text.contains("shop.py:"), "{text}");
        // Moved, and forgotten where it was.
        write("shop.py", "print(slug('a'))\n");
        assert!(told("print(slug('a'))\n").unwrap().contains("shop.py:1"));
    }
}
