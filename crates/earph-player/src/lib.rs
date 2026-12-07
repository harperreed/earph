// ABOUTME: The gpui desktop player: presentation model, window layout and views.
// ABOUTME: Built from the design handoff kept in this crate's design/handoff directory.

pub mod artwork;
pub mod assets;
pub mod cli;
pub mod demo;
pub mod engine;
pub mod host;
pub mod layout;
pub mod model;
/// The handoff's colour and size constants, used as delivered.
#[path = "../design/handoff/tokens.rs"]
pub mod tokens;
pub mod ui;

#[cfg(target_os = "linux")]
mod x11_size;
