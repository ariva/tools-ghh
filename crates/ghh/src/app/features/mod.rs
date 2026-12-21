//! The features of the app, one file each: the state a feature keeps and
//! its `impl App` block (what its keys do). No drawing here (`ui/`) and
//! no git plumbing (`git/`).

pub mod commit_list;
pub mod compare;
pub mod conflict;
pub mod context_menu;
pub mod debug_log;
pub mod diff_files;
pub mod diff_find;
pub mod file_find;
pub mod go;
pub mod diff_preload;
pub mod edit;
pub mod help;
pub mod help_search;
pub mod line_origin;
pub mod history_load;
pub mod input_history;
pub mod merge_branch;
pub mod move_commit;
pub mod options;
pub mod pick;
pub mod pictures;
pub mod pins;
pub mod pull;
pub mod put_into;
pub mod ref_actions;
pub mod reflog;
pub mod refs;
pub mod remote_actions;
pub mod repo_watch;
pub mod repos;
pub mod reset;
pub mod search;
pub mod session;
pub mod shell;
pub mod squash;
pub mod staging;
pub mod stash;
pub mod submodule;
pub mod undo;
pub mod views;
pub mod web;
pub mod working_tree;
