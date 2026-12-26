//! A tool's JSON Schemas, read from the `OpenAPI` document, so a tool can't describe an
//! operation differently from the API. `OpenAPI` 3.1 schemas are JSON Schema 2020-12, the
//! dialect MCP assumes. All that changes is where they live: a tool's schema has to stand
//! alone, so what it refers to moves under its own `$defs`. [`shorter()`] then writes it in fewer
//! characters, for a model to read, accepting the same.

mod shorter;
mod worded;
mod words;

use std::sync::LazyLock;

use rmcp::model::JsonObject;
use serde_json::{Map, Value, json};
use utoipa::ToSchema;

use crate::http::api::openapi;

const COMPONENT_PREFIX: &str = "#/components/schemas/";
const DEFS_PREFIX: &str = "#/$defs/";
/// The argument of a create tool that stands for the API's `Idempotency-Key` header.
pub(super) const IDEMPOTENCY_KEY: &str = "idempotency_key";
/// The parameter saying how much of each transaction to answer, and its short value, which is
/// the default of the tools that have it: whoever calls one pays for all it reads.
pub(super) const VIEW: &str = "view";
pub(super) const COMPACT: &str = "compact";

/// Something a tool needs that the document doesn't hold: a bug in the tool table or the
/// document, which a test catches.
#[derive(Debug, Clone, thiserror::Error)]
#[error("the OpenAPI document has no {0}")]
pub(super) struct MissingFromDocument(pub String);

static DOCUMENT: LazyLock<Value> =
    LazyLock::new(|| serde_json::to_value(openapi::document()).unwrap_or(Value::Null));

/// One operation of the document, by its `operationId`.
pub(super) struct Operation {
    body: &'static Value,
    id: &'static str,
    path: &'static str,
}

impl Operation {
    pub(super) fn find(id: &'static str) -> Result<Self, MissingFromDocument> {
        DOCUMENT["paths"]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(path, item)| Some((path, item.as_object()?)))
            .flat_map(|(path, item)| item.values().map(move |body| (path, body)))
            .find(|(_, body)| body["operationId"] == id)
            .map(|(path, body)| Self { body, id, path })
            .ok_or_else(|| MissingFromDocument(format!("operation {id}")))
    }

    /// The path the document gives this operation, `{…}` standing for its path
    /// parameters.
    pub(super) fn path(&self) -> &'static str {
        self.path
    }

    /// Whether the operation creates something, answering `201`.
    pub(super) fn creates(&self) -> bool {
        !self.body["responses"]["201"].is_null()
    }

    /// The tool's arguments: every path and query parameter as a property, beside the
    /// body's own for an operation taking one. `omit` names a parameter the tool fills in
    /// itself, or an optional member of the body, beside a parameter, that it doesn't take.
    pub(super) fn input(&self, omit: Option<&str>) -> Result<JsonObject, MissingFromDocument> {
        let mut properties = Map::new();
        let mut required = Vec::new();
        for parameter in self.body["parameters"].as_array().into_iter().flatten() {
            let Some(name) = parameter["name"].as_str() else {
                continue;
            };
            if parameter["in"] == "header" || omit == Some(name) {
                continue;
            }
            let mut schema = parameter["schema"].clone();
            if let (Some(schema), Some(description)) =
                (schema.as_object_mut(), parameter.get("description"))
            {
                schema.insert("description".to_owned(), description.clone());
            }
            properties.insert(name.to_owned(), schema);
            if parameter["required"] == true {
                required.push(name);
            }
        }
        let body = &self.body["requestBody"]["content"]["application/json"]["schema"];
        if body.is_null() {
            return standalone(json!({
                "type": "object",
                "properties": properties,
                "required": required,
                "additionalProperties": false,
            }));
        }
        if properties.is_empty() {
            return standalone(body.clone());
        }
        let mut input = match component_named(body) {
            Some(name) => DOCUMENT["components"]["schemas"]
                .get(name)
                .ok_or_else(|| MissingFromDocument(format!("schema {name}")))?
                .clone(),
            None => body.clone(),
        };
        if let (Some(name), Some(members)) = (omit, input["properties"].as_object_mut()) {
            members.remove(name);
        }
        for (name, schema) in properties {
            if input["properties"].get(&name).is_some() {
                return Err(MissingFromDocument(format!(
                    "separate names for the parameter and the body member `{name}` of {}",
                    self.id
                )));
            }
            input["properties"][name] = schema;
        }
        let mut all_required: Vec<Value> = required.into_iter().map(Value::from).collect();
        all_required.extend(input["required"].as_array().into_iter().flatten().cloned());
        input["required"] = Value::Array(all_required);
        standalone(input)
    }

    /// [`Self::input`] of a create, with the [`IDEMPOTENCY_KEY`] a tool takes where the
    /// API takes a header.
    pub(super) fn input_with_key(&self) -> Result<JsonObject, MissingFromDocument> {
        let mut input = self.input(None)?;
        let key = json!({
            "type": ["string", "null"],
            "minLength": 1,
            "maxLength": 128,
            "pattern": "^[!-~]+$",
            "description": "One per new thing. Repeat it to retry: for 24 hours that gets the first answer, creating \
                            nothing.",
        });
        input
            .get_mut("properties")
            .and_then(Value::as_object_mut)
            .ok_or_else(|| MissingFromDocument(format!("arguments of {}", self.id)))?
            .insert(IDEMPOTENCY_KEY.to_owned(), key);
        Ok(input)
    }

    /// Whether the operation queues work to be done later, answering `202`.
    pub(super) fn queues(&self) -> bool {
        !self.body["responses"]["202"].is_null()
    }

    /// [`Self::input`] of a tool that answers the `compact` [`VIEW`] unless asked for another.
    pub(super) fn input_compact(
        &self,
        omit: Option<&str>,
    ) -> Result<JsonObject, MissingFromDocument> {
        let mut input = self.input(omit)?;
        input
            .get_mut("properties")
            .and_then(|properties| properties.get_mut(VIEW))
            .and_then(Value::as_object_mut)
            .ok_or_else(|| MissingFromDocument(format!("`{VIEW}` of {}", self.id)))?
            .insert("default".to_owned(), Value::from(COMPACT));
        Ok(input)
    }

    /// What amounts the operation's answer holds, its `200`, `201` or `202`; a `204` holds
    /// nothing.
    pub(super) fn answers_amounts(&self) -> Result<Amounts, MissingFromDocument> {
        if !self.body["responses"]["204"].is_null() {
            return Ok(Amounts::None);
        }
        let status = if self.creates() {
            "201"
        } else if self.queues() {
            "202"
        } else {
            "200"
        };
        let schema = &self.body["responses"][status]["content"]["application/json"]["schema"];
        if schema.is_null() {
            return Err(MissingFromDocument(format!("answer of {}", self.id)));
        }
        let answer = Value::Object(standalone(schema.clone())?);
        Ok(if !answer.to_string().contains("\"minor_units\"") {
            Amounts::None
        } else if answer["$defs"].get(PLANNED_ITEM).is_some() {
            Amounts::WithPlannedItems
        } else {
            Amounts::Signed
        })
    }
}

/// The schema of what every answer naming a planned item holds.
const PLANNED_ITEM: &str = "PlannedItemId";

/// The amounts of an answer, by how a model has to read them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Amounts {
    None,
    /// None of them is about a planned item: negative is money out or owed.
    Signed,
    /// It names planned items, whose amounts are positive whichever way the money goes.
    WithPlannedItems,
}

/// The arguments of a tool narrower than its operation, from a type of the tool's own.
pub(super) fn input_of<T: ToSchema>() -> Result<JsonObject, MissingFromDocument> {
    let mut schemas = Vec::new();
    T::schemas(&mut schemas);
    let own = schemas
        .into_iter()
        .map(|(name, schema)| (name, serde_json::to_value(schema).unwrap_or(Value::Null)))
        .collect();
    standalone_with(
        serde_json::to_value(T::schema()).unwrap_or(Value::Null),
        &own,
    )
}

/// The arguments of `tool`, as `input` has them, in fewer characters. It can't fail: a shape
/// it doesn't know stays as it is.
pub(super) fn shorter(tool: &str, input: JsonObject) -> JsonObject {
    worded::worded(tool, shorter::written_out(input))
}

/// What is wrong with the rows of `schema/words.rs`, for every tool with its arguments.
#[cfg(test)]
pub(super) fn wrong_words(tools: Vec<(&str, JsonObject)>) -> Vec<String> {
    let written_out = |(tool, input)| (tool, shorter::written_out(input));
    let schemas: Vec<_> = tools.into_iter().map(written_out).collect();
    let rows: Vec<_> = words::words().copied().collect();
    worded::wrong_rows(&rows, &schemas)
}

/// `schema` as a schema of its own: an object at its root, as MCP asks, with what it
/// refers to under `$defs`.
fn standalone(schema: Value) -> Result<JsonObject, MissingFromDocument> {
    standalone_with(schema, &Map::new())
}

/// As [`standalone`], with `own` schemas beside the document's.
fn standalone_with(
    schema: Value,
    own: &Map<String, Value>,
) -> Result<JsonObject, MissingFromDocument> {
    let component = |name: &str| {
        own.get(name)
            .or_else(|| DOCUMENT["components"]["schemas"].get(name))
            .ok_or_else(|| MissingFromDocument(format!("schema {name}")))
    };
    let mut root = match component_named(&schema) {
        Some(name) => component(name)?.clone(),
        None => schema,
    };
    let mut wanted = Vec::new();
    point_at_defs(&mut root, &mut wanted);
    let mut defs = Map::new();
    while let Some(name) = wanted.pop() {
        if !defs.contains_key(&name) {
            let mut schema = component(&name)?.clone();
            point_at_defs(&mut schema, &mut wanted);
            defs.insert(name, schema);
        }
    }
    let Value::Object(mut root) = root else {
        return Err(MissingFromDocument("object schema".to_owned()));
    };
    if !defs.is_empty() {
        root.insert("$defs".to_owned(), Value::Object(defs));
    }
    Ok(root)
}

/// The component `schema` is nothing but a reference to.
fn component_named(schema: &Value) -> Option<&str> {
    schema.get("$ref")?.as_str()?.strip_prefix(COMPONENT_PREFIX)
}

/// Points every reference in `value` under `$defs`, adding its name to `wanted`.
fn point_at_defs(value: &mut Value, wanted: &mut Vec<String>) {
    match value {
        Value::Object(object) => {
            for (key, nested) in object.iter_mut() {
                if key == "$ref" {
                    if let Some(name) = nested
                        .as_str()
                        .and_then(|text| text.strip_prefix(COMPONENT_PREFIX))
                    {
                        wanted.push(name.to_owned());
                        *nested = Value::String(format!("{DEFS_PREFIX}{name}"));
                    }
                } else {
                    point_at_defs(nested, wanted);
                }
            }
        }
        Value::Array(items) => items
            .iter_mut()
            .for_each(|item| point_at_defs(item, wanted)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One argument can't be both: the parameter would silently replace the member.
    #[test]
    fn a_parameter_named_like_a_body_member_is_refused() {
        static BODY: LazyLock<Value> = LazyLock::new(|| {
            json!({
                "parameters": [{"name": "name", "in": "path", "required": true,
                                "schema": {"type": "string"}}],
                "requestBody": {"content": {"application/json": {"schema": {
                    "type": "object", "properties": {"name": {"type": "string"}},
                }}}},
            })
        });
        let operation = Operation {
            body: &BODY,
            id: "renameThing",
            path: "/things/{name}",
        };
        let refused = operation.input(None).map(|_| ()).map_err(|error| error.0);
        assert_eq!(
            refused,
            Err(
                "separate names for the parameter and the body member `name` of renameThing"
                    .to_owned()
            )
        );
    }
}
