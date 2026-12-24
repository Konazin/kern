//! The search window, shared by commands, conversations and files.

use std::path::MAIN_SEPARATOR;

use super::app::Action;
use crate::language::t;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Commands,
    Sessions,
    Files,
    Languages,
    Projects,
    Models,
    ModelFolder,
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
    pub query: String,
    pub selected: usize,
    pub items: Vec<Item>,
    /// The items are folders of a path being written.
    pub lists_paths: bool,
}

impl Picker {
    pub fn new(kind: Kind, items: Vec<Item>) -> Self {
        Self { kind, query: String::new(), selected: 0, items, lists_paths: false }
    }

    pub fn title(&self) -> &'static str {
        match self.kind {
            Kind::Commands => t().find_command,
            Kind::Sessions => t().find_session,
            Kind::Files => t().find_file,
            Kind::Languages => t().find_language,
            Kind::Projects => t().find_project,
            Kind::Models => t().find_model,
            Kind::ModelFolder => t().find_model_folder,
        }
    }

    /// Items with every word of the query, in any order and without caring for accents.
    pub fn found(&self) -> Vec<&Item> {
        let query = simple(&self.query);
        self.items
            .iter()
            .filter(|item| {
                let text = simple(&format!("{} {}", item.label, item.detail));
                query.split_whitespace().all(|word| text.contains(word))
            })
            .collect()
    }

    pub fn write(&mut self, text: &str) {
        self.query.extend(text.chars().filter(|c| !c.is_control()));
        self.selected = 0;
    }

    /// Goes into the chosen folder, as Tab does in a shell.
    pub fn complete(&mut self) {
        let Some(item) = self.found().get(self.selected).map(|item| (*item).clone()) else { return };
        if let Action::OpenTab(path) | Action::ModelFolder(path) = &item.action {
            let written = if self.lists_paths { item.label } else { crate::projects::shown(path) };
            self.query = format!("{}{MAIN_SEPARATOR}", written.trim_end_matches(['/', MAIN_SEPARATOR]));
            self.selected = 0;
        }
    }

    pub fn erase(&mut self) {
        self.query.pop();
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
