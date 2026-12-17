//! Where each motion lands, worked out on the text alone. Offsets are bytes,
//! as the editor's are, and a Normal cursor sits on the character at its
//! offset, where the editor's caret sits before it.

use std::ops::Range;

use gpui_component::input::{Rope, RopeExt};

use super::grammar::{Find, FindKind, MotionKeys, Word};

/// What a motion covers when an operator acts on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Reach {
    /// Up to the character it lands on, leaving that one out.
    Exclusive,
    /// The character it lands on too.
    Inclusive,
    /// Every line from the one it starts on to the one it lands on.
    Linewise,
}

impl MotionKeys {
    pub(super) fn reach(self, last_find: Option<Find>) -> Reach {
        match self {
            Self::Up | Self::Down | Self::BufferStart | Self::BufferEnd => Reach::Linewise,
            Self::NextWordEnd(_)
            | Self::PreviousWordEnd(_)
            | Self::LineEnd
            | Self::MatchingPair => Reach::Inclusive,
            Self::Find(find) => find.kind.reach(),
            Self::RepeatFind | Self::RepeatFindReversed => {
                last_find.map_or(Reach::Exclusive, |find| find.kind.reach())
            }
            Self::Left
            | Self::Right
            | Self::NextWordStart(_)
            | Self::PreviousWordStart(_)
            | Self::LineStart
            | Self::FirstNonBlank => Reach::Exclusive,
        }
    }
}

impl FindKind {
    fn reach(self) -> Reach {
        match self {
            Self::To | Self::Till => Reach::Inclusive,
            Self::BackTo | Self::BackTill => Reach::Exclusive,
        }
    }

    fn reversed(self) -> Self {
        match self {
            Self::To => Self::BackTo,
            Self::Till => Self::BackTill,
            Self::BackTo => Self::To,
            Self::BackTill => Self::Till,
        }
    }
}

/// Where `keys` lands from `at`, `count` times over, or None where it cannot
/// go at all, as `f` with nothing to find: then nothing moves and an
/// operator does nothing. `count` is None when none was typed, which `G`
/// and `%` read differently from a typed 1. `Up` and `Down` are `vertical`'s.
pub(super) fn target(
    text: &Rope,
    at: usize,
    keys: MotionKeys,
    count: Option<u32>,
    last_find: Option<Find>,
) -> Option<usize> {
    let times = count.unwrap_or(1);
    match keys {
        MotionKeys::Left => {
            let start = line_start(text, at);
            Some(repeat(times, at, |at| (at > start).then(|| prev(text, at))))
        }
        MotionKeys::Right => {
            let end = line_end(text, at);
            Some(repeat(times, at, |at| (at < end).then(|| next(text, at))))
        }
        // `vertical`'s, which needs the remembered column.
        MotionKeys::Up | MotionKeys::Down => Some(at),
        MotionKeys::NextWordStart(word) => Some(repeat(times, at, |at| {
            (at < text.len()).then(|| next_word_start(text, at, word))
        })),
        MotionKeys::PreviousWordStart(word) => Some(repeat(times, at, |at| {
            (at > 0).then(|| previous_word_start(text, at, word))
        })),
        MotionKeys::NextWordEnd(word) => Some(repeat(times, at, |at| {
            let end = next_word_end(text, at, word);
            (end != at).then_some(end)
        })),
        MotionKeys::PreviousWordEnd(word) => Some(repeat(times, at, |at| {
            (at > 0).then(|| previous_word_end(text, at, word))
        })),
        MotionKeys::LineStart => Some(line_start(text, at)),
        MotionKeys::FirstNonBlank => Some(first_non_blank(text, row(text, at))),
        MotionKeys::LineEnd => {
            let last = (row(text, at) + times as usize - 1).min(last_row(text));
            Some(normal(text, line_end(text, text.line_start_offset(last))))
        }
        MotionKeys::BufferStart => {
            Some(first_non_blank(text, line_number(text, count.unwrap_or(1))))
        }
        MotionKeys::BufferEnd => Some(first_non_blank(
            text,
            count.map_or(last_row(text), |n| line_number(text, n)),
        )),
        MotionKeys::Find(find) => find_in_line(text, at, find, times),
        MotionKeys::RepeatFind => last_find.and_then(|find| repeat_find(text, at, find, times)),
        MotionKeys::RepeatFindReversed => last_find.and_then(|find| {
            let reversed = Find {
                kind: find.kind.reversed(),
                ..find
            };
            repeat_find(text, at, reversed, times)
        }),
        MotionKeys::MatchingPair => match count {
            // `N%`: N percent of the way down, as Vim has it.
            Some(percent) => {
                let rows = last_row(text) as u64 + 1;
                let row = (u64::from(percent.min(100)) * rows).div_ceil(100);
                Some(first_non_blank(text, (row.max(1) - 1) as usize))
            }
            None => matching_pair(text, at),
        },
    }
}

/// `j` and `k`: `rows` lines down, or up when negative, at `column`
/// characters in, or on the line's last character where it is shorter.
/// None where there is no line that way.
pub(super) fn vertical(text: &Rope, at: usize, rows: i64, column: usize) -> Option<usize> {
    let from = row(text, at);
    let row = (from as i64)
        .saturating_add(rows)
        .clamp(0, last_row(text) as i64) as usize;
    if row == from {
        return None;
    }
    let start = text.line_start_offset(row);
    let end = line_end(text, start);
    let mut at = start;
    for _ in 0..column {
        if next(text, at) >= end {
            break;
        }
        at = next(text, at);
    }
    Some(at)
}

/// How many characters into its line `at` is.
pub(super) fn column(text: &Rope, at: usize) -> usize {
    text.slice(line_start(text, at)..at).chars().count()
}

/// Where a Normal cursor may sit: on a character, never on a line's end
/// unless the line is empty.
pub(super) fn normal(text: &Rope, at: usize) -> usize {
    let at = at.min(text.len());
    if at > line_start(text, at) && at == line_end(text, at) {
        prev(text, at)
    } else {
        at
    }
}

/// What an operator acts on, from the cursor at `from` to where its motion
/// lands at `to`. An inclusive motion lands on a newline only on an empty
/// line, as `$` does, and takes nothing there.
pub(super) fn covered(text: &Rope, from: usize, to: usize, reach: Reach) -> Range<usize> {
    let (start, end) = (from.min(to), from.max(to));
    match reach {
        Reach::Exclusive => start..end,
        Reach::Inclusive if char_at(text, end) == Some('\n') => start..end,
        Reach::Inclusive => start..next(text, end),
        Reach::Linewise => lines(text, row(text, start)..row(text, end) + 1),
    }
}

/// Visual's selection, both ends taken in.
pub(super) fn selection(text: &Rope, anchor: usize, head: usize) -> Range<usize> {
    anchor.min(head)..next(text, anchor.max(head))
}

/// The character a Visual selection ending before `end` ends on.
pub(super) fn last_char(text: &Rope, end: usize) -> usize {
    prev(text, end)
}

/// `dw`: `times` words on, except that the last word, at a line's end,
/// stops there rather than taking the newline and the next line's indent.
pub(super) fn word_starts_in_line(text: &Rope, at: usize, word: Word, times: u32) -> usize {
    let mut at = at;
    for left in (0..times).rev() {
        if at >= text.len() {
            break;
        }
        let to = next_word_start(text, at, word);
        if left == 0 && row(text, to) > row(text, at) {
            return line_end(text, at);
        }
        at = to;
    }
    at
}

/// `cw`: the end of the word, as `ce`, except that on a word's last
/// character it changes that character alone where `ce` would go on to the
/// next word. None on a blank, where `cw` is `dw`'s.
pub(super) fn change_word_end(text: &Rope, at: usize, word: Word, times: u32) -> Option<usize> {
    let on = class(text, at, word);
    if on == Class::Blank {
        return None;
    }
    let first = if class(text, next(text, at), word) == on {
        next_word_end(text, at, word)
    } else {
        at
    };
    Some(repeat(times - 1, first, |at| {
        let end = next_word_end(text, at, word);
        (end != at).then_some(end)
    }))
}

/// Whole lines, so the range ends at the start of the line after the last.
pub(super) fn lines(text: &Rope, rows: Range<usize>) -> Range<usize> {
    let end = if rows.end > last_row(text) {
        text.len()
    } else {
        text.line_start_offset(rows.end)
    };
    text.line_start_offset(rows.start)..end
}

pub(super) fn row(text: &Rope, at: usize) -> usize {
    text.offset_to_point(at).row
}

fn last_row(text: &Rope) -> usize {
    text.lines_len().saturating_sub(1)
}

/// Line `n`, counted from 1 as Vim counts them, and kept in the buffer.
fn line_number(text: &Rope, n: u32) -> usize {
    (n.max(1) as usize - 1).min(last_row(text))
}

fn line_start(text: &Rope, at: usize) -> usize {
    text.line_start_offset(row(text, at))
}

/// The offset of the line's newline, or the end of the text on the last
/// line, so what lies before it is the line's own characters.
fn line_end(text: &Rope, at: usize) -> usize {
    text.line_end_offset(row(text, at))
}

fn first_non_blank(text: &Rope, row: usize) -> usize {
    let start = text.line_start_offset(row);
    let end = line_end(text, start);
    let mut at = start;
    while at < end && char_at(text, at).is_some_and(|c| c == ' ' || c == '\t') {
        at = next(text, at);
    }
    at
}

/// Steps `times` times, stopping early where a step can go no further.
fn repeat(times: u32, at: usize, step: impl Fn(usize) -> Option<usize>) -> usize {
    let mut at = at;
    for _ in 0..times {
        match step(at) {
            Some(next) if next != at => at = next,
            _ => break,
        }
    }
    at
}

fn char_at(text: &Rope, at: usize) -> Option<char> {
    (at < text.len()).then(|| text.char(at))
}

fn next(text: &Rope, at: usize) -> usize {
    match char_at(text, at) {
        Some(c) => at + c.len_utf8(),
        None => text.len(),
    }
}

fn prev(text: &Rope, at: usize) -> usize {
    if at == 0 {
        0
    } else {
        text.floor_char_boundary(at - 1)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    Blank,
    Punctuation,
    Word,
}

/// Vim's character classes: a word is letters, digits and `_`, and any other
/// run of non-blanks is a word of its own; a WORD is any run of non-blanks.
fn class(text: &Rope, at: usize, word: Word) -> Class {
    match char_at(text, at) {
        None => Class::Blank,
        Some(c) if c.is_whitespace() => Class::Blank,
        Some(_) if word == Word::Big => Class::Word,
        Some(c) if c.is_alphanumeric() || c == '_' => Class::Word,
        Some(_) => Class::Punctuation,
    }
}

/// An empty line, where `w`, `b` and `ge` stop as if it were a word.
fn empty_line(text: &Rope, at: usize) -> bool {
    char_at(text, at) == Some('\n') && (at == 0 || char_at(text, at - 1) == Some('\n'))
}

/// `w`: past the rest of this word, then past blanks, to the next word.
fn next_word_start(text: &Rope, at: usize, word: Word) -> usize {
    let len = text.len();
    let start = class(text, at, word);
    let mut at = next(text, at);
    if start != Class::Blank {
        while at < len && class(text, at, word) == start {
            at = next(text, at);
        }
    }
    while at < len && class(text, at, word) == Class::Blank && !empty_line(text, at) {
        at = next(text, at);
    }
    at
}

/// `e`: one character on, past blanks, then to the last character of the
/// word there. Stays put where no word is left.
fn next_word_end(text: &Rope, at: usize, word: Word) -> usize {
    let len = text.len();
    let mut end = next(text, at);
    while end < len && class(text, end, word) == Class::Blank {
        end = next(text, end);
    }
    if end >= len {
        return at;
    }
    let found = class(text, end, word);
    while next(text, end) < len && class(text, next(text, end), word) == found {
        end = next(text, end);
    }
    end
}

/// `b`: one character back, past blanks, then to the first character of the
/// word there.
fn previous_word_start(text: &Rope, at: usize, word: Word) -> usize {
    let mut at = prev(text, at);
    while class(text, at, word) == Class::Blank {
        if empty_line(text, at) || at == 0 {
            return at;
        }
        at = prev(text, at);
    }
    let found = class(text, at, word);
    while at > 0 && class(text, prev(text, at), word) == found {
        at = prev(text, at);
    }
    at
}

/// `ge`: back past the rest of this word, then past blanks, to the last
/// character of the word before.
fn previous_word_end(text: &Rope, at: usize, word: Word) -> usize {
    let start = class(text, at, word);
    let mut at = at;
    if start != Class::Blank {
        while class(text, at, word) == start {
            if at == 0 {
                return 0;
            }
            at = prev(text, at);
        }
    } else {
        at = prev(text, at);
    }
    while class(text, at, word) == Class::Blank && !empty_line(text, at) {
        if at == 0 {
            return 0;
        }
        at = prev(text, at);
    }
    at
}

/// `f`, `t`, `F` and `T`: the `times`th `target` along the line.
fn find_in_line(text: &Rope, at: usize, find: Find, times: u32) -> Option<usize> {
    let (start, end) = (line_start(text, at), line_end(text, at));
    let forward = matches!(find.kind, FindKind::To | FindKind::Till);
    let mut found = at;
    for _ in 0..times {
        loop {
            if forward {
                found = next(text, found);
                if found >= end {
                    return None;
                }
            } else {
                if found <= start {
                    return None;
                }
                found = prev(text, found);
            }
            if char_at(text, found) == Some(find.target) {
                break;
            }
        }
    }
    Some(match find.kind {
        FindKind::To | FindKind::BackTo => found,
        FindKind::Till => prev(text, found),
        FindKind::BackTill => next(text, found),
    })
}

/// `;` and `,`: `t` and `T` again from beside their target would find that
/// same one, so they start a character further on, as Vim's do.
fn repeat_find(text: &Rope, at: usize, find: Find, times: u32) -> Option<usize> {
    let from = match find.kind {
        FindKind::Till if char_at(text, next(text, at)) == Some(find.target) => next(text, at),
        FindKind::BackTill if at > 0 && char_at(text, prev(text, at)) == Some(find.target) => {
            prev(text, at)
        }
        _ => at,
    };
    find_in_line(text, from, find, times)
}

/// `%`: the first bracket at or after the cursor on its line, and then the
/// one that closes or opens it.
///
/// ponytail: counts every bracket, as Vim does without matchit, so one in a
/// string or comment throws the count; reading them needs the SQL grammar.
fn matching_pair(text: &Rope, at: usize) -> Option<usize> {
    const PAIRS: [(char, char); 3] = [('(', ')'), ('[', ']'), ('{', '}')];
    let end = line_end(text, at);
    let mut on = at;
    let (bracket, open, close) = loop {
        if on >= end {
            return None;
        }
        let c = char_at(text, on)?;
        if let Some(&(open, close)) = PAIRS.iter().find(|(o, c2)| c == *o || c == *c2) {
            break (c, open, close);
        }
        on = next(text, on);
    };
    let forward = bracket == open;
    let mut depth = 0usize;
    let mut at = on;
    loop {
        let c = char_at(text, at)?;
        if c == open {
            depth = if forward {
                depth + 1
            } else {
                depth.checked_sub(1)?
            };
        } else if c == close {
            depth = if forward {
                depth.checked_sub(1)?
            } else {
                depth + 1
            };
        }
        if depth == 0 {
            return Some(at);
        }
        if forward {
            at = next(text, at);
        } else if at == 0 {
            return None;
        } else {
            at = prev(text, at);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Where `keys` lands from the `|` in `marked`, shown as a `|` in what
    /// comes back, so a test reads as the text it moves through.
    fn lands(marked: &str, keys: MotionKeys, count: Option<u32>) -> String {
        let at = marked.find('|').expect("a cursor");
        let text = Rope::from(marked.replacen('|', "", 1).as_str());
        match target(&text, at, keys, count, None) {
            None => "nowhere".into(),
            Some(to) => {
                let mut shown = text.to_string();
                shown.insert(to, '|');
                shown
            }
        }
    }

    const W: MotionKeys = MotionKeys::NextWordStart(Word::Small);
    const B: MotionKeys = MotionKeys::PreviousWordStart(Word::Small);
    const E: MotionKeys = MotionKeys::NextWordEnd(Word::Small);
    const GE: MotionKeys = MotionKeys::PreviousWordEnd(Word::Small);

    #[test]
    fn w_lands_on_the_next_words_first_character() {
        assert_eq!(lands("|select a.id", W, None), "select |a.id");
        assert_eq!(lands("select |a.id", W, None), "select a|.id");
        assert_eq!(lands("select a|.id", W, None), "select a.|id");
        assert_eq!(lands("|select a.id", W, Some(3)), "select a.|id");
        assert_eq!(
            lands("|select a.id", MotionKeys::NextWordStart(Word::Big), None),
            "select |a.id"
        );
        assert_eq!(lands("sel|ect\n  from", W, None), "select\n  |from");
        assert_eq!(lands("sel|ect\n\nfrom", W, None), "select\n|\nfrom");
        assert_eq!(lands("sel|ect", W, None), "select|");
        assert_eq!(lands("выбрать |ид из", W, None), "выбрать ид |из");
    }

    #[test]
    fn b_lands_on_the_first_character_of_the_word_before() {
        assert_eq!(lands("select a.i|d", B, None), "select a.|id");
        assert_eq!(lands("select a.|id", B, None), "select a|.id");
        assert_eq!(lands("select |a.id", B, None), "|select a.id");
        assert_eq!(
            lands(
                "select a.i|d",
                MotionKeys::PreviousWordStart(Word::Big),
                None
            ),
            "select |a.id"
        );
        assert_eq!(lands("select\n\n|from", B, None), "select\n|\nfrom");
        assert_eq!(lands("|select", B, None), "|select");
    }

    #[test]
    fn e_lands_on_the_last_character_of_this_word_or_the_next() {
        assert_eq!(lands("|select a.id", E, None), "selec|t a.id");
        assert_eq!(lands("selec|t a.id", E, None), "select |a.id");
        assert_eq!(lands("select |a.id", E, None), "select a|.id");
        assert_eq!(
            lands("selec|t a.id", MotionKeys::NextWordEnd(Word::Big), None),
            "select a.i|d"
        );
        assert_eq!(lands("selec|t\n\n  from", E, None), "select\n\n  fro|m");
        assert_eq!(lands("selec|t  ", E, None), "selec|t  ");
    }

    #[test]
    fn ge_lands_on_the_last_character_of_the_word_before() {
        assert_eq!(lands("select a.i|d", GE, None), "select a|.id");
        assert_eq!(lands("select |a.id", GE, None), "selec|t a.id");
        assert_eq!(
            lands("select a.i|d", MotionKeys::PreviousWordEnd(Word::Big), None),
            "selec|t a.id"
        );
    }

    #[test]
    fn h_and_l_stay_on_their_line() {
        assert_eq!(lands("ab\n|cd", MotionKeys::Left, None), "ab\n|cd");
        assert_eq!(lands("ab\nc|d", MotionKeys::Left, Some(9)), "ab\n|cd");
        assert_eq!(lands("a|b\ncd", MotionKeys::Right, Some(9)), "ab|\ncd");
    }

    #[test]
    fn line_motions_find_the_ends_and_the_first_non_blank() {
        assert_eq!(lands("  se|lect", MotionKeys::LineStart, None), "|  select");
        assert_eq!(
            lands("  se|lect", MotionKeys::FirstNonBlank, None),
            "  |select"
        );
        assert_eq!(lands("|ab\ncd", MotionKeys::LineEnd, None), "a|b\ncd");
        assert_eq!(lands("|ab\ncd", MotionKeys::LineEnd, Some(2)), "ab\nc|d");
        assert_eq!(lands("|\ncd", MotionKeys::LineEnd, None), "|\ncd");
        assert_eq!(
            lands("a\n  b\n|c", MotionKeys::BufferStart, Some(2)),
            "a\n  |b\nc"
        );
        assert_eq!(
            lands("|a\nb\n  c", MotionKeys::BufferEnd, None),
            "a\nb\n  |c"
        );
    }

    #[test]
    fn find_and_till_stay_on_the_line() {
        let find = |kind, target| MotionKeys::Find(Find { kind, target });
        assert_eq!(lands("|f(a, b)", find(FindKind::To, ','), None), "f(a|, b)");
        assert_eq!(
            lands("|f(a, b)", find(FindKind::Till, ','), None),
            "f(|a, b)"
        );
        assert_eq!(
            lands("f(a, b|)", find(FindKind::BackTo, '('), None),
            "f|(a, b)"
        );
        assert_eq!(
            lands("f(a, b|)", find(FindKind::BackTill, '('), None),
            "f(|a, b)"
        );
        assert_eq!(lands("|a,b,c", find(FindKind::To, ','), Some(2)), "a,b|,c");
        assert_eq!(lands("|ab\n,", find(FindKind::To, ','), None), "nowhere");
    }

    #[test]
    fn a_repeated_till_moves_past_the_target_it_stopped_beside() {
        let text = Rope::from("a,b,c");
        let till = Find {
            kind: FindKind::Till,
            target: ',',
        };
        assert_eq!(
            target(&text, 0, MotionKeys::RepeatFind, None, Some(till)),
            Some(2)
        );
        assert_eq!(target(&text, 0, MotionKeys::RepeatFind, None, None), None);
    }

    #[test]
    fn percent_jumps_to_the_matching_bracket() {
        let pair = MotionKeys::MatchingPair;
        assert_eq!(lands("|count(f(x))", pair, None), "count(f(x)|)");
        assert_eq!(lands("count(f(x)|)", pair, None), "count|(f(x))");
        assert_eq!(lands("|abc", pair, None), "nowhere");
        assert_eq!(lands("|a\nb\nc\nd", pair, Some(50)), "a\n|b\nc\nd");
    }

    #[test]
    fn vertical_keeps_the_column_where_the_line_has_it() {
        let text = Rope::from("abcd\nx\nabcd\n\nz");
        assert_eq!(vertical(&text, 3, 1, 3), Some(5));
        assert_eq!(vertical(&text, 5, 1, 3), Some(10));
        assert_eq!(vertical(&text, 10, -9, 3), Some(3));
        assert_eq!(vertical(&text, 10, 1, 3), Some(12));
        assert_eq!(vertical(&text, 3, -1, 3), None);
    }

    #[test]
    fn a_normal_cursor_never_sits_on_a_lines_end() {
        let text = Rope::from("ab\n\ncd");
        assert_eq!(normal(&text, 2), 1);
        assert_eq!(normal(&text, 3), 3);
        assert_eq!(normal(&text, 6), 5);
    }

    #[test]
    fn an_operator_covers_what_its_motion_reaches() {
        let text = Rope::from("ab cd\nef");
        assert_eq!(covered(&text, 0, 3, Reach::Exclusive), 0..3);
        assert_eq!(covered(&text, 0, 1, Reach::Inclusive), 0..2);
        assert_eq!(covered(&text, 4, 0, Reach::Inclusive), 0..5);
        assert_eq!(covered(&text, 1, 7, Reach::Linewise), 0..8);
        assert_eq!(covered(&Rope::from("a\n\nb"), 2, 2, Reach::Inclusive), 2..2);
    }

    #[test]
    fn dw_stops_at_the_end_of_the_line_its_last_word_is_on() {
        let text = Rope::from("ab cd\n  ef");
        assert_eq!(word_starts_in_line(&text, 0, Word::Small, 1), 3);
        assert_eq!(word_starts_in_line(&text, 3, Word::Small, 1), 5);
        assert_eq!(word_starts_in_line(&text, 0, Word::Small, 3), 10);
    }

    #[test]
    fn cw_changes_to_the_end_of_the_word_it_is_on() {
        let text = Rope::from("ab cd ef");
        assert_eq!(change_word_end(&text, 0, Word::Small, 1), Some(1));
        assert_eq!(change_word_end(&text, 1, Word::Small, 1), Some(1));
        assert_eq!(change_word_end(&text, 0, Word::Small, 2), Some(4));
        assert_eq!(change_word_end(&text, 2, Word::Small, 1), None);
    }
}
