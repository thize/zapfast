//! The screens of the GPUI port: login with QR, the chat list and the
//! conversation, drawn from [`state::UiState`], which backend events fill and
//! which hands the reader's actions back as the model's own `Action`s. The
//! backend itself is not here: `--demo` stands one in with synthetic data.

pub mod assets;
pub mod avatar;
pub mod chat;
pub mod chat_list;
pub mod cli;
pub mod copy;
pub mod demo;
pub mod login;
pub mod markup;
pub mod menus;
pub mod msgview;
pub mod palette;
pub mod run;
pub mod selection;
pub mod shell;
pub mod state;
pub mod stats;
pub mod timefmt;
pub mod ui;
