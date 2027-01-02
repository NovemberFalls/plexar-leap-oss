//! Plexar Leap: the whole agent in one process. The client crates
//! capture, read and act; this crate plans and decides what needs the user's yes. They talk over an in-memory transport.

pub mod agent;
pub mod answers;
pub mod api;
pub mod board;
pub mod canvas;
pub mod captions;
pub mod claude;
pub mod codex;
pub mod desktop;
pub mod early;
pub mod engine;
pub mod errors;
pub mod fence;
pub mod floor;
pub mod keys;
pub mod lines;
#[cfg(target_os = "linux")]
pub mod linux;
pub mod notes;
pub mod owner;
#[cfg(windows)]
mod paste;
pub mod planner;
pub mod play;
pub mod quick;
#[cfg(any(windows, target_os = "linux"))]
pub mod remind;
pub mod run;
pub mod speaker;
pub mod spelling;
pub mod steps;
pub mod studio;
pub mod voice;
