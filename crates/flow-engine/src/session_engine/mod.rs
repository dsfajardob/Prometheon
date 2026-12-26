//! Pure session rules: the appetite and plan fit, breakpoints, which card moves are legal, launch planning, step instantiation and preflight, turn
//! state, human gates and decisions, pause and resume, recovery after a restart, the YOLO
//! rules that decide gates without the user, delivery timing and tidy-up, and the first usable
//! version and unfinished-card deletion guard, step checks with their document lock, card and
//! session estimates, the plan's card waves, owner routing along the flow's router edges, what a
//! step takes of the values in its reach, the graph a session runs, the rounds a session
//! repeats, the rules of a session tree, the change sets a step without a card puts on the
//! session branch, the report of the finished cards an after step is told, and the nodes a start
//! turns off because they cannot work here (HC7, zero I/O).

pub mod advice;
pub mod appetite;
pub mod appetite_plan;
pub mod availability;
pub mod breakpoints;
pub mod card_loop;
pub mod cards;
pub mod change_sets;
pub mod custom_turns;
pub mod decide;
pub mod delivery;
pub mod estimates;
pub mod first_version;
pub mod gates;
pub mod integration;
pub mod launch;
pub mod lifecycle;
pub mod mixed;
pub mod progress;
pub mod recovery;
pub mod resolve_agent;
pub mod restore;
pub mod rounds;
pub mod routing;
pub mod run_graph;
pub mod slice_compiler;
pub mod spec_check;
pub mod state;
pub mod take_back;
pub mod tree;
pub mod waves;
pub mod yolo;
