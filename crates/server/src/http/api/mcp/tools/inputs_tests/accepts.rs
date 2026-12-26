//! What a JSON Schema accepts, in one form however it is written, so that two can be compared.
//! It is worked out from JSON Schema's own rules, for each type of value apart, and takes
//! nothing from `schema/shorter.rs`. A keyword or a shape it has no rule for is an error, never
//! a guess: a comparison that can't be made must fail.

use std::collections::{BTreeMap, BTreeSet};

use rmcp::model::JsonObject;
use serde_json::{Value, json};

const TYPES: [&str; 7] = [
    "array", "boolean", "integer", "null", "number", "object", "string",
];

/// For each type of value accepted, all that is asked of one; a type not here is refused.
/// Defaults are no constraint, but an agent reads them.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Accepts {
    types: BTreeMap<String, Value>,
    defaults: BTreeSet<String>,
}

impl Accepts {
    fn of_types<'a>(types: impl IntoIterator<Item = &'a str>) -> Self {
        let types = types.into_iter().map(|kind| (kind.to_owned(), json!({})));
        Self {
            types: types.collect(),
            defaults: BTreeSet::new(),
        }
    }

    fn into_value(self) -> Value {
        json!({"types": self.types, "defaults": self.defaults})
    }

    /// Asks `constraint` of the values of `kinds`, those that are accepted at all.
    fn ask(&mut self, kinds: &[&str], keyword: &str, constraint: &Value) {
        for kind in kinds {
            if let Some(asked) = self.types.get_mut(*kind) {
                asked[keyword] = constraint.clone();
            }
        }
    }
}

/// What `input`, with its own `$defs`, accepts.
pub(super) fn accepts(input: &JsonObject) -> Result<Accepts, String> {
    let mut root = input.clone();
    let defs = match root.remove("$defs") {
        Some(Value::Object(defs)) => defs,
        None => JsonObject::new(),
        Some(_) => return Err("$defs that isn't an object".to_owned()),
    };
    of_schema(&Value::Object(root), &defs, &[])
}

/// `inside` names the definitions being followed.
fn of_schema(schema: &Value, defs: &JsonObject, inside: &[&str]) -> Result<Accepts, String> {
    let object = match schema {
        Value::Bool(true) => return Ok(Accepts::of_types(TYPES)),
        Value::Bool(false) => return Ok(Accepts::default()),
        Value::Object(object) => object,
        _ => return Err(format!("no schema: {schema}")),
    };
    // Each has to hold by itself, whatever stands beside it.
    let mut all = Vec::new();
    let mut plain = JsonObject::new();
    let each = |parts: &[Value]| {
        let parts = parts.iter().map(|part| of_schema(part, defs, inside));
        parts.collect::<Result<Vec<_>, _>>()
    };
    for (keyword, value) in object {
        match (keyword.as_str(), value) {
            // The second is OpenAPI's, which JSON Schema doesn't know and so ignores.
            ("description", Value::String(_)) | ("discriminator", Value::Object(_)) => {}
            ("$ref", Value::String(target)) => {
                let name = target.strip_prefix("#/$defs/").unwrap_or(target);
                if inside.contains(&name) {
                    return Err(format!("{name} holds itself"));
                }
                let definition = defs.get(name).ok_or(format!("no definition {name}"))?;
                all.push(of_schema(definition, defs, &[inside, &[name]].concat())?);
            }
            ("allOf", Value::Array(parts)) => all.extend(each(parts)?),
            ("oneOf", Value::Array(parts)) => all.push(exactly_one(each(parts)?)?),
            ("anyOf", Value::Array(parts)) => all.push(at_least_one(each(parts)?)?),
            _ => {
                plain.insert(keyword.clone(), value.clone());
            }
        }
    }
    if !plain.is_empty() || all.is_empty() {
        all.push(of_plain(&plain, defs, inside)?);
    }
    Ok(every_one(all))
}

/// Each type with what every one of `parts` accepting it asks, and all their defaults.
fn by_type(parts: Vec<Accepts>) -> (BTreeMap<String, Vec<Value>>, BTreeSet<String>) {
    let mut asked: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    let mut defaults = BTreeSet::new();
    for part in parts {
        defaults.extend(part.defaults);
        for (kind, constraints) in part.types {
            asked.entry(kind).or_default().push(constraints);
        }
    }
    (asked, defaults)
}

fn every_one(parts: Vec<Accepts>) -> Accepts {
    let count = parts.len();
    let (mut asked, defaults) = by_type(parts);
    asked.retain(|_, constraints| constraints.len() == count);
    for constraints in asked.values_mut() {
        constraints.retain(|constraints| *constraints != json!({}));
    }
    Accepts {
        types: joined(asked, "allOf"),
        defaults,
    }
}

fn exactly_one(parts: Vec<Accepts>) -> Result<Accepts, String> {
    let (mut asked, defaults) = by_type(parts);
    no_number_twice(&asked)?;
    // There is one `null`: two parts accepting it are never exactly one.
    asked.retain(|kind, constraints| kind != "null" || constraints.len() == 1);
    Ok(Accepts {
        types: joined(asked, "oneOf"),
        defaults,
    })
}

fn at_least_one(parts: Vec<Accepts>) -> Result<Accepts, String> {
    let (mut asked, defaults) = by_type(parts);
    no_number_twice(&asked)?;
    if let Some(constraints) = asked.get_mut("null") {
        constraints.truncate(1);
    }
    Ok(Accepts {
        types: joined(asked, "anyOf"),
        defaults,
    })
}

/// An integer is a number too, which types held apart can't tell of alternatives.
fn no_number_twice(asked: &BTreeMap<String, Vec<Value>>) -> Result<(), String> {
    if asked.contains_key("integer") && asked.contains_key("number") {
        return Err("alternatives of integers and numbers".to_owned());
    }
    Ok(())
}

fn joined(asked: BTreeMap<String, Vec<Value>>, how: &str) -> BTreeMap<String, Value> {
    let join = |mut constraints: Vec<Value>| match constraints.len() {
        0 => json!({}),
        1 => constraints.remove(0),
        _ => json!({(how): sorted(constraints)}),
    };
    let asked = asked.into_iter();
    asked.map(|(kind, all)| (kind, join(all))).collect()
}

/// A schema of nothing but a type and what is asked of its values.
fn of_plain(schema: &JsonObject, defs: &JsonObject, inside: &[&str]) -> Result<Accepts, String> {
    let mut made = Accepts::of_types(types_of(schema)?);
    for (keyword, value) in schema {
        let unknown = || Err(format!("no rule for `{keyword}`: {value}"));
        match (keyword.as_str(), value) {
            ("type" | "enum" | "const", _) => {}
            ("default", value) => {
                made.defaults.insert(value.to_string());
            }
            // The one thing a tool leaves out on purpose: no keyword of JSON Schema.
            ("format", Value::String(format)) => {
                let on_integers = format != "int32" && format != "int64";
                let kinds: &[&str] = if on_integers {
                    &["integer", "number", "string"]
                } else {
                    &["number", "string"]
                };
                made.ask(kinds, keyword, value);
            }
            ("minLength" | "maxLength", Value::Number(_)) | ("pattern", Value::String(_)) => {
                made.ask(&["string"], keyword, value);
            }
            ("minimum" | "maximum", Value::Number(_)) => {
                made.ask(&["integer", "number"], keyword, value);
            }
            ("minItems" | "maxItems", Value::Number(_)) => made.ask(&["array"], keyword, value),
            ("items", items) => {
                let items = of_schema(items, defs, inside)?.into_value();
                made.ask(&["array"], keyword, &items);
            }
            ("required", Value::Array(names)) => {
                if !names.is_empty() {
                    made.ask(&["object"], keyword, &sorted(names.clone()).into());
                }
            }
            ("additionalProperties", others) => {
                let others = of_schema(others, defs, inside)?.into_value();
                made.ask(&["object"], keyword, &others);
            }
            ("properties", Value::Object(members)) => {
                let mut all = JsonObject::new();
                for (name, member) in members {
                    all.insert(name.clone(), of_schema(member, defs, inside)?.into_value());
                }
                made.ask(&["object"], keyword, &Value::Object(all));
            }
            _ => return unknown(),
        }
    }
    only_the_values(schema, made)
}

fn types_of(schema: &JsonObject) -> Result<Vec<&str>, String> {
    let named = match schema.get("type") {
        None => return Ok(TYPES.to_vec()),
        Some(Value::Array(kinds)) => kinds.iter().map(Value::as_str).collect(),
        Some(kind) => vec![kind.as_str()],
    };
    let known = named
        .into_iter()
        .map(|kind| kind.filter(|kind| TYPES.contains(kind)));
    known
        .collect::<Option<_>>()
        .ok_or_else(|| format!("no rule for the type of {schema:?}"))
}

/// `made`, with the values an `enum` or `const` of `schema` lists asked of each their type.
fn only_the_values(schema: &JsonObject, mut made: Accepts) -> Result<Accepts, String> {
    let values = match (schema.get("enum"), schema.get("const")) {
        (None, None) => return Ok(made),
        (Some(Value::Array(values)), None) => values.clone(),
        (None, Some(value)) => vec![value.clone()],
        _ => return Err(format!("no rule for the values of {schema:?}")),
    };
    let mut listed: BTreeMap<&str, Vec<Value>> = BTreeMap::new();
    for value in values {
        let kind = match &value {
            Value::Null => "null",
            Value::Bool(_) => "boolean",
            Value::String(_) => "string",
            Value::Number(number) if number.is_i64() && !made.types.contains_key("number") => {
                "integer"
            }
            _ => return Err(format!("no rule for the value {value}")),
        };
        listed.entry(kind).or_default().push(value);
    }
    made.types
        .retain(|kind, _| listed.contains_key(kind.as_str()));
    for (kind, values) in listed {
        if kind != "null" {
            made.ask(&[kind], "enum", &sorted(values).into());
        }
    }
    Ok(made)
}

/// In one order, each once.
fn sorted(mut values: Vec<Value>) -> Vec<Value> {
    values.sort_by_key(Value::to_string);
    values
}
