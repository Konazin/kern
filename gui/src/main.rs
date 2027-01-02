//! Kern in a window.

#![cfg_attr(windows, windows_subsystem = "windows")]

mod browse;
mod console;
mod disc;
mod opening;
mod palette;
mod pieces;
mod setup;
mod side;
mod sky;
mod sound;
mod tell;
mod window;
mod words;
mod work;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::{env, fs};

use kern_cli::config::{self, Config};
use kern_cli::language::{Language, t};
use kern_cli::{demo, projects, tui};

slint::include_modules!();

fn main() -> ExitCode {
    match start() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{}: {error}", t().error);
            ExitCode::FAILURE
        }
    }
}

/// `kern-gui [demo | FOLDER]`
fn start() -> Result<(), String> {
    let data = config::data_folder()?;
    Language::load(&data).set();
    let config = Config::load()?;
    match env::args_os().nth(1) {
        Some(word) if word == "demo" => {
            let (shared, project) = demo::shared(&config)?;
            window::run(shared, &project, true)
        }
        folder => {
            let project = folder.map_or_else(|| last_project(&data), PathBuf::from);
            window::run(tui::shared(&config)?, &project, false)
        }
    }
}

/// Opened from a menu there is no folder, so it goes back to the last one used.
fn last_project(data: &Path) -> PathBuf {
    let here = env::current_dir().ok().filter(|here| Some(here) != env::home_dir().as_ref() && here.parent().is_some());
    let used = here.or_else(|| projects::remembered(data).into_iter().find(|path| path.is_dir()));
    used.unwrap_or_else(|| {
        let folder = env::home_dir().unwrap_or_default().join("Kern");
        let _ = fs::create_dir_all(&folder);
        folder
    })
}
