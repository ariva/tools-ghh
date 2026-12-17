//! Which words of a changed line changed: the removed and the added lines
//! of a diff are compared in pairs, for the lines on screen only.

use super::diff::{line_numbers, sanitize_diff_line};

/// The changed pieces of a line, in its order: from character, to the
/// character after the last, of the line as it is drawn (its sign is 0).
pub(super) type Words = Vec<(usize, usize)>;

/// A block of removed and added lines longer than this is not compared:
/// its ends would have to be looked for on every frame.
const MOST_LINES: usize = 200;
/// A line of more bytes than this is not compared (minified files).
const MOST_BYTES: usize = 1000;
/// Two middles with more word pairs than this are not compared word by
/// word: what is between the common start and end is one change.
const MOST_PAIRS: usize = 40_000;

/// The changed words of each of `lines[start..end]`; empty for a line
/// that has none to show.
pub(super) fn changed_words(lines: &[String], start: usize, end: usize) -> Vec<Words> {
    let end = end.min(lines.len());
    let mut words = vec![Words::new(); end.saturating_sub(start)];
    for (old, new) in pairs(lines, start, end) {
        let Some((in_old, in_new)) = compare(&lines[old], &lines[new]) else {
            continue;
        };
        if (start..end).contains(&old) {
            words[old - start] = in_old;
        }
        if (start..end).contains(&new) {
            words[new - start] = in_new;
        }
    }
    words
}

/// The removed line the added line `at` took the place of. `None` when
/// it has no partner, or one with too little in common.
pub(crate) fn replaced_line(lines: &[String], at: usize) -> Option<usize> {
    let (old, new) = pairs(lines, at, at + 1).into_iter().find(|pair| pair.1 == at)?;
    compare(&lines[old], &lines[new]).map(|_| old)
}

/// The removed and the added lines that are compared, as pairs of their
/// places, where one of the two is in `lines[start..end]`. In a block the
/// first removed line goes with the first added one, the second with the
/// second, and so on.
fn pairs(lines: &[String], start: usize, end: usize) -> Vec<(usize, usize)> {
    let end = end.min(lines.len());
    let mut pairs = Vec::new();
    let changed = |line: &String| line.starts_with(['+', '-']);
    if start >= end || !lines[start..end].iter().any(changed) {
        return pairs;
    }
    // A block on screen can start above it and end under it. One that is
    // not whole in `from..to` is longer than `MOST_LINES`.
    let (from, to) = (start.saturating_sub(MOST_LINES), (end + MOST_LINES).min(lines.len()));
    // The numbers tell a removed line (no new one) from a file header
    // that starts with the same sign.
    let numbers = line_numbers(lines, from, to);
    let mut at = from;
    while at < to {
        let first = at;
        let (mut removed, mut added) = (Vec::new(), Vec::new());
        while at < to {
            match numbers[at - from] {
                (Some(_), None) if added.is_empty() => removed.push(at),
                (None, Some(_)) => added.push(at),
                // `\ No newline at end of file` stands between the two.
                _ if at > first && lines[at].starts_with('\\') => {}
                _ => break,
            }
            at += 1;
        }
        if at == first {
            at += 1;
            continue;
        }
        if at - first > MOST_LINES {
            continue;
        }
        let shown = |line: &usize| (start..end).contains(line);
        pairs.extend(removed.into_iter().zip(added).filter(|(old, new)| {
            (shown(old) || shown(new)) && lines[*old].len().max(lines[*new].len()) <= MOST_BYTES
        }));
    }
    pairs
}

/// What differs between a removed and an added line, both with their
/// sign. `None` when they share too little to be versions of one line.
fn compare(old: &str, new: &str) -> Option<(Words, Words)> {
    let (old, new): (Vec<char>, Vec<char>) =
        (sanitize_diff_line(old).chars().collect(), sanitize_diff_line(new).chars().collect());
    let (a, b) = (pieces(&old), pieces(&new));
    let text = |line: &[char], piece: (usize, usize)| line[piece.0..piece.1].to_vec();
    let a_text: Vec<Vec<char>> = a.iter().map(|piece| text(&old, *piece)).collect();
    let b_text: Vec<Vec<char>> = b.iter().map(|piece| text(&new, *piece)).collect();

    let head = a_text.iter().zip(&b_text).take_while(|(a, b)| a == b).count();
    let tail = a_text[head..].iter().rev().zip(b_text[head..].iter().rev()).take_while(|(a, b)| a == b).count();
    let (a_end, b_end) = (a.len() - tail, b.len() - tail);
    let mut a_same: Vec<bool> = (0..a.len()).map(|at| at < head || at >= a_end).collect();
    let mut b_same: Vec<bool> = (0..b.len()).map(|at| at < head || at >= b_end).collect();
    common_pieces(&a_text[head..a_end], &b_text[head..b_end], |a, b| {
        a_same[head + a] = true;
        b_same[head + b] = true;
    });

    // Blanks say nothing about two lines being versions of one.
    let weight = |piece: &Vec<char>| if piece[0].is_whitespace() { 0 } else { piece.len() };
    let all: usize = a_text.iter().chain(&b_text).map(weight).sum();
    let common: usize = a_text.iter().zip(&a_same).filter(|(_, same)| **same).map(|(piece, _)| weight(piece)).sum();
    // Less than two fifths of the two lines are common.
    if 5 * common < all {
        return None;
    }
    Some((marks(&old, &a, &a_same), marks(&new, &b, &b_same)))
}

/// The pieces a line is compared by, its sign left out: a word, a run of
/// blanks, or any other single character.
fn pieces(line: &[char]) -> Vec<(usize, usize)> {
    let kind = |c: char| match c {
        c if c.is_alphanumeric() || c == '_' => 1,
        c if c.is_whitespace() => 2,
        _ => 0,
    };
    let mut pieces: Vec<(usize, usize)> = Vec::new();
    for at in 1..line.len() {
        match pieces.last_mut() {
            Some(last) if kind(line[at]) != 0 && kind(line[at]) == kind(line[at - 1]) => last.1 = at + 1,
            _ => pieces.push((at, at + 1)),
        }
    }
    pieces
}

/// The longest common sequence of `a` and `b`: `same` gets the place of
/// each common piece in both. Nothing over `MOST_PAIRS`.
fn common_pieces(a: &[Vec<char>], b: &[Vec<char>], mut same: impl FnMut(usize, usize)) {
    if a.is_empty() || b.is_empty() || a.len() * b.len() > MOST_PAIRS {
        return;
    }
    // `longest[i][j]`: how many pieces `a[i..]` and `b[j..]` have in common.
    let width = b.len() + 1;
    let mut longest = vec![0u16; (a.len() + 1) * width];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            longest[i * width + j] = match a[i] == b[j] {
                true => longest[(i + 1) * width + j + 1] + 1,
                false => longest[(i + 1) * width + j].max(longest[i * width + j + 1]),
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        if a[i] == b[j] {
            same(i, j);
            (i, j) = (i + 1, j + 1);
        } else if longest[(i + 1) * width + j] >= longest[i * width + j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
}

/// The pieces that are not common as ranges of the line. Two with only
/// blanks between them are one: a phrase, not a row of single words.
fn marks(line: &[char], pieces: &[(usize, usize)], same: &[bool]) -> Words {
    let mut marks = Words::new();
    for (&(from, to), _) in pieces.iter().zip(same).filter(|(_, same)| !**same) {
        match marks.last_mut() {
            Some(last) if line[last.1..from].iter().all(|c| c.is_whitespace()) => last.1 = to,
            _ => marks.push((from, to)),
        }
    }
    marks
}

#[cfg(test)]
mod tests {
    use super::{MOST_BYTES, MOST_LINES, changed_words, compare, replaced_line};

    /// The two lines with their changed words in `‹ ›`.
    fn marked(old: &str, new: &str) -> [String; 2] {
        let show = |line: &str, words: &[(usize, usize)]| {
            let mut shown = String::new();
            for (at, c) in super::sanitize_diff_line(line).chars().chain(['\n']).enumerate() {
                if words.iter().any(|word| word.1 == at) {
                    shown.push('›');
                }
                if words.iter().any(|word| word.0 == at) {
                    shown.push('‹');
                }
                shown.push(c);
            }
            shown.trim_end_matches('\n').to_string()
        };
        let (in_old, in_new) = compare(old, new).unwrap_or_default();
        [show(old, &in_old), show(new, &in_new)]
    }

    #[test]
    fn marks_the_words_that_differ() {
        assert_eq!(
            marked("-let found = search(query, limit, false);", "+let found = search(&query, limit * 2, true);"),
            ["-let found = search(query, limit, ‹false›);", "+let found = search(‹&›query, limit‹ * 2›, ‹true›);"]
        );
        // A word is marked whole, neighbours as one phrase.
        assert_eq!(
            marked("-keep the old_name here, please", "+keep the new_name here, please"),
            ["-keep the ‹old_name› here, please", "+keep the ‹new_name› here, please"]
        );
        assert_eq!(
            marked("-please take one two now, thanks", "+please take three four now, thanks"),
            ["-please take ‹one two› now, thanks", "+please take ‹three four› now, thanks"]
        );
        // Only the end of the line.
        assert_eq!(marked("-eleven", "+eleven, changed"), ["-eleven", "+eleven‹, changed›"]);
    }

    /// Places are those of the line as it is drawn: a tab is four
    /// columns there, a wide or an accented character is one character.
    #[test]
    fn marks_are_places_in_the_line_as_drawn() {
        assert_eq!(compare("-\tone(a)", "+\tone(b)"), Some((vec![(9, 10)], vec![(9, 10)])));
        assert_eq!(marked("-日本 = žodis(1)", "+日本 = žodis(2)"), ["-日本 = žodis(‹1›)", "+日本 = žodis(‹2›)"]);
        // Indentation alone.
        assert_eq!(marked("-  call();", "+    call();"), ["-‹  ›call();", "+‹    ›call();"]);
    }

    /// Two lines that are no versions of each other, and equal ones.
    #[test]
    fn lines_with_little_in_common_are_not_marked() {
        for (old, new) in [
            ("-    return None;", "+    tracing::warn!(\"nothing found for {query}\");"),
            ("-", "+a new line"),
            ("-same", "+same"),
            ("-", "+"),
        ] {
            assert_eq!(compare(old, new).unwrap_or_default(), (vec![], vec![]), "{old} {new}");
        }
    }

    fn diff(lines: &[&str]) -> Vec<String> {
        lines.iter().map(|line| line.to_string()).collect()
    }

    /// Pairs by position; a line too many has no partner. The file
    /// headers are no pair, a note on the last newline is no border.
    #[test]
    fn lines_of_a_block_are_compared_in_pairs() {
        let lines = diff(&[
            "diff --git a/a.rs b/a.rs",
            "--- a/a.rs",
            "+++ b/a.rs",
            "@@ -1,4 +1,5 @@",
            "-one = 1;",
            "-two = 2;",
            "+one = 3;",
            "+two = 4;",
            "+three = 5;",
            " context",
            "-last = 1;",
            "\\ No newline at end of file",
            "+last = 2;",
        ]);
        let words = changed_words(&lines, 0, lines.len());
        let marked: Vec<usize> = (0..lines.len()).filter(|&at| !words[at].is_empty()).collect();
        assert_eq!(marked, [4, 5, 6, 7, 10, 12]);
        assert_eq!(words[4], [(7, 8)]);
        // The same from any window, also one that starts inside a block.
        for start in 0..lines.len() {
            for end in start..=lines.len() {
                assert_eq!(changed_words(&lines, start, end), words[start..end], "{start}..{end}");
            }
        }
        assert!(changed_words(&lines, 50, 60).is_empty());
        // The removed line an added one took the place of.
        let before: Vec<Option<usize>> = (6..=12).map(|at| replaced_line(&lines, at)).collect();
        assert_eq!(before, [Some(4), Some(5), None, None, None, None, Some(10)]);
        assert_eq!(replaced_line(&diff(&["@@ -1 +1 @@", "-return None;", "+tracing::warn!(x)"]), 2), None);
    }

    /// Long lines and long blocks are left alone, whatever part of the
    /// block is on screen.
    #[test]
    fn long_lines_and_long_blocks_are_not_compared() {
        let block = |count: usize| {
            let mut lines = vec![format!("@@ -1,{count} +1,{count} @@")];
            lines.extend((0..count).map(|n| format!("-line {n} old")));
            lines.extend((0..count).map(|n| format!("+line {n} new")));
            lines
        };
        let marked = |lines: &[String], start: usize, end: usize| {
            changed_words(lines, start, end).iter().filter(|words| !words.is_empty()).count()
        };
        let most = block(MOST_LINES / 2);
        assert_eq!(marked(&most, 0, most.len()), MOST_LINES);
        let longer = block(MOST_LINES / 2 + 1);
        for start in 0..longer.len() {
            assert_eq!(marked(&longer, start, start + 20), 0, "from {start}");
        }
        let long = "x ".repeat(MOST_BYTES / 2);
        let lines = vec!["@@ -1 +1 @@".to_string(), format!("-{long}a"), format!("+{long}b")];
        assert_eq!(marked(&lines, 0, 3), 0);
    }
}
