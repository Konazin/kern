//! Errors in terms of what the person can do about them.

use kern_core::Error;
use kern_tools::Summary;

use crate::language::t;
use crate::web::WEB;

pub fn explain(error: &Error) -> String {
    match error {
        Error::Cancelled => t().interrupted.into(),
        Error::Model(error) => explain_model(error),
        Error::Empty { cut_off: true } => t().out_of_output.into(),
        Error::Empty { cut_off: false } => t().empty_answer.into(),
        Error::TooLarge => t().too_large.into(),
    }
}

pub fn explain_model(error: &kern_llm::Error) -> String {
    match error {
        kern_llm::Error::Cancelled => t().interrupted.into(),
        kern_llm::Error::Unreachable(detail) => (t().unreachable)(detail),
        kern_llm::Error::NoModel(path) => (t().no_model)(&path.display().to_string()),
        kern_llm::Error::NotOpened { reason: Some(reason), .. } => (t().not_opened)(reason),
        kern_llm::Error::NotOpened { reason: None, log } => (t().not_opened)(&log.display().to_string()),
        kern_llm::Error::Server { status, message } => (t().refused)(*status, message),
        kern_llm::Error::Broken(detail) => (t().broken)(detail),
    }
}

/// What a tool did, or nothing when its name and status already say it.
pub fn describe(summary: &Summary) -> String {
    let texts = t();
    match summary {
        Summary::Plain => String::new(),
        Summary::Files(count) => (texts.files)(*count),
        Summary::Matches(count) => (texts.matches)(*count),
        Summary::Lines(count) => (texts.lines)(*count),
        Summary::NewFile => texts.new_file.into(),
        Summary::Unchanged => texts.unchanged.into(),
        Summary::TimedOut => texts.timed_out.into(),
        Summary::ExitCode(code) => (texts.exit_code)(*code),
        Summary::Interrupted => texts.interrupted.into(),
        Summary::FirstPart(lines) => (texts.first_part)(*lines),
        Summary::CutOff => texts.call_cut.into(),
        Summary::Reason(reason) => reason.clone(),
    }
}

/// What to know before a tool that did not come from Kern runs.
pub fn outside(source: &str) -> String {
    if source == WEB { t().web_why.into() } else { (t().from_outside)(source) }
}
