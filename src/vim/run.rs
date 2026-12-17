use std::ops::Range;

use gpui::{Action, ClipboardItem, Context, Window};
use gpui_component::input::{self, Rope, RopeExt};

use super::{
    Memory, Mode,
    grammar::{
        Command, Count, History, HistoryKeys, ModeChange, Modifier, Motion, MotionKeys, Operate,
        Operator, Paste, PasteKeys, Target, TextObject, TextObjectKeys, Visual, VisualSelection,
    },
    motion::{self, Reach},
};
use crate::{session::QueryTab, workspace::Workspace};

/// A command, or one of `Command`'s variants, carried out on the buffer.
pub(super) trait Run {
    fn run(self, tab: &mut QueryTab, window: &mut Window, cx: &mut Context<Workspace>);
}

impl Run for Command {
    fn run(self, tab: &mut QueryTab, window: &mut Window, cx: &mut Context<Workspace>) {
        match self {
            Command::Motion(motion) => motion.run(tab, window, cx),
            Command::ModeChange(change) => change.run(tab, window, cx),
            Command::Paste(paste) => paste.run(tab, window, cx),
            Command::History(history) => history.run(tab, window, cx),
            Command::Operate(operate) => operate.run(tab, window, cx),
        }
    }
}

impl Run for Operate {
    fn run(self, tab: &mut QueryTab, window: &mut Window, cx: &mut Context<Workspace>) {
        let memory = &mut tab.vim_memory;
        let at = tab.editor.read(cx).cursor();
        let covered = self.covers(tab.editor.read(cx).text(), at, memory);
        if let Some(range) = covered {
            self.operator.apply(range, tab, window, cx);
        }
    }
}

/// Moves the cursor.
impl Run for Motion {
    fn run(self, tab: &mut QueryTab, _: &mut Window, cx: &mut Context<Workspace>) {
        let memory = &mut tab.vim_memory;
        tab.editor.update(cx, |editor, cx| {
            let to = {
                let text = editor.text();
                self.land(text, editor.cursor(), memory)
                    .map(|to| motion::normal(text, to))
            };
            if let Some(to) = to {
                editor.set_selected_range(to..to, cx);
            }
        });
    }
}

/// Visual keeps its own ends, since the editor's selection always has its
/// caret at the end: `vb` would otherwise grow the selection from its far
/// side.
///
/// ponytail: the editor's caret, drawn at the selection's end, is there
/// too when the head is at its start, and the view follows it; the editor
/// has no way to reverse a selection from outside.
impl Run for Visual {
    fn run(self, tab: &mut QueryTab, window: &mut Window, cx: &mut Context<Workspace>) {
        let Mode::Visual { anchor, head } = tab.vim else {
            return;
        };
        let memory = &mut tab.vim_memory;
        let (anchor, head) = {
            let text = tab.editor.read(cx).text();
            match self {
                Visual::Operate(operator) => {
                    let range = motion::selection(text, anchor, head);
                    return operator.apply(range, tab, window, cx);
                }
                Visual::Select(VisualSelection::Motion(motion)) => {
                    match motion.land(text, head, memory) {
                        None => return,
                        Some(to) => (anchor, motion::normal(text, to)),
                    }
                }
                Visual::Select(VisualSelection::TextObject(object)) => {
                    let range = object.covers(text, head, 1);
                    if range.is_empty() {
                        return;
                    }
                    (range.start, motion::last_char(text, range.end))
                }
            }
        };
        tab.vim = Mode::Visual { anchor, head };
        show_selection(tab, cx);
    }
}

/// Paints Visual's selection, both ends taken in, as the editor's.
pub(super) fn show_selection(tab: &QueryTab, cx: &mut Context<Workspace>) {
    let Mode::Visual { anchor, head } = tab.vim else {
        return;
    };
    tab.editor.update(cx, |editor, cx| {
        let range = motion::selection(editor.text(), anchor, head);
        editor.set_selected_range(range, cx);
    });
    cx.notify();
}

impl Run for Paste {
    fn run(self, _: &mut QueryTab, window: &mut Window, cx: &mut Context<Workspace>) {
        match self.keys {
            // ponytail: pastes at the cursor, Vim's `P`, rather than after it,
            // and a yanked line lands mid-line rather than on the line below;
            // the editor's Paste knows nothing of either.
            PasteKeys::After => dispatch(&input::Paste, times(self.count), window, cx),
        }
    }
}

impl Run for History {
    fn run(self, _: &mut QueryTab, window: &mut Window, cx: &mut Context<Workspace>) {
        match self.keys {
            HistoryKeys::Undo => dispatch(&input::Undo, times(self.count), window, cx),
            HistoryKeys::Redo => dispatch(&input::Redo, times(self.count), window, cx),
        }
    }
}

/// Leaves Normal.
impl Run for ModeChange {
    fn run(self, tab: &mut QueryTab, _: &mut Window, cx: &mut Context<Workspace>) {
        match self {
            ModeChange::Insert => tab.vim = Mode::Insert,
            ModeChange::Visual => {
                let at = tab.editor.read(cx).cursor();
                tab.vim = Mode::Visual {
                    anchor: at,
                    head: at,
                };
                show_selection(tab, cx);
            }
        }
        cx.notify();
    }
}

impl Motion {
    /// Where the motion lands from `at`, keeping what `j`, `k`, `;` and `,`
    /// read next time.
    fn land(self, text: &Rope, at: usize, memory: &mut Memory) -> Option<usize> {
        let count = self.count.map(|Count(n)| n);
        let rows = i64::from(count.unwrap_or(1));
        let (to, column) = match self.keys {
            MotionKeys::Up | MotionKeys::Down => {
                // The column `j` and `k` aimed for, unless the cursor has been
                // moved since they left it.
                let column = match memory.column {
                    Some((left_at, column)) if left_at == at => column,
                    _ => motion::column(text, at),
                };
                let rows = if self.keys == MotionKeys::Up {
                    -rows
                } else {
                    rows
                };
                (motion::vertical(text, at, rows, column), Some(column))
            }
            keys => {
                if let MotionKeys::Find(find) = keys {
                    memory.find = Some(find);
                }
                let to = motion::target(text, at, keys, count, memory.find);
                // After `$`, `j` and `k` keep to the ends of lines.
                (to, (keys == MotionKeys::LineEnd).then_some(usize::MAX))
            }
        };
        memory.column = to.zip(column);
        to
    }
}

impl Operate {
    /// What the operator acts on from the cursor at `at`, or None where its
    /// motion cannot go.
    fn covers(self, text: &Rope, at: usize, memory: &mut Memory) -> Option<Range<usize>> {
        match self.target {
            Target::Motion(target) => {
                // Both counts multiply, `2d3w` taking six words; None where
                // neither was typed, which `G` reads as the last line.
                let count = match (self.count, target.count) {
                    (None, None) => None,
                    (a, b) => Some(Count(count(a).saturating_mul(count(b)))),
                };
                let times = count.map_or(1, |Count(n)| n);
                match (self.operator, target.keys) {
                    (Operator::Change, MotionKeys::NextWordStart(word)) => {
                        match motion::change_word_end(text, at, word, times) {
                            Some(end) => Some(motion::covered(text, at, end, Reach::Inclusive)),
                            None => Some(at..motion::word_starts_in_line(text, at, word, times)),
                        }
                    }
                    (_, MotionKeys::NextWordStart(word)) => {
                        Some(at..motion::word_starts_in_line(text, at, word, times))
                    }
                    (_, keys) => {
                        let to = Motion { count, keys }.land(text, at, memory)?;
                        Some(motion::covered(text, at, to, keys.reach(memory.find)))
                    }
                }
            }
            Target::TextObject(object) => Some(object.covers(text, at, count(self.count))),
            Target::Line => {
                let row = motion::row(text, at);
                let rows = (count(self.count) as usize).min(text.lines_len());
                Some(motion::lines(text, row..row + rows))
            }
        }
    }
}

impl TextObject {
    /// The object around `at`, `count` times over on top of its own count.
    fn covers(self, text: &Rope, at: usize, count: u32) -> Range<usize> {
        let row = motion::row(text, at);
        let count = count.saturating_mul(self::count(self.count));
        match (self.modifier, self.keys) {
            (Modifier::Around, TextObjectKeys::Paragraph) => around_paragraph(text, row, count),
            (Modifier::Inner, TextObjectKeys::Paragraph) => inner_paragraph(text, row, count),
        }
    }
}

impl Operator {
    /// Acts on `range` and leaves the mode the operator leaves. What it
    /// takes goes on the clipboard, as Vim's unnamed register would have it.
    ///
    /// ponytail: deleting a range and the text typed after `c` are two steps
    /// of undo where Vim's are one; the editor keeps its undo grouping to
    /// itself.
    fn apply(
        self,
        range: Range<usize>,
        tab: &mut QueryTab,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) {
        tab.vim = tab.editor.update(cx, |editor, cx| {
            let taken = editor.text().slice(range.clone()).to_string();
            let edits = self != Operator::Yank;
            if edits && !editor.is_editable() {
                return Mode::Normal;
            }
            if !taken.is_empty() {
                cx.write_to_clipboard(ClipboardItem::new_string(taken));
            }
            if edits && !range.is_empty() {
                editor.set_selected_range(range.clone(), cx);
                editor.replace("", window, cx);
            }
            if self == Operator::Change {
                editor.set_selected_range(range.start..range.start, cx);
                return Mode::Insert;
            }
            let at = motion::normal(editor.text(), range.start);
            editor.set_selected_range(at..at, cx);
            Mode::Normal
        });
        cx.notify();
    }
}

fn count(count: Option<Count>) -> u32 {
    count.map_or(1, |Count(n)| n)
}

/// The most times a command that dispatches an action repeats.
///
/// ponytail: capped, since each time is one dispatched action and `9999u`
/// would hang the window; undo and paste done on the text itself lift it.
const MOST: u32 = 9999;

fn times(count: Option<Count>) -> u32 {
    self::count(count).min(MOST)
}

fn dispatch(action: &dyn Action, times: u32, window: &mut Window, cx: &mut Context<Workspace>) {
    for _ in 0..times {
        window.dispatch_action(action.boxed_clone(), cx);
    }
}

fn inner_paragraph(text: &Rope, row: usize, count: u32) -> Range<usize> {
    motion::lines(text, paragraph_rows(text, row, count))
}

/// Vim's `ap`: twice the paragraphs of `ip`, so a paragraph brings the blank
/// lines after it, and a blank line the paragraph after it.
///
/// ponytail: Vim's last paragraph, with no blank lines after it, takes the
/// ones before it instead; here it takes none, leaving them behind.
fn around_paragraph(text: &Rope, row: usize, count: u32) -> Range<usize> {
    inner_paragraph(text, row, count.saturating_mul(2))
}

/// The rows of the paragraph around `row` and the `count - 1` after it,
/// where, as in Vim's `ip`, a run of blank lines counts as a paragraph too.
fn paragraph_rows(text: &Rope, row: usize, count: u32) -> Range<usize> {
    let mut first = row;
    while first > 0 && blank(text, first - 1) == blank(text, row) {
        first -= 1;
    }
    let mut next = row;
    for _ in 0..count {
        if next == text.lines_len() {
            break;
        }
        let run = blank(text, next);
        while next < text.lines_len() && blank(text, next) == run {
            next += 1;
        }
    }
    first..next
}

fn blank(text: &Rope, row: usize) -> bool {
    text.slice_line(row).chars().all(char::is_whitespace)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vim::grammar::{Command, Parse, parse};

    #[test]
    fn inner_paragraph_is_a_run_of_whole_lines() {
        let text = Rope::from("a\nb\n\nc\n");
        assert_eq!(inner_paragraph(&text, 1, 1), 0..4);
        assert_eq!(inner_paragraph(&text, 2, 1), 4..5);
        assert_eq!(inner_paragraph(&text, 0, 2), 0..5);
    }

    #[test]
    fn around_paragraph_takes_the_blank_lines_after() {
        let text = Rope::from("a\n\nb\nc");
        assert_eq!(around_paragraph(&text, 0, 1), 0..3);
        assert_eq!(around_paragraph(&text, 1, 1), 2..6);
        assert_eq!(around_paragraph(&text, 2, 1), 3..6);
    }

    /// What the operator command `keys` takes from the `|` in `marked`.
    fn takes(marked: &str, keys: &str) -> String {
        let at = marked.find('|').expect("a cursor");
        let text = Rope::from(marked.replacen('|', "", 1).as_str());
        let Parse::Complete(Command::Operate(operate)) = parse(keys) else {
            panic!("{keys} is not an operator command");
        };
        match operate.covers(&text, at, &mut Memory::default()) {
            None => "nothing".into(),
            Some(range) => text.slice(range).to_string(),
        }
    }

    #[test]
    fn an_operator_takes_what_vim_takes() {
        assert_eq!(takes("|select a.id", "dw"), "select ");
        assert_eq!(takes("|select a.id", "de"), "select");
        assert_eq!(takes("|select a.id", "cw"), "select");
        assert_eq!(takes("|select a.id", "dW"), "select ");
        assert_eq!(takes("select |a.id", "dW"), "a.id");
        assert_eq!(takes("select |a.id\nfrom", "dw"), "a");
        assert_eq!(takes("select a.|id\nfrom", "dw"), "id");
        assert_eq!(takes("select a.id|", "db"), "id");
        assert_eq!(takes("|select a.id", "d$"), "select a.id");
        assert_eq!(takes("|f(a, b)", "dt,"), "f(a");
        assert_eq!(takes("|f(a, b)", "df,"), "f(a,");
        assert_eq!(takes("|count(f(x))", "d%"), "count(f(x))");
        assert_eq!(takes("a\n|b\nc", "dj"), "b\nc");
        assert_eq!(takes("a\n|b\nc", "dk"), "a\nb\n");
        assert_eq!(takes("a\nb\n|c", "dj"), "nothing");
        assert_eq!(takes("|a\nb\nc", "2dd"), "a\nb\n");
        assert_eq!(takes("|a\nb\nc", "2d2w"), "a\nb\nc");
        assert_eq!(takes("a|b", "x"), "b");
        assert_eq!(takes("|\nb", "x"), "");
    }
}
