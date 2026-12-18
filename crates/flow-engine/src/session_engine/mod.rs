//! Pure session rules: breakpoints, launch planning, step instantiation and preflight, turn
//! state, human gates and decisions, pause and resume, recovery after a restart, and the YOLO
//! rules that decide gates without the user (HC7, zero I/O).

pub mod breakpoints;
pub mod decide;
pub mod gates;
pub mod launch;
pub mod lifecycle;
pub mod recovery;
pub mod restore;
pub mod slice_compiler;
pub mod state;
pub mod yolo;
