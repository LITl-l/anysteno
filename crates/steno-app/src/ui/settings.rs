//! The Settings screen, which is also where anything that went wrong is
//! reported. Pack loading is fallible and used to fail silently; a user who
//! mistypes their `user.json` needs to be told, not left wondering why their
//! new word doesn't work.

use nsh_core::prelude::*;
use steno_core::StenoKey;

use super::theme::{blend, font, Theme, ThemeMode, RADIUS, SPACE_MD, SPACE_SM};
use super::{
    button, card, checkbox, chip, heading, keyboard, label, mono, muted, row, selectable, small,
    space, Store,
};
use crate::app::Model;
use crate::platform::keymap::is_layout_name;

/// Everything the screen reports on.
#[derive(Debug, Clone, PartialEq)]
struct Page {
    theme: Theme,
    mode: ThemeMode,
    /// (code, name) of every pack, in menu order.
    packs: Vec<(String, String)>,
    active_code: String,
    active_name: String,
    description: String,
    entries: usize,
    steno_keys: usize,
    undo_stroke: String,
    font_status: String,
    /// Steno keys missing from the diagram that some key does play.
    unrendered: Vec<String>,
    /// Steno keys that no key in this window plays.
    unbound: Vec<String>,
    show_hints: bool,
    lessons_done: usize,
    enabled: bool,
    packs_dir: String,
    problems: Vec<String>,
}

fn page(m: &Model) -> Page {
    let active = m.pack();
    let ids = |keys: Vec<&StenoKey>| keys.iter().map(|k| k.id.clone()).collect();
    let (unrendered, unbound) = keyboard::unrendered_keys(&active.layout)
        .into_iter()
        .partition(|k| active.layout.physical_keys_for(&k.id).into_iter().any(is_layout_name));
    Page {
        theme: m.theme(),
        mode: m.settings.theme,
        packs: m
            .packs
            .iter()
            .map(|p| (p.code.clone(), p.name.clone()))
            .collect(),
        active_code: m.settings.pack_code.clone(),
        active_name: active.name.clone(),
        description: active.description.clone(),
        entries: active.dict.len(),
        steno_keys: active.layout.order().len(),
        undo_stroke: active.undo_stroke.clone(),
        font_status: m.font_status.clone(),
        unrendered: ids(unrendered),
        unbound: ids(unbound),
        show_hints: m.settings.show_hints,
        lessons_done: m.settings.lessons_done(&active.code),
        enabled: m.settings.enabled,
        packs_dir: m.paths.packs_dir.display().to_string(),
        problems: m.problems(),
    }
}

/// The Settings screen.
pub fn page_view(store: Store) -> impl IntoElement {
    let page = store.select(page);
    // Whether the language menu is open; kept outside the rebuilt region so a
    // rebuild doesn't snap it shut.
    let menu_open = signal(false);
    scroll().flex_1().child(dynamic(move || {
        let p = page.get();
        let t = p.theme;
        view()
            .gap(px(SPACE_MD))
            .child(heading(&t, "Settings"))
            .child(language(store, &p, menu_open.get(), menu_open))
            .child(learning(store, &p))
            .child(appearance(store, &p))
            .child(engine(store, &p))
            .child(files(store, &p))
            .child(muted(&t, &format!("anysteno {}", env!("CARGO_PKG_VERSION"))))
            .child(space(SPACE_SM))
    }))
}

fn section(t: &Theme, title: &str) -> Text {
    label(title, font::BODY, t.text).font_weight(FontWeight::BOLD)
}

fn language(store: Store, p: &Page, open: bool, menu_open: Signal<bool>) -> View {
    let t = &p.theme;
    let trigger = view()
        .test_id("pack-menu")
        .w(px(260.0))
        .flex_row()
        .items_center()
        .justify_between()
        .px(px(10.0))
        .py(px(6.0))
        .rounded(px(RADIUS))
        .bg(rgb(t.surface))
        .border_1()
        .border_color(rgb(if open { t.accent } else { t.border }))
        .cursor_pointer()
        .on_press(move || menu_open.update(|o| *o = !*o))
        .child(label(&p.active_name, font::BODY, t.text))
        .child(muted(t, if open { "close" } else { "change" }));

    let mut c = card(t).child(section(t, "Language")).child(trigger);
    if open {
        let mut menu = view()
            .w(px(260.0))
            .p(px(4.0))
            .gap(px(2.0))
            .rounded(px(RADIUS))
            .bg(rgb(blend(t.surface, t.bg, 0.4)))
            .border_1()
            .border_color(rgb(t.border));
        for (i, (code, name)) in p.packs.iter().enumerate() {
            let selected = *code == p.active_code;
            menu = menu.child(selectable(t, selected, name, move || {
                menu_open.set(false);
                if !selected {
                    store.write(|m| m.set_pack(i));
                }
            }));
        }
        c = c.child(menu);
    }
    if !p.description.is_empty() {
        c = c.child(muted(t, &p.description));
    }
    c = c.child(muted(
        t,
        &format!(
            "{} entries · {} steno keys · undo stroke “{}”",
            p.entries, p.steno_keys, p.undo_stroke
        ),
    ));
    if !p.font_status.is_empty() {
        c = c.child(muted(t, &p.font_status));
    }
    // A pack may bind a key this app has no picture of.
    if !p.unrendered.is_empty() {
        c = c.child(small(
            t,
            &format!(
                "Not shown on the keyboard diagram: {}. They still chord — the diagram only \
                 draws the main letter block.",
                p.unrendered.join(", ")
            ),
            t.mid,
        ));
    }
    if !p.unbound.is_empty() {
        c = c.child(small(
            t,
            &format!(
                "No key plays: {}. Lessons leave out the words that need them; check [map] in \
                 the pack's layout.toml.",
                p.unbound.join(", ")
            ),
            t.mid,
        ));
    }
    c
}

fn learning(store: Store, p: &Page) -> View {
    let t = &p.theme;
    card(t)
        .child(section(t, "Learning"))
        .child(checkbox(
            t,
            p.show_hints,
            "Show the stroke hint before I miss",
            move |on| store.write(|m| m.set_show_hints(on)),
        ))
        .child(muted(
            t,
            "Off means the keyboard only lights up after a wrong answer.",
        ))
        .child(
            row()
                .child(muted(
                    t,
                    &match p.lessons_done {
                        1 => "1 lesson finished in this pack.".to_string(),
                        n => format!("{n} lessons finished in this pack."),
                    },
                ))
                .child(button(t, "Reset progress", move || {
                    store.write(|m| m.reset_progress())
                })),
        )
}

fn appearance(store: Store, p: &Page) -> View {
    let t = &p.theme;
    let mut modes = row();
    for mode in [ThemeMode::Dark, ThemeMode::Light] {
        modes = modes.child(selectable(t, p.mode == mode, mode.label(), move || {
            store.write(|m| m.set_theme(mode))
        }));
    }
    card(t).child(section(t, "Appearance")).child(modes)
}

fn engine(store: Store, p: &Page) -> View {
    let t = &p.theme;
    card(t)
        .child(section(t, "Engine"))
        .child(checkbox(t, p.enabled, "Translate chords", move |on| {
            store.write(|m| m.set_enabled(on))
        }))
        .child(muted(
            t,
            "Turn off to type normally without anysteno interpreting your keys.",
        ))
}

fn files(store: Store, p: &Page) -> View {
    let t = &p.theme;
    let status = if p.problems.is_empty() {
        chip(t, "all loaded", t.ok)
    } else {
        chip(t, &format!("{} problem(s)", p.problems.len()), t.err)
    };
    let mut c = card(t)
        .child(row().child(section(t, "Packs on disk")).child(status))
        .child(mono(&p.packs_dir, font::MONO, t.muted))
        .child(muted(
            t,
            "Add a folder here to add a language. Drop a user.json beside any dict.json to \
             override or add words.",
        ));
    for problem in &p.problems {
        c = c.child(small(t, problem, t.err));
    }
    c.child(row().child(button(t, "Reload packs", move || {
        store.write(|m| m.reload_packs())
    })))
}
