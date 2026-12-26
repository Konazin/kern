//! The search window, shared by commands, conversations and files.

use std::path::{MAIN_SEPARATOR, MAIN_SEPARATOR_STR};

use super::app::Action;
use super::editor::Editor;
use crate::language::t;
use crate::persona::Persona;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Commands,
    Sessions,
    Files,
    Languages,
    Projects,
    Models,
    Endpoints,
    ModelFolder,
    Contexts,
    Thinking,
    Persona,
    Extras,
    Messages,
    Back,
}

#[derive(Clone, Debug)]
pub struct Item {
    pub label: String,
    /// Shown on the right, and also searched.
    pub detail: String,
    pub action: Action,
}

#[derive(Debug)]
pub struct Picker {
    pub kind: Kind,
    pub query: Editor,
    pub selected: usize,
    pub items: Vec<Item>,
    /// The items are folders of a path being written.
    pub lists_paths: bool,
}

impl Picker {
    pub fn new(kind: Kind, items: Vec<Item>) -> Self {
        Self { kind, query: Editor::default(), selected: 0, items, lists_paths: false }
    }

    pub fn title(&self) -> &'static str {
        match self.kind {
            Kind::Commands => t().find_command,
            Kind::Sessions => t().find_session,
            Kind::Files => t().find_file,
            Kind::Languages => t().find_language,
            Kind::Projects => t().find_project,
            Kind::Models => t().find_model,
            Kind::Endpoints => t().find_endpoint,
            Kind::ModelFolder => t().find_model_folder,
            Kind::Contexts => t().find_context,
            Kind::Thinking => t().find_thinking,
            Kind::Persona => t().persona.find,
            Kind::Extras => t().find_extra,
            Kind::Messages => t().find_message,
            Kind::Back => t().find_back,
        }
    }

    /// Models come from this computer or from a server, and each has its side.
    pub fn sides(&self) -> Option<[(Kind, &'static str); 2]> {
        let sides = [(Kind::Models, t().on_this_computer), (Kind::Endpoints, "Endpoint")];
        sides.iter().any(|(kind, _)| *kind == self.kind).then_some(sides)
    }

    /// Items with every word of the query, in any order and without caring for accents.
    pub fn found(&self) -> Vec<&Item> {
        let query = simple(self.query.text());
        let mut found: Vec<&Item> = self
            .items
            .iter()
            .filter(|item| {
                // It says what was written, but never shows a key.
                let written = |persona: &Persona| !persona.words.is_empty() && item.label == self.query.text().trim();
                if matches!(&item.action, Action::AddEndpoint(_))
                    || matches!(&item.action, Action::SetPersona(persona) if written(persona))
                {
                    return true;
                }
                let text = simple(&format!("{} {}", item.label, item.detail));
                query.split_whitespace().all(|word| text.contains(word))
            })
            .collect();
        // Whoever writes `/context` wants that command, not the first one that speaks of context.
        let command = format!("/{}", query.trim());
        if command.len() > 1 {
            found.sort_by_key(|item| !item.detail.split_whitespace().any(|word| simple(word).starts_with(&command)));
        }
        found
    }

    pub fn write(&mut self, text: &str) {
        let text: String = text.chars().filter(|c| !c.is_control()).collect();
        // Nobody wants a whole path inside the folder that was offered as a start.
        let start = self.query.text().strip_prefix('~').is_some_and(|rest| rest == MAIN_SEPARATOR_STR);
        let drive = text.as_bytes().get(1) == Some(&b':');
        if start && (drive || text.starts_with(['~', '/', MAIN_SEPARATOR])) {
            self.query.clear();
        }
        self.query.insert(&text);
        self.selected = 0;
    }

    /// Goes into the chosen folder, as Tab does in a shell.
    pub fn complete(&mut self) {
        let Some(item) = self.found().get(self.selected).map(|item| (*item).clone()) else { return };
        if let Action::OpenTab(path) | Action::ModelFolder(path) = &item.action {
            let written = if self.lists_paths { item.label } else { crate::projects::shown(path) };
            self.query.clear();
            self.query.insert(&format!("{}{MAIN_SEPARATOR}", written.trim_end_matches(['/', MAIN_SEPARATOR])));
            self.selected = 0;
        }
    }

    /// Changes what is written, such as erasing a letter.
    pub fn rewrite(&mut self, change: fn(&mut Editor)) {
        change(&mut self.query);
        self.selected = 0;
    }

    pub fn step(&mut self, by: isize) {
        let count = self.found().len() as isize;
        if count > 0 {
            self.selected = (self.selected as isize + by).rem_euclid(count) as usize;
        }
    }

    /// Like `step`, but stops at the ends, which is what a mouse wheel is expected to do.
    pub fn scroll(&mut self, by: isize) {
        let last = self.found().len().saturating_sub(1);
        self.selected = self.selected.saturating_add_signed(by).min(last);
    }

    pub fn chosen(&self) -> Option<Action> {
        self.found().get(self.selected).map(|item| item.action.clone())
    }
}

fn simple(text: &str) -> String {
    text.to_lowercase()
        .chars()
        .map(|c| match c {
            'á' | 'à' | 'â' | 'ã' => 'a',
            'é' | 'ê' => 'e',
            'í' => 'i',
            'ó' | 'ô' | 'õ' => 'o',
            'ú' | 'ü' => 'u',
            'ç' => 'c',
            c => c,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_whole_path_takes_the_place_of_the_offered_start() {
        let written = |parts: &[&str]| {
            let mut picker = Picker::new(Kind::ModelFolder, Vec::new());
            parts.iter().for_each(|part| picker.write(part));
            picker.query.text().to_string()
        };
        let start = format!("~{MAIN_SEPARATOR}");
        assert_eq!(written(&[&start, "/mnt/models"]), "/mnt/models");
        assert_eq!(written(&[&start, "/", "m", "n", "t", "/"]), "/mnt/");
        assert_eq!(written(&[&start, "ia"]), format!("{start}ia"));
        assert_eq!(written(&[&start, "D:\\ia"]), "D:\\ia");
    }

    #[test]
    fn the_middle_of_the_text_can_be_corrected() {
        let mut picker = Picker::new(Kind::Projects, Vec::new());
        picker.write("/mtn/x");
        (0..2).for_each(|_| picker.query.left());
        picker.rewrite(Editor::backspace);
        picker.query.left();
        picker.write("n");
        assert_eq!(picker.query.text(), "/mnt/x");
    }
}
