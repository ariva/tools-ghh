use std::process::Command;

fn command_output(command: &str, arguments: &[&str]) -> Option<String> {
    Command::new(command)
        .args(arguments)
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|output| output.trim().to_owned())
        .filter(|output| !output.is_empty())
}

fn main() {
    // The crate lives under crates/, so ask git where the repository is
    // instead of assuming `.git` next to this file.
    if let Some(git_dir) = command_output("git", &["rev-parse", "--absolute-git-dir"]) {
        println!("cargo:rerun-if-changed={git_dir}/HEAD");
        println!("cargo:rerun-if-changed={git_dir}/index");
    }
    // What is compiled in: an edit that is not staged touches neither
    // HEAD nor the index, and the hash below has to say "-dirty" then.
    for source in ["src", "Cargo.toml", "../../Cargo.lock", "../../docs/FAQ.md"] {
        println!("cargo:rerun-if-changed={source}");
    }

    let mut build_hash = command_output("git", &["rev-parse", "--short", "HEAD"])
        .unwrap_or_else(|| "unknown".to_owned());
    // Tracked files changed or staged, anywhere in the repository: this
    // build is not the commit the hash names. `command_output` gives
    // `None` for a clean tree (no output) and without git.
    if command_output("git", &["status", "--porcelain", "--untracked-files=no"]).is_some() {
        build_hash.push_str("-dirty");
    }
    let build_date = std::env::var("SOURCE_DATE_EPOCH")
        .ok()
        .and_then(|epoch| {
            command_output(
                "date",
                &["-u", "-d", &format!("@{epoch}"), "+%Y-%m-%dT%H:%M:%SZ"],
            )
        })
        .or_else(|| command_output("date", &["-u", "+%Y-%m-%dT%H:%M:%SZ"]))
        .unwrap_or_else(|| "unknown".to_owned());

    println!("cargo:rustc-env=GIT_HELPER_BUILD_HASH={build_hash}");
    println!("cargo:rustc-env=GIT_HELPER_BUILD_DATE={build_date}");
}
