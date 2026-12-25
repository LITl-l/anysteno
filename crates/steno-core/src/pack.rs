//! Language packs — the unit of extensibility.
//!
//! A pack is a folder of plain files loaded at runtime (no recompile to add a
//! language):
//!
//! ```text
//!   <pack>/
//!     pack.toml     # meta: code, name, lang, undo stroke, spaces
//!     layout.toml   # steno key order + physical->steno map
//!     dict.json     # { "STROKE": "text", ... }
//!     user.json     # optional overlay, wins over dict.json
//! ```
//!
//! Loading is fallible and never silent: a malformed pack yields a
//! [`PackError`] describing what failed, so the app can keep the previous pack
//! and show the reason.

use std::collections::HashMap;
use std::io::ErrorKind;
use std::path::Path;

use serde::Deserialize;
use thiserror::Error;

use crate::dictionary::Dictionary;
use crate::layout::Layout;
use crate::stroke::StenoKey;

/// Everything needed to translate one language.
#[derive(Debug, Clone)]
pub struct Pack {
    pub code: String,
    pub name: String,
    pub lang: String,
    pub description: String,
    /// The stroke (e.g. `"*"`) that means "undo the last output". Empty = none.
    pub undo_stroke: String,
    /// Whether the language separates words with spaces. `false` for
    /// languages such as Japanese, where every translation joins the text
    /// directly.
    pub spaces: bool,
    pub layout: Layout,
    pub dict: Dictionary,
}

#[derive(Debug, Error)]
pub enum PackError {
    #[error("failed to read {file}: {source}")]
    Io {
        file: String,
        #[source]
        source: std::io::Error,
    },
    /// Editors that save as "Unicode" (UTF-16) or an old code page cause this;
    /// the system's own message would not tell the user what to change.
    #[error("{file} is not UTF-8 text; save it again with the encoding set to UTF-8")]
    Encoding { file: String },
    #[error("invalid pack.toml: {0}")]
    Meta(String),
    #[error("invalid layout.toml: {0}")]
    Layout(String),
    #[error("invalid dict.json: {0}")]
    Dict(String),
    #[error("invalid user.json: {0}")]
    User(String),
}

#[derive(Deserialize)]
struct MetaFile {
    code: String,
    name: String,
    lang: String,
    #[serde(default)]
    description: String,
    #[serde(default = "default_undo")]
    undo_stroke: String,
    #[serde(default = "default_spaces")]
    spaces: bool,
}

fn default_undo() -> String {
    "*".to_string()
}

fn default_spaces() -> bool {
    true
}

#[derive(Deserialize)]
struct LayoutFile {
    key: Vec<StenoKey>,
    map: HashMap<String, String>,
}

impl Pack {
    /// Build a pack directly from file contents. `user_json` is an optional
    /// overlay merged on top of `dict_json`. This is the pure, I/O-free entry
    /// point used by embedded defaults and by tests.
    pub fn from_strs(
        pack_toml: &str,
        layout_toml: &str,
        dict_json: &str,
        user_json: Option<&str>,
    ) -> Result<Pack, PackError> {
        let meta: MetaFile =
            toml::from_str(pack_toml).map_err(|e| PackError::Meta(e.to_string()))?;
        let layout_file: LayoutFile =
            toml::from_str(layout_toml).map_err(|e| PackError::Layout(e.to_string()))?;

        let base = parse_words(dict_json).map_err(PackError::Dict)?;

        let mut pack = Pack {
            code: meta.code,
            name: meta.name,
            lang: meta.lang,
            description: meta.description,
            undo_stroke: meta.undo_stroke,
            spaces: meta.spaces,
            layout: Layout::new(layout_file.key, layout_file.map),
            dict: Dictionary::from_map(join_old_characters(base, meta.spaces)),
        };
        if let Some(user_json) = user_json {
            pack.overlay(user_json)?;
        }
        Ok(pack)
    }

    /// Load a pack's own files (`pack.toml`, `layout.toml`, `dict.json`) from a
    /// directory on disk. Follow with [`Pack::add_user_words`]; the two are
    /// separate so that a mistake in `user.json` cannot cost the whole pack.
    pub fn load_dir(dir: &Path) -> Result<Pack, PackError> {
        Pack::from_strs(
            &read(dir, "pack.toml")?,
            &read(dir, "layout.toml")?,
            &read(dir, "dict.json")?,
            None,
        )
    }

    /// Merge the optional `user.json` in `dir` over the pack's dictionary. On
    /// an error the pack is unchanged and still usable.
    pub fn add_user_words(&mut self, dir: &Path) -> Result<(), PackError> {
        // A link to nowhere is also "not found", but someone put it there.
        let missing = |e: std::io::Error| e.kind() == ErrorKind::NotFound;
        if std::fs::symlink_metadata(dir.join("user.json")).is_err_and(missing) {
            return Ok(());
        }
        self.overlay(&read(dir, "user.json")?)
    }

    fn overlay(&mut self, user_json: &str) -> Result<(), PackError> {
        if !user_json.trim().is_empty() {
            let words = parse_words(user_json).map_err(PackError::User)?;
            self.dict = self
                .dict
                .overlaid_with(&join_old_characters(words, self.spaces));
        }
        Ok(())
    }
}

fn read(dir: &Path, name: &str) -> Result<String, PackError> {
    std::fs::read_to_string(dir.join(name)).map_err(|e| match e.kind() {
        ErrorKind::InvalidData => PackError::Encoding {
            file: name.to_string(),
        },
        _ => PackError::Io {
            file: name.to_string(),
            source: e,
        },
    })
}

fn parse_words(json: &str) -> Result<HashMap<String, String>, String> {
    // Windows editors put a byte order mark in front, which serde_json refuses
    // with a message that points at nothing visible. The toml crate skips it.
    let json = json.strip_prefix('\u{feff}').unwrap_or(json);
    serde_json::from_str(json).map_err(|e| e.to_string())
}

/// Keep a bare single character (`c`, `.`, `か`) joined to the text before it
/// in a file written before translations were Plover-formatted.
///
/// Such files spell with bare characters and belong to their users, so nothing
/// on disk can turn them into `{&c}`. In a dictionary written for Plover a bare
/// `a` is the article, a word. The two are told apart by which spelling is the
/// more common in the file. Any other operator, or a mere first `{&c}`, says
/// nothing: users add those to old files, whose letters must not change.
///
/// Call it once per file, before merging: `user.json` may be old where
/// `dict.json` is not.
fn join_old_characters(
    mut words: HashMap<String, String>,
    spaces: bool,
) -> HashMap<String, String> {
    let is_bare = |t: &str| t.chars().count() == 1;
    let bare = words.values().filter(|t| is_bare(t)).count();
    let glued = words.values().filter(|t| t.contains("{&")).count();
    if !spaces || glued > bare {
        return words;
    }
    for text in words.values_mut().filter(|t| is_bare(t)) {
        // Glue, so that a `{&t}` from the other file joins it in turn, and
        // `{*!}` for after a word, where glue alone takes a space. Not `{^}`,
        // which would forget a pending capital.
        *text = match text.as_str() {
            // A meta ends at the first brace, so this one cannot be inside.
            "}" => "\\}{*!}".to_string(),
            c => format!("{{&{c}}}{{*!}}"),
        };
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    const PACK: &str = r#"
        code = "t"
        name = "Test"
        lang = "xx"
        undo_stroke = "*"
    "#;

    const LAYOUT: &str = r#"
        key = [
          { id = "S-", letter = "S", bank = "left" },
          { id = "A",  letter = "A", bank = "mid" },
          { id = "-T", letter = "T", bank = "right" },
        ]
        [map]
        KeyA = "S-"
        KeyC = "A"
        KeyP = "-T"
    "#;

    #[test]
    fn parses_a_valid_pack() {
        let p = Pack::from_strs(PACK, LAYOUT, r#"{"SAT":"sat"}"#, None).unwrap();
        assert_eq!(p.code, "t");
        assert_eq!(p.undo_stroke, "*");
        assert_eq!(p.layout.order().len(), 3);
        assert_eq!(p.layout.steno_for("KeyC"), Some("A"));
        assert_eq!(p.dict.lookup("SAT"), Some("sat"));
    }

    #[test]
    fn words_are_spaced_unless_the_pack_says_otherwise() {
        let p = Pack::from_strs(PACK, LAYOUT, "{}", None).unwrap();
        assert!(p.spaces);
        let unspaced = format!("{PACK}\nspaces = false");
        let p = Pack::from_strs(&unspaced, LAYOUT, "{}", None).unwrap();
        assert!(!p.spaces);
    }

    #[test]
    fn user_overlay_wins() {
        let p =
            Pack::from_strs(PACK, LAYOUT, r#"{"SAT":"sat"}"#, Some(r#"{"SAT":"seat"}"#)).unwrap();
        assert_eq!(p.dict.lookup("SAT"), Some("seat"));
    }

    #[test]
    fn bad_json_is_reported_not_panicked() {
        let err = Pack::from_strs(PACK, LAYOUT, "{ not json", None).unwrap_err();
        assert!(matches!(err, PackError::Dict(_)));
    }

    #[test]
    fn a_mistake_in_user_json_is_not_blamed_on_dict_json() {
        let err = Pack::from_strs(PACK, LAYOUT, "{}", Some(r#"{"SAT": "sat",}"#)).unwrap_err();
        assert!(err.to_string().contains("user.json"), "{err}");
    }

    #[test]
    fn a_byte_order_mark_is_accepted() {
        let [pack, layout, dict, user] = [PACK, LAYOUT, r#"{"SAT":"sat"}"#, r#"{"TA":"ta"}"#]
            .map(|text| format!("\u{feff}{text}"));
        let p = Pack::from_strs(&pack, &layout, &dict, Some(&user)).unwrap();
        assert_eq!(p.dict.len(), 2);
    }

    #[test]
    fn missing_meta_field_is_reported() {
        let err = Pack::from_strs("name = \"x\"", LAYOUT, "{}", None).unwrap_err();
        assert!(matches!(err, PackError::Meta(_)));
    }
}
