// Normal mode's command language, one type per rule:
//
//   count       := {digits}
//   modifier    := a | i
//   motion      := [<count>] (<motion-keys> | <find-keys> <char>)
//   text-object := [<count>] <modifier> <text-object-keys>
//   mode-change := i | v
//   shorthand   := x | X | D | C | s | S | Y
//   paste       := [<count>] <paste-keys>
//   history     := [<count>] (u | <ctrl-r>)
//   command     := <motion>
//                | <mode-change>
//                | [<count>] <shorthand>
//                | <paste>
//                | <history>
//                | [<count>] <operator> <motion>
//                | [<count>] <operator> <text-object>
//                | [<count>] <operator> <operator>
//
// Visual mode's, parsed one step at a time while the mode lasts:
//
//   visual-selection := <motion> | <text-object>
//   visual           := <visual-selection> | <operator>
//
// so a whole Visual command is  v {<visual-selection>} <operator>
// https://www.jameswhanlon.com/vim-command-composition.html

/// `ctrl-r` as it reaches the parser: its ASCII control character, as a
/// terminal would send it to Vim.
pub(super) const CTRL_R: char = '\u{12}';

/// `{digits}`: how many times.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Count(pub(super) u32);

/// What a command does to what it acts on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Operator {
    /// `d`
    Delete,
    /// `y`
    Yank,
    /// `c`
    Change,
}

impl Operator {
    fn from_key(key: char) -> Option<Self> {
        match key {
            'd' => Some(Self::Delete),
            'y' => Some(Self::Yank),
            'c' => Some(Self::Change),
            _ => None,
        }
    }
}

/// How much of a text object to take.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Modifier {
    /// `a`: the object and what surrounds it.
    Around,
    /// `i`: the object alone.
    Inner,
}

impl Modifier {
    fn from_key(key: char) -> Option<Self> {
        match key {
            'a' => Some(Self::Around),
            'i' => Some(Self::Inner),
            _ => None,
        }
    }
}

/// Vim's two kinds of word.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Word {
    /// `w`: letters, digits and `_`, or a run of other non-blanks.
    Small,
    /// `W`: any run of non-blanks.
    Big,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MotionKeys {
    /// `h`
    Left,
    /// `l`
    Right,
    /// `k`
    Up,
    /// `j`
    Down,
    /// `w` and `W`
    NextWordStart(Word),
    /// `b` and `B`
    PreviousWordStart(Word),
    /// `e` and `E`
    NextWordEnd(Word),
    /// `ge` and `gE`
    PreviousWordEnd(Word),
    /// `0`
    LineStart,
    /// `^`
    FirstNonBlank,
    /// `$`
    LineEnd,
    /// `gg`
    BufferStart,
    /// `G`
    BufferEnd,
    /// `f`, `t`, `F` and `T`, with the character to find.
    Find(Find),
    /// `;`
    RepeatFind,
    /// `,`
    RepeatFindReversed,
    /// `%`
    MatchingPair,
}

/// Every motion of fixed keys by its keys. A table rather than one key per
/// variant, since `gg` is two.
const MOTIONS: [(&str, MotionKeys); 20] = [
    ("h", MotionKeys::Left),
    ("l", MotionKeys::Right),
    ("k", MotionKeys::Up),
    ("j", MotionKeys::Down),
    ("w", MotionKeys::NextWordStart(Word::Small)),
    ("W", MotionKeys::NextWordStart(Word::Big)),
    ("b", MotionKeys::PreviousWordStart(Word::Small)),
    ("B", MotionKeys::PreviousWordStart(Word::Big)),
    ("e", MotionKeys::NextWordEnd(Word::Small)),
    ("E", MotionKeys::NextWordEnd(Word::Big)),
    ("ge", MotionKeys::PreviousWordEnd(Word::Small)),
    ("gE", MotionKeys::PreviousWordEnd(Word::Big)),
    ("0", MotionKeys::LineStart),
    ("^", MotionKeys::FirstNonBlank),
    ("$", MotionKeys::LineEnd),
    ("gg", MotionKeys::BufferStart),
    ("G", MotionKeys::BufferEnd),
    (";", MotionKeys::RepeatFind),
    (",", MotionKeys::RepeatFindReversed),
    ("%", MotionKeys::MatchingPair),
];

/// Which way along the line a find looks, and whether it lands on what it
/// finds or beside it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FindKind {
    /// `f`
    To,
    /// `t`
    Till,
    /// `F`
    BackTo,
    /// `T`
    BackTill,
}

impl FindKind {
    fn from_key(key: char) -> Option<Self> {
        match key {
            'f' => Some(Self::To),
            't' => Some(Self::Till),
            'F' => Some(Self::BackTo),
            'T' => Some(Self::BackTill),
            _ => None,
        }
    }
}

/// `<find-keys> <char>`
///
/// ponytail: the character is the key's, as every key in Normal is, so on a
/// layout that is not ASCII `f` finds the letter the command layout has
/// there; finding the typed one needs the keystroke's character kept apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Find {
    pub(super) kind: FindKind,
    pub(super) target: char,
}

/// Which mode Normal leaves for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ModeChange {
    /// `i`
    Insert,
    /// `v`
    Visual,
}

impl ModeChange {
    fn from_key(key: char) -> Option<Self> {
        match key {
            'i' => Some(Self::Insert),
            'v' => Some(Self::Visual),
            _ => None,
        }
    }
}

/// One key standing for an operator and its target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shorthand {
    /// `x`: `dl`
    DeleteRight,
    /// `X`: `dh`
    DeleteLeft,
    /// `D`: `d$`
    DeleteToLineEnd,
    /// `C`: `c$`
    ChangeToLineEnd,
    /// `s`: `cl`
    ChangeRight,
    /// `S`: `cc`
    ChangeLine,
    /// `Y`: `y$`, as Neovim has it, rather than Vim's `yy`.
    YankToLineEnd,
}

impl Shorthand {
    fn from_key(key: char) -> Option<Self> {
        match key {
            'x' => Some(Self::DeleteRight),
            'X' => Some(Self::DeleteLeft),
            'D' => Some(Self::DeleteToLineEnd),
            'C' => Some(Self::ChangeToLineEnd),
            's' => Some(Self::ChangeRight),
            'S' => Some(Self::ChangeLine),
            'Y' => Some(Self::YankToLineEnd),
            _ => None,
        }
    }

    /// The `<operator> <target>` it stands for.
    fn expand(self) -> (Operator, Target) {
        let motion = |keys| Target::Motion(Motion { count: None, keys });
        match self {
            Self::DeleteRight => (Operator::Delete, motion(MotionKeys::Right)),
            Self::DeleteLeft => (Operator::Delete, motion(MotionKeys::Left)),
            Self::DeleteToLineEnd => (Operator::Delete, motion(MotionKeys::LineEnd)),
            Self::ChangeToLineEnd => (Operator::Change, motion(MotionKeys::LineEnd)),
            Self::ChangeRight => (Operator::Change, motion(MotionKeys::Right)),
            Self::ChangeLine => (Operator::Change, Target::Line),
            Self::YankToLineEnd => (Operator::Yank, motion(MotionKeys::LineEnd)),
        }
    }
}

/// Puts back what was last cut or yanked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PasteKeys {
    /// `p`
    After,
}

impl PasteKeys {
    fn from_key(key: char) -> Option<Self> {
        match key {
            'p' => Some(Self::After),
            _ => None,
        }
    }
}

/// `[<count>] <paste-keys>`
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Paste {
    pub(super) count: Option<Count>,
    pub(super) keys: PasteKeys,
}

/// Steps through the buffer's undo history.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum HistoryKeys {
    /// `u`
    Undo,
    /// `ctrl-r`
    Redo,
}

impl HistoryKeys {
    fn from_key(key: char) -> Option<Self> {
        match key {
            'u' => Some(Self::Undo),
            CTRL_R => Some(Self::Redo),
            _ => None,
        }
    }
}

/// `[<count>] (u | <ctrl-r>)`
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct History {
    pub(super) count: Option<Count>,
    pub(super) keys: HistoryKeys,
}

/// `[<count>] <motion-keys>`
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Motion {
    pub(super) count: Option<Count>,
    pub(super) keys: MotionKeys,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TextObjectKeys {
    /// `p`
    Paragraph,
}

impl TextObjectKeys {
    fn from_key(key: char) -> Option<Self> {
        match key {
            'p' => Some(Self::Paragraph),
            _ => None,
        }
    }
}

/// `[<count>] <modifier> <text-object-keys>`
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct TextObject {
    pub(super) count: Option<Count>,
    pub(super) modifier: Modifier,
    pub(super) keys: TextObjectKeys,
}

/// What an operator acts on: the alternatives after `<operator>`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Target {
    /// `<motion>`
    Motion(Motion),
    /// `<text-object>`
    TextObject(TextObject),
    /// `<operator>` again, the same one: the line.
    Line,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Operate {
    pub(super) count: Option<Count>,
    pub(super) operator: Operator,
    pub(super) target: Target,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Command {
    /// `<motion>`
    Motion(Motion),
    /// `<mode-change>`
    ModeChange(ModeChange),
    /// `<paste>`
    Paste(Paste),
    /// `<history>`
    History(History),
    /// `[<count>] <operator> <motion | text-object | operator>`
    Operate(Operate),
}

/// `<motion> | <text-object>`: grows the selection, and Visual stays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum VisualSelection {
    Motion(Motion),
    TextObject(TextObject),
}

/// What Visual mode parses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Visual {
    /// `<visual-selection>`
    Select(VisualSelection),
    /// `<operator>`: acts on the selection and ends Visual.
    Operate(Operator),
}

/// What the keys typed so far amount to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Parse<C> {
    /// A whole command, to run.
    Complete(C),
    /// Valid so far, waiting for more keys.
    More,
    /// Can never become a command, so the keys are dropped.
    Invalid,
}

/// Why a rule did not match: it needs more keys, or no more keys can help.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stop {
    Pending,
    Invalid,
}

/// `count := {digits}`.
/// A count never starts with `0`, which is the line-start motion.
fn count(keys: &str) -> (Option<Count>, &str) {
    if keys.starts_with('0') {
        return (None, keys);
    }
    let rest = keys.trim_start_matches(|c: char| c.is_ascii_digit());
    let digits = &keys[..keys.len() - rest.len()];
    match digits.parse() {
        Ok(n) => (Some(Count(n)), rest),
        Err(_) => (None, keys),
    }
}

/// A rule of one key, which `from_key` names.
fn one<T>(keys: &str, from_key: fn(char) -> Option<T>) -> Result<(T, &str), Stop> {
    let mut chars = keys.chars();
    let key = chars.next().ok_or(Stop::Pending)?;
    let found = from_key(key).ok_or(Stop::Invalid)?;
    Ok((found, chars.as_str()))
}

/// `motion := [<count>] <motion-keys>`
fn motion(keys: &str) -> Result<(Motion, &str), Stop> {
    let (count, rest) = count(keys);
    // <find-keys> <char>: any character at all follows, so no table holds it.
    let mut chars = rest.chars();
    if let Some(kind) = chars.next().and_then(FindKind::from_key) {
        let target = chars.next().ok_or(Stop::Pending)?;
        let keys = MotionKeys::Find(Find { kind, target });
        return Ok((Motion { count, keys }, chars.as_str()));
    }
    for (motion_keys, found) in MOTIONS {
        if let Some(rest) = rest.strip_prefix(motion_keys) {
            return Ok((Motion { count, keys: found }, rest));
        }
    }
    // What was typed is the start of some motion's keys, such as `g` of `gg`.
    if MOTIONS.iter().any(|(keys, _)| keys.starts_with(rest)) {
        Err(Stop::Pending)
    } else {
        Err(Stop::Invalid)
    }
}

/// `text-object := [<count>] <modifier> <text-object-keys>`
fn text_object(keys: &str) -> Result<(TextObject, &str), Stop> {
    let (count, rest) = count(keys);
    let (modifier, rest) = one(rest, Modifier::from_key)?;
    let (object_keys, rest) = one(rest, TextObjectKeys::from_key)?;
    Ok((
        TextObject {
            count,
            modifier,
            keys: object_keys,
        },
        rest,
    ))
}

/// The grammar's `|` when no alternative matched: wait for more keys if any of
/// them still could.
fn none_matched<const N: usize>(stops: [Stop; N]) -> Stop {
    if stops.contains(&Stop::Pending) {
        Stop::Pending
    } else {
        Stop::Invalid
    }
}

/// `command`, each alternative tried in turn: the first to match returns, so
/// the ones after it are never read.
fn command(keys: &str) -> Result<(Command, &str), Stop> {
    // <motion>
    let not_motion = match motion(keys) {
        Ok((motion, rest)) => return Ok((Command::Motion(motion), rest)),
        Err(stop) => stop,
    };

    // | <mode-change>
    let not_mode_change = match one(keys, ModeChange::from_key) {
        Ok((change, rest)) => return Ok((Command::ModeChange(change), rest)),
        Err(stop) => stop,
    };

    // Every alternative left starts with `[<count>]`.
    let (count, rest) = count(keys);

    // | [<count>] <shorthand>
    let not_shorthand = match one(rest, Shorthand::from_key) {
        Ok((shorthand, rest)) => {
            let (operator, target) = shorthand.expand();
            return Ok((
                Command::Operate(Operate {
                    count,
                    operator,
                    target,
                }),
                rest,
            ));
        }
        Err(stop) => stop,
    };

    // | <paste>
    let not_paste = match one(rest, PasteKeys::from_key) {
        Ok((keys, rest)) => return Ok((Command::Paste(Paste { count, keys }), rest)),
        Err(stop) => stop,
    };

    // | <history>
    let not_history = match one(rest, HistoryKeys::from_key) {
        Ok((keys, rest)) => return Ok((Command::History(History { count, keys }), rest)),
        Err(stop) => stop,
    };

    // | [<count>] <operator> (<motion> | <text-object> | <operator>)
    let (first, rest) = match one(rest, Operator::from_key) {
        Ok(found) => found,
        Err(not_operator) => {
            return Err(none_matched([
                not_motion,
                not_mode_change,
                not_shorthand,
                not_paste,
                not_history,
                not_operator,
            ]));
        }
    };
    let operate = |target| {
        Command::Operate(Operate {
            count,
            operator: first,
            target,
        })
    };
    let not_motion = match motion(rest) {
        Ok((motion, rest)) => return Ok((operate(Target::Motion(motion)), rest)),
        Err(stop) => stop,
    };
    let not_object = match text_object(rest) {
        Ok((object, rest)) => return Ok((operate(Target::TextObject(object)), rest)),
        Err(stop) => stop,
    };
    // The second operator must be the first again.
    match one(rest, Operator::from_key) {
        Ok((second, rest)) if second == first => Ok((operate(Target::Line), rest)),
        Ok(_) => Err(none_matched([not_motion, not_object])),
        Err(not_operator) => Err(none_matched([not_motion, not_object, not_operator])),
    }
}

/// `visual-selection := <motion> | <text-object>`
fn visual_selection(keys: &str) -> Result<(VisualSelection, &str), Stop> {
    let not_motion = match motion(keys) {
        Ok((motion, rest)) => return Ok((VisualSelection::Motion(motion), rest)),
        Err(stop) => stop,
    };
    match text_object(keys) {
        Ok((object, rest)) => Ok((VisualSelection::TextObject(object), rest)),
        Err(not_object) => Err(none_matched([not_motion, not_object])),
    }
}

/// `visual := <visual-selection> | <operator>`
fn visual(keys: &str) -> Result<(Visual, &str), Stop> {
    let not_selection = match visual_selection(keys) {
        Ok((selection, rest)) => return Ok((Visual::Select(selection), rest)),
        Err(stop) => stop,
    };
    match one(keys, Operator::from_key) {
        Ok((operator, rest)) => Ok((Visual::Operate(operator), rest)),
        Err(not_operator) => Err(none_matched([not_selection, not_operator])),
    }
}

/// A rule's match, with no keys left over.
fn whole<C>(matched: Result<(C, &str), Stop>) -> Parse<C> {
    match matched {
        Ok((command, "")) => Parse::Complete(command),
        Ok(_) | Err(Stop::Invalid) => Parse::Invalid,
        Err(Stop::Pending) => Parse::More,
    }
}

/// `command`, with no keys left over.
pub(super) fn parse(keys: &str) -> Parse<Command> {
    whole(command(keys))
}

/// `visual`, with no keys left over.
pub(super) fn parse_visual(keys: &str) -> Parse<Visual> {
    whole(visual(keys))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn motion(count: Option<u32>, keys: MotionKeys) -> Motion {
        Motion {
            count: count.map(Count),
            keys,
        }
    }

    #[test]
    fn every_command_a_key_starts_parses_without_panicking() {
        // Every printable ASCII key and the pairs they start, so a variant
        // added to the grammar but not to the parser is found here and not
        // by a keystroke in the app.
        for first in ' '..='~' {
            let _ = parse(&first.to_string());
            let _ = parse_visual(&first.to_string());
            for second in ' '..='~' {
                let _ = parse(&format!("{first}{second}"));
                let _ = parse_visual(&format!("{first}{second}"));
            }
        }
    }

    #[test]
    fn a_command_is_whole_waiting_or_dropped() {
        assert_eq!(
            parse("3j"),
            Parse::Complete(Command::Motion(motion(Some(3), MotionKeys::Down)))
        );
        assert_eq!(
            parse("0"),
            Parse::Complete(Command::Motion(motion(None, MotionKeys::LineStart)))
        );
        assert_eq!(
            parse("i"),
            Parse::Complete(Command::ModeChange(ModeChange::Insert))
        );
        assert_eq!(
            parse("2dd"),
            Parse::Complete(Command::Operate(Operate {
                count: Some(Count(2)),
                operator: Operator::Delete,
                target: Target::Line,
            }))
        );
        assert_eq!(
            parse("x"),
            Parse::Complete(Command::Operate(Operate {
                count: None,
                operator: Operator::Delete,
                target: Target::Motion(motion(None, MotionKeys::Right)),
            }))
        );
        assert_eq!(
            parse("u"),
            Parse::Complete(Command::History(History {
                count: None,
                keys: HistoryKeys::Undo,
            }))
        );
        assert_eq!(
            parse(&format!("2{CTRL_R}")),
            Parse::Complete(Command::History(History {
                count: Some(Count(2)),
                keys: HistoryKeys::Redo,
            }))
        );
        assert_eq!(
            parse("2dt,"),
            Parse::Complete(Command::Operate(Operate {
                count: Some(Count(2)),
                operator: Operator::Delete,
                target: Target::Motion(motion(
                    None,
                    MotionKeys::Find(Find {
                        kind: FindKind::Till,
                        target: ',',
                    })
                )),
            }))
        );
        assert_eq!(
            parse("gE"),
            Parse::Complete(Command::Motion(motion(
                None,
                MotionKeys::PreviousWordEnd(Word::Big)
            )))
        );
        assert_eq!(parse("f"), Parse::More);
        assert_eq!(parse("d"), Parse::More);
        assert_eq!(parse("g"), Parse::More);
        assert_eq!(parse("dy"), Parse::Invalid);
        assert_eq!(parse("q"), Parse::Invalid);
    }

    #[test]
    fn visual_is_a_selection_or_an_operator() {
        assert_eq!(
            parse_visual("3w"),
            Parse::Complete(Visual::Select(VisualSelection::Motion(motion(
                Some(3),
                MotionKeys::NextWordStart(Word::Small)
            ))))
        );
        assert_eq!(
            parse_visual("ip"),
            Parse::Complete(Visual::Select(VisualSelection::TextObject(TextObject {
                count: None,
                modifier: Modifier::Inner,
                keys: TextObjectKeys::Paragraph,
            })))
        );
        assert_eq!(
            parse_visual("d"),
            Parse::Complete(Visual::Operate(Operator::Delete))
        );
        assert_eq!(parse_visual("g"), Parse::More);
        assert_eq!(parse_visual("q"), Parse::Invalid);
    }
}
