//! The dictionary read backwards: text → the strokes that produce it.
//!
//! The forward dictionary answers "what did I just chord?". Learners need the
//! opposite question — "how do I chord *cat*?" — for lesson hints and for the
//! dictionary browser. A dictionary may spell the same text several ways, so
//! the index also has to pick a *best* one.
//!
//! Entries are keyed by the text a translation *shows* ([`display`]), not by
//! its raw dictionary string, so `{&c}` is found, taught and drilled as `c`.

use std::collections::{HashMap, HashSet};

use crate::dictionary::Dictionary;
use crate::format::display;
use crate::layout::Layout;
use crate::stroke::parse_stroke;

/// One dictionary entry, keeping the strokes split rather than joined so the
/// UI can render each stroke on its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The strokes to chord, in order (`["KAT", "-S"]`).
    pub strokes: Vec<String>,
    /// The text they produce on their own, with Plover formatting applied
    /// (`c` for `{&c}`). Empty for a translation that only changes state,
    /// such as `{-|}`.
    pub text: String,
    /// The raw dictionary string (`{&c}`).
    pub translation: String,
    /// Whether the layout can play these strokes at all. An entry that it
    /// cannot (a misspelt stroke, a key nothing is bound to, the undo stroke)
    /// is kept so that it can be found and corrected, but is never a hint.
    pub chordable: bool,
}

impl Entry {
    /// The dictionary key form (`"KAT/-S"`).
    pub fn key(&self) -> String {
        self.strokes.join("/")
    }

    /// Ordering used to choose between spellings of the same text: fewest
    /// strokes first, then fewest characters, then alphabetical. The final
    /// tiebreak exists so the choice is deterministic across runs — without it
    /// the winner would depend on `HashMap` iteration order.
    fn is_better_than(&self, other: &Entry) -> bool {
        let key = |e: &Entry| {
            let joined = e.key();
            (e.strokes.len(), joined.chars().count(), joined)
        };
        key(self) < key(other)
    }
}

/// How well an entry matched a search query. Lower sorts first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Rank {
    TextExact,
    StrokeExact,
    StrokeExactAnyCase,
    TextPrefix,
    StrokePrefix,
    StrokePrefixAnyCase,
    TextContains,
    StrokeContains,
    StrokeContainsAnyCase,
}

/// An inverted view of a [`Dictionary`], built once per pack.
///
/// Entries are stored once; `best` indexes into `all` rather than cloning, so a
/// large user dictionary doesn't cost a second copy.
#[derive(Debug, Clone, Default)]
pub struct ReverseIndex {
    /// Every entry, sorted by text then key — a stable order for browsing.
    all: Vec<Entry>,
    /// Index in `all` of each text's best chordable spelling, in text order.
    best: Vec<usize>,
}

impl ReverseIndex {
    /// `layout` and `undo_stroke` are the pack's: they decide which entries can
    /// be played.
    pub fn build(dict: &Dictionary, layout: &Layout, undo_stroke: &str) -> Self {
        let unbound: HashSet<&str> = layout.unbound_keys().map(|k| k.id.as_str()).collect();
        let chordable = |stroke: &str| {
            // The engine acts on the undo stroke before it consults the
            // dictionary, even in the middle of an entry.
            stroke != undo_stroke
                && parse_stroke(layout.order(), stroke).is_some_and(|ids| {
                    !ids.is_empty() && !ids.iter().any(|id| unbound.contains(id.as_str()))
                })
        };

        // A dictionary spells its many entries with far fewer distinct strokes.
        let mut known: HashMap<&str, bool> = HashMap::new();

        let mut all: Vec<Entry> = dict
            .entries()
            .map(|(key, translation)| Entry {
                strokes: key.split('/').map(str::to_string).collect(),
                text: display(translation),
                translation: translation.to_string(),
                chordable: key
                    .split('/')
                    .all(|stroke| *known.entry(stroke).or_insert_with(|| chordable(stroke))),
            })
            .collect();
        all.sort_by(|a, b| a.text.cmp(&b.text).then_with(|| a.key().cmp(&b.key())));

        // `all` is text-sorted, so the spellings of one text are neighbours.
        let mut best: Vec<usize> = Vec::new();
        for (i, entry) in all.iter().enumerate().filter(|(_, e)| e.chordable) {
            match best.last_mut() {
                Some(current) if all[*current].text == entry.text => {
                    if entry.is_better_than(&all[*current]) {
                        *current = i;
                    }
                }
                _ => best.push(i),
            }
        }

        Self { all, best }
    }

    /// The best strokes for some text, or `None` if no chordable entry
    /// produces it.
    pub fn strokes_for(&self, text: &str) -> Option<&[String]> {
        self.entry_for(text).map(|e| e.strokes.as_slice())
    }

    /// The best entry for some text.
    pub fn entry_for(&self, text: &str) -> Option<&Entry> {
        let at = self.best.binary_search_by(|&i| self.all[i].text.as_str().cmp(text)).ok()?;
        Some(&self.all[self.best[at]])
    }

    /// Every entry for some text, chordable or not.
    pub fn spellings(&self, text: &str) -> &[Entry] {
        let from = self.all.partition_point(|e| e.text.as_str() < text);
        let len = self.all[from..].partition_point(|e| e.text == text);
        &self.all[from..from + len]
    }

    /// Every entry, sorted by text.
    pub fn entries(&self) -> &[Entry] {
        &self.all
    }

    /// One entry per distinct output text — its best chordable spelling — in
    /// text order. This is the candidate pool for lesson generation: drilling two
    /// spellings of the same word would set a target the drill can't tell
    /// apart.
    pub fn best_entries(&self) -> impl Iterator<Item = &Entry> {
        self.best.iter().map(|&i| &self.all[i])
    }

    pub fn len(&self) -> usize {
        self.all.len()
    }

    pub fn is_empty(&self) -> bool {
        self.all.is_empty()
    }

    /// Search both sides of the dictionary at once — a query matches if it
    /// appears in the text *or* in the strokes, so "cat" and "KAT" both find
    /// the same entry. Letter case never prevents a match, but strokes that
    /// match as typed come first, since a layout may tell two keys apart by
    /// case alone. Results are ordered exact → prefix → substring, then by the
    /// entry ordering. An empty query returns the first `limit` entries.
    pub fn search(&self, query: &str, limit: usize) -> Vec<&Entry> {
        let query = query.trim();
        if query.is_empty() {
            return self.all.iter().take(limit).collect();
        }
        let folded = query.to_lowercase();

        let mut hits: Vec<(Rank, &Entry)> = self
            .all
            .iter()
            .filter_map(|e| rank(e, query, &folded).map(|r| (r, e)))
            .collect();

        // `all` is already sorted, and sort_by is stable, so entries of equal
        // rank keep their alphabetical order.
        hits.sort_by_key(|(rank, _)| *rank);
        hits.into_iter().take(limit).map(|(_, e)| e).collect()
    }
}

/// `folded` is `query` in lower case.
fn rank(entry: &Entry, query: &str, folded: &str) -> Option<Rank> {
    let text = entry.text.to_lowercase();
    let key = entry.key();
    let folded_key = key.to_lowercase();

    if text == folded {
        Some(Rank::TextExact)
    } else if key == query {
        Some(Rank::StrokeExact)
    } else if folded_key == folded {
        Some(Rank::StrokeExactAnyCase)
    } else if text.starts_with(folded) {
        Some(Rank::TextPrefix)
    } else if key.starts_with(query) {
        Some(Rank::StrokePrefix)
    } else if folded_key.starts_with(folded) {
        Some(Rank::StrokePrefixAnyCase)
    } else if text.contains(folded) {
        Some(Rank::TextContains)
    } else if key.contains(query) {
        Some(Rank::StrokeContains)
    } else if folded_key.contains(folded) {
        Some(Rank::StrokeContainsAnyCase)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The index of a dictionary on the English layout.
    fn index(pairs: &[(&str, &str)]) -> ReverseIndex {
        let entries = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string()));
        let dict = Dictionary::from_map(entries.collect());
        let pack = crate::defaults::embedded("en-beginner").unwrap().load().unwrap();
        ReverseIndex::build(&dict, &pack.layout, &pack.undo_stroke)
    }

    #[test]
    fn formatting_is_applied_to_the_text_but_kept_in_the_translation() {
        let idx = index(&[("KR", "{&c}"), ("-G", "{^ing}")]);
        let c = idx.entry_for("c").expect("found by its rendered text");
        assert_eq!(c.translation, "{&c}");
        assert_eq!(idx.strokes_for("ing"), Some(&["-G".to_string()][..]));
        assert_eq!(idx.entry_for("{&c}"), None);
    }

    #[test]
    fn finds_the_strokes_for_a_word() {
        let idx = index(&[("KAT", "cat"), ("HAT", "hat")]);
        assert_eq!(idx.strokes_for("cat"), Some(&["KAT".to_string()][..]));
        assert_eq!(idx.strokes_for("nothing"), None);
    }

    /// The shorter spelling gives `K-T` when its keys are held.
    #[test]
    fn the_best_spelling_is_one_that_can_be_played() {
        let idx = index(&[("KT", "kit"), ("KEUT", "kit"), ("TK-", "dead")]);
        assert_eq!(idx.strokes_for("kit"), Some(&["KEUT".to_string()][..]));
        assert_eq!(idx.strokes_for("dead"), None);
        assert_eq!(idx.spellings("kit").len(), 2);
        assert!(!idx.search("TK-", 10)[0].chordable, "still found, and marked");
    }

    #[test]
    fn splits_multi_stroke_entries() {
        let idx = index(&[("KAT/-S", "cats")]);
        assert_eq!(
            idx.strokes_for("cats"),
            Some(&["KAT".to_string(), "-S".to_string()][..])
        );
    }

    #[test]
    fn prefers_the_fewest_strokes() {
        let idx = index(&[("K/A/T", "cat"), ("KAT", "cat")]);
        assert_eq!(idx.strokes_for("cat"), Some(&["KAT".to_string()][..]));
    }

    #[test]
    fn prefers_the_shorter_stroke_when_counts_tie() {
        let idx = index(&[("KWAT", "cat"), ("KAT", "cat")]);
        assert_eq!(idx.strokes_for("cat"), Some(&["KAT".to_string()][..]));
    }

    /// Equal-cost spellings must resolve the same way every run, regardless of
    /// the dictionary's hash order.
    #[test]
    fn ties_break_deterministically() {
        let entries = [("KAT", "cat"), ("SAT", "cat"), ("PAT", "cat")];
        let first = index(&entries);
        let reversed: Vec<_> = entries.iter().rev().copied().collect();
        let second = index(&reversed);
        assert_eq!(first.strokes_for("cat"), second.strokes_for("cat"));
        assert_eq!(first.strokes_for("cat"), Some(&["KAT".to_string()][..]));
    }

    #[test]
    fn search_matches_text_and_strokes() {
        let idx = index(&[("KAT", "cat"), ("HAT", "hat")]);
        assert_eq!(idx.search("cat", 10).len(), 1);
        assert_eq!(idx.search("KAT", 10)[0].text, "cat");
    }

    #[test]
    fn search_ranks_exact_before_substring() {
        let idx = index(&[("KAT", "cat"), ("KAT/-S", "cats")]);
        let hits = idx.search("cat", 10);
        assert_eq!(hits[0].text, "cat");
        assert_eq!(hits[1].text, "cats");
    }

    #[test]
    fn search_is_case_insensitive_on_text() {
        let idx = index(&[("KAT", "cat")]);
        assert_eq!(idx.search("CAT", 10)[0].text, "cat");
    }

    #[test]
    fn search_finds_strokes_in_any_letter_case() {
        let idx = index(&[("KAT", "cat"), ("kÉ", "け")]);
        for query in ["kat", "Kat", "KAT"] {
            assert_eq!(idx.search(query, 10)[0].text, "cat", "{query}");
        }
        for query in ["kÉ", "ké", "KÉ", "É"] {
            assert_eq!(idx.search(query, 10)[0].text, "け", "{query}");
        }
    }

    /// A layout may tell two keys apart by case alone.
    #[test]
    fn search_puts_the_case_as_typed_first() {
        let idx = index(&[("KA", "カ"), ("KA/A", "カア"), ("kA", "か"), ("kA/A", "かあ")]);
        let texts = |q: &str| idx.search(q, 10).iter().map(|e| e.text.clone()).collect::<Vec<_>>();
        assert_eq!(texts("kA"), ["か", "カ", "かあ", "カア"]);
        assert_eq!(texts("KA"), ["カ", "か", "カア", "かあ"]);
    }

    #[test]
    fn empty_query_browses_alphabetically() {
        let idx = index(&[("HAT", "hat"), ("KAT", "cat")]);
        let hits = idx.search("", 10);
        assert_eq!(hits[0].text, "cat");
        assert_eq!(hits[1].text, "hat");
    }

    #[test]
    fn best_entries_keeps_one_spelling_per_text() {
        // `en-beginner` really does spell "r" two ways; only one may be drilled.
        let idx = index(&[("R", "r"), ("-R", "r"), ("KAT", "cat")]);
        let best: Vec<_> = idx.best_entries().map(|e| e.key()).collect();
        assert_eq!(best, vec!["KAT", "R"]);
    }

    #[test]
    fn search_respects_the_limit() {
        let idx = index(&[("KAT", "cat"), ("HAT", "hat"), ("SAT", "sat")]);
        assert_eq!(idx.search("", 2).len(), 2);
    }
}
