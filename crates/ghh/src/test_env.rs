//! Tests only: git's configuration of the machine and of the user is kept
//! out of every test.
//!
//! A `pull.rebase`, `core.autocrlf` or `commit.gpgsign` somebody set for
//! themselves would change what the tests see. What a test needs it sets in
//! its own repository.

use git2::ConfigLevel;

/// Runs before `main` of the test binary, so before any thread: every
/// `git` the tests start, libgit2 and gix read no file outside the
/// repository.
#[ctor::ctor(unsafe)]
fn keep_the_git_config_of_the_machine_out() {
    let dir = std::env::temp_dir().join("ghh-tests-git-config");
    let global = dir.join("gitconfig");
    // Empty, also after a test that wrote `--global`.
    std::fs::create_dir_all(&dir)
        .and_then(|()| std::fs::write(&global, ""))
        .expect("a folder for temporary files");
    // SAFETY: no other thread runs yet, nothing else reads the environment
    // or libgit2's search paths at this moment.
    unsafe {
        std::env::set_var("GIT_CONFIG_NOSYSTEM", "1");
        std::env::set_var("GIT_CONFIG_GLOBAL", &global);
        // libgit2 does not look at the two variables. It looks for
        // `.gitconfig` and `config` in these folders: neither is there.
        for level in [
            ConfigLevel::ProgramData,
            ConfigLevel::System,
            ConfigLevel::XDG,
            ConfigLevel::Global,
        ] {
            git2::opts::set_search_path(level, &dir).expect("libgit2 takes a search path");
        }
    }
}
