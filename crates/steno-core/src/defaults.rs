//! The official packs, embedded in the binary so anysteno works out of the box
//! with zero setup. They are also written to the user config dir on first run
//! (by the app) so users can read and customize them.
//!
//! The app never overwrites a file the user may have edited, so a copy written
//! by an earlier release would otherwise stay on disk forever. [`SUPERSEDED`]
//! lists the earlier shipped versions: a file on disk that is one of them was
//! never touched by the user and can be replaced with the current one
//! ([`is_superseded`]). The same goes for a file whose writing was interrupted
//! ([`EmbeddedPack::is_cut_short`]).
//!
//! Line ends do not count in either comparison. Windows builds used to embed,
//! and so write, these files with CRLF.

use crate::pack::{Pack, PackError};

/// One embedded pack's raw files.
pub struct EmbeddedPack {
    pub code: &'static str,
    pub pack_toml: &'static str,
    pub layout_toml: &'static str,
    pub dict_json: &'static str,
}

impl EmbeddedPack {
    /// Parse this embedded pack (no user overlay).
    pub fn load(&self) -> Result<Pack, PackError> {
        Pack::from_strs(self.pack_toml, self.layout_toml, self.dict_json, None)
    }

    /// The pack's files, by the name they have on disk.
    pub fn files(&self) -> [(&'static str, &'static str); 3] {
        [
            ("pack.toml", self.pack_toml),
            ("layout.toml", self.layout_toml),
            ("dict.json", self.dict_json),
        ]
    }

    /// Whether `contents` is what an interrupted write of `file` leaves: the
    /// beginning of a shipped version, and no longer usable. A cut that still
    /// loads may be a user who deleted the last lines, so it is not claimed.
    pub fn is_cut_short(&self, file: &str, contents: &[u8]) -> bool {
        let mut shipped = self
            .files()
            .into_iter()
            .chain(
                SUPERSEDED
                    .iter()
                    .filter(|(code, ..)| *code == self.code)
                    .map(|&(_, name, text)| (name, text)),
            )
            .filter(|(name, _)| *name == file);
        // A cut can also fall between the two bytes of a line end.
        let start = with_lf(contents.strip_suffix(b"\r").unwrap_or(contents));
        let cut = |text: &str| {
            let text = with_lf(text.as_bytes());
            start.len() < text.len() && text.starts_with(&start)
        };
        if !shipped.any(|(_, text)| cut(text)) {
            return false;
        }
        let Ok(contents) = std::str::from_utf8(contents) else {
            return true;
        };
        let [pack, layout, dict] = self
            .files()
            .map(|(name, text)| if name == file { contents } else { text });
        Pack::from_strs(pack, layout, dict, None).is_err()
    }
}

/// Files shipped by earlier releases and since replaced: (pack code, file
/// name, contents). Add the old contents here whenever a shipped file changes.
pub const SUPERSEDED: &[(&str, &str, &str)] = &[
    // Before fingerspelling covered the whole alphabet (#2).
    (
        "en-beginner",
        "dict.json",
        include_str!("../superseded/en-beginner/dict.json.1"),
    ),
    // Before the unchordable entries HELP, PEST, REST and TEST were removed (#3).
    (
        "en-beginner",
        "dict.json",
        include_str!("../superseded/en-beginner/dict.json.2"),
    ),
    // Before fingerspelling became Plover glue (`{&c}`).
    (
        "en-beginner",
        "dict.json",
        include_str!("../superseded/en-beginner/dict.json.3"),
    ),
    // Before `spaces = false`.
    (
        "ja-beginner",
        "pack.toml",
        include_str!("../superseded/ja-beginner/pack.toml.1"),
    ),
];

/// Whether `contents` is an earlier shipped version of `file` in the official
/// pack `code`, line ends aside, and so safe to replace with the current one.
pub fn is_superseded(code: &str, file: &str, contents: &str) -> bool {
    let contents = with_lf(contents.as_bytes());
    SUPERSEDED
        .iter()
        .any(|&(c, f, old)| c == code && f == file && with_lf(old.as_bytes()) == contents)
}

/// `text` with every CRLF turned into LF. Bytes, because a cut can leave half a
/// character.
fn with_lf(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    for (i, &byte) in text.iter().enumerate() {
        if byte != b'\r' || text.get(i + 1) != Some(&b'\n') {
            out.push(byte);
        }
    }
    out
}

macro_rules! embed {
    ($code:literal, $dir:literal) => {
        EmbeddedPack {
            code: $code,
            pack_toml: include_str!(concat!("../packs/", $dir, "/pack.toml")),
            layout_toml: include_str!(concat!("../packs/", $dir, "/layout.toml")),
            dict_json: include_str!(concat!("../packs/", $dir, "/dict.json")),
        }
    };
}

/// All packs shipped with the binary.
pub const EMBEDDED: &[EmbeddedPack] = &[
    embed!("en-beginner", "en-beginner"),
    embed!("ja-beginner", "ja-beginner"),
];

/// Find an embedded pack by its code.
pub fn embedded(code: &str) -> Option<&'static EmbeddedPack> {
    EMBEDDED.iter().find(|p| p.code == code)
}

/// Parse every embedded pack. Panics only if a *shipped* pack is malformed,
/// which a test guards against.
pub fn load_all() -> Vec<Pack> {
    EMBEDDED
        .iter()
        .map(|e| e.load().expect("shipped pack must be valid"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `text` as a Windows build used to write it.
    fn crlf(text: &str) -> String {
        text.replace("\r\n", "\n").replace('\n', "\r\n")
    }

    #[test]
    fn every_shipped_pack_parses() {
        let packs = load_all();
        assert_eq!(packs.len(), 2);
    }

    #[test]
    fn superseded_files_are_recognised_and_current_ones_are_not() {
        for &(code, file, old) in SUPERSEDED {
            let pack = embedded(code).expect("superseded file of a shipped pack");
            let (_, current) = pack
                .files()
                .into_iter()
                .find(|(name, _)| *name == file)
                .expect("superseded file is one of the pack's files");
            assert_ne!(
                old, current,
                "{code}/{file}: superseded copy equals the current one"
            );
            assert!(is_superseded(code, file, old));
            assert!(!is_superseded(code, file, current));
        }
        // An edited copy belongs to the user.
        let (_, _, old) = SUPERSEDED[0];
        assert!(!is_superseded(
            "en-beginner",
            "dict.json",
            &format!("{old} ")
        ));
    }

    /// What `.gitattributes` is for: without it a Windows build embeds CRLF.
    #[test]
    fn shipped_files_have_the_same_line_ends_on_every_system() {
        let current = EMBEDDED.iter().flat_map(EmbeddedPack::files);
        let old = SUPERSEDED.iter().map(|&(_, file, text)| (file, text));
        for (file, text) in current.chain(old) {
            assert!(!text.contains('\r'), "{file} was checked out with CRLF");
        }
    }

    #[test]
    fn a_shipped_file_with_windows_line_ends_is_still_recognised() {
        for &(code, file, old) in SUPERSEDED {
            assert!(is_superseded(code, file, &crlf(old)), "{code}/{file}");
            let edited = format!("{} ", crlf(old));
            assert!(!is_superseded(code, file, &edited), "{code}/{file}");
        }
        for pack in EMBEDDED {
            for (file, text) in pack.files() {
                assert!(!is_superseded(pack.code, file, &crlf(text)), "{file}");
            }
        }
    }

    #[test]
    fn a_cut_file_with_windows_line_ends_is_still_recognised() {
        let en = embedded("en-beginner").unwrap();
        let layout = crlf(en.layout_toml);
        let in_a_line = layout.find("KeyQ").unwrap() + 2;
        // Between the two bytes of a line end, so what is left does not load.
        let in_a_line_end = layout.trim_end().rfind('\n').unwrap();
        for at in [in_a_line, in_a_line_end] {
            let left = &layout[..at];
            assert!(en.is_cut_short("layout.toml", left.as_bytes()), "{at}");
            // Broken as well, but by someone's own words.
            let edited = left.replacen("steno", "my", 1);
            assert!(!en.is_cut_short("layout.toml", edited.as_bytes()), "{at}");
        }
        // The last keys deleted: this still loads.
        let fewer_keys = &layout[..in_a_line_end - 1];
        assert!(!en.is_cut_short("layout.toml", fewer_keys.as_bytes()));
        assert!(!en.is_cut_short("layout.toml", layout.as_bytes()));
    }

    #[test]
    fn english_pack_translates_known_words() {
        let p = embedded("en-beginner").unwrap().load().unwrap();
        assert_eq!(p.dict.lookup("KAT"), Some("cat"));
        assert_eq!(p.dict.lookup("WORLD"), Some("world"));
        assert_eq!(p.dict.lookup("THE"), Some("the"));
        // fingerspelling fallback exists, as glue so letters join up
        assert_eq!(p.dict.lookup("A"), Some("{&a}"));
    }

    #[test]
    fn japanese_pack_translates_kana() {
        let p = embedded("ja-beginner").unwrap().load().unwrap();
        assert_eq!(p.dict.lookup("KA"), Some("か"));
        assert_eq!(p.dict.lookup("SI"), Some("し"));
        assert_eq!(p.dict.lookup("-B"), Some("ん"));
    }

    #[test]
    fn english_pack_can_fingerspell_every_letter() {
        let p = embedded("en-beginner").unwrap().load().unwrap();
        // One canonical stroke per letter a–z. Letters with a dedicated steno
        // key use it directly; the rest use short Plover-style chords so the
        // whole alphabet is always spellable. Each is Plover glue (`{&c}`), so
        // consecutive letters form one word instead of being spaced apart.
        let spell = [
            ('a', "A"), ('b', "-B"), ('c', "KR"), ('d', "-D"),
            ('e', "E"), ('f', "-F"), ('g', "-G"), ('h', "H"),
            ('i', "EU"), ('j', "SKWR"), ('k', "K"), ('l', "-L"),
            ('m', "PH"), ('n', "TPH"), ('o', "O"), ('p', "P"),
            ('q', "KW"), ('r', "R"), ('s', "S"), ('t', "T"),
            ('u', "U"), ('v', "SR"), ('w', "W"), ('x', "KP"),
            ('y', "KWR"), ('z', "-Z"),
        ];
        assert_eq!(spell.len(), 26, "every letter must be covered");
        for (letter, stroke) in spell {
            let expected = format!("{{&{letter}}}");
            assert_eq!(
                p.dict.lookup(stroke),
                Some(expected.as_str()),
                "stroke {stroke} should fingerspell {letter}"
            );
        }
        let spelled: Vec<&str> = ["KR", "A", "T"]
            .iter()
            .map(|s| p.dict.lookup(s).unwrap())
            .collect();
        assert_eq!(crate::format::format(&spelled), "cat");
    }

    #[test]
    fn japanese_pack_is_written_without_spaces() {
        assert!(embedded("en-beginner").unwrap().load().unwrap().spaces);
        assert!(!embedded("ja-beginner").unwrap().load().unwrap().spaces);
    }

    /// Every shipped dictionary key must be a stroke this layout can actually
    /// produce. The engine looks up the *rendered* stroke, so a key whose
    /// letters are out of steno order is dead weight: the user can hold exactly
    /// the right keys and still get `NoMatch`. This caught four such entries
    /// (`HELP`, `PEST`, `REST`, `TEST`) — `-S` sorts after `-T` in the right
    /// bank, so "PEST" renders as "PETS" and never matched.
    #[test]
    fn every_shipped_stroke_is_chordable() {
        use crate::stroke::{parse_stroke, render_stroke};
        use std::collections::BTreeSet;

        for e in EMBEDDED {
            let pack = e.load().unwrap();
            let order = pack.layout.order();
            for (key, text) in pack.dict.entries() {
                for stroke in key.split('/') {
                    let ids = parse_stroke(order, stroke).unwrap_or_else(|| {
                        panic!("{}: {key} ({text}) — stroke {stroke:?} uses keys this layout has no way to chord", e.code)
                    });
                    let rendered = render_stroke(order, &ids.into_iter().collect::<BTreeSet<_>>());
                    assert_eq!(
                        rendered, stroke,
                        "{}: {key} ({text}) — chording those keys produces {rendered:?}, so {stroke:?} can never be looked up",
                        e.code
                    );
                }
            }
        }
    }

    /// Physical keys must map onto steno keys the layout actually declares,
    /// or a keypress resolves to an id that renders as nothing.
    #[test]
    fn shipped_layouts_map_only_declared_keys() {
        for e in EMBEDDED {
            let pack = e.load().unwrap();
            let ids: Vec<&str> = pack.layout.order().iter().map(|k| k.id.as_str()).collect();
            for key in pack.layout.order() {
                for physical in pack.layout.physical_keys_for(&key.id) {
                    let mapped = pack.layout.steno_for(physical).expect("mapping exists");
                    assert!(
                        ids.contains(&mapped),
                        "{}: physical {physical} maps to undeclared steno key {mapped}",
                        e.code
                    );
                }
            }
        }
    }
}
