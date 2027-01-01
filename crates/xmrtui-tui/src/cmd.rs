//! Slash-command menu: parse + fuzzy filter. No I/O, no state.
//!
//! The prompt always starts a command with `/`. Typing filters the menu;
//! Enter runs the highlighted match.

mod commands;
mod parser;

pub use commands::{MenuItem, Parsed, UnlockModeCmd};
pub use parser::{filter_menu, parse};

#[cfg(test)]
mod tests;
