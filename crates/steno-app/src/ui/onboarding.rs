//! First run. Steno's one counter-intuitive idea is that you press several keys
//! *together* and the word appears when you let go — someone who types normally
//! will hold nothing and see nothing. This screen exists to say that once, with
//! the keyboard right there, before handing over to the first lesson.

use nsh_core::prelude::*;
use steno_core::{Curriculum, LessonItem, Pack};

use super::theme::{font, Theme, SPACE_MD, SPACE_SM};
use super::{body, button, card, heading, keyboard, label, muted, row, space, Store};

/// Pick something to demonstrate with.
///
/// It must be a *chord*, and preferably a real word. The earliest lesson items
/// are single keys, so demonstrating "hold these keys at once" with the first
/// one available would teach nothing; and a fingerspelled letter, while
/// technically a chord, doesn't show why anyone would bother. Each preference
/// falls back to the next, so an unusual pack still gets something to show.
fn example(pack: &Pack, curriculum: &Curriculum) -> Option<LessonItem> {
    let order = pack.layout.order();
    let items = || curriculum.lessons().iter().flat_map(|l| l.items.iter());
    let is_chord = |item: &LessonItem| {
        item.strokes.len() == 1
            && item
                .strokes
                .first()
                .and_then(|s| steno_core::parse_stroke(order, s))
                .is_some_and(|ids| ids.len() >= 2)
    };
    let is_word = |item: &LessonItem| item.text.chars().count() > 1;

    items()
        .find(|item| is_chord(item) && is_word(item))
        .or_else(|| items().find(|item| is_chord(item)))
        .or_else(|| items().next())
        .cloned()
}

/// What the walkthrough shows, apart from the live keyboard.
#[derive(Clone, PartialEq)]
struct Onboarding {
    theme: Theme,
    demo: Option<LessonItem>,
    undo_stroke: String,
}

/// The walkthrough. Its button dismisses it for good.
pub fn page_view(store: Store) -> impl IntoElement {
    let page = store.select(|m| Onboarding {
        theme: m.theme(),
        demo: example(m.pack(), &m.curriculum),
        undo_stroke: m.pack().undo_stroke.clone(),
    });
    scroll().flex_1().child(dynamic(move || {
        let p = page.get();
        let t = p.theme;
        let mut col = view()
            .gap(px(SPACE_MD))
            .child(
                view()
                    .items_center()
                    .child(label("Welcome to anysteno", font::DISPLAY, t.text))
                    .child(muted(
                        &t,
                        "Stenography on the keyboard you already own — no machine required.",
                    )),
            )
            .child(
                card(&t)
                    .child(heading(&t, "Press keys together, not one at a time"))
                    .child(body(
                        &t,
                        "A whole word is one chord. Hold all of its keys down at once and let go — \
                         the word appears when the last key comes up. Staggered presses still count \
                         as one chord, so you don't have to be precise.",
                    )),
            );

        if let Some(item) = p.demo.clone() {
            let ids_item = item.clone();
            col = col.child(
                card(&t)
                    .child(
                        row()
                            .child(heading(&t, "Try it:"))
                            .child(label(&item.text, font::HEADING, t.accent))
                            .child(muted(&t, "— hold the outlined keys, then release")),
                    )
                    .child(keyboard::live(store, 2.0 * SPACE_MD + 2.0, move |m| {
                        let ids = ids_item
                            .strokes
                            .first()
                            .and_then(|s| steno_core::parse_stroke(m.pack().layout.order(), s))
                            .unwrap_or_default();
                        (m.held(), ids)
                    }))
                    .child(keyboard::legend(&t)),
            );
        }

        let mut tips = card(&t);
        for line in [
            format!(
                "The “{}” chord undoes the last word — it's your backspace.",
                p.undo_stroke
            ),
            "Learn drills you word by word. Practice is a free page to write on.".to_string(),
        ] {
            tips = tips.child(body(&t, &format!("· {line}")));
        }
        col = col.child(tips);

        col.child(
            view().items_center().child(button(&t, "Start the first lesson", move || {
                store.write(|m| m.finish_onboarding())
            })),
        )
        .child(space(SPACE_SM))
    }))
}
