//! What a diff says about a binary file. git only says "Binary files
//! a/x and b/x differ"; `describe_binaries` puts in its place the name,
//! and for the version before and the one after: size, date and where it
//! is from. git keeps no time of a file: for a committed version the date
//! is the commit's, for one on disk the file's modification time.

//!
//! When the file is an image ghh can read, the picture follows: rows of
//! half-cell pixels (`PICTURE_ROW` lines), which every diff pane draws as
//! coloured half-blocks. Coarse — two pixels per character cell — but it
//! works in every terminal. (Real pictures through a terminal's graphics
//! protocol: ticket G-0020, phase 2.)

use super::{diff_header_path, plain_name};
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// Pictures are put into the diffs (`image_preview` of the settings).
pub static PICTURES: AtomicBool = AtomicBool::new(true);

/// First character of a line that is a row of a picture, not text. After
/// it, twelve hex digits per cell: the colour of the upper half pixel,
/// then of the lower one (`rrggbbrrggbb`); twelve dashes: an empty cell.
pub const PICTURE_ROW: char = '\u{1}';

/// In the first row of a picture, after its cells: where the whole
/// picture can be read from, for a terminal that draws real pictures.
/// One per picture of the row, each `<source>\u{3}<column>\u{3}<columns>
/// \u{3}<rows>`: `blob:<id>` or `disk:<path in the repository>`, the cell
/// the picture starts at, and its size in cells.
pub const PICTURE_SOURCE: char = '\u{2}';
/// Between the fields of one `PICTURE_SOURCE` note.
const FIELD: char = '\u{3}';

/// Where a version of a file is read from.
#[derive(Clone)]
enum Source {
    /// A blob in git, by its id: a committed or a staged version.
    Blob(String),
    /// The file on disk, by its path inside the repository.
    Disk(String),
}

impl Source {
    /// As it is written into a `PICTURE_SOURCE` note; `source_bytes`
    /// reads it back.
    fn text(&self) -> String {
        match self {
            Self::Blob(id) => format!("blob:{id}"),
            Self::Disk(path) => format!("disk:{path}"),
        }
    }
}

/// The bytes a `PICTURE_SOURCE` names; `None` when they are gone or too
/// many.
pub fn source_bytes(repo: &Path, source: &str) -> Option<Vec<u8>> {
    let bytes = match source.split_once(':')? {
        ("blob", id) => git_bytes(repo, &["cat-file", "blob", id])?,
        ("disk", path) => {
            let root = git(repo, &["rev-parse", "--show-toplevel"])?;
            std::fs::read(Path::new(&root).join(path)).ok()?
        }
        _ => return None,
    };
    (bytes.len() as u64 <= MOST_BYTES).then_some(bytes)
}

/// The largest a picture is drawn, in cells, while the size of the pane
/// is not known: one alone, and each of two side by side (before and
/// after). A row is two pixels high.
const ALONE: (u32, u32) = (72, 24);
/// Each of two pictures side by side (columns, rows); see `ALONE`.
const BESIDE: (u32, u32) = (38, 20);

/// Inner size of the diff pane last drawn, in cells (`columns << 16 |
/// rows`; 0: not known). The UI notes it; pictures are made to fill it.
pub static PANE: AtomicU32 = AtomicU32::new(0);

#[cfg(test)]
thread_local! {
    /// The pane size a test asks for, in the place of `PANE` (same
    /// packing): its own per test thread.
    static TEST_PANE: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// The boxes for a pane: a picture alone takes the pane's width, and of
/// its height what the lines above the picture leave, so that the whole
/// picture is in view at once; two side by side share the width.
fn boxes() -> ((u32, u32), (u32, u32)) {
    // Tests run side by side and each draws panes of its own: a test
    // sees only the pane it names itself.
    #[cfg(test)]
    let pane = TEST_PANE.with(|pane| pane.get());
    #[cfg(not(test))]
    let pane = PANE.load(Ordering::Relaxed);
    let (columns, rows) = (pane >> 16, pane & 0xffff);
    // Not known yet, or too small to be worth fitting: the fixed boxes.
    if columns < 20 || rows < 10 {
        return (ALONE, BESIDE);
    }
    // Margins of two cells; the header, name, before / after and caption
    // lines above. Bounded: a row of the text is twelve characters a cell.
    let height = rows.saturating_sub(7).clamp(6, 100);
    let alone = (columns.saturating_sub(4).min(240), height);
    let beside = ((columns.saturating_sub(6) / 2).min(120), height);
    (alone, beside)
}
/// Not decoded beyond these: the bytes of the file, its pixels.
const MOST_BYTES: u64 = 20 * 1024 * 1024;
/// Width times height; a larger image is "too large", not decoded.
const MOST_PIXELS: u64 = 40_000_000;

/// A version of an image file: its pixel size, and its pixels scaled
/// down to a box — or why there is no picture.
struct Picture {
    /// Width and height of the image itself, in pixels; `None` when
    /// they could not be read.
    size: Option<(u32, u32)>,
    /// The pixels to draw, scaled down and with no transparency left;
    /// or the reason shown to the user in their place.
    pixels: Result<image::RgbImage, &'static str>,
    /// Where the whole picture is, when it is known.
    source: Option<Source>,
}

/// The name ends like an image format that is read here. The content is
/// not looked at.
fn is_image_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    ["png", "jpg", "jpeg", "gif", "webp", "bmp"]
        .iter()
        .any(|ext| lower.ends_with(&format!(".{ext}")))
}

/// Decode `bytes` and scale the picture down to `fit` cells (never up).
/// The source is left empty: the caller knows where the bytes are from.
fn picture_of(bytes: &[u8], fit: (u32, u32)) -> Picture {
    // The size is read from the header first, so that an image with too
    // many pixels is turned down before it is decoded.
    let reader = match image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format() {
        Ok(reader) => reader,
        Err(_) => return Picture { size: None, pixels: Err("not a readable image"), source: None },
    };
    let Ok((width, height)) = reader.into_dimensions() else {
        return Picture { size: None, pixels: Err("not a readable image"), source: None };
    };
    let size = Some((width, height));
    if u64::from(width) * u64::from(height) > MOST_PIXELS {
        return Picture { size, pixels: Err("too large"), source: None };
    }
    let Ok(decoded) = image::load_from_memory(bytes) else {
        return Picture { size, pixels: Err("not a readable image"), source: None };
    };
    // A cell is one pixel wide and two high: the box in pixels.
    let (most_w, most_h) = (fit.0, fit.1 * 2);
    let scaled = match width > most_w || height > most_h {
        true => decoded.resize(most_w, most_h, image::imageops::FilterType::Triangle),
        false => decoded,
    };
    // Transparent parts over the dark ground the panes have.
    let mut flat = image::RgbImage::from_pixel(scaled.width(), scaled.height(), image::Rgb([30, 30, 46]));
    for (x, y, pixel) in scaled.to_rgba8().enumerate_pixels() {
        let alpha = u32::from(pixel[3]);
        let ground = flat.get_pixel(x, y).0;
        let mix = |c: usize| ((u32::from(pixel[c]) * alpha + u32::from(ground[c]) * (255 - alpha)) / 255) as u8;
        flat.put_pixel(x, y, image::Rgb([mix(0), mix(1), mix(2)]));
    }
    Picture { size, pixels: Ok(flat), source: None }
}

/// The rows of one picture, each `width` cells wide (shorter pictures
/// are padded with empty cells so two can stand side by side).
fn picture_rows(pixels: &image::RgbImage, width: u32) -> Vec<String> {
    let hex = |x: u32, y: u32| -> String {
        match (x < pixels.width() && y < pixels.height()).then(|| pixels.get_pixel(x, y).0) {
            Some([r, g, b]) => format!("{r:02x}{g:02x}{b:02x}"),
            // Under the last row of an odd height: the ground.
            None => "1e1e2e".to_string(),
        }
    };
    (0..pixels.height().div_ceil(2))
        .map(|row| {
            (0..width)
                .map(|x| match x < pixels.width() {
                    true => format!("{}{}", hex(x, row * 2), hex(x, row * 2 + 1)),
                    false => "------------".to_string(),
                })
                .collect()
        })
        .collect()
}

/// The pictures of a binary file, as lines: a caption, then the rows —
/// before and after side by side when both are there.
fn picture_lines(before: Option<&Picture>, after: Option<&Picture>) -> Vec<String> {
    let mut lines = Vec::new();
    // The pixels of a picture that can be drawn.
    fn drawn(picture: Option<&Picture>) -> Option<&image::RgbImage> {
        picture.and_then(|picture| picture.pixels.as_ref().ok())
    }
    // A side that is an image but cannot be drawn says why.
    for (name, picture) in [("before", before), ("after", after)] {
        if let Some(Picture { pixels: Err(why), .. }) = picture {
            lines.push(format!("  ({name}: picture not shown: {why})"));
        }
    }
    // What a terminal with graphics needs to draw the whole picture in
    // the place of the half blocks: appended to the first row.
    let reference = |picture: Option<&Picture>, column: u32| -> String {
        match picture.and_then(|p| Some((p.source.as_ref()?, p.pixels.as_ref().ok()?))) {
            Some((source, pixels)) => format!(
                "{PICTURE_SOURCE}{}{FIELD}{column}{FIELD}{}{FIELD}{}",
                source.text(),
                pixels.width(),
                pixels.height().div_ceil(2)
            ),
            None => String::new(),
        }
    };
    // Empty cells left of a picture, and between two.
    const MARGIN: u32 = 2;
    let margin = "------------".repeat(MARGIN as usize);
    match (drawn(before), drawn(after)) {
        (Some(old), Some(new)) => {
            // At least 8 cells, so that the caption "before" has room.
            let width = old.width().max(8);
            lines.push(format!("  {:<w$}  after", "before", w = width as usize));
            let (left, right) = (picture_rows(old, width), picture_rows(new, new.width()));
            // The two may differ in height: the shorter one ends early.
            let empty_left = "------------".repeat(width as usize);
            for row in 0..left.len().max(right.len()) {
                let sources = match row {
                    0 => reference(before, MARGIN) + &reference(after, MARGIN + width + MARGIN),
                    _ => String::new(),
                };
                lines.push(format!(
                    "{PICTURE_ROW}{margin}{}{margin}{}{sources}",
                    left.get(row).unwrap_or(&empty_left),
                    right.get(row).map_or("", String::as_str)
                ));
            }
        }
        (Some(only), None) | (None, Some(only)) => {
            let which = if drawn(before).is_some() { before } else { after };
            for (index, row) in picture_rows(only, only.width()).into_iter().enumerate() {
                let sources = if index == 0 { reference(which, MARGIN) } else { String::new() };
                lines.push(format!("{PICTURE_ROW}{margin}{row}{sources}"));
            }
        }
        (None, None) => {}
    }
    lines
}

/// What a git command printed, as bytes (the content of a blob);
/// `None` when it failed.
fn git_bytes(repo: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let output = Command::new("git").arg("-C").arg(repo).args(args).output().ok()?;
    output.status.success().then_some(output.stdout)
}

/// "   800×600", or nothing when the size is not known.
fn pixel_size(picture: Option<&Picture>) -> String {
    match picture.and_then(|picture| picture.size) {
        Some((width, height)) => format!("   {width}\u{d7}{height}"),
        None => String::new(),
    }
}

/// The two versions a patch compares.
pub enum BinarySides {
    /// Commits (or anything that names one). `before: None` = the parent
    /// of `after`.
    Revs { before: Option<String>, after: String },
    /// The last commit against the index.
    Staged,
    /// The index against the files on disk.
    Unstaged,
    /// A commit against the files on disk.
    Disk { before: String },
}

/// What a git command printed, trimmed; `None` when it failed.
fn git(repo: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new("git").arg("-C").arg(repo).args(args).output().ok()?;
    (output.status.success()).then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// 1536 → "1.5 KB". Under 1024 the bytes as they are ("1023 B"); units
/// of 1024, up to TB.
pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut size = bytes as f64 / 1024.0;
    let mut unit = 0;
    while size >= 1024.0 && unit + 1 < UNITS.len() {
        size /= 1024.0;
        unit += 1;
    }
    format!("{size:.1} {}", UNITS[unit])
}

/// Size and modification time of a file on disk. `path` is counted from
/// the top of the working tree; `None` when the file is not there.
fn disk_meta(repo: &Path, path: &str) -> Option<(u64, Option<String>)> {
    let root = git(repo, &["rev-parse", "--show-toplevel"])?;
    file_meta(&Path::new(&root).join(path))
}

/// Size and modification time (local, to the minute) of the file at
/// `path`; `None` when it is not there.
fn file_meta(path: &Path) -> Option<(u64, Option<String>)> {
    let meta = std::fs::metadata(path).ok()?;
    let when = meta.modified().ok().map(|time| {
        chrono::DateTime::<chrono::Local>::from(time)
            .format("%Y-%m-%d %H:%M")
            .to_string()
    });
    Some((meta.len(), when))
}

/// One version of a file as the text after `before` / `after`:
/// `48.2 KB    2026-03-01 14:20   (commit a1b2c3d)`. The date is left
/// out when there is none.
fn side_text(size: Option<u64>, date: Option<&str>, label: &str) -> String {
    let size = size.map_or("size unknown".to_string(), human_size);
    match date {
        Some(date) => format!("{size:<10} {date}   ({label})"),
        None => format!("{size:<10} ({label})"),
    }
}

/// The untracked binary file `path`: its name, then size and date on a
/// line of its own, then its picture when it is an image.
pub fn untracked_binary(repo: &Path, path: &str) -> String {
    let Some((size, when)) = disk_meta(repo, path) else {
        return format!("(binary or unreadable: {path})");
    };
    let picture = disk_picture(repo, path, size, boxes().0);
    let mut text = format!(
        "Binary file {path}\n  after   {}{}",
        side_text(Some(size), when.as_deref(), "on disk, untracked"),
        pixel_size(picture.as_ref())
    );
    for line in picture_lines(None, picture.as_ref()) {
        text.push('\n');
        text.push_str(&line);
    }
    text
}

/// The picture of the file on disk, when pictures are on and it is an
/// image of a size that is read.
fn disk_picture(repo: &Path, path: &str, size: u64, fit: (u32, u32)) -> Option<Picture> {
    if !PICTURES.load(Ordering::Relaxed) || !is_image_path(path) {
        return None;
    }
    if size > MOST_BYTES {
        return Some(Picture { size: None, pixels: Err("too large"), source: None });
    }
    let root = git(repo, &["rev-parse", "--show-toplevel"])?;
    let bytes = std::fs::read(Path::new(&root).join(path)).ok()?;
    let mut picture = picture_of(&bytes, fit);
    picture.source = Some(Source::Disk(path.to_string()));
    Some(picture)
}

/// `patch` as the diff panes show it: every text file with a line about
/// its size ([`add_sizes`]), every binary file described
/// ([`describe_binaries`]).
pub fn describe_files(repo: &Path, patch: String, sides: &BinarySides) -> String {
    describe_binaries(repo, add_sizes(repo, patch, matches!(sides, BinarySides::Unstaged | BinarySides::Disk { .. })), sides)
}

/// First word of the line [`add_sizes`] puts under the header of a file.
/// No line of a patch starts with it: those of a file's text start with
/// a space, `+`, `-` or `\`.
pub const SIZE_LINE: &str = "size ";

/// "+512 B", "-1.2 KB": how much larger or smaller.
fn size_change(old: u64, new: u64) -> String {
    match new >= old {
        true => format!("+{}", human_size(new - old)),
        false => format!("-{}", human_size(old - new)),
    }
}

/// The size line of a file: `size 12.4 KB → 12.9 KB (+512 B)`, for a
/// new or a deleted file its one size and which it is, and for a file
/// on disk when it was last written. `None`: no size is known.
fn size_line(old: Option<u64>, new: Option<u64>, on_disk: Option<&str>) -> Option<String> {
    let mut line = match (old, new) {
        (Some(old), Some(new)) if old == new => format!("{SIZE_LINE}{} (same)", human_size(old)),
        (Some(old), Some(new)) => {
            format!("{SIZE_LINE}{} \u{2192} {} ({})", human_size(old), human_size(new), size_change(old, new))
        }
        (None, Some(new)) => format!("{SIZE_LINE}{} (new)", human_size(new)),
        (Some(old), None) => format!("{SIZE_LINE}{} (deleted)", human_size(old)),
        (None, None) => return None,
    };
    if let Some(when) = on_disk {
        line.push_str(&format!("   on disk {when}"));
    }
    Some(line)
}

/// The size line of a new file that is only on disk (untracked), as
/// [`add_sizes`] writes it for the others; `None` when it is gone.
pub fn untracked_size_line(root: &Path, path: &str) -> Option<String> {
    let (size, when) = file_meta(&root.join(path))?;
    size_line(None, Some(size), when.as_deref())
}

/// `patch` with a line under the `index` line of every text file:
///
/// ```text
/// diff --git a/src/app.rs b/src/app.rs
/// index d8649da..3e75765 100644
/// size 12.4 KB → 12.9 KB (+512 B)
/// ```
///
/// The sizes are those of the two blobs the `index` line names, read
/// from the headers of the objects in this process: no content is read
/// and no `git` is started. `after_on_disk`: the version after is the
/// file in the working tree (its blob is in no object store); its size
/// and its modification time come from the file. git keeps no time of a
/// file, so a committed version has none to show.
///
/// A binary file gets no such line (`describe_binaries` says more about
/// it), nor does a file of a merge shown against several parents.
pub fn add_sizes(repo: &Path, patch: String, after_on_disk: bool) -> String {
    if !patch.contains("\nindex ") {
        return patch;
    }
    match git2::Repository::discover(repo) {
        Ok(repo) => add_sizes_in(&repo, patch, after_on_disk, &[]),
        Err(_) => patch,
    }
}

/// [`add_sizes`] for a caller that has the repository open already:
/// opening it costs as much as the sizes of a small commit.
///
/// `known`: full ids of blobs of the patch, when the caller has them (the
/// deltas of a diff). A short id of an `index` line that is among them
/// needs no search for its prefix through every pack.
pub fn add_sizes_in(repo: &git2::Repository, patch: String, after_on_disk: bool, known: &[git2::Oid]) -> String {
    if !patch.contains("\nindex ") {
        return patch;
    }
    // By the seven characters every short id starts with.
    let known: std::collections::HashMap<String, git2::Oid> =
        known.iter().map(|id| (id.to_string()[..7].to_string(), *id)).collect();
    let Ok(odb) = repo.odb() else {
        return patch;
    };
    // Size of a blob, by the (short) id of an `index` line. All zeros:
    // the file is not there on that side.
    let blob_size = |id: &str| -> Option<u64> {
        if id.is_empty() || id.bytes().all(|c| c == b'0') {
            return None;
        }
        // The object store is asked for the prefix itself: a name
        // lookup (`revparse`) would try the refs first, on disk.
        let id = match id.get(..7).and_then(|start| known.get(start)).filter(|full| full.to_string().starts_with(id)) {
            Some(full) => *full,
            None => odb.exists_prefix(git2::Oid::from_str(id).ok()?, id.len()).ok()?,
        };
        Some(odb.read_header(id).ok()?.0 as u64)
    };
    let mut out = String::with_capacity(patch.len() + patch.len() / 16);
    // The file the lines belong to, and its size line while it waits for
    // the line after `index`: "Binary files …" there means none.
    let mut path = String::new();
    let mut waiting: Option<String> = None;
    for line in patch.lines() {
        if let Some(size) = waiting.take()
            && !line.starts_with("Binary file")
            && !line.starts_with("GIT binary patch")
        {
            out.push_str(&size);
            out.push('\n');
        }
        out.push_str(line);
        out.push('\n');
        if let Some(name) = diff_header_path(line) {
            path = name;
        } else if let Some(ids) = line.strip_prefix("index ") {
            let ids = ids.split(' ').next().unwrap_or("");
            let Some((old, new)) = ids.split_once("..") else {
                continue;
            };
            let on_disk = match after_on_disk && !new.bytes().all(|c| c == b'0') {
                true => repo.workdir().and_then(|root| file_meta(&root.join(&path))),
                false => None,
            };
            waiting = match (after_on_disk, on_disk) {
                (true, Some((size, when))) => size_line(blob_size(old), Some(size), when.as_deref()),
                (true, None) => size_line(blob_size(old), None, None),
                (false, _) => size_line(blob_size(old), blob_size(new), None),
            };
        }
    }
    if let Some(size) = waiting {
        out.push_str(&size);
        out.push('\n');
    }
    out
}

/// A patch as git prints it has a binary file in it: `describe_binaries`
/// has work to do on it.
pub fn has_binaries(patch: &str) -> bool {
    patch.contains("Binary files ")
}

/// `patch` with every "Binary files … differ" line replaced by:
///
/// ```text
/// Binary file docs/logo.png
///   before  48.2 KB    2026-03-01 14:20   (commit a1b2c3d)
///   after   51.7 KB    2026-03-03 01:27   (commit 3f2a91c)
/// ```
///
/// An added file has no `before`, a deleted one no `after`. A patch
/// without a binary file comes back as it is, and costs nothing.
pub(super) fn describe_binaries(repo: &Path, patch: String, sides: &BinarySides) -> String {
    if !has_binaries(&patch) {
        return patch;
    }
    // Date and short hash of a commit, asked once per side.
    let commit = |rev: &str| -> Option<(String, String)> {
        let out = git(
            repo,
            &["log", "-1", "--date=format:%Y-%m-%d %H:%M", "--format=%ad\t%h", &format!("{rev}^{{commit}}")],
        )?;
        let (date, hash) = out.split_once('\t')?;
        Some((date.to_string(), hash.to_string()))
    };
    let (before_commit, after_commit) = match sides {
        BinarySides::Revs { before, after } => (
            commit(&before.clone().unwrap_or_else(|| format!("{after}^"))),
            commit(after),
        ),
        BinarySides::Staged => (commit("HEAD"), None),
        BinarySides::Unstaged => (None, None),
        BinarySides::Disk { before } => (commit(before), None),
    };
    // Size of a blob, by the (short) id of an `index` line.
    let blob_size = |id: &str| -> Option<u64> {
        // All zeros: the file is not there on that side.
        if id.is_empty() || id.chars().all(|c| c == '0') {
            return None;
        }
        git(repo, &["cat-file", "-s", id])?.parse().ok()
    };
    // The text of a version that is in a commit.
    let from_commit = |id: &str, commit: &Option<(String, String)>| {
        let (date, label) = match commit {
            Some((date, hash)) => (Some(date.as_str()), format!("commit {hash}")),
            None => (None, "commit".to_string()),
        };
        side_text(blob_size(id), date, &label)
    };

    let mut out = String::with_capacity(patch.len() + 128);
    // The blob ids of the file the lines belong to: `index a1b2..c3d4 100644`.
    let (mut old_id, mut new_id) = (String::new(), String::new());
    for line in patch.lines() {
        if line.starts_with("diff --git ") {
            old_id.clear();
            new_id.clear();
        } else if let Some(ids) = line.strip_prefix("index ") {
            let ids = ids.split(' ').next().unwrap_or("");
            if let Some((old, new)) = ids.split_once("..") {
                old_id = old.to_string();
                new_id = new.to_string();
            }
        }
        // Every line that is not git's "Binary files a/x and b/x differ"
        // goes through as it is.
        let Some(names) = (line.strip_prefix("Binary files ")).and_then(|rest| rest.strip_suffix(" differ"))
        else {
            out.push_str(line);
            out.push('\n');
            continue;
        };
        let (old_name, new_name) = names.rsplit_once(" and ").unwrap_or((names, names));
        let (old_name, new_name) = (&*plain_name(old_name), &*plain_name(new_name));
        // `/dev/null` on a side: the file is not there on that side.
        let (added, deleted) = (old_name == "/dev/null", new_name == "/dev/null");
        let path = match deleted {
            true => old_name.strip_prefix("a/").unwrap_or(old_name),
            false => new_name.strip_prefix("b/").unwrap_or(new_name),
        };
        out.push_str(&format!("Binary file {path}\n"));
        let disk = disk_meta(repo, path);
        let disk_date = disk.as_ref().and_then(|(_, when)| when.as_deref());
        // The pictures, when the file is an image: both sides in boxes
        // that fit beside each other, one alone in a larger box.
        let wanted = PICTURES.load(Ordering::Relaxed) && is_image_path(path);
        let fit = if added || deleted { boxes().0 } else { boxes().1 };
        let blob_picture = |id: &str| -> Option<Picture> {
            if !wanted {
                return None;
            }
            match blob_size(id) {
                Some(size) if size > MOST_BYTES => Some(Picture { size: None, pixels: Err("too large"), source: None }),
                Some(_) => git_bytes(repo, &["cat-file", "blob", id]).map(|bytes| {
                    let mut picture = picture_of(&bytes, fit);
                    picture.source = Some(Source::Blob(id.to_string()));
                    picture
                }),
                None => None,
            }
        };
        let (mut old_picture, mut new_picture) = (None, None);
        if !added {
            let side = match sides {
                BinarySides::Unstaged => side_text(blob_size(&old_id), None, "staged, or the last commit"),
                _ => from_commit(&old_id, &before_commit),
            };
            old_picture = blob_picture(&old_id);
            out.push_str(&format!("  before  {side}{}\n", pixel_size(old_picture.as_ref())));
        }
        if !deleted {
            let side = match sides {
                BinarySides::Revs { .. } => from_commit(&new_id, &after_commit),
                // The index holds the content: its size; the time is the
                // file's on disk.
                BinarySides::Staged => side_text(blob_size(&new_id), disk_date, "staged"),
                BinarySides::Unstaged | BinarySides::Disk { .. } => {
                    side_text(disk.as_ref().map(|(size, _)| *size), disk_date, "on disk")
                }
            };
            new_picture = match sides {
                // Not in git yet: the file itself.
                BinarySides::Unstaged | BinarySides::Disk { .. } if wanted => {
                    disk_picture(repo, path, disk.as_ref().map_or(0, |(size, _)| *size), fit)
                }
                _ => blob_picture(&new_id),
            };
            out.push_str(&format!("  after   {side}{}\n", pixel_size(new_picture.as_ref())));
        }
        for line in picture_lines(old_picture.as_ref(), new_picture.as_ref()) {
            out.push_str(&line);
            out.push('\n');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::refs::testing::{repo, run};

    /// An image file: its pixel size on the text lines, and the picture
    /// as rows of half-cell pixels — one alone, before and after side by
    /// side; a file that is no image says so; switched off, text only.
    #[test]
    fn image_files_are_followed_by_their_picture() {
        let dir = repo("pictures");
        let save = |name: &str, colours: [[u8; 3]; 4]| {
            let mut picture = image::RgbImage::new(2, 2);
            for (index, colour) in colours.into_iter().enumerate() {
                picture.put_pixel(index as u32 % 2, index as u32 / 2, image::Rgb(colour));
            }
            picture.save(dir.join(name)).unwrap();
        };
        let (red, green, blue, white) = ([255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 255]);
        save("dot.png", [red, green, blue, white]);
        std::fs::write(dir.join("broken.png"), [0u8, 1, 2, 3, 0, 0, 0]).unwrap();
        run(&dir, &["add", "."]);
        run(&dir, &["commit", "-qm", "pictures"]);
        let added = crate::git::get_commit_diff(&dir, "HEAD").unwrap();
        let rows = |text: &str| -> Vec<String> {
            (text.lines())
                .filter_map(|line| line.strip_prefix(PICTURE_ROW))
                // Without the note for terminals with graphics.
                .map(|row| row.split(PICTURE_SOURCE).next().unwrap_or("").to_string())
                .collect()
        };
        // 2x2 pixels are one row of two cells: upper pixel, lower pixel.
        let margin = "------------".repeat(2);
        assert_eq!(rows(&added), [format!("{margin}ff00000000ff00ff00ffffff")], "{added}");
        assert!(added.contains("2\u{d7}2"), "the pixel size: {added}");
        // The first row says where the whole picture is, where it stands
        // and how large: column 2, 2 cells wide, 1 row.
        let note = added.split(PICTURE_SOURCE).nth(1).unwrap().lines().next().unwrap();
        let fields: Vec<&str> = note.split(FIELD).collect();
        assert!(fields[0].starts_with("blob:") && fields[1..] == ["2", "2", "1"], "{fields:?}");
        let bytes = source_bytes(&dir, fields[0]).unwrap();
        assert_eq!(image::load_from_memory(&bytes).unwrap().width(), 2);
        assert!(added.contains("(after: picture not shown: not a readable image)"), "{added}");

        // Changed: before and after in one row, under a caption.
        save("dot.png", [white, white, white, white]);
        run(&dir, &["commit", "-qam", "all white"]);
        let changed = crate::git::get_commit_diff(&dir, "HEAD").unwrap();
        assert!(changed.contains("  before    after"), "{changed}");
        let both = rows(&changed);
        assert_eq!(both.len(), 1, "{changed}");
        assert!(both[0].contains("ff00000000ff") && both[0].ends_with("ffffffffffffffffffffffff"), "{}", both[0]);

        // On disk, not staged: read from the file.
        save("dot.png", [blue, blue, blue, blue]);
        let files = crate::git::load_status(&dir).unwrap();
        let unstaged = crate::git::get_file_diff(&dir, &files[0]).unwrap();
        assert!(rows(&unstaged)[0].ends_with("0000ff0000ff0000ff0000ff"), "{unstaged}");

        // Larger than the box: scaled down, proportions kept (4:1).
        image::RgbImage::from_pixel(400, 100, image::Rgb(green)).save(dir.join("wide.png")).unwrap();
        let files = crate::git::load_status(&dir).unwrap();
        let wide = (files.iter()).find(|f| f.path == "wide.png").unwrap();
        let untracked = crate::git::get_file_diff(&dir, wide).unwrap();
        let drawn = rows(&untracked);
        assert!(untracked.contains("400\u{d7}100"), "{untracked}");
        assert_eq!((drawn[0].len() / 12 - 2, drawn.len()), (72, 9), "72 cells wide, 18 pixels high");

        // The pane is known: a picture alone fills its width or its
        // height, whichever is reached first (200x60 cells: 196 wide).
        TEST_PANE.with(|pane| pane.set(200 << 16 | 60));
        let fitted = rows(&crate::git::get_file_diff(&dir, wide).unwrap());
        TEST_PANE.with(|pane| pane.set(0));
        assert_eq!((fitted[0].len() / 12 - 2, fitted.len()), (196, 25), "400x100 scaled down to the width");

        // Switched off: the text lines only.
        PICTURES.store(false, Ordering::Relaxed);
        let plain = crate::git::get_commit_diff(&dir, "HEAD").unwrap();
        PICTURES.store(true, Ordering::Relaxed);
        assert!(rows(&plain).is_empty() && plain.contains("Binary file dot.png"), "{plain}");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// Bytes under 1024 as they are, above with one decimal and the
    /// unit (of 1024).
    #[test]
    fn sizes_read_like_a_file_manager_writes_them() {
        assert_eq!(human_size(0), "0 B");
        assert_eq!(human_size(1023), "1023 B");
        assert_eq!(human_size(1536), "1.5 KB");
        assert_eq!(human_size(5 * 1024 * 1024), "5.0 MB");
        assert_eq!(human_size(3 * 1024 * 1024 * 1024), "3.0 GB");
    }

    /// A binary file added, changed and deleted in commits; staged, not
    /// staged and untracked: each time the name, the sizes, a date and
    /// where the version is from — and nothing else of the patch changes.
    #[test]
    fn text_files_get_a_line_with_their_sizes() {
        let dir = repo("sizes");
        // The line under the header of `path`.
        let size_of = |patch: &str, path: &str| -> Option<String> {
            let mut lines = patch.lines().skip_while(|line| *line != format!("diff --git a/{path} b/{path}"));
            lines.find(|line| line.starts_with("index ")).and(lines.next()).map(String::from)
        };
        std::fs::write(dir.join("words.txt"), "a".repeat(1536)).unwrap();
        std::fs::write(dir.join("logo.bin"), vec![0u8; 64]).unwrap();
        run(&dir, &["add", "."]);
        run(&dir, &["commit", "-qm", "add"]);
        let added = crate::git::get_commit_diff(&dir, "HEAD").unwrap();
        assert_eq!(size_of(&added, "words.txt").as_deref(), Some("size 1.5 KB (new)"), "{added}");
        // A binary file has its own description, and no such line.
        assert_eq!(added.matches(SIZE_LINE).count(), 1, "{added}");

        std::fs::write(dir.join("words.txt"), "a".repeat(2048)).unwrap();
        run(&dir, &["commit", "-qam", "longer"]);
        let changed = crate::git::get_commit_diff(&dir, "HEAD").unwrap();
        assert_eq!(
            size_of(&changed, "words.txt").as_deref(),
            Some("size 1.5 KB \u{2192} 2.0 KB (+512 B)"),
            "{changed}"
        );
        // The line is no line of the file: the text follows it untouched.
        assert!(changed.contains("\n--- a/words.txt\n+++ b/words.txt\n@@ "), "{changed}");

        // Staged: two blobs. Not staged: the file on disk, with its time.
        std::fs::write(dir.join("words.txt"), "b".repeat(2048)).unwrap();
        run(&dir, &["add", "words.txt"]);
        std::fs::write(dir.join("words.txt"), "b".repeat(100)).unwrap();
        let patch = crate::git::working_tree_patch(&dir, &crate::git::load_status(&dir).unwrap(), None).unwrap();
        let text = patch.lines.join("\n");
        assert!(text.contains("\nsize 2.0 KB (same)\n"), "{text}");
        let on_disk = (patch.lines.iter()).find(|line| line.starts_with("size 2.0 KB \u{2192} 100 B (-1.9 KB)")).unwrap();
        assert!(on_disk.contains("   on disk 20") && on_disk.contains(':'), "{on_disk}");

        // Deleted in a commit, and deleted on disk only.
        run(&dir, &["rm", "-qf", "words.txt"]);
        run(&dir, &["commit", "-qm", "gone"]);
        let deleted = crate::git::get_commit_diff(&dir, "HEAD").unwrap();
        assert_eq!(size_of(&deleted, "words.txt").as_deref(), Some("size 2.0 KB (deleted)"), "{deleted}");
        std::fs::remove_file(dir.join("a.txt")).unwrap();
        let patch = crate::git::working_tree_patch(&dir, &crate::git::load_status(&dir).unwrap(), None).unwrap();
        let line = patch.lines.iter().find(|line| line.starts_with(SIZE_LINE)).unwrap();
        assert!(line.ends_with("(deleted)") && !line.contains("on disk"), "{line}");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[test]
    fn binary_files_get_size_date_and_origin() {
        let dir = repo("binary");
        let write = |name: &str, bytes: usize| {
            std::fs::write(dir.join(name), vec![0u8; bytes]).unwrap();
        };
        write("logo.bin", 2048);
        std::fs::write(dir.join("words.txt"), "text\n").unwrap();
        run(&dir, &["add", "."]);
        run(&dir, &["commit", "-qm", "add logo"]);
        let added = crate::git::get_commit_diff(&dir, "HEAD").unwrap();
        assert!(added.contains("Binary file logo.bin\n  after   2.0 KB"), "{added}");
        assert!(!added.contains("  before  "), "added: no version before\n{added}");
        assert!(added.contains("(commit ") && !added.contains("Binary files "), "{added}");
        assert!(added.contains("+text"), "the text file is as it was\n{added}");

        write("logo.bin", 3 * 1024 * 1024);
        run(&dir, &["commit", "-qam", "bigger logo"]);
        let changed = crate::git::changes_text(&dir, &crate::git::ChangesOf::Commit("HEAD".into())).unwrap();
        assert!(changed.contains("  before  2.0 KB") && changed.contains("  after   3.0 MB"), "{changed}");
        let between = crate::git::changes_text(
            &dir,
            &crate::git::ChangesOf::Between("HEAD~1".into(), "HEAD".into()),
        )
        .unwrap();
        assert!(between.contains("  before  2.0 KB") && between.contains("  after   3.0 MB"), "{between}");
        // A date: 2026-11-27 16:02.
        let date = changed.lines().find(|line| line.starts_with("  after ")).unwrap();
        assert!(date.contains("-") && date.contains(":") && date.contains("(commit "), "{date}");

        // Staged, then changed again on disk, and one that is untracked.
        write("logo.bin", 100);
        run(&dir, &["add", "logo.bin"]);
        write("logo.bin", 7);
        write("new.bin", 5000);
        let files = crate::git::load_status(&dir).unwrap();
        let of = |state: crate::git::StageState, name: &str| {
            let file = (files.iter()).find(|f| f.stage_state == state && f.path == name).unwrap();
            crate::git::get_file_diff(&dir, file).unwrap()
        };
        let staged = of(crate::git::StageState::Staged, "logo.bin");
        assert!(staged.contains("  before  3.0 MB") && staged.contains("(commit "), "{staged}");
        assert!(staged.contains("  after   100 B") && staged.contains("(staged)"), "{staged}");
        let unstaged = of(crate::git::StageState::Unstaged, "logo.bin");
        assert!(unstaged.contains("  before  100 B") && unstaged.contains("  after   7 B"), "{unstaged}");
        assert!(unstaged.contains("(on disk)"), "{unstaged}");
        let untracked = of(crate::git::StageState::Untracked, "new.bin");
        assert!(untracked.contains("Binary file new.bin\n  after   4.9 KB") && untracked.contains("untracked"), "{untracked}");
        // A new binary file that is staged: no version before.
        run(&dir, &["add", "new.bin"]);
        let files_now = crate::git::load_status(&dir).unwrap();
        let new_staged = (files_now.iter())
            .find(|f| f.stage_state == crate::git::StageState::Staged && f.path == "new.bin")
            .unwrap();
        let text = crate::git::get_file_diff(&dir, new_staged).unwrap();
        assert!(text.contains("Binary file new.bin\n  after   4.9 KB") && text.contains("(staged)"), "{text}");
        assert!(!text.contains("  before  "), "{text}");
        run(&dir, &["reset", "-q", "--", "new.bin"]);
        // Row 0 of the commit list shows the three together.
        let whole = crate::git::working_tree_patch(&dir, &files, None).unwrap().lines.join("\n");
        assert!(whole.contains("  after   100 B") && whole.contains("  after   7 B") && whole.contains("  after   4.9 KB"), "{whole}");

        // Deleted: no version after.
        run(&dir, &["reset", "-q", "--hard"]);
        run(&dir, &["rm", "-q", "logo.bin"]);
        run(&dir, &["commit", "-qm", "no logo"]);
        let deleted = crate::git::get_commit_diff(&dir, "HEAD").unwrap();
        assert!(deleted.contains("Binary file logo.bin\n  before  3.0 MB"), "{deleted}");
        assert!(!deleted.contains("  after "), "{deleted}");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}
