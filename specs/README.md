# specs

Behaviour specs for `steno-core`, written in Quint for [trs](https://github.com/LITl-l/trs).
They are written from `DESIGN.md` / `README.md`, not from the Rust, so that
`trs conform` can catch the code drifting away from what the docs promise.

| Spec | Covers | Adapter mode |
|---|---|---|
| `steno-core/ChordAccumulator.qnt` | a chord is emitted when the last held key is released; staggered and rolled presses; reset | `chord` |
| `steno-core/Translator.qnt` | greedy longest match, waiting on prefixes, explicit `NoMatch`, `flush()` | `translator` |

The adapter, `crates/steno-core/examples/trs_adapter.rs`, only translates between
trs's JSON Lines and the public API. It never decides what the right answer is.

## Running

trs is not a dependency of this repo; take it from its own flake.

```sh
nix develop --command cargo build -p steno-core --example trs_adapter
ADAPTER="$PWD/target/debug/examples/trs_adapter"

trs check  specs/steno-core/ChordAccumulator.qnt
trs matrix specs/steno-core/ChordAccumulator.qnt
trs conform specs/steno-core/ChordAccumulator.qnt --adapter "$ADAPTER chord" \
  --traces 200 --max-steps 20 --record .trs-out/chord

trs check  specs/steno-core/Translator.qnt
trs matrix specs/steno-core/Translator.qnt
trs conform specs/steno-core/Translator.qnt --adapter "$ADAPTER translator" \
  --record .trs-out/translator
```

The chord spec needs `--traces 200 --max-steps 20`: with the defaults (20 × 10), random
traces rarely produce a rolled chord, and `Witness_RolledChord` comes back
`unexercised`. `--record` must point outside any directory the adapter needs.
`.trs-out/` is gitignored.

`trs check` on the Translator takes 10–16 minutes, because Apalache verifies 9 properties to depth 10.
The ChordAccumulator check takes under a minute.

Exit codes: `0` no findings, `1` findings, `2` trs could not check (this is not a pass).

The Translator conform currently exits `1`. When a waiting buffer such as `A, B` is followed by a
stroke that cannot extend it, steno-core commits the strokes one at a time (`a`, `b`). It never
commits the longest leading entry (`ab`), which is what DESIGN.md's "greedy longest match"
promises. Replay it with `push A → push B → push D`.
