//! Spare: if this disk died now, what would be lost. The state of Time Machine and, per
//! folder, whether the work in it exists anywhere else. A library so that the Patina suite
//! can show it as one of its sections; `spare` the program is `run`.

#[cfg(not(target_os = "macos"))]
compile_error!("Spare asks Time Machine (tmutil), so it only builds on macOS.");

mod cloud;
mod folders;
mod git;
mod gui;
pub mod menu;
mod run;
mod scan;
mod tm;
mod tools;

pub use gui::{App, Link, run};
pub use menu::{Menu, MenuItem};
