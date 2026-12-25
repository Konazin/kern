//! One model serves every tab, so their tasks take turns. A task keeps its turn until it ends or stops to
//! ask the person something: switching at each request would make the model read everything again.

use std::collections::VecDeque;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use kern_llm::{Abilities, Backend, Cancel, Error, Message, Piece, Request, Turn};
use serde_json::Value;

use super::worker::News;

const POLL: Duration = Duration::from_millis(50);

/// Tabs that want the model. The first one is using it.
#[derive(Default)]
pub struct Turns(Mutex<VecDeque<u64>>);

/// The place of one tab.
#[derive(Clone)]
pub struct Place {
    pub turns: Arc<Turns>,
    pub tab: u64,
    pub news: Sender<News>,
}

impl Place {
    /// Waits for the model to be free, unless this tab already has it.
    pub fn enter(&self, cancel: &Cancel) -> Result<(), Error> {
        let mut told = false;
        loop {
            {
                let mut line = self.turns.0.lock().unwrap();
                if !line.contains(&self.tab) {
                    line.push_back(self.tab);
                }
                if line.front() == Some(&self.tab) {
                    return Ok(());
                }
            }
            if cancel.is_cancelled() {
                self.leave();
                return Err(Error::Cancelled);
            }
            if !told {
                told = true;
                let _ = self.news.send(News::InLine);
            }
            thread::sleep(POLL);
        }
    }

    pub fn leave(&self) {
        self.turns.0.lock().unwrap().retain(|tab| *tab != self.tab);
    }
}

/// Gives the turn back even if the task breaks.
pub struct Leaving<'a>(pub &'a Place);

impl Drop for Leaving<'_> {
    fn drop(&mut self) {
        self.0.leave();
    }
}

/// The model as one tab sees it.
pub struct SharedModel {
    pub model: Arc<dyn Backend>,
    pub place: Place,
}

impl Backend for SharedModel {
    fn chat(&self, request: &Request, cancel: &Cancel, on_piece: &mut dyn FnMut(Piece)) -> Result<Turn, Error> {
        self.place.enter(cancel)?;
        self.model.chat(request, cancel, on_piece)
    }

    /// Without waiting for a turn: only the task that has it asks.
    fn yes_or_no(&self, messages: &[Message], cancel: &Cancel) -> Option<f64> {
        self.model.yes_or_no(messages, cancel)
    }

    fn count_prompt(&self, messages: &[Message], tools: &[Value]) -> Option<usize> {
        self.model.count_prompt(messages, tools)
    }

    fn context_window(&self) -> Option<usize> {
        self.model.context_window()
    }

    fn model_name(&self) -> Option<String> {
        self.model.model_name()
    }

    fn abilities(&self) -> Option<Abilities> {
        self.model.abilities()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;

    #[test]
    fn the_second_tab_waits_and_can_give_up() {
        let (news, received) = mpsc::channel();
        let turns = Arc::new(Turns::default());
        let place = |tab| Place { turns: turns.clone(), tab, news: news.clone() };
        let (first, second) = (place(1), place(2));
        let cancel = Cancel::default();
        first.enter(&cancel).unwrap();
        first.enter(&cancel).unwrap();
        thread::scope(|scope| {
            let waiting = scope.spawn(|| second.enter(&cancel));
            assert!(matches!(received.recv(), Ok(News::InLine)));
            assert!(!waiting.is_finished());
            first.leave();
            assert!(waiting.join().unwrap().is_ok());
        });
        cancel.cancel();
        assert!(matches!(first.enter(&cancel), Err(Error::Cancelled)));
        second.leave();
        assert!(turns.0.lock().unwrap().is_empty());
    }
}
