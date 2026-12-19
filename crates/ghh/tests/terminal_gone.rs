//! ghh must end when its terminal goes away (a closed window or tab, a
//! killed tmux pane, a dropped ssh connection).
//!
//! It did not: crossterm's read loop takes "end of input" for "nothing
//! yet" and reads again without end, so the process stayed, used a whole
//! processor core and ignored SIGTERM. The real binary is run here on a
//! pseudo-terminal that is then closed.
#![cfg(unix)]

use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// A folder of this test under the temp folder, empty.
fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ghh-tty-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A repository with one commit.
fn repository(root: &Path) -> PathBuf {
    let repo = root.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["-c", "user.name=T", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "one"],
    ] {
        let done = Command::new("git").arg("-C").arg(&repo).args(args).status().unwrap();
        assert!(done.success(), "git {args:?}");
    }
    repo
}

/// ghh started on a new pseudo-terminal of 120 x 30; the returned
/// descriptor is the terminal's side: dropping it closes the terminal.
fn ghh_on_a_terminal(root: &Path, repo: &Path, more: &[&str]) -> (Child, OwnedFd) {
    // One start at a time: see the note on inheriting below.
    static STARTING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one_at_a_time = STARTING.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let (mut terminal, mut inside) = (0, 0);
    let size = libc::winsize { ws_row: 30, ws_col: 120, ws_xpixel: 0, ws_ypixel: 0 };
    // SAFETY: openpty fills the two descriptors; no name or termios is
    // asked for, the size is read from a value on this stack frame.
    // The last two are `*mut` on macOS and `*const` on Linux: a `*mut`
    // pointer is taken by both (a `&mut` is a lint on Linux); openpty
    // only reads the size.
    let opened = unsafe {
        libc::openpty(&mut terminal, &mut inside, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::from_ref(&size).cast_mut())
    };
    assert_eq!(opened, 0, "openpty");
    // Not inherited by a ghh another test of this file starts meanwhile:
    // a terminal stays open for as long as anybody holds its other side.
    for fd in [terminal, inside] {
        // SAFETY: fcntl on a descriptor that was just opened.
        unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
    }
    // SAFETY: both descriptors were just opened and are owned by nothing else.
    let (terminal, inside) = unsafe { (OwnedFd::from_raw_fd(terminal), OwnedFd::from_raw_fd(inside)) };
    let end = || Stdio::from(inside.try_clone().unwrap());
    let child = Command::new(env!("CARGO_BIN_EXE_ghh"))
        .arg("--path")
        .arg(repo)
        .arg("--fresh")
        // Read by `log_of` when a test fails.
        .arg("--logs")
        .arg(root.join("log.txt"))
        .args(more)
        // Its own settings file: the test must not touch the user's.
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("TERM", "xterm-256color")
        .stdin(end())
        .stdout(end())
        .stderr(end())
        .spawn()
        .unwrap();
    // The child holds its own copies; the terminal must not stay open
    // through ours.
    drop(inside);
    (child, terminal)
}

/// What the ghh of `root` wrote to its log: a forced exit says there
/// where the main thread was.
fn log_of(root: &Path) -> String {
    std::fs::read_to_string(root.join("log.txt")).unwrap_or_else(|error| format!("no log: {error}"))
}

/// Reads away what ghh draws for `time`, so it never waits on a full
/// terminal.
fn let_it_draw(terminal: &OwnedFd, time: Duration) {
    // SAFETY: fcntl and read on a descriptor this test owns, into a
    // buffer on this stack frame.
    unsafe {
        let flags = libc::fcntl(terminal.as_raw_fd(), libc::F_GETFL);
        libc::fcntl(terminal.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK);
    }
    let until = Instant::now() + time;
    let mut buffer = [0u8; 65536];
    while Instant::now() < until {
        let read = unsafe { libc::read(terminal.as_raw_fd(), buffer.as_mut_ptr().cast(), buffer.len()) };
        if read <= 0 {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// The exit code of `child` if it ends within `time`; it is killed if not.
fn ends_within(child: &mut Child, time: Duration) -> Option<i32> {
    let until = Instant::now() + time;
    while Instant::now() < until {
        if let Some(status) = child.try_wait().unwrap() {
            return Some(status.code().unwrap_or(-1));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = child.kill();
    let _ = child.wait();
    None
}

/// The terminal closes while ghh shows the commit list: ghh leaves the
/// normal way (exit code 0) and the session is saved.
///
/// The terminal is closed after 4 seconds: at start ghh asks the terminal
/// a question and waits up to 2 seconds for an answer this test does not
/// give.
#[test]
fn ghh_ends_and_saves_the_session_when_its_terminal_closes() {
    let root = scratch("running");
    let repo = repository(&root);
    let (mut ghh, terminal) = ghh_on_a_terminal(&root, &repo, &[]);
    let_it_draw(&terminal, Duration::from_secs(4));
    assert!(ghh.try_wait().unwrap().is_none(), "ghh ended before the terminal closed");
    drop(terminal);
    let code = ends_within(&mut ghh, Duration::from_secs(3));
    assert_eq!(code, Some(0), "ghh must leave by itself, the normal way; its log:\n{}", log_of(&root));
    assert!(
        repo.join(".git/ghh/session.json").is_file(),
        "the session is saved on the way out"
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// The terminal closes while ghh is still starting (inside the question
/// to the terminal, where only the watching thread can help): the process
/// still ends, with the exit code of a hang-up.
#[test]
fn ghh_ends_when_its_terminal_closes_during_the_start() {
    let root = scratch("starting");
    let repo = repository(&root);
    let (mut ghh, terminal) = ghh_on_a_terminal(&root, &repo, &[]);
    let_it_draw(&terminal, Duration::from_millis(700));
    drop(terminal);
    // The watch looks twice a second and gives the main loop 3 seconds.
    let code = ends_within(&mut ghh, Duration::from_secs(6));
    assert!(matches!(code, Some(0 | 129)), "ghh did not end: {code:?}");
    let _ = std::fs::remove_dir_all(&root);
}

/// The first half of an escape sequence arrives and the rest does not
/// (what Alt+[ sends): ghh must not stand still in a read of the
/// terminal. A SIGTERM then ends it the normal way, with the session
/// saved; a main thread that stood still was ended by force (130).
#[test]
fn ghh_does_not_wait_for_the_rest_of_a_half_escape_sequence() {
    let root = scratch("half-sequence");
    let repo = repository(&root);
    let (mut ghh, terminal) = ghh_on_a_terminal(&root, &repo, &[]);
    let_it_draw(&terminal, Duration::from_secs(4));
    // SAFETY: write to a descriptor this test owns, from a constant.
    let written = unsafe { libc::write(terminal.as_raw_fd(), b"\x1b[".as_ptr().cast(), 2) };
    assert_eq!(written, 2, "the half sequence was not written");
    let_it_draw(&terminal, Duration::from_millis(500));
    assert!(ghh.try_wait().unwrap().is_none(), "ghh ended before the signal");
    // SAFETY: a signal to the child this test started and still owns.
    unsafe { libc::kill(ghh.id() as libc::pid_t, libc::SIGTERM) };
    let code = ends_within(&mut ghh, Duration::from_secs(5));
    assert_eq!(code, Some(0), "ghh must leave by itself, the normal way; its log:\n{}", log_of(&root));
    assert!(repo.join(".git/ghh/session.json").is_file(), "the session is saved on the way out");
    let _ = std::fs::remove_dir_all(&root);
}

/// The same with standard input that is not the terminal
/// (`ghh </dev/null`): ghh then reads `/dev/tty`, and that one must not
/// wait either.
///
/// `portable-pty` starts the child here: `/dev/tty` needs a terminal that
/// is the controlling one of the process, which the start of the other
/// tests does not give.
#[test]
fn ghh_does_not_wait_for_a_half_escape_sequence_on_dev_tty() {
    use portable_pty::{CommandBuilder, PtySize, native_pty_system};
    use std::io::{Read, Write};
    let root = scratch("half-sequence-dev-tty");
    let repo = repository(&root);
    let pair = native_pty_system().openpty(PtySize { rows: 30, cols: 120, pixel_width: 0, pixel_height: 0 }).unwrap();
    let mut command = CommandBuilder::new("sh");
    command.args(["-c", "exec \"$0\" \"$@\" </dev/null", env!("CARGO_BIN_EXE_ghh"), "--fresh", "--path"]);
    command.arg(&repo);
    command.arg("--logs");
    command.arg(root.join("log.txt"));
    command.env("XDG_CONFIG_HOME", root.join("config"));
    command.env("TERM", "xterm-256color");
    let mut ghh = pair.slave.spawn_command(command).unwrap();
    drop(pair.slave);
    // Reads away what ghh draws, so it never waits on a full terminal.
    let mut drawn = pair.master.try_clone_reader().unwrap();
    std::thread::spawn(move || while drawn.read(&mut [0u8; 65536]).is_ok_and(|read| read > 0) {});
    std::thread::sleep(Duration::from_secs(4));
    let mut keys = pair.master.take_writer().unwrap();
    keys.write_all(b"\x1b[").unwrap();
    keys.flush().unwrap();
    std::thread::sleep(Duration::from_millis(500));
    assert!(ghh.try_wait().unwrap().is_none(), "ghh ended before the signal; its log:\n{}", log_of(&root));
    let pid = ghh.process_id().unwrap().to_string();
    assert!(Command::new("kill").args(["-TERM", &pid]).status().unwrap().success(), "kill");
    let until = Instant::now() + Duration::from_secs(5);
    let code = loop {
        match ghh.try_wait().unwrap() {
            Some(status) => break Some(status.exit_code()),
            None if Instant::now() > until => break None,
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    };
    if code.is_none() {
        let _ = ghh.kill();
    }
    assert_eq!(code, Some(0), "ghh must leave by itself, the normal way; its log:\n{}", log_of(&root));
    assert!(repo.join(".git/ghh/session.json").is_file(), "the session is saved on the way out");
    let _ = std::fs::remove_dir_all(&root);
}

/// Every file below `dir`, as paths from it; nothing for no folder.
fn files_below(dir: &Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut folders = vec![dir.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
            match entry.path() {
                path if path.is_dir() => folders.push(path),
                path => found.push(path.strip_prefix(dir).unwrap().to_string_lossy().into_owned()),
            }
        }
    }
    found.sort();
    found
}

/// `--config-dir`: the settings and the list of repositories are kept in
/// that folder, not in the user's; the session is saved as always.
#[test]
fn config_dir_takes_the_settings_and_the_list_of_repositories() {
    let root = scratch("config-dir");
    let repo = repository(&root);
    let own = root.join("own");
    let (mut ghh, terminal) = ghh_on_a_terminal(&root, &repo, &["--config-dir", own.to_str().unwrap()]);
    let_it_draw(&terminal, Duration::from_secs(4));
    drop(terminal);
    assert_eq!(ends_within(&mut ghh, Duration::from_secs(3)), Some(0), "the log of ghh:\n{}", log_of(&root));
    let kept = files_below(&own);
    for file in ["ghh-repos.json", "ghh-settings.json"] {
        assert!(kept.iter().any(|kept| kept == file), "{file} is not among {kept:?}");
    }
    assert!(std::fs::read_to_string(own.join("ghh-repos.json")).unwrap().contains("/repo\""));
    assert_eq!(files_below(&root.join("config")), Vec::<String>::new(), "the user's folder");
    assert!(repo.join(".git/ghh/session.json").is_file());
    let _ = std::fs::remove_dir_all(&root);
}

/// `--no-save`: the run leaves none of ghh's files behind: no settings,
/// no list of repositories, nothing in the repository's `ghh` folder.
#[test]
fn no_save_leaves_no_file_behind() {
    let root = scratch("no-save");
    let repo = repository(&root);
    let (mut ghh, terminal) = ghh_on_a_terminal(&root, &repo, &["--no-save"]);
    let_it_draw(&terminal, Duration::from_secs(4));
    assert!(ghh.try_wait().unwrap().is_none(), "ghh ended before the terminal closed");
    drop(terminal);
    assert_eq!(ends_within(&mut ghh, Duration::from_secs(3)), Some(0), "the log of ghh:\n{}", log_of(&root));
    assert_eq!(files_below(&root.join("config")), Vec::<String>::new(), "the settings folder");
    assert_eq!(files_below(&repo.join(".git/ghh")), Vec::<String>::new(), "the repository's folder");
    let _ = std::fs::remove_dir_all(&root);
}
