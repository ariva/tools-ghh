//! `--debug-log <FILE>`: the events of the debug log, written to a file or a
//! pipe as they happen, in the columns of the screen.
//!
//! A thread writes. The program never waits for it: a reader that is slow
//! or gone costs lines, not time.

use crate::ui::helpers::{fit_path, short_path};
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
#[cfg(unix)]
use std::os::fd::AsFd;
#[cfg(unix)]
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, channel, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Lines that wait for a slow reader at most; more are dropped.
const MOST_WAITING: usize = 10_000;

/// Where the events go.
pub struct EventStream {
    /// `None` once writing has failed.
    lines: Option<SyncSender<String>>,
    /// Lines that found no room since the last one that did.
    dropped: usize,
    /// The file is open; false while nobody reads the pipe yet.
    open: Arc<AtomicBool>,
    /// Something to tell the user, once.
    news: Arc<Mutex<Option<String>>>,
    /// Hangs up when the thread has written everything.
    done: Receiver<()>,
}

/// `path` is the terminal ghh draws on.
#[cfg(unix)]
fn is_own_terminal(path: &str) -> bool {
    if ["-", "/dev/tty"].contains(&path) {
        return true;
    }
    let Ok(target) = std::fs::metadata(path) else {
        return false;
    };
    let drawn_on = io::stdout().as_fd().try_clone_to_owned().and_then(|fd| File::from(fd).metadata());
    // As a device number and not as a file: one terminal has many names.
    target.file_type().is_char_device()
        && drawn_on.is_ok_and(|drawn_on| drawn_on.file_type().is_char_device() && drawn_on.rdev() == target.rdev())
}

/// `path` is the terminal ghh draws on. Not unix (ticket G-0086): by its
/// names only, nothing says there which device a file is.
#[cfg(not(unix))]
fn is_own_terminal(path: &str) -> bool {
    ["-", "/dev/tty", "CON", "CONOUT$"].iter().any(|name| name.eq_ignore_ascii_case(path))
}

/// The file to write to: a new one, or the pipe that is there; `None` for a
/// pipe nobody reads yet.
#[cfg(unix)]
fn begin(path: &str) -> io::Result<Option<File>> {
    let is_pipe = std::fs::metadata(path).is_ok_and(|meta| meta.file_type().is_fifo());
    Ok(match is_pipe {
        false => Some(File::create(path)?),
        // A plain open of a pipe waits for its reader.
        true => match OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open(path) {
            Ok(_) => Some(OpenOptions::new().write(true).open(path)?),
            Err(error) if error.raw_os_error() == Some(libc::ENXIO) => None,
            Err(error) => return Err(error),
        },
    })
}

/// The file to write to. Not unix (ticket G-0086): a new file, always;
/// pipes that have a name in the file system are a unix thing.
#[cfg(not(unix))]
fn begin(path: &str) -> io::Result<Option<File>> {
    File::create(path).map(Some)
}

impl EventStream {
    /// Begin a new file at `path`, or write into the pipe that is there. A
    /// pipe nobody reads yet is waited for, beside the program.
    pub fn open(path: &str) -> io::Result<Self> {
        if is_own_terminal(path) {
            return Err(io::Error::other("ghh draws its screen there: name a file, a pipe or another terminal"));
        }
        let file = begin(path)?;
        let (lines, waiting) = sync_channel::<String>(MOST_WAITING);
        let (finished, done) = channel::<()>();
        let open = Arc::new(AtomicBool::new(file.is_some()));
        let shown = fit_path(&short_path(path), 40);
        let news = Arc::new(Mutex::new(
            file.is_none().then(|| format!("Debug log: nobody reads the pipe yet: {shown}")),
        ));
        let (is_open, tell, name) = (open.clone(), news.clone(), path.to_string());
        std::thread::spawn(move || {
            // Dropped last: whoever waits for the end finds the lines closed.
            let _finished = finished;
            let waiting = waiting;
            let write = || -> io::Result<()> {
                let mut file = match file {
                    Some(file) => file,
                    None => OpenOptions::new().write(true).open(&name)?,
                };
                is_open.store(true, Ordering::Relaxed);
                // "Nobody reads it yet" is over, said or not.
                if let Ok(mut news) = tell.lock() {
                    *news = None;
                }
                while let Ok(mut text) = waiting.recv() {
                    // All that is there in one write.
                    waiting.try_iter().for_each(|line| text.push_str(&line));
                    file.write_all(text.as_bytes())?;
                }
                Ok(())
            };
            if let Err(error) = write()
                && let Ok(mut news) = tell.lock()
            {
                let why = match error.kind() {
                    io::ErrorKind::BrokenPipe => "the reader is gone".to_string(),
                    _ => error.to_string(),
                };
                *news = Some(format!("Debug log: {why}, nothing more goes to {shown}"));
            }
        });
        Ok(Self { lines: Some(lines), dropped: 0, open, news, done })
    }

    /// One line more; dropped when there is no room for it.
    pub fn send(&mut self, line: &str) {
        let Some(lines) = &self.lines else {
            return;
        };
        match lines.try_send(format!("{}{line}\n", self.missing())) {
            Ok(()) => self.dropped = 0,
            Err(TrySendError::Full(_)) => self.dropped += 1,
            Err(TrySendError::Disconnected(_)) => self.lines = None,
        }
    }

    /// The line that stands for the dropped ones; empty without any.
    fn missing(&self) -> String {
        match self.dropped {
            0 => String::new(),
            count => format!("({count} events are missing here: the reader was too slow)\n"),
        }
    }

    /// What the user should know now, if anything: said once.
    pub fn take_news(&mut self) -> Option<String> {
        self.news.lock().ok()?.take()
    }

    /// No more lines: wait until those sent are written, but not long for
    /// a reader that does not read, and not at all for one that never came.
    pub fn finish(mut self) {
        let missing = self.missing();
        if let Some(lines) = self.lines.take().filter(|_| !missing.is_empty()) {
            let _ = lines.try_send(missing);
        }
        if self.open.load(Ordering::Relaxed) {
            let _ = self.done.recv_timeout(Duration::from_secs(1));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::io::Read;
    use std::path::PathBuf;

    fn scratch(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("ghh-stream-{name}-{}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        path
    }

    #[cfg(unix)]
    fn pipe(name: &str) -> PathBuf {
        let path = scratch(name);
        let c_path = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
        // SAFETY: the path is a string that ends with a zero.
        assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);
        path
    }

    #[test]
    fn a_file_is_begun_anew_and_has_every_line_at_the_end() {
        let path = scratch("file");
        std::fs::write(&path, "of the last run\n").unwrap();
        let mut stream = EventStream::open(path.to_str().unwrap()).unwrap();
        (0..100).for_each(|i| stream.send(&format!("line {i}")));
        assert_eq!(stream.take_news(), None);
        stream.finish();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("line 0\nline 1\n") && text.ends_with("line 99\n"), "{text}");
        assert_eq!(text.lines().count(), 100);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn what_cannot_be_written_is_an_error_at_once() {
        assert!(EventStream::open("-").is_err());
        assert!(EventStream::open("/dev/tty").is_err());
        assert!(EventStream::open("/no/such/folder/log").is_err());
        assert!(EventStream::open(std::env::temp_dir().to_str().unwrap()).is_err(), "a folder");
    }

    /// Nobody reads the pipe: that is said, nothing waits, and who comes
    /// later gets what was sent until then.
    #[cfg(unix)]
    #[test]
    fn a_pipe_waits_for_its_reader_beside_the_program() {
        let path = pipe("late");
        let mut stream = EventStream::open(path.to_str().unwrap()).unwrap();
        assert!(stream.take_news().unwrap().contains("nobody reads the pipe yet"));
        assert_eq!(stream.take_news(), None, "once");
        stream.send("early");
        let reading = path.clone();
        let reader = std::thread::spawn(move || {
            let mut text = String::new();
            File::open(reading).unwrap().read_to_string(&mut text).unwrap();
            text
        });
        while !stream.open.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(1));
        }
        stream.send("late");
        stream.finish();
        assert_eq!(reader.join().unwrap(), "early\nlate\n");
        std::fs::remove_file(&path).unwrap();
    }

    /// A reader that went away ends the writing, with one message.
    #[cfg(unix)]
    #[test]
    fn a_reader_that_goes_away_is_told_once() {
        let path = pipe("gone");
        let reader = OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(&path).unwrap();
        let mut stream = EventStream::open(path.to_str().unwrap()).unwrap();
        drop(reader);
        // More than once: a program another test starts just now has the
        // reading end too, until it runs.
        let news = (0..1000).find_map(|_| {
            stream.send("nobody gets this");
            std::thread::sleep(Duration::from_millis(5));
            stream.take_news()
        });
        assert!(news.unwrap().contains("the reader is gone"));
        let _ = stream.done.recv_timeout(Duration::from_secs(10));
        stream.send("nor this");
        assert!(stream.lines.is_none());
        stream.finish();
        std::fs::remove_file(&path).unwrap();
    }

    /// A reader that does not read costs lines, never time.
    #[test]
    fn a_slow_reader_loses_lines_and_is_told_how_many() {
        let (lines, waiting) = sync_channel(1);
        let (_finished, done) = channel();
        let mut stream = EventStream {
            lines: Some(lines),
            dropped: 0,
            open: Arc::new(AtomicBool::new(false)),
            news: Default::default(),
            done,
        };
        ["a", "b", "c"].iter().for_each(|line| stream.send(line));
        assert_eq!(waiting.recv().unwrap(), "a\n");
        stream.send("d");
        assert_eq!(waiting.recv().unwrap(), "(2 events are missing here: the reader was too slow)\nd\n");
    }
}
