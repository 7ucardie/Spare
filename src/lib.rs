//! Spare: if this disk died now, what would be lost. The state of Time Machine and, per
//! folder, whether the work in it exists anywhere else. A library so that the Patina suite
//! can show it as one of its sections; `spare` the program is `run`.

#[cfg(not(target_os = "macos"))]
compile_error!("Spare asks Time Machine (tmutil), so it only builds on macOS.");

/// `spare-cli`: the verdicts on the command line.
pub mod cli;
mod cloud;
mod folders;
mod git;
mod gui;
pub mod menu;
/// The Patina suite's module protocol, the same file in Patina and in every module.
pub mod module;
mod run;
mod scan;
/// The rest of the Patina suite, as the window on its own shows it; the same file in every app.
pub mod suite;
mod tm;
mod tools;

pub use gui::{App, Link, run, serve_module};
pub use menu::{Menu, MenuItem};
