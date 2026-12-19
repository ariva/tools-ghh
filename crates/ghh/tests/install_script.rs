//! `install.sh` at the root of the repository, run against a release made
//! up in a folder: it installs the binary of this machine, and it writes
//! nothing when the checksum does not fit.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// A folder of this test under the temp folder, empty.
fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ghh-install-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// What the shell prints for `command`, trimmed.
fn shell(command: &str, folder: &Path) -> String {
    let output = Command::new("sh")
        .arg("-c")
        .arg(command)
        .current_dir(folder)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{command}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// The target the script picks on this machine, or `None` where it has
/// no binary to offer.
fn target() -> Option<&'static str> {
    Some(match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => "x86_64-unknown-linux-musl",
        ("linux", "aarch64") => "aarch64-unknown-linux-musl",
        ("macos", "aarch64") => "aarch64-apple-darwin",
        ("macos", "x86_64") => "x86_64-apple-darwin",
        _ => return None,
    })
}

/// A release 9.8.7 in `root/release`: the tarball for this machine, with
/// a `ghh` that is a small script, and `SHA256SUMS`. Returns the folder.
fn release(root: &Path, target: &str) -> PathBuf {
    let release = root.join("release");
    let name = format!("ghh-9.8.7-{target}");
    std::fs::create_dir_all(release.join(&name)).unwrap();
    std::fs::write(
        release.join(&name).join("ghh"),
        "#!/bin/sh\necho made-up ghh\n",
    )
    .unwrap();
    shell(
        &format!("tar -czf {name}.tar.gz {name} && rm -r {name}"),
        &release,
    );
    shell(
        "if command -v sha256sum >/dev/null; then sha256sum *.tar.gz; else shasum -a 256 *.tar.gz; fi > SHA256SUMS",
        &release,
    );
    release
}

/// The script run with the release in `release`, installing into `bin`.
fn install(release: &Path, bin: &Path) -> Output {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../install.sh");
    Command::new("sh")
        .arg(script)
        .env("GHH_INSTALL_BASE", format!("file://{}", release.display()))
        .env("GHH_INSTALL_DIR", bin)
        .output()
        .unwrap()
}

#[test]
fn installs_the_binary_of_this_machine() {
    let Some(target) = target() else { return };
    let root = scratch("ok");
    let bin = root.join("bin");
    let output = install(&release(&root, target), &bin);
    let said = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "{said}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(said.contains("ghh 9.8.7 for"), "{said}");
    assert!(said.contains("checksum     ok"), "{said}");
    // `bin` is not on the PATH of the test, so the script says how to add it.
    assert!(said.contains("is not on your PATH"), "{said}");
    let ran = Command::new(bin.join("ghh")).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&ran.stdout).trim(), "made-up ghh");
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn a_wrong_checksum_installs_nothing() {
    let Some(target) = target() else { return };
    let root = scratch("bad-sum");
    let bin = root.join("bin");
    let release = release(&root, target);
    let sums = std::fs::read_to_string(release.join("SHA256SUMS")).unwrap();
    // The same list with another sum in front of the file name.
    let wrong = format!("{}{}", "0".repeat(64), &sums[64..]);
    std::fs::write(release.join("SHA256SUMS"), wrong).unwrap();
    let output = install(&release, &bin);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("nothing was installed"));
    assert!(!bin.exists(), "the folder was made before the check");
    let _ = std::fs::remove_dir_all(root);
}
