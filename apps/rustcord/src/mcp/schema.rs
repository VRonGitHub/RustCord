//! What a tool takes: one table says it, and both what AI apps are told (JSON
//! Schema) and what RustCord checks before it runs a tool come from that.

use serde_json::{json, Map, Value};

/// What a value has to look like.
#[derive(Debug)]
pub enum Kind {
    /// Text of at most so many characters.
    Text(usize),
    /// The same for a setting: a number, or true and false, become text.
    Value(usize),
    /// Something on Discord: its ID, a link to it or its name.
    Thing,
    Flag,
    /// A whole number, from and to.
    Whole(i64, i64),
    OneOf(&'static [&'static str]),
    /// At most so many of these.
    List(&'static Kind, usize),
    Object(&'static [Field]),
}

#[derive(Debug)]
pub struct Field {
    pub name: &'static str,
    pub kind: Kind,
    pub needed: bool,
    pub about: &'static str,
}

/// A value that has to be given.
pub const fn need(name: &'static str, kind: Kind, about: &'static str) -> Field {
    Field { name, kind, needed: true, about }
}

/// A value that can be left out.
pub const fn may(name: &'static str, kind: Kind, about: &'static str) -> Field {
    Field { name, kind, needed: false, about }
}

/// Names and links are never longer than this.
const LONGEST_THING: usize = 300;

/// What a tool does to what it works on, for AI apps that ask their user
/// before some of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Does {
    /// Only looks.
    Looks,
    /// Changes something, and doing it again changes nothing more.
    Sets,
    /// Adds something each time it is called.
    Adds,
    /// Takes something away, or may.
    Removes,
}

#[derive(Debug)]
pub struct Tool {
    pub name: &'static str,
    /// What people read.
    pub title: &'static str,
    /// What the AI reads.
    pub about: &'static str,
    pub does: Does,
    /// It deals with Discord, not with RustCord's own settings and window.
    pub discord: bool,
    pub fields: &'static [Field],
}

impl Tool {
    /// The tool as `tools/list` gives it.
    pub fn listed(&self) -> Value {
        json!({
            "name": self.name,
            "title": self.title,
            "description": self.about,
            "inputSchema": object_schema(self.fields),
            "annotations": {
                "title": self.title,
                "readOnlyHint": self.does == Does::Looks,
                "destructiveHint": self.does == Does::Removes,
                "idempotentHint": matches!(self.does, Does::Looks | Does::Sets),
                "openWorldHint": self.discord,
            },
        })
    }

    /// The arguments as the tool works with them, or everything that is wrong
    /// with them.
    pub fn read(&self, given: &Value) -> Result<Args, String> {
        let mut wrong = Vec::new();
        let args = read_object(self.fields, given, "", &mut wrong);
        if wrong.is_empty() {
            return Ok(Args(args));
        }
        Err(format!("{} wasn't called, because its arguments aren't right:\n- {}", self.name, wrong.join("\n- ")))
    }
}

fn object_schema(fields: &[Field]) -> Value {
    let mut out = json!({ "type": "object", "additionalProperties": false });
    if fields.is_empty() {
        return out;
    }
    let mut properties = Map::new();
    for f in fields {
        let mut schema = kind_schema(&f.kind);
        if !f.about.is_empty() {
            schema["description"] = json!(f.about);
        }
        properties.insert(f.name.into(), schema);
    }
    out["properties"] = Value::Object(properties);
    let needed: Vec<&str> = fields.iter().filter(|f| f.needed).map(|f| f.name).collect();
    if !needed.is_empty() {
        out["required"] = json!(needed);
    }
    out
}

fn kind_schema(kind: &Kind) -> Value {
    match kind {
        Kind::Text(_) | Kind::Value(_) | Kind::Thing => json!({ "type": "string" }),
        Kind::Flag => json!({ "type": "boolean" }),
        Kind::Whole(from, to) => json!({ "type": "integer", "minimum": from, "maximum": to }),
        Kind::OneOf(options) => json!({ "type": "string", "enum": options }),
        Kind::List(of, most) => json!({ "type": "array", "items": kind_schema(of), "maxItems": most }),
        Kind::Object(fields) => object_schema(fields),
    }
}

fn read_object(fields: &[Field], given: &Value, at: &str, wrong: &mut Vec<String>) -> Map<String, Value> {
    let mut out = Map::new();
    let empty = Map::new();
    let given = match given {
        Value::Object(o) => o,
        Value::Null => &empty,
        _ => {
            wrong.push(format!("{} has to be an object.", if at.is_empty() { "the whole" } else { at }));
            return out;
        }
    };
    let path = |name: &str| if at.is_empty() { name.to_owned() } else { format!("{at}.{name}") };
    for name in given.keys().filter(|name| !fields.iter().any(|f| f.name == name.as_str())) {
        let known: Vec<&str> = fields.iter().map(|f| f.name).collect();
        let known = if known.is_empty() { "it takes nothing".to_owned() } else { format!("there are: {}", known.join(", ")) };
        wrong.push(format!("there is no `{}` ({known}).", path(name)));
    }
    for f in fields {
        // (Some AI apps send what they leave out as null.)
        match given.get(f.name).filter(|v| !v.is_null()) {
            Some(v) => {
                if let Some(v) = read_value(&f.kind, v, &path(f.name), wrong) {
                    out.insert(f.name.into(), v);
                }
            }
            None if f.needed => wrong.push(format!("`{}` is missing: {}", path(f.name), f.about)),
            None => {}
        }
    }
    out
}

/// The value as its kind wants it. A few slips are let through: a number in
/// quotes, one value where a list belongs.
fn read_value(kind: &Kind, v: &Value, at: &str, wrong: &mut Vec<String>) -> Option<Value> {
    let mut no = |what: String| {
        wrong.push(format!("`{at}` has to be {what}."));
        None
    };
    match kind {
        Kind::Text(most) => match v.as_str() {
            Some(s) if s.chars().count() <= *most => Some(json!(s)),
            Some(s) => no(format!("{most} characters at most, and this is {}", s.chars().count())),
            None => no("text".into()),
        },
        Kind::Value(most) => match v {
            Value::Bool(b) => Some(json!(b.to_string())),
            Value::Number(n) => Some(json!(n.to_string())),
            _ => read_value(&Kind::Text(*most), v, at, wrong),
        },
        Kind::Thing => match v {
            Value::String(s) if s.trim().is_empty() => no("an ID, a link or a name, not empty".into()),
            Value::String(s) if s.chars().count() <= LONGEST_THING => Some(json!(s.trim())),
            Value::String(_) => no(format!("{LONGEST_THING} characters at most")),
            // (A Discord ID is too long for a number in most AI apps, which
            // change its last digits without a word.)
            Value::Number(_) => no("text: put IDs in quotes, or their last digits get lost".into()),
            _ => no("text: an ID, a link or a name".into()),
        },
        Kind::Flag => match v {
            Value::Bool(b) => Some(json!(b)),
            Value::String(s) if s == "true" => Some(json!(true)),
            Value::String(s) if s == "false" => Some(json!(false)),
            _ => no("true or false".into()),
        },
        Kind::Whole(from, to) => {
            let n = v.as_i64().or_else(|| v.as_f64().filter(|n| n.fract() == 0.0 && n.abs() < 1e15).map(|n| n as i64)).or_else(|| v.as_str()?.trim().parse().ok());
            match n {
                Some(n) if (*from..=*to).contains(&n) => Some(json!(n)),
                _ => no(format!("a whole number from {from} to {to}")),
            }
        }
        Kind::OneOf(options) => match v.as_str().and_then(|s| options.iter().find(|o| o.eq_ignore_ascii_case(s.trim()))) {
            Some(option) => Some(json!(option)),
            None => no(format!("one of: {}", options.join(", "))),
        },
        Kind::List(of, most) => {
            let one = std::slice::from_ref(v);
            let list = v.as_array().map_or(one, Vec::as_slice);
            if list.len() > *most {
                return no(format!("a list of {most} at most, and this has {}", list.len()));
            }
            let list: Vec<Option<Value>> = list.iter().enumerate().map(|(i, v)| read_value(of, v, &format!("{at}[{i}]"), wrong)).collect();
            list.into_iter().collect::<Option<Vec<Value>>>().map(Value::Array)
        }
        Kind::Object(fields) => {
            let before = wrong.len();
            let object = read_object(fields, v, at, wrong);
            (wrong.len() == before).then_some(Value::Object(object))
        }
    }
}

/// A tool's arguments, checked against its table: what had to be there is.
#[derive(Clone, Debug, Default)]
pub struct Args(Map<String, Value>);

impl Args {
    pub fn has(&self, name: &str) -> bool {
        self.0.contains_key(name)
    }

    /// The text given, or an empty one.
    pub fn text(&self, name: &str) -> &str {
        self.0.get(name).and_then(Value::as_str).unwrap_or_default()
    }

    /// The text given, if it was and says anything.
    pub fn some(&self, name: &str) -> Option<&str> {
        self.0.get(name).and_then(Value::as_str).filter(|s| !s.trim().is_empty())
    }

    pub fn flag(&self, name: &str) -> Option<bool> {
        self.0.get(name).and_then(Value::as_bool)
    }

    /// Given and true.
    pub fn on(&self, name: &str) -> bool {
        self.flag(name) == Some(true)
    }

    pub fn whole(&self, name: &str) -> Option<i64> {
        self.0.get(name).and_then(Value::as_i64)
    }

    pub fn wholes(&self, name: &str) -> Vec<i64> {
        self.0.get(name).and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_i64).collect()
    }

    pub fn list(&self, name: &str) -> Vec<String> {
        self.0.get(name).and_then(Value::as_array).into_iter().flatten().filter_map(|v| v.as_str().map(str::to_owned)).collect()
    }

    /// The object given.
    pub fn item(&self, name: &str) -> Option<Args> {
        self.0.get(name).and_then(Value::as_object).cloned().map(Args)
    }

    /// The objects in a list.
    pub fn items(&self, name: &str) -> Vec<Args> {
        self.0.get(name).and_then(Value::as_array).into_iter().flatten().filter_map(|v| v.as_object().cloned().map(Args)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static STEP: &[Field] = &[need("do", Kind::OneOf(&["click", "type"]), "What to do."), may("text", Kind::Text(5), "What to type.")];
    static TOOL: Tool = Tool {
        name: "try_it",
        title: "Try it",
        about: "For the tests.",
        does: Does::Sets,
        discord: false,
        fields: &[
            need("channel", Kind::Thing, "Where."),
            may("limit", Kind::Whole(1, 100), "How many."),
            may("quiet", Kind::Flag, ""),
            may("ids", Kind::List(&Kind::Thing, 3), "Which."),
            may("steps", Kind::List(&Kind::Object(STEP), 10), "One after the other."),
        ],
    };

    #[test]
    fn the_schema_says_what_the_check_wants() {
        let listed = TOOL.listed();
        let schema = &listed["inputSchema"];
        assert_eq!((&schema["type"], &schema["required"], &schema["additionalProperties"]), (&json!("object"), &json!(["channel"]), &json!(false)));
        assert_eq!(schema["properties"]["limit"], json!({ "type": "integer", "minimum": 1, "maximum": 100, "description": "How many." }));
        assert_eq!(schema["properties"]["steps"]["items"]["properties"]["do"]["enum"], json!(["click", "type"]));
        assert!(schema["properties"]["quiet"].get("description").is_none());
        assert_eq!(listed["annotations"]["idempotentHint"], true);
        assert_eq!(object_schema(&[]), json!({ "type": "object", "additionalProperties": false }));
    }

    #[test]
    fn small_slips_are_let_through() {
        let args = TOOL.read(&json!({ "channel": " #general ", "limit": "20", "quiet": "true", "ids": "1", "steps": [{ "do": "Click" }] })).unwrap();
        assert_eq!((args.text("channel"), args.whole("limit"), args.on("quiet")), ("#general", Some(20), true));
        assert_eq!((args.list("ids"), args.items("steps")[0].text("do")), (vec!["1".to_owned()], "click"));
        // (What is left out may come as null.)
        let args = TOOL.read(&json!({ "channel": "1", "limit": null })).unwrap();
        assert!(!args.has("limit") && args.some("channel").is_some());
    }

    #[test]
    fn everything_that_is_wrong_is_said_at_once() {
        let e = TOOL.read(&json!({ "limit": 500, "speed": 1, "ids": ["1", 2, "3"], "steps": [{ "do": "fly", "text": "far too long" }] })).unwrap_err();
        for said in ["`channel` is missing", "`limit` has to be a whole number from 1 to 100", "there is no `speed`", "`ids[1]`", "`steps[0].do` has to be one of: click, type", "`steps[0].text` has to be 5 characters"] {
            assert!(e.contains(said), "{said} isn't in: {e}");
        }
        assert!(TOOL.read(&json!({ "channel": 1588594970506305720u64 })).unwrap_err().contains("quotes"));
        assert!(TOOL.read(&json!({ "channel": "1", "ids": ["1", "2", "3", "4"] })).unwrap_err().contains("3 at most"));
    }
}
