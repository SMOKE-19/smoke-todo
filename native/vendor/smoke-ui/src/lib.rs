//! A shell and small presentation contracts. The caller owns data, effects and focus.
#![forbid(unsafe_code)]

mod app_id;
pub mod commands;
pub mod components;
pub mod layout;
pub mod shell;
pub mod theme;

pub use gpui_kit as kit;
