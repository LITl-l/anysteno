# anysteno — Design

## Goals

Cross-platform (Linux/Windows/macOS) stenography for **any keyboard** and **any
language**, delivered as a fast, tiny, single binary that is also a gentle
trainer for beginners. English and Japanese ship officially; more languages are
data, not code.

## Layering

The overriding principle is to isolate everything hard-to-test (OS input,
injection, GUI) from the logic, so the logic can be exhaustively unit-tested and
is identical on every OS.

```
┌──────────────────────────────────────────────────────────┐
│ steno-app (nsh)    screens · keyboard view · routing      │
├──────────────────────────────────────────────────────────┤
│ platform           capture (rdev grab/listen) · inject     │  thin OS shims
│                    (enigo: X11 + Wayland)                  │
├──────────────────────────────────────────────────────────┤
│ steno-core         pure engine, NO I/O, NO OS deps        │  fully tested
│   pack → layout → chord → stroke → dictionary → engine     │
│   + format · reverse index · curriculum/drill · stats      │
└──────────────────────────────────────────────────────────┘
```

Only `capture`, `devices` and `inject` touch the OS keyboard; only `app` touches the
screen. `steno-core` depends on nothing but `serde`.

## Core modules

- **`stroke`** — `StenoKey` (id, letter, bank) and `render_stroke`, which turns a
  set of pressed key ids into a canonical stroke string, applying the steno
  hyphen rule (a `-` separates the hands when a chord has no middle/vowel key).
  `parse_stroke` is its inverse, recovering the key ids from a stroke string.
  That direction is what lets the UI show *which keys to press* for a word, and
  what lets the shipped packs be checked for strokes that can never be chorded.
- **`layout`** — physical key name → steno key id, plus the ordered key list.
  Physical keys use platform-neutral names (`"KeyS"`, `"SemiColon"`), so the core
  never sees an OS type.
- **`chord`** — `ChordAccumulator`. Presses grow the current chord; the chord is
  emitted when the **last** held key is released. This tolerates staggered
  presses, which is what makes ordinary keyboards usable.
- **`dictionary`** — `Dictionary` (stroke→text with a derived prefix index) and
  `Translator`, which buffers strokes and resolves them with **greedy longest
  match**: it waits while the buffer could still be the prefix of a longer
  multi-stroke entry, otherwise commits the best match. Unmatched strokes become
  an explicit `NoMatch` (never silently dropped). `flush()` force-resolves
  pending strokes (on space/idle).
- **`pack`** — loads a `Pack` (layout + dictionary + meta) from TOML/JSON, with an
  optional `user.json` overlay that wins over shipped entries. Errors are typed
  (`PackError`) so the app keeps the previous pack and shows why.
- **`engine`** — the single façade the app uses. Owns the pack, accumulator and
  translator; converts raw `KeyEvent`s into `EngineOutput` (stroke + translations
  + what an undo removes). Handles enable/disable and the pack's undo stroke.
- **`format`** — `Formatter`, which interprets Plover's translation language:
  attach (`{^}`, `{^ing}`), glue (`{&a}`, bare numbers), case (`{-|}`, `{>}`,
  `{<}` and their retro forms), punctuation (`{.}`, `{,}` …) and retro spacing
  (`{*!}`, `{*?}`), with full-state undo. Each step returns the rendered text
  and the minimal edit to reach it (backspaces, then text to type), so a caller
  driving a keyboard never retypes what is already there. `{*!}` / `{*?}` act on
  the rendered text rather than on earlier translations as Plover's do. Key
  presses (`{#…}`) and orthography rules are out of scope. A pack's
  `spaces = false` (Japanese) makes every fragment join the text directly.
  `display` renders one translation on its own (`{&c}` → `c`); that is the
  text lessons, the reverse index and drills work with.
- **`reverse`** — `ReverseIndex`, the dictionary read backwards: text → the
  strokes that write it. A dictionary may spell the same text several ways, so
  it also picks a *best* one (fewest strokes, then fewest characters, then
  alphabetical — the last tiebreak makes the choice independent of hash order)
  among those the layout can play. An entry it cannot play is still listed in the
  dictionary browser, marked, so that a slip in a `user.json` can be found.
  Backs the dictionary browser and every stroke hint.
- **`lesson`** — `Curriculum::derive` generates a progression from a pack alone,
  and `Drill` runs one, judging each stroke itself. The translator's greedy
  match would hold a right answer back whenever it also starts a longer entry,
  and join it to the next one; a drill knows which word it is waiting for. See
  [Generated curricula](#generated-curricula).
- **`stats`** — `SessionStats`: WPM and accuracy. Clock-free; the caller supplies
  elapsed milliseconds, which keeps `std::time` out of the core and lets tests
  assert exact rates instead of sleeping.
- **`defaults`** — the official packs embedded via `include_str!`, so the app
  works with zero setup.

## Data flow

```
nsh events (window focused)  ─┐
rdev grab   (keys consumed)  ─┼─▶ engine.on_key ─▶ EngineOutput ─▶ [StenoEvent]
rdev listen (keys observed)  ─┘                                         │
                                        ┌───────────────────────────────┴──┐
                                        ▼                                  ▼
                              Learn: judge against            Practice: append to the
                              the drill target                page, and inject if enabled
keyboard view (held keys / hint chord) redraws every event
```

Engine output is normalised into a list of `StenoEvent`s (`Stroke`, `Text`,
`NoMatch`, `Undo`) before any screen sees it. Screens therefore never touch the
engine, the capture thread or the injector — they consume a list of things that
happened, which is what keeps them small enough to be obviously correct without
a UI test harness.

## Generated curricula

Lessons are **generated, not authored**. Requiring a hand-written lesson plan per
language would break the project's central promise that a language is just a
folder, so the progression is derived from the two files that already exist:

1. Walk `layout.order()` — already grouped by hand — and introduce keys a few at
   a time. The middle bank goes second, straight after the first group of
   left-hand keys: it is by definition the bank that joins the hands, which in
   practice means the vowels, and almost nothing is reachable without one.
   Teaching it early is what makes lesson two produce words instead of letters.
2. A lesson drills the dictionary entries reachable with the keys taught so far
   that also use at least one key just introduced.
3. Chunks that reach too few entries carry their keys into the next lesson —
   Japanese has no consonant-only entries at all, so its first chunk would
   otherwise be empty.
4. Entries that overflow a lesson's item cap become **review lessons** at the
   end. Without this they would be lost: every key is taught by the last lesson,
   so no later lesson would ever pick them up.

Candidates are deduplicated by rendered output *text*, not by stroke.
`en-beginner` spells "r" both as `R` and `-R` (both `{&r}`), and a drill can only check the text that came
out, not which key produced it — offering both would set a target that cannot be
marked wrong.

A lesson counts as finished once one of its words was answered correctly. The
bar is that low because skipping is a fair way through words one already knows;
with no right answer at all, "finished" would say nothing. Progress is a count,
so finishing a lesson finishes every one before it. The summary of a lesson that
does not count therefore offers to repeat it but not to go on, which would bypass
the rule; the lesson list still opens any lesson.

## Key decisions & trade-offs

- **Chording, not sequential typing.** Required for "any keyboard" and real
  steno feel. Cost: needs press/release events and some keyboards limit
  simultaneous keys; short chords are fine on virtually all keyboards.
- **Beginner theory = standard Plover geometry + a tiny curated dictionary.**
  Recognisable mechanics, but small and intuitive. The default English dict is
  deliberately **single-stroke only** so common words fire instantly (a word that
  is also the prefix of a multi-stroke entry must wait one stroke — avoided by
  design). Multi-stroke support still exists and is unit-tested.
- **Two input paths, one engine.** In-app reads the nsh window's key events (no OS
  permission, no double-typing because no text widget is focused); system-wide
  reads a global `rdev` capture thread and injects via `enigo`.
- **Suppression by grabbing, with observing as the fallback.** `rdev::grab`
  consumes the keys it takes: on Linux via evdev, on Windows a low-level hook,
  on macOS a `CGEventTap`. When it fails, usually because the OS withholds
  permission, anysteno drops to `rdev::listen` — observing only — and gives the
  reason instead of pretending the keys were held back. evdev sits below the
  display server, but rdev 0.5.3 also opens an X display to grab, and its Linux
  `listen` is XRecord, so a Wayland session without XWayland has neither. That
  is `Status::Unavailable`, not a kind of observing: observing promises that
  keystrokes still arrive.
- **Only the pack's own keys are ever consumed, and the policy fails open.** The
  decision lives in `capture::Policy`, which is shared with the capture thread
  and read on every keystroke. Anything unbound — Escape, modifiers, Tab,
  function keys — always passes through, so a capture cannot trap the user; and
  a poisoned lock resolves to "pass the key on", because letting a keystroke
  through is an annoyance while swallowing one is not.
- **A key pressed under a modifier belongs to the other application.** Taking it
  would eat shortcuts, and the chord it completes would be typed as shortcuts
  too. A modifier that joins a chord voids it. Shift counts as a modifier,
  because the application capitalises what is typed while it is held, so the
  page and the application would disagree; Plover passes it on as well.
  `route::Router` decides this per key press and lets every key-up follow its
  key-down, since an application that sees only one of them has a stuck key.
- **Typing and the user's own key presses take turns.** They happen on different
  threads. A `Gate` between them holds a key press back until the text chorded
  before it has been typed (on Linux, for at most a second), so Ctrl+A selects
  the whole word and not half of it. No key is typed while a modifier is down.
  Text caught by a modifier anyway is dropped, not typed later: by then the
  shortcut may have selected something it would replace. Windows and macOS
  cannot wait, because the hook would block the very typing it waits for or be
  switched off for being slow, so there a fast shortcut can cost a word.
- **Grab is confirmed by the absence of failure, and only until it fails.** There
  is no success signal, so the status stays `NotStarted` until a grace period
  passes with no error, and only then becomes `Suppressing`. Grab can still fail
  after that, or end without an error, so the capture is polled for as long as
  the user is in system-wide mode; a capture thread that has ended counts as a
  failure whether or not it gave a reason.
- **A grab that worked is started again when it ends.** rdev 0.5.3 opens every
  device that is plugged in at once, before udev has made it readable, and ends
  the grab over the error; stopping and continuing the process ends it as well.
  One thread runs every attempt, so two grabs never compete, and the attempts
  are few, with growing pauses, before anysteno falls back to observing and says
  so. A grab refused at the start is not retried: that is a missing permission.
  Keys pressed during the pause, about half a second, reach the other
  application as they are.
- **Capture starts with no key down.** On Linux a grab takes the keyboard away
  from the display server, which then never hears that a held key was let go and
  repeats it for ever. The kernel is asked which keys are down, and the grab
  waits for none. A key pressed in the instant between is let go through the X
  server's test keyboard when it comes up.
- **Extensibility via files, not plugins.** A language is a folder; adding one
  never recompiles the binary. This satisfies "extend itself" and "user
  customizable dictionary" with one mechanism.
- **The keyboard picture lives in the app, not the core.** `steno-core` must not
  learn what a keyboard looks like. The geometry table is keyed by the same
  platform-neutral names `layout.toml` uses, so one table renders every pack.
- **Output goes through the formatter, and the formatter's edits are what get
  typed.** The Practice page is the formatter's text; injection sends each step's
  backspaces and new text, so undo and retro operators (`{*-|}`) correct the
  other application the same way they correct the page. An edit that fails is
  taken off the page again, or cut to the part that was sent, so the two stay
  alike.
- **Undo ends where anysteno's own text does.** Undo and retro operators are
  backspaces, and those delete whatever is in front of the cursor. So the page
  is cut (`Model::cut_undo`) whenever something else may have changed what that
  is: a mode or screen change, a click, or any key that went to the other
  application, including every chord key while only observing. The text before
  the cut stays on the page, out of reach; only a pending capital survives, so
  that a full stop, Return and the next sentence still work. A touchpad tap, a
  touchscreen, a window that takes the focus by itself, and a key rdev has no
  name for (the extra keys of ISO and Japanese keyboards) cannot be seen from
  here.
- **Undo removes the last waiting stroke before anything written.** A stroke
  that waits for a longer entry has written nothing, so taking it back must not
  touch the page, nor send a backspace to another application. It goes one
  stroke at a time, as in Plover: the strokes before a slip are usually right,
  and the screen shows which ones still wait. A drill, which keeps its own
  waiting strokes, follows the same rule. A cut leaves a waiting stroke alone:
  there is no text of it that could be out of reach, and dropping it would lose
  a word.
- **A bare single character means what its file meant by it.** Packs from before
  Plover formatting spell with bare characters; in a Plover dictionary a bare `a`
  is a word. Files the user edited are never converted, so `pack.rs` decides at
  load, per file: where `{&…}` entries outnumber bare characters they are words,
  elsewhere they are read as joining. Counting glue rather than looking for any
  operator means that adding `{^ing}` to an old `user.json` does not re-space its
  letters. The cost is a Plover-style file with no glue, whose `a` joins; `a{}`
  is a word in either kind.
- **System-wide words always lead with a space.** Whether a word is the first
  one is answerable for anysteno's own buffer and unanswerable for someone
  else's document, so injection follows the usual steno space-before convention
  (a formatter started with `continuing()`) rather than guessing from local
  state and running words together.
- **Shipped packs on disk are refreshed only when untouched.** The official
  packs are written to the config folder once and the user may edit them, so a
  file is replaced only when it is a version an earlier release shipped
  (`defaults::SUPERSEDED`), or the beginning of a shipped version that no longer
  loads, which is what an interrupted write leaves. Without this, a release that
  changes a shipped pack would never reach anyone who already ran anysteno. Line
  ends do not count: `.gitattributes` keeps the embedded files at LF everywhere,
  but earlier Windows builds wrote CRLF.
- **Injection is confined to the Practice screen.** A drill's answers appearing
  in whatever window happens to be behind anysteno would be a nasty surprise.
- **Kana are embedded, kanji are not.** A ~36 KB subset of Noto Sans CJK (CJK
  punctuation, hiragana, katakana, and the kanji the shipped pack's metadata
  uses) makes Japanese work on a machine with no fonts installed. A full CJK
  face is several times the size of the whole binary, so a system font is still
  used for anything the subset lacks (kanji), through the platform's font
  fallback. A unit test
  asserts, through a rasterizer that demands outlines, that every character the
  shipped packs can emit actually has an outline.

## Testing

`steno-core` has 121 unit tests covering hyphenation, stroke parsing and its
round-trip against rendering, chord accumulation (including
staggered/duplicate/reset), greedy multi-stroke translation, pack
parsing/errors/overlays, reverse-index ranking and tie-breaking, curriculum
generation against both shipped packs, drill state, statistics, and
recognising superseded shipped files, plus 44 integration tests: 36 for the
formatter in `tests/format.rs`, including undo replayed over multi-byte text and
unspaced languages, seven in `tests/bare_characters.rs` for dictionaries that
spell with bare characters, and one in `tests/format_memory.rs` that counts
allocations to keep undo history linear. The `steno-app` layer adds 157: one
headless test per screen and for the keyboard view, chords, formatted output in
English and Japanese, text fields, file problems, drills and lookup in packs other
than the shipped ones, the walkthrough, moving between screens, and what stays in
the window (46, through `nsh_testing::Headless` and the model), packs that spell
with bare characters (6), damaged, missing and unwritable files (23), settings
migration, progress tracking and refreshing shipped packs (5), the embedded
font's coverage of the shipped packs (2), the keyboard drawing (2), theme colour
blending (1), physical key mapping (5), the suppression policy (7), when a grab is
restarted and what the user is told when capture fails (18, on a fake capture),
where each key press goes (12), the order between the user's keys and typed text
(5), which held keys delay a grab (2), what an edit types (4), and the page, the
undo and a stand-in for the other application staying alike (19). They need no
display and run in about five seconds.

Two invariants are asserted against the shipped packs specifically:

- **every stroke is chordable** — each dictionary key must parse in its layout
  *and* render back to itself. This caught four dead entries (`HELP`, `PEST`,
  `REST`, `TEST`): `-S` sorts after `-T` in the right bank, so chording "PEST"
  produces the stroke `PETS`, which was never in the dictionary. Those words
  could not be typed at all.
- **every word is taught somewhere** — no dictionary entry may be dropped by
  curriculum generation.

`steno-app` also unit-tests the suppression policy — including that an inactive
or empty policy consumes nothing, that unbound keys always pass through, and
that a poisoned lock fails open — because that logic decides whether a
keystroke reaches the rest of the system, and it is the part of the capture
path that is ours rather than rdev's.

The headless UI tests cannot hold several keys at once, so chords there are
checked against the steno-core model; real chording is validated by launching
the app and driving it.

Separately from the unit tests, `specs/` holds Quint specs for the chord
accumulator and the translator, written from this document rather than from the
code, and checked against the real implementation with
[trs](https://github.com/LITl-l/trs) (see `specs/README.md`). Their first run
found that the translator was not doing the greedy longest match described
above; that was fixed in the code.

### What is not covered by tests

The OS bindings themselves: `rdev::grab` cannot run without `/dev/input`, and
enigo's Wayland backend needs a live compositor session. Those paths are
exercised only by running anysteno on a real desktop. What *is* covered is
everything around them — the policy that decides what to consume, the fallback
when a backend fails, when a grab is restarted, and that the failure reaches the
screen. The advice given for each grab error is covered for macOS only.

## Build

A Nix `shell.nix`/`flake.nix` provides the Rust toolchain and the Linux system
libraries (GTK >= 4.14 for nsh, XTest for rdev/enigo, and `libevdev` for the
suppressing capture backend). Release profile is
tuned for size (`opt-level="z"`, LTO, `strip`, `panic="abort"`): a ~7.6 MB
single binary on Linux with the native (nsh) UI.

Key suppression, Wayland injection and built-in kana together cost about 140 KB
— evdev and the Wayland virtual-keyboard protocol are both small, and the font
subset is 36 KB.

enigo's desktop-portal (`libei`) backend was enabled during this work and then
removed: it `unwrap()`s a D-Bus error when no portal is running, which kills the
app on any machine without one, and `panic = "abort"` makes that unrecoverable.
It cost a crash on the first switch to system-wide mode and was caught by
running the app, not by the test suite.
