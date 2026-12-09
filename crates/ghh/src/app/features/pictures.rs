//! Real pictures in the diff panes, drawn by the terminal's own graphics
//! (kitty's protocol, iTerm2's, sixel). The half blocks of `git/binary.rs`
//! are always drawn; a picture that is wholly in view is drawn over them
//! (`ui::screens::diff::overlay_pictures`).
//!
//! `image_preview: "terminal"` uses whichever protocol the terminal is
//! known for. `"auto"`, the default, uses only kitty's: the other two
//! are untested on real terminals (ticket G-0020).
//!
//! The terminal is not asked which protocol it speaks — one that does not
//! answer costs a second at every start and shows the question on screen.
//! The protocol is taken from the environment, or from
//! `GHH_IMAGE_PROTOCOL` (`kitty`, `iterm2`, `sixel`).

use ratatui::layout::Rect;
use ratatui_image::picker::{Picker, ProtocolType};
use ratatui_image::protocol::Protocol;
use ratatui_image::Resize;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// The protocol the environment names; `None`: none that is known.
/// `get` reads an environment variable.
pub(crate) fn protocol_of(get: impl Fn(&str) -> Option<String>) -> Option<ProtocolType> {
    let named = |value: Option<String>| match value?.to_ascii_lowercase().as_str() {
        "kitty" => Some(ProtocolType::Kitty),
        "iterm2" | "iterm" => Some(ProtocolType::Iterm2),
        "sixel" => Some(ProtocolType::Sixel),
        _ => None,
    };
    if let Some(forced) = named(get("GHH_IMAGE_PROTOCOL")) {
        return Some(forced);
    }
    // A multiplexer passes pictures on only when set up for it.
    if get("TMUX").is_some() || get("STY").is_some() {
        return None;
    }
    // The terminals known to speak each protocol.
    let term = get("TERM").unwrap_or_default();
    let program = get("TERM_PROGRAM").unwrap_or_default();
    if get("KITTY_WINDOW_ID").is_some() || term.contains("kitty") || term.contains("ghostty") || program == "ghostty" {
        Some(ProtocolType::Kitty)
    } else if matches!(program.as_str(), "iTerm.app" | "WezTerm" | "vscode") {
        Some(ProtocolType::Iterm2)
    } else if term.starts_with("foot") || get("WT_SESSION").is_some() {
        Some(ProtocolType::Sixel)
    } else {
        None
    }
}

/// What drawing real pictures needs while it is on. `None` in `STORE`
/// means real pictures are off.
struct Store {
    /// The repository the picture files are read from.
    repo: PathBuf,
    /// Knows the protocol and the size of a cell in pixels.
    picker: Picker,
    /// Pictures prepared for a place of a size, by source and size.
    /// `None`: the picture could not be read, and is not tried again at
    /// every draw.
    ready: HashMap<(String, u16, u16), Option<Protocol>>,
}

// One per thread: only the UI thread draws, and each test has its own.
thread_local! {
    static STORE: RefCell<Option<Store>> = const { RefCell::new(None) };
}

/// Start drawing real pictures, or say why not. `proven_only`: only with
/// a protocol that was seen working on a real terminal (kitty's) — what
/// `image_preview: "auto"` may switch on by itself.
pub(crate) fn start(repo: &Path, proven_only: bool) -> Result<ProtocolType, &'static str> {
    let protocol = protocol_of(|name| std::env::var(name).ok())
        .ok_or("this terminal is not one known to draw pictures (GHH_IMAGE_PROTOCOL=kitty|iterm2|sixel says otherwise)")?;
    if proven_only && protocol != ProtocolType::Kitty {
        return Err("only kitty's protocol is used without being asked for: image_preview \"terminal\" uses this terminal's");
    }
    // The size of a cell in pixels: what a picture is scaled by.
    let size = crossterm::terminal::window_size().map_err(|_| "the terminal does not say its size")?;
    if size.width == 0 || size.height == 0 || size.columns == 0 || size.rows == 0 {
        return Err("the terminal does not say its size in pixels");
    }
    // Deprecated in favour of `from_query_stdio`, which asks the terminal
    // and waits for its answer; the protocol is decided here from the
    // environment instead (`protocol_of`), without a question that an
    // unknown terminal never answers.
    #[allow(deprecated)]
    let mut picker = Picker::from_fontsize((size.width / size.columns, size.height / size.rows).into());
    picker.set_protocol_type(protocol);
    STORE.with(|store| {
        *store.borrow_mut() = Some(Store {
            repo: repo.to_path_buf(),
            picker,
            ready: HashMap::new(),
        })
    });
    Ok(protocol)
}

/// Tests: real pictures with this protocol, for a cell of 10 × 20 pixels.
#[cfg(test)]
pub(crate) fn start_for_test(repo: &Path, protocol: ProtocolType) {
    #[allow(deprecated)]
    let mut picker = Picker::from_fontsize((10, 20).into());
    picker.set_protocol_type(protocol);
    STORE.with(|store| {
        *store.borrow_mut() = Some(Store {
            repo: repo.to_path_buf(),
            picker,
            ready: HashMap::new(),
        })
    });
}

/// Real pictures off: only the half blocks are drawn from here on.
pub(crate) fn stop() {
    STORE.with(|store| *store.borrow_mut() = None);
}

/// Hand the picture `source`, prepared for `columns` × `rows` cells, to
/// `draw`. Nothing happens when real pictures are off or the picture
/// cannot be read: the half blocks under it stay.
pub(crate) fn with_picture(source: &str, columns: u16, rows: u16, draw: impl FnOnce(&Protocol)) {
    STORE.with(|store| {
        let mut store = store.borrow_mut();
        let Some(store) = store.as_mut() else {
            return;
        };
        // A few pictures at a time: a long scroll must not keep them all.
        if store.ready.len() > 12 {
            store.ready.clear();
        }
        let key = (source.to_string(), columns, rows);
        if !store.ready.contains_key(&key) {
            let prepared = crate::git::binary::source_bytes(&store.repo, source)
                .and_then(|bytes| image::load_from_memory(&bytes).ok())
                .and_then(|picture| {
                    let place = Rect::new(0, 0, columns, rows);
                    store.picker.new_protocol(picture, place.as_size(), Resize::Fit(None)).ok()
                });
            store.ready.insert(key.clone(), prepared);
        }
        if let Some(Some(protocol)) = store.ready.get(&key) {
            draw(protocol);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An environment in which only `pairs` are set.
    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let pairs: Vec<(String, String)> =
            pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        move |name| pairs.iter().find(|(key, _)| key == name).map(|(_, value)| value.clone())
    }

    /// The terminal is told from its environment; a multiplexer and an
    /// unknown terminal get no protocol; the variable overrides both.
    #[test]
    fn the_protocol_is_read_from_the_environment() {
        let of = |pairs: &[(&str, &str)]| protocol_of(env(pairs));
        assert_eq!(of(&[("TERM", "xterm-256color")]), None);
        assert_eq!(of(&[("TERM", "xterm-kitty")]), Some(ProtocolType::Kitty));
        assert_eq!(of(&[("KITTY_WINDOW_ID", "1")]), Some(ProtocolType::Kitty));
        assert_eq!(of(&[("TERM", "xterm-ghostty")]), Some(ProtocolType::Kitty));
        assert_eq!(of(&[("TERM_PROGRAM", "iTerm.app")]), Some(ProtocolType::Iterm2));
        assert_eq!(of(&[("TERM_PROGRAM", "WezTerm")]), Some(ProtocolType::Iterm2));
        assert_eq!(of(&[("TERM", "foot")]), Some(ProtocolType::Sixel));
        assert_eq!(of(&[("WT_SESSION", "x")]), Some(ProtocolType::Sixel));
        assert_eq!(of(&[("TERM", "xterm-kitty"), ("TMUX", "/tmp/x")]), None);
        assert_eq!(
            of(&[("TERM", "xterm-256color"), ("TMUX", "/tmp/x"), ("GHH_IMAGE_PROTOCOL", "sixel")]),
            Some(ProtocolType::Sixel)
        );
    }
}
