//! The app's presentation layer: one module per screen, plus the shared
//! design tokens and widgets they are built from, and the root component that
//! hosts them in a window.
//!
//! State lives in one [`Model`] held by a [`Store`]. nsh components run once
//! and update through signals, so the store pairs the model (not itself
//! reactive) with a revision signal bumped after every change. Each screen
//! reads a small, comparable view model out of it through [`Store::select`];
//! a screen region is rebuilt only when its own view model changes, not on
//! every change to the model.

pub mod keyboard;
pub mod learn;
pub mod lookup;
pub mod onboarding;
pub mod practice;
pub mod settings;
pub mod theme;
#[cfg(test)]
mod tests;

use std::time::Duration;

use nsh_core::element::desktop::window as app_window;
use nsh_core::element::Root;
use nsh_core::prelude::*;

use crate::app::Model;
use crate::state::Screen;
use theme::{blend, font, Colour, Theme, RADIUS, SPACE_MD, SPACE_SM};

/// Size used the first time the app runs, before there is a saved one.
pub const DEFAULT_SIZE: [f32; 2] = [980.0, 760.0];
const MIN_SIZE: [f32; 2] = [720.0, 560.0];
/// Width of the navigation column.
const NAV_WIDTH: f32 = 150.0;
/// How often the global capture is polled (system-wide mode only does work).
const CAPTURE_POLL: Duration = Duration::from_millis(16);
/// How often a changed window size is written back to settings.
const WINDOW_SAVE: Duration = Duration::from_secs(5);

// --- the store -------------------------------------------------------------

/// The model plus the revision signal that makes it observable. `Copy`, so
/// every closure can capture it.
#[derive(Clone, Copy)]
pub struct Store {
    model: Stored<Model>,
    rev: Signal<u64>,
    /// Width of the central panel's content, which sizes the keyboard.
    pub width: Signal<f32>,
}

impl Store {
    pub fn new(model: Model) -> Self {
        Self {
            model: stored(model),
            rev: signal(0),
            width: signal(DEFAULT_SIZE[0] - NAV_WIDTH - 2.0 * SPACE_MD),
        }
    }

    /// Read the model, subscribing the running computation to changes.
    pub fn read<R>(&self, f: impl FnOnce(&Model) -> R) -> R {
        self.rev.get();
        self.model.with(|m| f(m))
    }

    /// Read the model without subscribing: for data a view model already
    /// keys (the active pack's layout, say).
    pub fn peek<R>(&self, f: impl FnOnce(&Model) -> R) -> R {
        self.model.with(|m| f(m))
    }

    /// Change the model, save what needs saving, and notify readers.
    pub fn write<R>(&self, f: impl FnOnce(&mut Model) -> R) -> R {
        let out = self.model.with(|m| {
            let out = f(m);
            m.persist_if_dirty();
            out
        });
        self.rev.update(|r| *r += 1);
        out
    }

    /// [`Store::write`] that notifies only when `f` reports a visible change.
    pub fn write_if(&self, f: impl FnOnce(&mut Model) -> bool) {
        let changed = self.model.with(|m| {
            let changed = f(m);
            m.persist_if_dirty();
            changed
        });
        if changed {
            self.rev.update(|r| *r += 1);
        }
    }

    /// Change the model without notifying anyone (bookkeeping no screen shows).
    pub fn quietly(&self, f: impl FnOnce(&mut Model)) {
        self.model.with(f);
    }

    /// A view model derived from the model, recomputed on every change but
    /// propagated only when it differs from the last one.
    pub fn select<T: PartialEq + Clone + 'static>(
        &self,
        f: impl Fn(&Model) -> T + 'static,
    ) -> Memo<T> {
        let store = *self;
        computed(move || store.read(&f))
    }
}

// --- the root --------------------------------------------------------------

/// The root component's props: where the config lives. Tests point it at a
/// scratch directory.
#[derive(Debug, Clone, PartialEq, Props)]
pub struct AppProps {
    #[prop(default)]
    pub config_dir: Prop<String>,
}

/// The nsh root of the app, with the embedded kana font registered.
pub fn root(config_dir: String) -> Root {
    crate::fonts::register(Root::new::<App>(move || AppProps {
        config_dir: Prop::new(config_dir.clone()),
    }))
}

/// The application: one window with navigation, the active screen and a
/// status bar.
#[component]
pub fn App(props: AppProps) -> impl IntoElement {
    let paths = crate::state::Paths::at(props.config_dir.get().into());
    window(Model::new(crate::app::boot(paths)))
}

/// The window and the timers that drive `model`. Apart from [`App`] so that
/// tests can run it on a model that does not capture the real keyboard.
fn window(model: Model) -> impl IntoElement {
    let size = model.settings.window.unwrap_or(DEFAULT_SIZE);
    let store = Store::new(model);

    // The global capture is polled off the key-event path: rdev's thread feeds
    // a channel, and this drains it on the engine thread.
    set_interval(CAPTURE_POLL, move || store.write_if(Model::tick));
    set_interval(WINDOW_SAVE, move || store.write_if(Model::save_window_if_changed));

    let mut attributes = nsh_core::desktop::WindowAttributes::default();
    attributes.min_size = Some(Some(nsh_core::geometry::size(
        px(MIN_SIZE[0]),
        px(MIN_SIZE[1]),
    )));
    // Escape is the app's own key: it ends a drill.
    attributes.close_on_escape = Some(false);

    app_window()
        .id("main")
        .title("anysteno")
        .default_size(nsh_core::geometry::size(px(size[0]), px(size[1])))
        .attributes(attributes)
        .content(move || shell(store))
}

/// Navigation, the screen and the status bar, plus keyboard routing.
fn shell(store: Store) -> impl IntoElement {
    let theme = store.select(Model::theme);
    let wants_keys = store.select(|m| m.wants_keys() && !m.system_wide());
    let body = element_ref();

    // Chords reach the engine through the shell's key listeners, so the shell
    // (or something inside it) must have the keyboard focus: from the start,
    // before anything has been clicked, and again after a press on a control
    // that the next page no longer has (Start, Next lesson). One frame later,
    // once the new page is mounted; never away from a text field.
    let page = store.select(|m| (m.onboarding(), m.settings.screen, m.learn.is_drilling()));
    let take_focus = move || {
        spawn(async move {
            next_frame().await;
            if !store.peek(|m| m.typing) {
                body.focus();
            }
        });
    };
    effect(move || {
        page.get();
        wants_keys.get();
        take_focus();
    });

    view()
        .test_id("shell")
        .flex_1()
        .flex_row()
        .font_family(crate::fonts::FONT_STACK)
        .bg(move || rgb(theme.get().bg))
        .text_color(move || rgb(theme.get().text))
        .focusable(true)
        .element_ref(&body)
        // A press anywhere takes the focus away, also where the page stays the
        // same (Skip word, Clear). GTK still sends the window's keys here then,
        // but nsh does not promise that of every platform.
        .on_blur(move |_: &()| {
            if wants_keys.get() {
                take_focus();
            }
        })
        // While chording, every key belongs to the engine: Space must settle
        // strokes rather than press a focused button. Text inputs keep their
        // own keys either way.
        .capture_keys(move || {
            if wants_keys.get() {
                KeyCapture::All
            } else {
                KeyCapture::None
            }
        })
        .on_key_down(move |e: &KeyEvent| {
            store.write_if(|m| m.key(&e.code, &e.key, true, e.repeat))
        })
        .on_key_up(move |e: &KeyEvent| store.write_if(|m| m.key(&e.code, &e.key, false, false)))
        .on_layout(move |b: &Bounds<Points>| {
            store.quietly(|m| m.set_window_size([b.size.width.0, b.size.height.0]))
        })
        .child(nav(store))
        .child(
            view()
                .flex_1()
                .flex_col()
                .child(
                    view()
                        .flex_1()
                        .p(px(SPACE_MD))
                        .bg(move || rgb(theme.get().panel))
                        .on_layout(move |b: &Bounds<Points>| {
                            store.width.set(b.size.width.0 - 2.0 * SPACE_MD)
                        })
                        .child(screen(store)),
                )
                .child(status_bar(store)),
        )
}

/// The active screen. Rebuilt only when the screen itself changes; each
/// screen keeps its own regions current.
fn screen(store: Store) -> impl IntoElement {
    #[derive(Clone, Copy, PartialEq)]
    enum Shown {
        Onboarding,
        Screen(Screen),
    }
    let shown = store.select(|m| {
        if m.onboarding() {
            Shown::Onboarding
        } else {
            Shown::Screen(m.settings.screen)
        }
    });
    view().flex_1().child(dynamic(move || match shown.get() {
        Shown::Onboarding => onboarding::page_view(store).into_element(),
        Shown::Screen(Screen::Learn) => learn::page_view(store).into_element(),
        Shown::Screen(Screen::Practice) => practice::page_view(store).into_element(),
        Shown::Screen(Screen::Dictionary) => lookup::page_view(store).into_element(),
        Shown::Screen(Screen::Settings) => settings::page_view(store).into_element(),
    }))
}

fn nav(store: Store) -> impl IntoElement {
    #[derive(Clone, PartialEq)]
    struct Nav {
        theme: Theme,
        pack: String,
        screen: Screen,
        issues: usize,
        enabled: bool,
        walkthrough: bool,
    }
    let nav = store.select(|m| Nav {
        theme: m.theme(),
        pack: m.pack().name.clone(),
        screen: m.settings.screen,
        issues: m.problems().len(),
        enabled: m.settings.enabled,
        walkthrough: m.onboarding(),
    });
    dynamic(move || {
        let n = nav.get();
        let t = n.theme;
        let mut items = view().gap(px(2.0));
        // Not offered during the walkthrough: leaving would have to dismiss it
        // for good, and a stray click must not cost the only explanation of
        // chording. Its own button is the way on.
        let screens: &[Screen] = if n.walkthrough { &[] } else { &Screen::ALL };
        for &screen in screens {
            let selected = n.screen == screen;
            items = items.child(
                selectable(&t, selected, screen.label(), move || {
                    store.write(|m| m.navigate(screen))
                })
                .w_full()
                .h(px(30.0)),
            );
        }
        let mut footer = view().gap(px(SPACE_SM / 2.0));
        if !n.enabled {
            footer = footer.child(small(&t, "translation off", t.mid));
        }
        if n.issues > 0 {
            footer = footer.child(small(&t, &format!("{} file problem(s)", n.issues), t.err));
        }
        view()
            .w(px(NAV_WIDTH))
            .h_full()
            .p(px(SPACE_SM))
            .bg(rgb(t.bg))
            .child(view().h(px(SPACE_SM)))
            .child(heading(&t, "anysteno"))
            .child(muted(&t, &n.pack))
            .child(view().h(px(SPACE_MD)))
            .child(items)
            .child(view().flex_1())
            .child(footer)
            .child(view().h(px(SPACE_SM)))
    })
}

fn status_bar(store: Store) -> impl IntoElement {
    let status = store.select(|m| (m.theme(), [m.typing_status.clone(), m.status.clone()]));
    dynamic(move || {
        let (t, status) = status.get();
        let mut lines: Vec<_> = status.into_iter().filter(|line| !line.is_empty()).collect();
        if lines.is_empty() {
            lines.push("ready".to_string());
        }
        let bar = view()
            .w_full()
            .px(px(SPACE_MD))
            .py(px(6.0))
            .bg(rgb(t.bg));
        lines.iter().fold(bar, |bar, line| bar.child(muted(&t, line)))
    })
}

/// Open the window and run until it closes.
pub fn run(config_dir: String) {
    let [w, h] = DEFAULT_SIZE;
    #[cfg(target_os = "linux")]
    use nsh_platform_linux as backend;
    #[cfg(target_os = "macos")]
    use nsh_platform_macos as backend;
    #[cfg(target_os = "windows")]
    use nsh_platform_windows as backend;
    let options = backend::AppOptions {
        app_id: "dev.anysteno.anysteno".into(),
        title: "anysteno".into(),
        size: (w as i32, h as i32),
        ..Default::default()
    };
    let _ = backend::run_app(backend::AppSource::Rust(root(config_dir)), options);
}

// --- shared widgets ----------------------------------------------------------

/// A block of content on a raised surface, claiming the full width so a stack
/// of cards lines up.
pub fn card(t: &Theme) -> View {
    view()
        .w_full()
        .gap(px(SPACE_SM))
        .bg(rgb(t.surface))
        .border_1()
        .border_color(rgb(t.border))
        .rounded(px(RADIUS))
        .p(px(SPACE_MD))
}

/// A horizontal run of children, vertically centred.
pub fn row() -> View {
    view().flex_row().items_center().gap(px(SPACE_SM))
}

/// Text in a size and colour.
pub fn label(s: &str, size: f32, colour: Colour) -> Text {
    text(s.to_string()).text_size(px(size)).text_color(rgb(colour))
}

/// Monospace text.
pub fn mono(s: &str, size: f32, colour: Colour) -> Text {
    label(s, size, colour).font_family(font::MONO_FAMILY)
}

/// A screen title.
pub fn heading(t: &Theme, s: &str) -> Text {
    label(s, font::HEADING, t.text)
}

/// Secondary explanatory text.
pub fn muted(t: &Theme, s: &str) -> Text {
    label(s, font::SMALL, t.muted)
}

/// Small text in a colour.
pub fn small(_t: &Theme, s: &str, colour: Colour) -> Text {
    label(s, font::SMALL, colour)
}

/// Body text.
pub fn body(t: &Theme, s: &str) -> Text {
    label(s, font::BODY, t.text)
}

/// A labelled number, e.g. "28  wpm".
pub fn stat(t: &Theme, value: &str, name: &str) -> View {
    view()
        .child(mono(value, font::MONO_LG, t.text))
        .child(muted(t, name))
}

/// A flat progress bar.
pub fn progress_bar(t: &Theme, fraction: f32, colour: Colour) -> View {
    let height = 6.0;
    let fraction = fraction.clamp(0.0, 1.0);
    let track = view()
        .w_full()
        .h(px(height))
        .rounded(px(height / 2.0))
        .bg(rgb(blend(t.border, t.bg, 0.3)))
        .overflow_hidden();
    if fraction > 0.0 {
        track.child(
            view()
                .h_full()
                .min_w(px(height))
                .w(relative(fraction))
                .rounded(px(height / 2.0))
                .bg(rgb(colour)),
        )
    } else {
        track
    }
}

/// A small coloured tag.
pub fn chip(t: &Theme, s: &str, colour: Colour) -> View {
    view()
        .bg(rgb(blend(colour, t.bg, 0.8)))
        .border_1()
        .border_color(rgb(blend(colour, t.bg, 0.45)))
        .rounded(px(4.0))
        .px(px(6.0))
        .py(px(2.0))
        .child(label(s, font::SMALL, colour))
}

/// A push button.
pub fn button(t: &Theme, s: &str, on_press: impl Fn() + 'static) -> View {
    let raised = t.raised;
    view()
        .flex_row()
        .items_center()
        .justify_center()
        .px(px(10.0))
        .py(px(6.0))
        .min_h(px(26.0))
        .rounded(px(RADIUS))
        .bg(rgb(t.surface))
        .border_1()
        .border_color(rgb(t.border))
        .cursor_pointer()
        .hover(move |s| s.bg(rgb(raised)))
        .on_press(move || on_press())
        .child(label(s, font::BODY, t.text))
}

/// A label that reads as chosen or not, e.g. one of a set of modes.
pub fn selectable(t: &Theme, selected: bool, s: &str, on_press: impl Fn() + 'static) -> View {
    let (fill, colour) = if selected {
        (blend(t.accent, t.bg, 0.65), t.text)
    } else {
        (t.bg, t.text)
    };
    let raised = t.raised;
    let v = view()
        .flex_row()
        .items_center()
        .px(px(8.0))
        .py(px(4.0))
        .rounded(px(RADIUS))
        .bg(rgb(fill))
        .cursor_pointer()
        .on_press(move || on_press())
        .child(label(s, font::BODY, colour));
    if selected {
        v
    } else {
        v.hover(move |s| s.bg(rgb(raised)))
    }
}

/// A checkbox with its label; the whole row toggles it.
pub fn checkbox(t: &Theme, checked: bool, s: &str, on_toggle: impl Fn(bool) + 'static) -> View {
    let mut tick = view()
        .size(px(16.0))
        .rounded(px(3.0))
        .border_1()
        .border_color(rgb(if checked { t.accent } else { t.border }))
        .bg(rgb(t.surface))
        .items_center()
        .justify_center();
    if checked {
        tick = tick.child(view().size(px(8.0)).rounded(px(2.0)).bg(rgb(t.accent)));
    }
    row()
        .cursor_pointer()
        .on_press(move || on_toggle(!checked))
        .child(tick)
        .child(label(s, font::BODY, t.text))
}

/// Vertical breathing room.
pub fn space(points: f32) -> View {
    view().h(px(points)).flex_shrink_0()
}
