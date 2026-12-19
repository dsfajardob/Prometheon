//! Pure session rules: breakpoints, launch planning, step instantiation and preflight, turn
//! state, human gates and decisions, pause and resume, recovery after a restart, the YOLO
//! rules that decide gates without the user, delivery timing and tidy-up, and the first usable
//! version and unfinished-card deletion guard, and step checks with their document lock (HC7,
//! zero I/O).

pub mod breakpoints;
pub mod decide;
pub mod delivery;
pub mod first_version;
pub mod gates;
pub mod launch;
pub mod lifecycle;
pub mod recovery;
pub mod restore;
pub mod slice_compiler;
pub mod spec_check;
pub mod state;
pub mod take_back;
pub mod yolo;
