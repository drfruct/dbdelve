//! Vim's modes in the query buffer: `escape` leaves Insert for Normal, `i`
//! goes back. Off unless Settings turns it on.

mod grammar;
mod motion;
mod run;

use std::time::Duration;

use gpui::{
    Context, Entity, Focusable, Hsla, IntoElement, Keystroke, Styled, Task, Window, canvas, fill,
    px,
};
use gpui_component::input;

use self::{
    grammar::{CTRL_R, Find, MotionKeys, Parse, parse, parse_visual},
    run::Run,
};
use crate::{session::QueryTab, workspace::Workspace};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Mode {
    Normal,
    /// Selecting from `anchor` to `head`, both characters taken in, as Vim's
    /// Visual takes them.
    Visual {
        anchor: usize,
        head: usize,
    },
    /// Where a buffer starts, so one is typed into as it always was until
    /// `escape` is pressed in it.
    #[default]
    Insert,
}

impl Mode {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Normal => "NORMAL",
            Self::Visual { .. } => "VISUAL",
            Self::Insert => "INSERT",
        }
    }
}

/// A command still being typed. Dropping it drops `_timeout`, which cancels
/// the timer, so a new key replacing it starts the countdown again.
pub(crate) struct Pending {
    keys: String,
    _timeout: Task<()>,
}

/// What Normal keeps from one command for the next.
#[derive(Default)]
pub(crate) struct Memory {
    /// The column `j` and `k` aim for, and where they left the cursor: a
    /// cursor found anywhere else has moved since, and its own column counts.
    column: Option<(usize, usize)>,
    /// The last `f`, `t`, `F` or `T`, for `;` and `,`.
    find: Option<Find>,
}

/// How long a half-typed command waits for its next key.
const TIMEOUT: Duration = Duration::from_secs(2);

/// Clears the pending keys of the query tab `tab_id` once `TIMEOUT` passes
/// without them being replaced.
fn start_timeout(tab_id: u64, cx: &mut Context<Workspace>) -> Task<()> {
    cx.spawn(async move |workspace, cx| {
        cx.background_executor().timer(TIMEOUT).await;
        let _ = workspace.update(cx, |workspace, cx| {
            if let Some(tab) = workspace
                .profile_mut()
                .and_then(|profile| profile.session.query_tab_mut(tab_id))
            {
                tab.vim_pending = None;
                cx.notify();
            }
        });
    })
}

/// None with Vim mode off in Settings, so the buffer types as it always did.
fn tab(workspace: &mut Workspace) -> Option<&mut QueryTab> {
    if !workspace.settings.vim_mode {
        return None;
    }
    workspace.profile_mut()?.session.active_query_tab_mut()
}

/// Normal mode's block caret, painted over the editor's own: the editor draws
/// only a one-pixel line and has no setting for another shape. Painted after
/// the editor, so it reads the caret the editor laid out this frame.
pub(crate) fn block_cursor(
    editor: &Entity<input::EditorState>,
    font_size: f32,
    color: Hsla,
) -> impl IntoElement {
    let editor = editor.clone();
    canvas(
        |_, _, _| {},
        move |_, _, window, cx| {
            let editor = editor.read(cx);
            if !editor.focus_handle(cx).is_focused(window) {
                return;
            }
            let caret = match editor.prepaint_caret_geometry() {
                None => return,
                Some(caret) => caret,
            };
            // The buffer is monospace, so any character's width is the block's.
            let text_system = window.text_system();
            let font = text_system.resolve_font(&window.text_style().font());
            let width = match text_system.advance(font, px(font_size), 'm') {
                Err(_) => return,
                Ok(size) => size.width,
            };
            let mut bounds = caret.cursor_bounds();
            // The caret's bounds leave out the vertical scroll; the editor adds
            // it when it paints.
            bounds.origin.y += caret.scroll_offset().y;
            bounds.size.width = width;
            window.paint_quad(fill(bounds, color));
        },
    )
    .absolute()
}

/// Bound on the buffer's bubble phase, so it is reached only once the editor
/// has nothing of its own to dismiss, such as a completion menu or extra
/// cursors, and the workspace nothing stacked over the tab.
pub(crate) fn escape(
    workspace: &mut Workspace,
    _: &input::Escape,
    _: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let Some(tab) = tab(workspace) else {
        return;
    };
    // Leaving Insert steps back onto the character just typed, as Vim's
    // does; leaving Visual drops the selection where its head is.
    let mode = tab.vim;
    tab.editor.update(cx, |editor, cx| {
        let text = editor.text();
        let at = match mode {
            Mode::Visual { head, .. } => head,
            Mode::Insert => motion::target(text, editor.cursor(), MotionKeys::Left, None, None)
                .unwrap_or(editor.cursor()),
            Mode::Normal => editor.cursor(),
        };
        let at = motion::normal(text, at);
        editor.set_selected_range(at..at, cx);
    });
    tab.vim = Mode::Normal;
    tab.vim_pending = None;
    cx.notify();
}

/// What a keystroke is to Normal and Visual.
#[derive(Debug, PartialEq, Eq)]
enum Key {
    /// A key of Vim's, to parse.
    Vim(char),
    /// Means nothing here, and must not type or run what the editor binds to
    /// it either, as `enter` and `backspace` would.
    Swallow,
    /// The app's: its chords, `escape`, and the keys that move the caret
    /// the same way in Vim.
    Pass,
}

/// Reads the key, never the character it types: on a layout that is not
/// ASCII the platform reports the key the command layout has there, so
/// Normal reads `i` where Russian types `ш`.
fn key(keystroke: &Keystroke) -> Key {
    let modifiers = &keystroke.modifiers;
    if modifiers.platform || modifiers.function {
        return Key::Pass;
    }
    if modifiers.control {
        // Vim's own chord takes `secondary-r`, Refresh Rows, on Linux and
        // Windows while Normal has the buffer.
        return match keystroke.key.as_str() {
            "r" if !modifiers.shift && !modifiers.alt => Key::Vim(CTRL_R),
            _ => Key::Pass,
        };
    }
    match keystroke.key.as_str() {
        "escape" | "left" | "right" | "up" | "down" | "home" | "end" | "pageup" | "pagedown" => {
            return Key::Pass;
        }
        // What `f` and `t` find as often as anything.
        "space" if !modifiers.alt => return Key::Vim(' '),
        _ => {}
    }
    let mut chars = keystroke.key.chars();
    match (chars.next(), chars.next()) {
        // Option on macOS types a symbol of its own, which no command reads.
        (Some(_), None) if modifiers.alt => Key::Swallow,
        (Some(key), None) if modifiers.shift => Key::Vim(key.to_ascii_uppercase()),
        (Some(key), None) => Key::Vim(key),
        _ => Key::Swallow,
    }
}

/// Run ahead of the keymap, from the workspace's keystroke interceptor:
/// in Normal and Visual the editor's own bindings (`enter`, `backspace`,
/// `tab`) must not run either, and only an interceptor comes before them. A
/// keystroke stopped here never reaches the platform's text input.
pub(crate) fn intercept(
    workspace: &mut Workspace,
    keystroke: &Keystroke,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let Some(tab) = tab(workspace) else {
        return;
    };
    if tab.vim == Mode::Insert || !tab.editor.focus_handle(cx).is_focused(window) {
        return;
    }
    let key = match key(keystroke) {
        Key::Pass => return,
        Key::Swallow => {
            cx.stop_propagation();
            return;
        }
        Key::Vim(key) => key,
    };
    cx.stop_propagation();
    // Taking the pending keys drops their timer.
    let mut keys = tab
        .vim_pending
        .take()
        .map_or_else(String::new, |pending| pending.keys);
    keys.push(key);
    match tab.vim {
        Mode::Normal => run(parse(&keys), keys, tab, window, cx),
        Mode::Visual { .. } => run(parse_visual(&keys), keys, tab, window, cx),
        Mode::Insert => {}
    }
}

/// Runs a whole command, or keeps the keys of a half-typed one.
fn run<C: Run>(
    parsed: Parse<C>,
    keys: String,
    tab: &mut QueryTab,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    match parsed {
        Parse::Complete(command) => command.run(tab, window, cx),
        Parse::More => {
            tab.vim_pending = Some(Pending {
                keys,
                _timeout: start_timeout(tab.id, cx),
            })
        }
        Parse::Invalid => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key_of(source: &str) -> Key {
        key(&Keystroke::parse(source).expect("a keystroke"))
    }

    #[test]
    fn normal_reads_vim_keys_and_leaves_the_apps_chords_alone() {
        assert_eq!(key_of("j"), Key::Vim('j'));
        assert_eq!(key_of("shift-g"), Key::Vim('G'));
        assert_eq!(key_of("$"), Key::Vim('$'));
        assert_eq!(key_of("ctrl-r"), Key::Vim(CTRL_R));
        assert_eq!(key_of("space"), Key::Vim(' '));
        assert_eq!(key_of("enter"), Key::Swallow);
        assert_eq!(key_of("backspace"), Key::Swallow);
        assert_eq!(key_of("tab"), Key::Swallow);
        assert_eq!(key_of("alt-j"), Key::Swallow);
        assert_eq!(key_of("escape"), Key::Pass);
        assert_eq!(key_of("left"), Key::Pass);
        assert_eq!(key_of("secondary-enter"), Key::Pass);
        assert_eq!(key_of("ctrl-shift-r"), Key::Pass);
    }
}
