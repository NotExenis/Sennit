//! Provider adapters that drive the official CLIs. No UI code here.
mod backend;
pub mod claude;
pub mod codex;
pub mod cursor;
mod event;
mod exe;
pub mod images;
pub mod mcp;
mod mode;
pub mod models;
mod open_pane;
pub mod options;
mod permissions;
pub mod pilot;
mod process;
pub mod server;
pub mod transcript;
mod usage;

pub use backend::{AgentBackend, Run, RunInput};
pub use event::{
    tool_text, AgentEvent, FileChange, Hunk, RunRequest, Todo, TodoChange, TodoState, Tokens, Usage,
};
pub use exe::{find_in, find_program, program, quiet, quiet_std};
pub use mode::Mode;
pub use open_pane::{NewPane, PaneCall, PaneOffer, PaneProgram, PaneWish, SERVER as PANES_SERVER};
pub use permissions::{
    free_tools, is_reading_rule, is_removal, is_removal_rule, only_reads, reading_tools,
    removal_rules, removal_rules_except, Answer, Choice, ChoiceOption, Denial, Question,
    ASKING_GUIDANCE, DENIAL_GUIDANCE,
};
pub use process::end_all;
pub use usage::{ModelWeek, UsageReport};
