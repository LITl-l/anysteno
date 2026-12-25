//! The Dictionary screen: "how do I write this?"
//!
//! Search runs over both sides of the dictionary at once, so typing `cat` and
//! typing `KAT` find the same entry. Selecting a result paints its chord onto
//! the keyboard, which is the answer the learner actually needs — a stroke
//! string like `TPH` means nothing until you see which keys it is.

use nsh_core::element::input;
use nsh_core::prelude::*;
use steno_core::Entry;

use super::theme::{blend, font, Theme, RADIUS, SPACE_MD, SPACE_SM};
use super::{button, card, heading, keyboard, label, mono, muted, row, small, space, Store};

/// Results shown at once. The browser is for looking things up, not for
/// scrolling a whole Plover dictionary.
const LIMIT: usize = 60;

#[derive(Default)]
pub struct LookupState {
    pub query: String,
    pub selected: Option<Entry>,
}

/// The Dictionary screen.
pub fn page_view(store: Store) -> impl IntoElement {
    let header = store.select(|m| (m.theme(), m.index.len(), m.pack().name.clone()));
    let has_query = store.select(|m| (m.theme(), !m.lookup.query.is_empty()));
    let selected = store.select(|m| (m.theme(), m.lookup.selected.clone()));
    let results = store.select(|m| {
        let selected = m.lookup.selected.clone();
        let results: Vec<(Entry, bool)> = m
            .index
            .search(&m.lookup.query, LIMIT)
            .into_iter()
            .map(|e| {
                let is_selected = selected
                    .as_ref()
                    .is_some_and(|s| s.text == e.text && s.strokes == e.strokes);
                (e.clone(), is_selected)
            })
            .collect();
        (m.theme(), results)
    });
    let theme = store.select(|m| m.theme());

    // The text field is built once, outside every rebuilt region, so it keeps
    // the keyboard focus while the results change under it.
    let search = input()
        .test_id("search")
        .w(px(240.0))
        .px(px(8.0))
        .py(px(4.0))
        .rounded(px(RADIUS))
        .border_1()
        .border_color(move || rgb(theme.get().border))
        .bg(move || rgb(theme.get().surface))
        .text_color(move || rgb(theme.get().text))
        .placeholder("a word, or a stroke like KAT")
        .value(move || store.read(|m| m.lookup.query.clone()))
        .on_change(move |q: &str| store.write(|m| m.set_query(q)))
        .on_focus(move |_: &()| store.write(|m| m.typing = true))
        .on_blur(move |_: &()| store.write(|m| m.typing = false));

    view()
        .flex_1()
        .child(dynamic(move || {
            let (t, len, name) = header.get();
            view().child(heading(&t, "Dictionary")).child(muted(
                &t,
                &format!("{len} entries in “{name}”. Search by word or by stroke."),
            ))
        }))
        .child(space(SPACE_SM))
        .child(row().child(search).child(dynamic(move || {
            let (t, has_query) = has_query.get();
            has_query.then(|| {
                button(&t, "Clear", move || {
                    store.write(|m| {
                        m.set_query("");
                    })
                })
            })
        })))
        .child(space(SPACE_MD))
        .child(dynamic(move || {
            let (t, entry) = selected.get();
            entry.map(|entry| chord_card(store, &t, entry))
        }))
        .child(dynamic(move || {
            let (t, results) = results.get();
            result_list(store, &t, results)
        }))
}

/// The chord for whatever is selected.
fn chord_card(store: Store, t: &Theme, entry: Entry) -> View {
    let layout = store.peek(|m| m.pack().layout.clone());
    let mut strokes = row().child(label(&shown(&entry), font::HEADING, t.text));
    for stroke in &entry.strokes {
        strokes = strokes.child(keyboard::stroke_label(t, &layout, stroke));
    }
    let mut c = card(t).test_id("chord").child(strokes);
    if entry.strokes.len() > 1 {
        c = c.child(muted(
            t,
            &format!("{} strokes, chorded one after the other", entry.strokes.len()),
        ));
    }
    if !entry.chordable {
        c = c.child(small(
            t,
            "This entry can never be written: a stroke is not spelt the way this layout \
             writes it, needs a key that nothing plays, or is the undo stroke.",
            t.err,
        ));
    }
    // Only the first stroke can be shown as a chord: later strokes are
    // separate presses, and lighting them all up would depict a chord that
    // must never be pressed.
    let first = entry.strokes.first().filter(|_| entry.chordable).cloned();
    view()
        .child(c.child(keyboard::live_at_start(store, 2.0 * SPACE_MD + 2.0, move |m| {
            let ids = first
                .as_ref()
                .and_then(|s| steno_core::parse_stroke(m.pack().layout.order(), s))
                .unwrap_or_default();
            (Vec::new(), ids)
        })))
        .child(space(SPACE_MD))
}

fn result_list(store: Store, t: &Theme, results: Vec<(Entry, bool)>) -> View {
    if results.is_empty() {
        return view().child(muted(t, "Nothing matches that."));
    }
    let mut v = view().flex_1();
    if results.len() == LIMIT {
        v = v.child(muted(
            t,
            &format!("Showing the first {LIMIT} matches — narrow the search to see more."),
        ))
        .child(space(SPACE_SM));
    }
    let mut list = view().gap(px(2.0));
    for (entry, selected) in results {
        let fill = if selected {
            blend(t.accent, t.bg, 0.65)
        } else {
            t.panel
        };
        let raised = t.raised;
        let chordable = entry.chordable;
        // Two columns with a fixed-width word column: padding the word with
        // spaces only lines up in a monospace font, which a bare system may
        // not resolve.
        let word = mono(&shown(&entry), font::MONO, t.text).whitespace_nowrap();
        let key = mono(&entry.key(), font::MONO, t.text).whitespace_nowrap();
        let mut item = view()
            .flex_row()
            .px(px(8.0))
            .py(px(3.0))
            .rounded(px(RADIUS))
            .bg(rgb(fill))
            .cursor_pointer()
            .on_press(move || store.write(|m| m.select_entry(entry.clone())))
            .child(view().w(px(150.0)).flex_shrink_0().child(word))
            .child(key);
        if !chordable {
            item = item.child(view().px(px(8.0)).child(small(t, "cannot be chorded", t.err)));
        }
        if !selected {
            item = item.hover(move |s| s.bg(rgb(raised)));
        }
        list = list.child(item);
    }
    v.child(scroll().flex_1().child(list))
}

/// An entry's text, or its raw translation when it renders nothing alone.
fn shown(entry: &Entry) -> String {
    if entry.text.is_empty() {
        entry.translation.clone()
    } else {
        entry.text.clone()
    }
}
