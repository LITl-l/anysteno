//! JSON Lines adapter between `trs conform` and steno-core (see specs/README.md).
//!
//! Usage: `trs_adapter chord` (specs/steno-core/ChordAccumulator.qnt) or
//! `trs_adapter translator` (specs/steno-core/Translator.qnt).
//!
//! It only translates vocabulary: spec values in, real calls, observed values
//! out. It must never decide what the right answer is — if it did, trs would be
//! comparing the spec with the adapter instead of with steno-core.

use std::collections::{BTreeSet, HashMap};
use std::io::{self, BufRead, Write};

use serde_json::{json, Value};
use steno_core::{ChordAccumulator, Dictionary, Translation, Translator};

fn main() {
    let mode = std::env::args().nth(1).unwrap_or_default();
    let mut adapter: Box<dyn Adapter> = match mode.as_str() {
        "chord" => Box::new(Chord::default()),
        "translator" => Box::new(Trans::new()),
        other => {
            eprintln!("usage: trs_adapter chord|translator (got {other:?})");
            std::process::exit(2);
        }
    };
    let stdin = io::stdin();
    let mut stdout = io::stdout();
    for line in stdin.lock().lines() {
        let line = line.expect("stdin");
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(msg) => adapter.handle(&msg).unwrap_or_else(|e| json!({ "error": e })),
            Err(e) => json!({ "error": format!("bad json: {e}") }),
        };
        writeln!(stdout, "{reply}").expect("stdout");
        stdout.flush().expect("stdout");
    }
}

trait Adapter {
    fn reset(&mut self);
    fn case(&mut self, input: &Value) -> Result<Value, String>;
    fn step(&mut self, action: &str, args: &Value) -> Result<Value, String>;

    fn handle(&mut self, msg: &Value) -> Result<Value, String> {
        match msg["type"].as_str() {
            Some("reset") => {
                self.reset();
                Ok(json!({}))
            }
            Some("case") => Ok(json!({ "observation": self.case(&msg["input"])? })),
            Some("step") => {
                let action = msg["action"].as_str().ok_or("step without action")?;
                Ok(json!({ "observation": self.step(action, &msg["args"])? }))
            }
            other => Err(format!("unknown message type {other:?}")),
        }
    }
}

fn arg<'a>(args: &'a Value, name: &str) -> Result<&'a str, String> {
    args[name].as_str().ok_or_else(|| format!("missing string arg {name:?} in {args}"))
}

fn field<'a>(input: &'a Value, name: &str) -> Result<&'a str, String> {
    input[name].as_str().ok_or_else(|| format!("missing field {name:?} in {input}"))
}

// ---------------------------------------------------------------- chord

#[derive(Default)]
struct Chord {
    acc: ChordAccumulator,
}

/// Spec key `K1` etc. is used verbatim as the steno key id; a BTreeSet<String>
/// iterates in the same order trs sorts sets (by JSON text).
fn keys(set: &BTreeSet<String>) -> Value {
    Value::from(set.iter().cloned().collect::<Vec<_>>())
}

impl Adapter for Chord {
    fn reset(&mut self) {
        self.acc = ChordAccumulator::new();
    }

    /// Build the "before" situation the input names on a fresh accumulator,
    /// apply the event to key K1, and report whether a chord came back.
    fn case(&mut self, input: &Value) -> Result<Value, String> {
        let mut acc = ChordAccumulator::new();
        if field(input, "others")? == "OthersHeld" {
            acc.press("K2");
        }
        if field(input, "thisKey")? == "KeyHeld" {
            acc.press("K1");
        }
        let emitted = match field(input, "ev")? {
            "Press" => {
                acc.press("K1");
                false
            }
            "Release" => acc.release("K1").is_some(),
            other => return Err(format!("unknown ev {other:?}")),
        };
        Ok(json!(if emitted { "Emitted" } else { "Pending" }))
    }

    fn step(&mut self, action: &str, args: &Value) -> Result<Value, String> {
        let out = match action {
            "init" => {
                self.acc = ChordAccumulator::new();
                None
            }
            "press" => {
                self.acc.press(arg(args, "k")?);
                None
            }
            "release" => self.acc.release(arg(args, "k")?),
            "reset" => {
                self.acc.reset();
                None
            }
            other => return Err(format!("unknown action {other:?}")),
        };
        let out = match out {
            None => json!("NoChord"),
            Some(chord) => json!({ "tag": "Chord", "value": keys(&chord) }),
        };
        Ok(json!({
            "held": keys(self.acc.held()),
            "building": keys(self.acc.building()),
            "active": self.acc.is_active(),
            "out": out,
        }))
    }
}

// ----------------------------------------------------------- translator

struct Trans {
    dict: Dictionary,
    tr: Translator,
}

impl Trans {
    /// The dictionary the spec models (Translator.qnt, DICT).
    fn new() -> Self {
        let entries: HashMap<String, String> = [
            ("A", "a"),
            ("A/B", "ab"),
            ("A/B/C", "abc"),
            ("B", "b"),
            ("C/D", "cd"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        Self { dict: Dictionary::from_map(entries), tr: Translator::new() }
    }
}

fn translation(t: &Translation) -> Value {
    match t {
        Translation::Text { strokes, text } => {
            json!({ "tag": "Text", "value": { "strokes": strokes, "text": text } })
        }
        Translation::NoMatch { stroke } => json!({ "tag": "NoMatch", "value": stroke }),
    }
}

impl Adapter for Trans {
    fn reset(&mut self) {
        self.tr = Translator::new();
    }

    /// Reach the named first resolve step through the public API with the
    /// modelled dictionary, and report what kind of translation came first.
    /// Which stroke produces which buffer class is a property of the fixture
    /// dictionary (test data), not a judgement about the result.
    fn case(&mut self, input: &Value) -> Result<Value, String> {
        let mut tr = Translator::new();
        let (op, buf, head) = (field(input, "op")?, field(input, "buf")?, field(input, "head")?);
        let stroke = match (buf, head) {
            ("Extendable", "Matched") => Some("A"),
            ("Extendable", "Unmatched") => Some("C"),
            ("Final", "Matched") => Some("B"),
            ("Final", "Unmatched") => Some("D"),
            ("BufEmpty", "Unmatched") => None,
            other => return Err(format!("cannot build buffer {other:?}")),
        };
        let out = match (op, stroke) {
            ("Push", Some(s)) => tr.push(&self.dict, s.to_string()),
            ("Flush", Some(s)) => {
                let early = tr.push(&self.dict, s.to_string());
                if !early.is_empty() {
                    return Err(format!("setup push {s} resolved early: {early:?}"));
                }
                tr.flush(&self.dict)
            }
            ("Flush", None) => tr.flush(&self.dict),
            other => return Err(format!("cannot build case {other:?}")),
        };
        Ok(json!(match out.first() {
            None => "NoOutput",
            Some(Translation::Text { .. }) => "Commits",
            Some(Translation::NoMatch { .. }) => "EmitsNoMatch",
        }))
    }

    fn step(&mut self, action: &str, args: &Value) -> Result<Value, String> {
        let out = match action {
            "init" => {
                self.tr = Translator::new();
                Vec::new()
            }
            "push" => self.tr.push(&self.dict, arg(args, "s")?.to_string()),
            "flush" => self.tr.flush(&self.dict),
            other => return Err(format!("unknown action {other:?}")),
        };
        Ok(json!({
            "pending": self.tr.pending(),
            "out": out.iter().map(translation).collect::<Vec<_>>(),
        }))
    }
}
