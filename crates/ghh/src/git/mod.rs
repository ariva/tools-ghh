//! Everything that talks to Git: libgit2 for reading objects and writing
//! commits, the `git` CLI where it is faster or does what libgit2 cannot.
//! No TUI code here; the `app` layer calls in through the re-exports below.

pub mod binary;
mod code_search;
pub mod commit_reader;
mod compare;
pub mod conflict;
pub mod error;
mod file_names;
pub mod graph;
pub mod graph_engine;
pub mod history;
mod hunks;
mod line_origin;
pub mod models;
pub mod pick;
pub mod pull;
mod put_into;
mod raw_commit;
pub mod reflog;
pub mod refs;
pub mod remote;
pub mod reorder;
pub mod staging;
pub mod stash;
pub mod submodule;
pub mod tree_layout;
pub mod watch;
mod web;

pub use code_search::CodeSearch;
pub use compare::{CompareFact, Comparison, PATCH_CUT, Reading};
pub use conflict::{
    Conflict, ConflictKind, Explain, Part, Side, Sides, conflict_again, conflict_kind, conflict_sides, explain_conflict,
    load_conflicts, mark_resolved, take_whole_side, write_conflict_file,
};
pub use error::{Error, Result};
pub use file_names::{diff_header_path, plain_name};
pub use hunks::discard_hunk;
pub use graph::{compute_merge_points, find_branch_commit_indices};
pub use graph_engine::{ClassicEngine, GraphEngine, GraphEngineKind, TreeEngine};
pub use commit_reader::set_history_reader_libgit2;
#[cfg(test)]
pub use history::load_commits;
pub use history::{
    CommitSort, ProgressiveLoadTimings, commit_graph_usable, count_head_commits,
    ensure_commit_graph, load_newest_commits,
    file_status_in_commit, first_matching_path, get_commit_author_email, get_commit_author_name, get_commit_details, get_commit_diff,
    get_commit_full_message,
    get_commit_patch, get_commit_stats, head_commit_hash, list_repo_files,
    load_commits_progressive, load_ref_labels, matching_commit_hashes_for_file, FileSearch, Rewritten, modify_commit,
    populate_commit_parents, squash_commits,
};
pub use line_origin::{Before, LineOrigin, LineOriginSearch};
pub use models::{CommitInfo, CommitStats, FileStatus, RefKind, RefLabel, StageState};
pub use pick::{Committer, Operation, abort_pick, cherry_pick, continue_pick, is_merge, pick_is_empty};
pub use pull::{
    abort_merge, abort_rebase, conclude_merge, config_value, conflict_files, continue_rebase,
    commit_lines, merge_commit_from, merge_from, rebase_onto, subjects,
};
pub use put_into::{put_staged_into, staged_fits};
pub use reflog::{REFLOG_LIMIT, ReflogEntry, lost_commits, reflog_entries};
pub use refs::{
    ahead_behind, count_commits, fast_forward, files_between, have_common_commit, is_ancestor, reset_keep, short_ref_name,
    reset_soft,
    tracked_branch,
    ChangesOf, changes_text,
    MergeInfo, RefEntry, RefGroup, RefLogLine, apply_snapshot, branch_name_problem,
    checkout_history, commit_summary, commits_only_on, create_branch, create_tag, current_branch,
    delete_branch, delete_tag, drop_keep_alive, keep_alive, list_refs, main_branch, merge_info,
    operation_in_progress, ref_hash, ref_log, rename_branch, restore_tag, set_upstream,
    snapshot_changes, stash_all, stash_changes, stash_pop_hash, stash_path, stash_pop_hash_as, stash_staged, switch_branch, switch_detached,
    switch_new_tracking, tag_name_problem, tag_object, upstream_of,
};
pub use remote::{
    fetch_remote, force_push, push_commit,
    default_remote, delete_on_remote, delete_on_remote_if, fetch_prune, last_fetch, push_branch, push_object, push_tag,
    RemoteTagHashes, remote_object, remote_tags, split_remote_branch,
};
pub use web::{WebKind, WebPage, WebSite, is_on_remote, web_site};
pub use reorder::{
    RebaseOutcome, movable_chain, move_commit, parent_of, rebase_abort, rebase_continue,
    rebase_in_progress, replayed,
};
pub use staging::{
    amend_staged, last_commit,
    change_stats_of, changes_patch, commit_staged, has_staged_changes, status_rank, get_file_diff, load_status, load_status_with_nested_repos, IndexJob,
    finish_interrupted_delete, forget_interrupted_delete, interrupted_deletes, restore_deleted_untracked, size_on_disk,
    restore_index, restore_worktree, worktree_has, working_tree_patch, FoldedStatus, fold_untracked, untracked_folder_note, untracked_folders,
};
// The app stages through `IndexJob`; its tests also at once.
#[cfg(test)]
pub use staging::{stage_file, unstage_file};
pub use stash::{
    StashEntry, is_bare, list_stashes, stash_apply, stash_drop, stash_patch, stash_stat,
    stash_store, applied_changed_since, stash_new_files, unapply_stash,
};
pub use submodule::{
    NestedRepo, add_nested_as_submodule, added_submodules, nested_repo, submodule_refusal,
    real_path, repo_glance, repo_root, submodule_url_is_local, submodule_url_problem, take_back_submodule, worktree_root,
};
pub use tree_layout::{TreeLaneEngine, TreeLayout};
pub use watch::{RepoSnapshot, repo_snapshot, repo_snapshot_with_stats};

pub(crate) use history::has_stable_commit_prefix;
