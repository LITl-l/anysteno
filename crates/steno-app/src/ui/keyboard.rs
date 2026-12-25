//! The live keyboard: the app's main teaching surface.
//!
//! It draws the *physical* QWERTY keyboard the user actually has, with each
//! pack's steno letters overlaid on the keys that chord. Showing the real
//! keyboard rather than an abstract steno diagram is the whole point of
//! "stenography for any keyboard" — the learner needs to map steno onto the
//! hardware in front of them, not onto a machine they don't own.
//!
//! The geometry table below is presentation data and deliberately lives in the
//! app, not the core: `steno-core` must not learn what a keyboard looks like.
//! Because it is keyed by the same platform-neutral names that `layout.toml`
//! uses (`KeyQ`, `SemiColon`), it renders any pack — shipped or user-written —
//! with no per-pack code.
//!
//! Keys are positioned views rather than canvas strokes: their letters are
//! then real text, laid out by the platform with the app's font stack (kana
//! included) and visible to accessibility and to headless tests. Each key's
//! test id carries its state (`key-KeyS-held`).

use std::collections::HashSet;

use nsh_core::prelude::*;
use steno_core::{Bank, Layout, StenoKey};

use super::theme::{blend, font, luma, Colour, Theme, RADIUS};
use super::{label, mono, muted, row, Store};
use crate::app::Model;

/// One row of the physical keyboard. `offset` is the row's stagger, in key
/// widths, which is what makes the drawing read as a keyboard at a glance.
struct Row {
    offset: f32,
    keys: &'static [&'static str],
}

const ROWS: &[Row] = &[
    Row {
        offset: 0.0,
        keys: &[
            "KeyQ", "KeyW", "KeyE", "KeyR", "KeyT", "KeyY", "KeyU", "KeyI", "KeyO", "KeyP",
            "LeftBracket", "RightBracket",
        ],
    },
    Row {
        offset: 0.35,
        keys: &[
            "KeyA", "KeyS", "KeyD", "KeyF", "KeyG", "KeyH", "KeyJ", "KeyK", "KeyL", "SemiColon",
            "Quote",
        ],
    },
    Row {
        offset: 0.85,
        keys: &[
            "KeyZ", "KeyX", "KeyC", "KeyV", "KeyB", "KeyN", "KeyM", "Comma", "Dot", "Slash",
        ],
    },
];

/// Widest row, in key units — the drawing's aspect ratio.
const COLUMNS: f32 = 12.0;
const GAP: f32 = 4.0;

/// What a key is showing right now. Ordered by visual priority: a key that is
/// both hinted and held reads as held.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyState {
    /// Not part of this pack's chording at all.
    Inert,
    /// Chords, but idle.
    Resting,
    /// Part of the chord the user is being asked to press.
    Hinted,
    /// Currently held down.
    Held,
}

impl KeyState {
    fn name(self) -> &'static str {
        match self {
            KeyState::Inert => "inert",
            KeyState::Resting => "rest",
            KeyState::Hinted => "hint",
            KeyState::Held => "held",
        }
    }
}

/// One key as drawn.
#[derive(Debug, Clone, PartialEq)]
pub struct Cap {
    pub physical: &'static str,
    /// The steno letter and its bank, for keys that chord.
    pub steno: Option<(String, Bank)>,
    pub state: KeyState,
}

/// Everything the drawing shows: one row of caps per physical row.
#[derive(Debug, Clone, PartialEq)]
pub struct Board {
    pub rows: Vec<Vec<Cap>>,
}

impl Board {
    /// `held` and `target` are steno key *ids*; `target` is the hint chord and
    /// may be empty.
    pub fn new(layout: &Layout, held: &[String], target: &[String]) -> Self {
        let held: HashSet<&str> = held.iter().map(String::as_str).collect();
        let target: HashSet<&str> = target.iter().map(String::as_str).collect();
        let rows = ROWS
            .iter()
            .map(|row| {
                row.keys
                    .iter()
                    .map(|physical| {
                        let steno = layout
                            .steno_for(physical)
                            .and_then(|id| layout.order().iter().find(|k| k.id == id));
                        let state = match steno {
                            None => KeyState::Inert,
                            Some(k) if held.contains(k.id.as_str()) => KeyState::Held,
                            Some(k) if target.contains(k.id.as_str()) => KeyState::Hinted,
                            Some(_) => KeyState::Resting,
                        };
                        Cap {
                            physical,
                            steno: steno.map(|k| (k.letter.clone(), k.bank)),
                            state,
                        }
                    })
                    .collect()
            })
            .collect();
        Board { rows }
    }

    #[cfg(test)]
    pub fn state_of(&self, physical: &str) -> Option<KeyState> {
        self.rows
            .iter()
            .flatten()
            .find(|c| c.physical == physical)
            .map(|c| c.state)
    }
}

/// [`live_at_start`], centred: for a drill, where the word above and the
/// feedback below are.
pub fn live(
    store: Store,
    inset: f32,
    keys: impl Fn(&Model) -> (Vec<String>, Vec<String>) + 'static,
) -> AnyElement {
    view()
        .items_center()
        .flex_shrink_0()
        .child(live_at_start(store, inset, keys))
        .into_element()
}

/// A keyboard that follows the model: `keys` picks the held and hinted steno
/// ids. `inset` is how much narrower than the panel its container is.
pub fn live_at_start(
    store: Store,
    inset: f32,
    keys: impl Fn(&Model) -> (Vec<String>, Vec<String>) + 'static,
) -> AnyElement {
    let board = store.select(move |m| {
        let (held, target) = keys(m);
        (m.theme(), Board::new(&m.pack().layout, &held, &target))
    });
    dynamic(move || {
        let (t, b) = board.get();
        draw(&t, &b, store.width.get() - inset)
    })
}

/// Draw `board` to fit `width`.
pub fn draw(theme: &Theme, board: &Board, width: f32) -> View {
    let unit = ((width - GAP) / COLUMNS).clamp(24.0, 56.0);
    let mut surface = view()
        .test_id("keyboard")
        .flex_shrink_0()
        .w(px(unit * COLUMNS))
        .h(px(unit * ROWS.len() as f32 + GAP));
    for (r, (row, caps)) in ROWS.iter().zip(&board.rows).enumerate() {
        for (c, cap) in caps.iter().enumerate() {
            let x = (row.offset + c as f32) * unit;
            let y = r as f32 * unit;
            surface = surface.child(key(theme, cap, x, y, unit));
        }
    }
    surface
}

fn key(theme: &Theme, cap: &Cap, x: f32, y: f32, unit: f32) -> View {
    let bank = cap.steno.as_ref().map(|(_, b)| theme.bank(*b));
    let (fill, border, width) = match (cap.state, bank) {
        (KeyState::Inert, _) | (_, None) => (
            blend(theme.surface, theme.bg, 0.55),
            blend(theme.border, theme.bg, 0.45),
            1.0,
        ),
        (KeyState::Resting, Some(c)) => (blend(c, theme.bg, 0.88), blend(c, theme.bg, 0.55), 1.0),
        (KeyState::Hinted, Some(c)) => (blend(c, theme.bg, 0.68), c, 2.0),
        (KeyState::Held, Some(c)) => (c, c, 2.0),
    };

    // The physical letter sits small in the corner: it's what the user hunts
    // for, but the steno letter is what they should be learning.
    let physical_colour = match cap.state {
        KeyState::Held => contrast_on(theme, bank.unwrap_or(theme.accent)),
        KeyState::Inert => blend(theme.muted, theme.bg, 0.45),
        _ => theme.muted,
    };
    let size = unit - GAP;
    let mut v = view()
        .test_id(&format!("key-{}-{}", cap.physical, cap.state.name()))
        .absolute()
        .left(px(x))
        .top(px(y))
        .size(px(size))
        .rounded(px(RADIUS))
        .bg(rgb(fill))
        .border_color(rgb(border))
        .items_center()
        .justify_center();
    v = if width > 1.0 { v.border_2() } else { v.border_1() };
    v = v.child(
        view().absolute().left(px(4.0)).top(px(2.0)).child(mono(
            physical_label(cap.physical),
            (unit * 0.24).clamp(8.0, 12.0),
            physical_colour,
        )),
    );

    let Some((letter, _)) = &cap.steno else {
        return v;
    };
    let steno_colour = match cap.state {
        KeyState::Held => contrast_on(theme, bank.unwrap_or(theme.accent)),
        KeyState::Hinted => theme.text,
        _ => bank.unwrap_or(theme.text),
    };
    v.child(
        view()
            .mt(px(6.0))
            .child(label(letter, (unit * 0.42).clamp(12.0, 22.0), steno_colour)),
    )
}

/// Pick a legible foreground for a filled key.
fn contrast_on(theme: &Theme, fill: Colour) -> Colour {
    if luma(fill) > 140.0 {
        0x101216
    } else {
        theme.text
    }
}

/// The glyph printed on a physical key.
fn physical_label(name: &str) -> &str {
    match name {
        "SemiColon" => ";",
        "Quote" => "'",
        "LeftBracket" => "[",
        "RightBracket" => "]",
        "Comma" => ",",
        "Dot" => ".",
        "Slash" => "/",
        "BackSlash" => "\\",
        "Minus" => "-",
        "Equal" => "=",
        // "KeyQ" -> "Q"
        other => other.strip_prefix("Key").unwrap_or(other),
    }
}

/// Steno keys this pack defines that the drawing has nowhere to put — a pack
/// may bind a key the geometry doesn't include. Surfaced rather than silently
/// omitted, so a user debugging their own layout can see it. This includes keys
/// that nothing plays, which have no place on any drawing.
pub fn unrendered_keys(layout: &Layout) -> Vec<&StenoKey> {
    let drawn: HashSet<&str> = ROWS.iter().flat_map(|r| r.keys.iter().copied()).collect();
    layout
        .order()
        .iter()
        .filter(|key| {
            !layout
                .physical_keys_for(&key.id)
                .iter()
                .any(|p| drawn.contains(p))
        })
        .collect()
}

/// A colour key for the three banks, so the keyboard's colouring is decodable.
pub fn legend(theme: &Theme) -> View {
    let mut r = row();
    for (colour, name) in [
        (theme.left, "left hand"),
        (theme.mid, "vowels"),
        (theme.right, "right hand"),
    ] {
        r = r.child(
            row()
                .gap(px(4.0))
                .mr(px(6.0))
                .child(view().size(px(9.0)).rounded(px(2.0)).bg(rgb(colour)))
                .child(muted(theme, name)),
        );
    }
    r
}

/// Render a stroke with each letter in its bank's colour, e.g. `KAT` as a blue
/// K, an amber A and a teal T — the same colours the keyboard uses, so the
/// hint and the keys agree at a glance. The row shrink-wraps, so a centring
/// parent centres it.
pub fn stroke_label(theme: &Theme, layout: &Layout, stroke: &str) -> View {
    let Some(ids) = steno_core::parse_stroke(layout.order(), stroke) else {
        // An unparseable stroke still has to be readable; show it verbatim.
        return view().child(mono(stroke, font::MONO_LG, theme.muted));
    };
    let mut r = view().flex_row().gap(px(6.0));
    for id in &ids {
        let Some(key) = layout.order().iter().find(|k| &k.id == id) else {
            continue;
        };
        r = r.child(mono(&key.letter, font::MONO_LG, theme.bank(key.bank)));
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout() -> Layout {
        steno_core::defaults::EMBEDDED
            .iter()
            .find(|p| p.code == "en-beginner")
            .expect("shipped pack")
            .load()
            .expect("parses")
            .layout
    }

    #[test]
    fn held_outranks_hinted_and_unbound_keys_are_inert() {
        let layout = layout();
        let s = layout.steno_for("KeyA").expect("KeyA chords").to_string();
        let board = Board::new(&layout, std::slice::from_ref(&s), std::slice::from_ref(&s));
        assert_eq!(board.state_of("KeyA"), Some(KeyState::Held));

        let board = Board::new(&layout, &[], std::slice::from_ref(&s));
        assert_eq!(board.state_of("KeyA"), Some(KeyState::Hinted));

        let unbound = ROWS
            .iter()
            .flat_map(|r| r.keys.iter())
            .find(|p| layout.steno_for(p).is_none());
        if let Some(p) = unbound {
            assert_eq!(board.state_of(p), Some(KeyState::Inert));
        }
    }

    #[test]
    fn every_physical_row_is_drawn() {
        let board = Board::new(&layout(), &[], &[]);
        let counts: Vec<usize> = board.rows.iter().map(Vec::len).collect();
        assert_eq!(counts, vec![12, 11, 10]);
    }
}
