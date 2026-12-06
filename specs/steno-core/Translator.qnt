/// steno-core: Translator — resolving buffered strokes against a dictionary
///
/// @source SRC-1 DESIGN.md "Core modules" → `dictionary`; "Key decisions" → beginner theory (a prefix entry must wait one stroke) (anysteno main @ 7f94883e)
/// @source SRC-2 module docs of crates/steno-core/src/dictionary.rs (multi-stroke keys are joined by `/`; Translation::NoMatch carries one stroke)
/// @source SRC-3 DESIGN.md "Goals" (anysteno main @ 7f94883e)
///
/// Why: the product concept in SRC-3 (usable on any keyboard, in any language, and approachable for
/// beginners so that steno is easier to learn) is what AC decisions here are judged against. Greedy
/// longest match (CommitLongest) follows from it: a learner must be able to predict the output from the
/// strokes alone, and multi-stroke entries arrive with every new language pack and user dictionary, so
/// a shorter entry must never win just because a longer lookahead failed.
/// @story US-01 As a writer, I want multi-stroke entries to win over their single-stroke prefixes and unknown strokes to show up, so that I always see what I chorded.
/// @limit Dictionary loading, user overlays and the engine's undo stroke — out of scope (pack / engine tests).
/// @limit When flush() is called (space / idle) is the engine's decision — here flush is just an action the environment may take at any time.
/// @limit Only one fixed dictionary is modelled (DICT below). It contains a single-stroke entry that prefixes a 2- and a 3-stroke entry, a plain single-stroke entry, a multi-stroke entry whose first stroke is not an entry, and a stroke with no entry at all.
///
/// Human-owned: types / AC pre・post / @rule / Inv_* / Witness_*. AI may write action bodies only.
module Translator {

  // ---------- factors: what one resolve step sees ----------

  /// @factor operation @basis SRC-1 "flush() force-resolves pending strokes"
  type Op = Push | Flush
  /// @factor the buffer at this resolve step @basis SRC-1 "waits while the buffer could still be the prefix of a longer multi-stroke entry"
  type Buf = BufEmpty | Extendable | Final
  /// @factor whether some leading run of the buffer is a dictionary entry @basis SRC-1 "commits the best match", "Unmatched strokes become an explicit NoMatch"
  type Head = Matched | Unmatched

  /// @outcome what the resolve step yields (the first translation of the call, if any)
  type Result = NoOutput | Commits | EmitsNoMatch

  type Input = { op: Op, buf: Buf, head: Head }

  pure val OPS = Set(Push, Flush)
  pure val BUFS = Set(BufEmpty, Extendable, Final)
  pure val HEADS = Set(Matched, Unmatched)

  /// Excluded, because they cannot be the first resolve step of a call:
  /// - Push with an empty buffer (the pushed stroke is in the buffer)
  /// - an empty buffer with a matching head (nothing to match)
  /// - Flush on a Final buffer (a pending buffer is always Extendable or empty — Inv_PendingExtendable)
  pure val ALL_INPUTS: Set[Input] =
    tuples(OPS, BUFS, HEADS)
      .map(t => { op: t._1, buf: t._2, head: t._3 })
      .filter(i => not(i.op == Push and i.buf == BufEmpty))
      .filter(i => not(i.buf == BufEmpty and i.head == Matched))
      .filter(i => not(i.op == Flush and i.buf == Final))

  // ---------- UC-01 translate strokes ----------

  type AC = WaitForLonger | CommitLongest | FlushGivesUpWaiting | NoMatchExplicit | FlushNothingPending
  pure val ACS = Set(WaitForLonger, CommitLongest, FlushGivesUpWaiting, NoMatchExplicit, FlushNothingPending)

  /// WaitForLonger       = UC-01/AC-normal-001 While the buffer could still grow into a longer entry, a push resolves nothing
  ///   @when a stroke is pushed and the buffer is a proper prefix of a longer entry
  ///   @then nothing is emitted; the strokes stay pending
  ///   @basis SRC-1 @witness Witness_CommitShorterAfterWait, Witness_PrefixWithoutEntry
  /// CommitLongest       = UC-01/AC-normal-002 Otherwise the longest leading entry is committed (greedy longest match)
  ///   @given the buffer cannot grow into a longer entry, and some leading run of it is an entry
  ///   @then the longest such run is emitted as Text and removed from the buffer
  ///   @basis SRC-1 @witness Witness_ThreeStroke
  /// FlushGivesUpWaiting = UC-01/AC-alt-001 flush() stops waiting: the longest leading entry is committed now
  ///   @given strokes are pending and some leading run is an entry
  ///   @when flush() is called
  ///   @then the longest such run is emitted as Text
  ///   @basis SRC-1 @witness Witness_FlushResolves
  /// NoMatchExplicit     = UC-01/AC-exc-001 A stroke that starts no entry becomes an explicit NoMatch — never dropped
  ///   @given no leading run of the buffer is an entry, and the buffer cannot (or, on flush, may no longer) grow
  ///   @then the first stroke is emitted as NoMatch and removed from the buffer
  ///   @basis SRC-1, SRC-2 @witness Witness_NoMatchUnknown, Witness_NoMatchAfterWait
  /// FlushNothingPending = UC-01/AC-alt-002 flush() with nothing pending emits nothing
  ///   @basis SRC-1 "force-resolves pending strokes" (with none pending there is nothing to resolve)
  pure def acId(ac: AC): str = match ac {
    | WaitForLonger       => "UC-01/AC-normal-001"
    | CommitLongest       => "UC-01/AC-normal-002"
    | FlushGivesUpWaiting => "UC-01/AC-alt-001"
    | NoMatchExplicit     => "UC-01/AC-exc-001"
    | FlushNothingPending => "UC-01/AC-alt-002"
  }

  pure def pre(ac: AC, i: Input): bool = match ac {
    | WaitForLonger       => i.op == Push and i.buf == Extendable
    | CommitLongest       => i.buf == Final and i.head == Matched
    | FlushGivesUpWaiting => i.op == Flush and i.buf == Extendable and i.head == Matched
    | NoMatchExplicit     => i.head == Unmatched and (i.buf == Final or (i.op == Flush and i.buf == Extendable))
    | FlushNothingPending => i.op == Flush and i.buf == BufEmpty
  }

  pure def post(ac: AC, i: Input): Result = match ac {
    | WaitForLonger       => NoOutput
    | CommitLongest       => Commits
    | FlushGivesUpWaiting => Commits
    | NoMatchExplicit     => EmitsNoMatch
    | FlushNothingPending => NoOutput
  }

  pure def decide(i: Input): Result =
    ACS.fold(NoOutput, (acc, ac) => if (pre(ac, i)) post(ac, i) else acc)

  /// @rule R-01 @basis SRC-1 "Unmatched strokes become an explicit NoMatch (never silently dropped)"
  /// A step that has strokes and may not wait always emits something
  pure val R01: bool = ALL_INPUTS.forall(i =>
    (i.buf == Final or (i.op == Flush and i.buf != BufEmpty)) implies decide(i) != NoOutput)

  // ---------- the modelled dictionary ----------
  //
  // Encoding note (not behaviour): a stroke sequence is a record of three
  // fixed slots plus a length, not a List. With List keys, symbolic slices and
  // a list-keyed Map, `quint verify` (Apalache) needed 100 s for 3 steps and
  // exceeded trs's 600 s limit at the default 10. Slots past `n` are padding
  // and are never read.

  type Stroke = A | B | C | D
  pure val STROKES = Set(A, B, C, D)

  type Seq = { n: int, s1: Stroke, s2: Stroke, s3: Stroke }
  pure val MAX_LEN = 3

  pure val seq0: Seq = { n: 0, s1: A, s2: A, s3: A }
  pure def seq1(a: Stroke): Seq = { n: 1, s1: a, s2: A, s3: A }
  pure def seq2(a: Stroke, b: Stroke): Seq = { n: 2, s1: a, s2: b, s3: A }
  pure def seq3(a: Stroke, b: Stroke, c: Stroke): Seq = { n: 3, s1: a, s2: b, s3: c }

  type Entry = { key: Seq, text: str }

  /// A → a, A/B → ab, A/B/C → abc (prefix chain); B → b; C/D → cd (C alone is no entry); D has no entry.
  pure val DICT: Set[Entry] = Set(
    { key: seq1(A), text: "a" },
    { key: seq2(A, B), text: "ab" },
    { key: seq3(A, B, C), text: "abc" },
    { key: seq1(B), text: "b" },
    { key: seq2(C, D), text: "cd" },
  )

  /// the first m strokes of x and y agree
  pure def samePrefix(x: Seq, y: Seq, m: int): bool =
    (m < 1 or x.s1 == y.s1) and (m < 2 or x.s2 == y.s2) and (m < 3 or x.s3 == y.s3)

  /// the first m strokes of b are exactly an entry's key
  pure def isEntryPrefix(b: Seq, m: int): bool =
    m <= b.n and DICT.exists(e => e.key.n == m and samePrefix(b, e.key, m))

  /// b is a proper prefix of a longer entry
  pure def extendable(b: Seq): bool =
    DICT.exists(e => e.key.n > b.n and samePrefix(b, e.key, b.n))

  /// length of the longest leading run of b that is an entry (0 if none)
  pure def longestMatch(b: Seq): int =
    if (isEntryPrefix(b, 3)) 3 else if (isEntryPrefix(b, 2)) 2 else if (isEntryPrefix(b, 1)) 1 else 0

  pure def textOf(b: Seq, m: int): str =
    DICT.fold("", (t, e) => if (e.key.n == m and samePrefix(b, e.key, m)) e.text else t)

  pure def take(b: Seq, m: int): Seq = { ...b, n: m }

  pure def drop(b: Seq, m: int): Seq =
    if (m == 0) b
    else if (m == 1) { n: b.n - 1, s1: b.s2, s2: b.s3, s3: A }
    else if (m == 2) { n: b.n - 2, s1: b.s3, s2: A, s3: A }
    else seq0

  pure def snoc(b: Seq, s: Stroke): Seq =
    if (b.n == 0) seq1(s) else if (b.n == 1) { ...b, n: 2, s2: s } else { ...b, n: 3, s3: s }

  pure def toList(b: Seq): List[Stroke] =
    if (b.n == 0) List() else if (b.n == 1) [b.s1] else if (b.n == 2) [b.s1, b.s2] else [b.s1, b.s2, b.s3]

  pure def bufOf(b: Seq): Buf =
    if (b.n == 0) BufEmpty else if (extendable(b)) Extendable else Final
  pure def headOf(b: Seq): Head =
    if (longestMatch(b) > 0) Matched else Unmatched

  type Translation = Text({ strokes: List[Stroke], text: str }) | NoMatch(Stroke)

  pure def strokeCount(t: Translation): int = match t { | Text(x) => x.strokes.length() | NoMatch(s) => 1 }

  type Resolved = { rest: Seq, outs: List[Translation], stop: bool }

  /// Repeat resolve steps (each decided by the table) until the buffer is empty or a step waits.
  pure def resolve(start: Seq, op: Op): Resolved =
    0.to(MAX_LEN).fold({ rest: start, outs: List(), stop: false }, (acc, iter) => {
      val b = acc.rest
      if (acc.stop or b.n == 0) acc
      else match decide({ op: op, buf: bufOf(b), head: headOf(b) }) {
        | NoOutput => { ...acc, stop: true }
        | Commits => {
            val m = longestMatch(b)
            { rest: drop(b, m),
              outs: acc.outs.append(Text({ strokes: toList(take(b, m)), text: textOf(b, m) })),
              stop: false }
          }
        | EmitsNoMatch =>
            { rest: drop(b, 1), outs: acc.outs.append(NoMatch(b.s1)), stop: false }
      }
    })

  // ---------- state ----------

  /// Strokes buffered awaiting disambiguation (SRC-1 "buffers strokes"; Translator::pending)
  /// @observe
  var pending: List[Stroke]
  /// Translations returned by the last push / flush
  /// @observe
  var out: List[Translation]

  // model state (not observed): `pending` in slot form
  var buf: Seq
  // ghost state for invariants / witnesses
  /// strokes the last push / flush had to resolve (pending before, plus the pushed stroke)
  var lastIn: int
  var lastWasFlush: bool

  action init = all {
    buf' = seq0, pending' = List(), out' = List(),
    lastIn' = 0, lastWasFlush' = false,
  }

  action apply(op: Op, b: Seq): bool = {
    val r = resolve(b, op)
    all {
      buf' = r.rest,
      pending' = toList(r.rest),
      out' = r.outs,
      lastIn' = b.n,
      lastWasFlush' = (op == Flush),
    }
  }

  action push(s: Stroke): bool = all {
    buf.n < MAX_LEN,
    apply(Push, snoc(buf, s)),
  }

  action flush = all {
    apply(Flush, buf),
  }

  action step = any {
    nondet s = STROKES.oneOf()
    push(s),
    flush,
  }

  // ---------- invariants (human-owned) ----------

  /// @rule R-02 @basis SRC-1 "waits while the buffer could still be the prefix of a longer multi-stroke entry, otherwise commits"
  /// Strokes stay pending only while they could still become a longer entry
  val Inv_PendingExtendable: bool = buf.n > 0 implies extendable(buf)
  /// @rule R-03 @basis SRC-1 "never silently dropped"
  /// On every push / flush, each stroke it had to resolve comes out exactly once or stays pending. Stated per step, so it needs no unbounded counter; order is checked per step by conform.
  val Inv_NoStrokeDropped: bool = lastIn == out.foldl(0, (k, t) => k + strokeCount(t)) + pending.length()
  /// @rule R-04 @basis SRC-1 greedy longest match
  /// Text is only ever emitted for a dictionary entry, with that entry's text
  val Inv_TextIsEntry: bool = out.foldl(true, (ok, t) => ok and match t {
    | Text(x) => DICT.exists(e => toList(e.key) == x.strokes and e.text == x.text)
    | NoMatch(s) => true
  })

  // ---------- witnesses ----------

  pure def has(l: List[Translation], t: Translation): bool = l.foldl(false, (found, u) => found or u == t)

  /// @ac UC-01/AC-normal-002 the 3-stroke entry wins over its 1- and 2-stroke prefixes
  val Witness_ThreeStroke: bool = has(out, Text({ strokes: [A, B, C], text: "abc" }))
  /// @ac UC-01/AC-normal-001 A waited (it prefixes A/B), then a non-continuing stroke made it commit alone
  val Witness_CommitShorterAfterWait: bool = has(out, Text({ strokes: [A], text: "a" })) and not(lastWasFlush)
  /// @ac UC-01/AC-normal-001 C (no entry by itself) waited for D
  val Witness_PrefixWithoutEntry: bool = has(out, Text({ strokes: [C, D], text: "cd" }))
  /// @ac UC-01/AC-exc-001 a stroke with no entry at all
  val Witness_NoMatchUnknown: bool = has(out, NoMatch(D))
  /// @ac UC-01/AC-exc-001 C waited for D, but something else came: C becomes NoMatch
  val Witness_NoMatchAfterWait: bool = has(out, NoMatch(C))
  /// @ac UC-01/AC-alt-001 flush resolved a waiting entry
  val Witness_FlushResolves: bool = lastWasFlush and out.length() > 0 and match out[0] { | Text(x) => true | NoMatch(s) => false }
}
