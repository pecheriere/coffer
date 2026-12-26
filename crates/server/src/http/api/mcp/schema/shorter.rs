//! A tool's schema written in fewer characters without changing what it accepts: a client may
//! put every tool's in a model's context before anything is asked. What a definition says moves
//! to where it is used, so a client has no reference to follow.
//!
//! Only the shapes named here change, each in a way that can't change what is accepted. Any
//! other stays as the `OpenAPI` document has it, longer but right, a reference with its
//! definition included. `tools/inputs_tests.rs` compares each result with the schema it was
//! made from.

use std::collections::BTreeSet;

use rmcp::model::JsonObject;
use serde_json::{Map, Value, json};

use super::DEFS_PREFIX;

/// The keywords of a schema that `null` can join as one more type. But for `enum`, which gets
/// `null` too, each speaks of values of its own type alone and leaves `null` be.
const INDIFFERENT_TO_NULL: &[&str] = &[
    "additionalProperties",
    "default",
    "description",
    "enum",
    "format",
    "items",
    "maxItems",
    "maxLength",
    "maximum",
    "minItems",
    "minLength",
    "minimum",
    "pattern",
    "properties",
    "required",
    "type",
];

/// `input`, which refers to its own `$defs`, in fewer characters.
pub(super) fn written_out(input: JsonObject) -> JsonObject {
    let mut root = input.clone();
    let defs = match root.remove("$defs") {
        Some(Value::Object(defs)) => defs,
        Some(_) => return input,
        None => Map::new(),
    };
    let known = |(keyword, value): (&String, &Value)| leads_to_defs(keyword, value, &defs);
    if !root.iter().all(known) || !defs.iter().all(known) {
        return input;
    }
    let mut made = short_object(&root, &defs);
    let kept: JsonObject = reached(&made, &defs)
        .into_iter()
        .filter_map(|name| Some((name.to_owned(), defs.get(name)?.clone())))
        .collect();
    if !kept.is_empty() {
        made.insert("$defs".to_owned(), Value::Object(kept));
    }
    made
}

/// Whether every reference in `value` names one of `defs`, and no other keyword gives a part of
/// the schema an address, which moving that part could break.
fn leads_to_defs(keyword: &str, value: &Value, defs: &JsonObject) -> bool {
    if keyword.starts_with('$') {
        return keyword == "$ref"
            && value
                .as_str()
                .and_then(|target| target.strip_prefix(DEFS_PREFIX))
                .is_some_and(|name| defs.contains_key(name));
    }
    match value {
        Value::Object(object) => object
            .iter()
            .all(|(keyword, value)| leads_to_defs(keyword, value, defs)),
        Value::Array(items) => items.iter().all(|item| leads_to_defs("", item, defs)),
        _ => true,
    }
}

/// The definitions `schema` refers to, and those they do.
fn reached<'a>(schema: &'a JsonObject, defs: &'a JsonObject) -> BTreeSet<&'a str> {
    let mut found = Vec::new();
    for (keyword, value) in schema {
        references(keyword, value, &mut found);
    }
    let mut reached = BTreeSet::new();
    while let Some(name) = found.pop() {
        if reached.insert(name)
            && let Some(definition) = defs.get(name)
        {
            references("", definition, &mut found);
        }
    }
    reached
}

fn references<'a>(keyword: &str, value: &'a Value, found: &mut Vec<&'a str>) {
    match value {
        Value::String(target) if keyword == "$ref" => {
            found.extend(target.strip_prefix(DEFS_PREFIX));
        }
        Value::Object(object) => object
            .iter()
            .for_each(|(keyword, value)| references(keyword, value, found)),
        Value::Array(items) => items.iter().for_each(|item| references("", item, found)),
        _ => {}
    }
}

fn short(schema: &Value, defs: &JsonObject) -> Value {
    match schema {
        Value::Object(object) => Value::Object(short_object(object, defs)),
        other => other.clone(),
    }
}

fn short_object(schema: &JsonObject, defs: &JsonObject) -> JsonObject {
    let mut made = JsonObject::new();
    for (keyword, value) in schema {
        let value = match (keyword.as_str(), value) {
            ("description", Value::String(text)) => Value::String(on_one_line(text)),
            // Not JSON Schema's, and nothing for a model to decide: a number too big is refused.
            ("format", Value::String(format))
                if (format == "int32" || format == "int64") && of_integers(schema) =>
            {
                continue;
            }
            // OpenAPI's, not JSON Schema's: it accepts and refuses nothing, and names definitions
            // of the document that no tool's schema holds. Each alternative says its own tag.
            ("discriminator", Value::Object(_)) => continue,
            ("required", Value::Array(names)) if names.is_empty() => continue,
            ("properties", Value::Object(members)) => members
                .iter()
                .map(|(name, member)| (name.clone(), short(member, defs)))
                .collect(),
            ("oneOf" | "anyOf" | "allOf", Value::Array(parts)) => {
                parts.iter().map(|part| short(part, defs)).collect()
            }
            ("items", items) => short(items, defs),
            _ => value.clone(),
        };
        made.insert(keyword.clone(), value);
    }
    if let Some(definition) = to_write_out(schema, defs) {
        made.remove("$ref");
        let mut definition = short_object(definition, defs);
        // Where it is used first, then what holds everywhere: neither replaces the other.
        if let Some(Value::String(here)) = made.get("description")
            && let Some(Value::String(everywhere)) = definition.get_mut("description")
        {
            *everywhere = format!("{here} {everywhere}");
        }
        made.extend(definition);
    }
    or_null(made)
}

fn of_integers(schema: &JsonObject) -> bool {
    match schema.get("type") {
        Some(Value::String(kind)) => kind == "integer",
        Some(Value::Array(kinds)) => {
            kinds.contains(&json!("integer"))
                && kinds.iter().all(|kind| kind == "integer" || kind == "null")
        }
        _ => false,
    }
}

/// The definition `schema` refers to, when it can stand in the reference's place: nothing
/// beside the reference accepts or refuses anything, and the definition doesn't hold itself.
fn to_write_out<'a>(schema: &JsonObject, defs: &'a JsonObject) -> Option<&'a JsonObject> {
    let name = schema.get("$ref")?.as_str()?.strip_prefix(DEFS_PREFIX)?;
    let definition = defs.get(name)?.as_object()?;
    let only_notes = schema.keys().all(|keyword| match keyword.as_str() {
        "$ref" | "description" => true,
        "default" => !definition.contains_key("default"),
        _ => false,
    });
    (only_notes && !reached(definition, defs).contains(name)).then_some(definition)
}

/// `oneOf` a schema of one plain type or `null`, as that schema with `null` among its types.
fn or_null(schema: JsonObject) -> JsonObject {
    let folded = match schema.get("oneOf") {
        Some(Value::Array(parts)) if schema.len() == 1 => match parts.as_slice() {
            [Value::Object(one), other] if *other == json!({"type": "null"}) => with_null(one),
            _ => None,
        },
        _ => None,
    };
    folded.unwrap_or(schema)
}

fn with_null(plain: &JsonObject) -> Option<JsonObject> {
    let kind = plain.get("type")?.as_str().filter(|kind| *kind != "null")?;
    if !plain
        .keys()
        .all(|keyword| INDIFFERENT_TO_NULL.contains(&keyword.as_str()))
    {
        return None;
    }
    let mut folded = plain.clone();
    if let Some(values) = folded.get_mut("enum") {
        let values = values.as_array_mut()?;
        if values.contains(&Value::Null) {
            return None;
        }
        values.push(Value::Null);
    }
    folded.insert("type".to_owned(), json!([kind, "null"]));
    Some(folded)
}

/// A paragraph as it reads: the document breaks its lines where the source does.
fn on_one_line(text: &str) -> String {
    text.replace('\n', " ").trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn made(input: &Value) -> Value {
        Value::Object(written_out(input.as_object().cloned().unwrap_or_default()))
    }

    /// The schema of an argument, and what is made of it.
    fn assert_argument(document: &Value, expected: &Value) {
        let input = json!({"properties": {"a": document}});
        let expected = json!({"properties": {"a": expected}});
        assert_eq!(made(&input), expected, "{document}");
    }

    #[test]
    fn a_plain_type_or_null_becomes_one_schema() {
        for (one, expected) in [
            (
                json!({"type": "string", "maxLength": 9, "description": "A\nname."}),
                json!({"type": ["string", "null"], "maxLength": 9, "description": "A name."}),
            ),
            (
                json!({"type": "string", "enum": ["x", "y"]}),
                json!({"type": ["string", "null"], "enum": ["x", "y", null]}),
            ),
            (
                json!({"type": "integer", "format": "int64", "minimum": 1}),
                json!({"type": ["integer", "null"], "minimum": 1}),
            ),
        ] {
            assert_argument(&json!({"oneOf": [one, {"type": "null"}]}), &expected);
        }
    }

    #[test]
    fn any_other_union_stays() {
        let nothing = json!({"type": "null"});
        let text = json!({"type": "string"});
        for one in [
            json!({"type": "string", "const": "x"}),
            json!({"type": "string", "allOf": [{"maxLength": 9}]}),
            json!({"type": "string", "anyOf": [{"maxLength": 9}, {"pattern": "^x"}]}),
            json!({"type": "string", "oneOf": [{"maxLength": 9}, {"pattern": "^x"}]}),
            json!({"type": "string", "not": {"maxLength": 9}}),
            json!({"type": "string", "enum": ["x", null]}),
            json!({"type": ["string", "null"]}),
            json!({"type": "null"}),
            json!({"oneOf": [text, {"type": "integer"}]}),
            json!({"maxLength": 9}),
            json!(true),
        ] {
            let union = json!({"oneOf": [one, nothing]});
            assert_argument(&union, &union);
        }
        for union in [
            json!({"oneOf": [text, nothing], "maxLength": 9}),
            json!({"oneOf": [text, nothing, {"type": "integer"}]}),
            json!({"anyOf": [text, nothing]}),
        ] {
            assert_argument(&union, &union);
        }
    }

    /// They go only where they say nothing, and never an argument named like one.
    #[test]
    fn a_format_goes_from_integers_alone_and_required_when_empty() {
        assert_argument(
            &json!({"type": "object", "required": [],
                    "properties": {"format": {"type": "integer", "format": "int32"}}}),
            &json!({"type": "object", "properties": {"format": {"type": "integer"}}}),
        );
        let text = json!({"type": "string", "format": "int32"});
        assert_argument(&text, &text);
    }

    #[test]
    fn a_reference_is_written_out_with_both_texts() {
        let input = json!({
            "properties": {
                "alone": {"$ref": "#/$defs/Kind"},
                "or_null": {"oneOf": [
                    {"$ref": "#/$defs/Kind", "description": "Said\nhere."}, {"type": "null"},
                ]},
                "with_default": {"$ref": "#/$defs/Kind", "default": "x"},
                "list": {"type": "array", "items": {"$ref": "#/$defs/Kind"}},
            },
            "$defs": {"Kind": {"type": "string", "enum": ["x"], "description": "Said there."}},
        });
        let expected = json!({"properties": {
            "alone": {"type": "string", "enum": ["x"], "description": "Said there."},
            "or_null": {"type": ["string", "null"], "enum": ["x", null],
                        "description": "Said here. Said there."},
            "with_default": {"type": "string", "enum": ["x"], "description": "Said there.",
                             "default": "x"},
            "list": {"type": "array",
                     "items": {"type": "string", "enum": ["x"], "description": "Said there."}},
        }});
        assert_eq!(made(&input), expected);
    }

    #[test]
    fn a_reference_with_a_constraint_beside_it_stays_with_its_definition() {
        let few = json!({"type": "integer", "maximum": 9, "default": 1});
        let closed = json!({"type": "object", "additionalProperties": false});
        let defs = json!({"Few": few, "Closed": closed});
        for (beside, kept) in [
            (
                json!({"$ref": "#/$defs/Few", "maximum": 5}),
                json!({"Few": few}),
            ),
            (
                json!({"$ref": "#/$defs/Few", "minimum": 5}),
                json!({"Few": few}),
            ),
            (
                json!({"$ref": "#/$defs/Few", "default": 2}),
                json!({"Few": few}),
            ),
            (
                json!({"$ref": "#/$defs/Closed", "properties": {"b": {"type": "string"}}}),
                json!({"Closed": closed}),
            ),
        ] {
            let input = json!({"properties": {"a": beside}, "$defs": defs});
            let expected = json!({"properties": {"a": beside}, "$defs": kept});
            assert_eq!(made(&input), expected, "{beside}");
        }
    }

    #[test]
    fn a_definition_that_holds_itself_stays_one() {
        let tree = json!({"type": "array", "items": {"$ref": "#/$defs/Branch"}});
        let branch = json!({"type": "object", "properties": {"tree": {"$ref": "#/$defs/Tree"}}});
        let garden = json!({"type": "object", "properties": {"tree": {"$ref": "#/$defs/Tree"}}});
        let input = json!({
            "properties": {"a": {"$ref": "#/$defs/Garden"}},
            "$defs": {"Garden": garden, "Tree": tree, "Branch": branch},
        });
        let expected = json!({
            "properties": {"a": garden},
            "$defs": {"Tree": tree, "Branch": branch},
        });
        assert_eq!(made(&input), expected);
    }

    #[test]
    fn a_reference_in_any_other_place_stays_with_its_definitions() {
        let defs = json!({
            "Sum": {"type": "object", "properties": {"in": {"$ref": "#/$defs/Money"}}},
            "Money": {"type": "string", "description": "Three\nletters."},
        });
        let sum = json!({"$ref": "#/$defs/Sum"});
        for place in [
            json!({"type": "object", "additionalProperties": sum}),
            json!({"type": "object", "patternProperties": {"^x": sum}}),
            json!({"type": "object", "propertyNames": sum}),
            json!({"type": "array", "prefixItems": [sum]}),
            json!({"type": "array", "contains": sum}),
            json!({"not": sum}),
            json!({"if": sum, "then": sum, "else": sum}),
        ] {
            let input = json!({"properties": {"a": place}, "$defs": defs});
            assert_eq!(made(&input), input, "{place}");
        }
    }

    /// Moving any part could break an address, so nothing moves.
    #[test]
    fn a_schema_with_other_addresses_stays_whole() {
        for one in [
            json!({"$ref": "#/properties/b"}),
            json!({"$ref": "#/$defs/Gone"}),
            json!({"$ref": "https://example.com/schema"}),
            json!({"$dynamicRef": "#there"}),
            json!({"$anchor": "there", "type": "string"}),
            json!({"$id": "https://example.com/schema", "$ref": "#/$defs/Kind"}),
        ] {
            let input = json!({
                "properties": {"a": one, "b": {"$ref": "#/$defs/Kind"}},
                "required": [],
                "$defs": {"Kind": {"type": "string"}},
            });
            assert_eq!(made(&input), input, "{one}");
        }
    }
}
