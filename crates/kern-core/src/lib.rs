//! The agent. It knows nothing about terminals or windows: it emits [`Event`]s and each interface
//! draws them its own way.

mod agent;
mod budget;
mod event;
mod history;
mod prompt;

pub use agent::{Agent, Answer, Config, Error, Report, Stats, Stop};
pub use event::Event;
pub use history::{Exchange, Step};
pub use prompt::{DEFAULT_PROMPT, instruction_file};
