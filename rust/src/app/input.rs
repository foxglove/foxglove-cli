//! Tool arguments from `--input`, `--field` and `--tab`.

use std::io::BufRead;
use std::path::Path;

use serde_json::{Map, Value};

use super::client::Tool;
use super::names::short_name;
use super::AppError;

/// The tool input that names the app tab. Users set it with `--tab`.
pub(super) const TAB_FIELD: &str = "__mcp_app_tab_id";

/// Read the `--input` value: JSON text, `@file`, or `-` for stdin.
pub(super) fn read_input(
    input: Option<&str>,
    stdin: &mut dyn BufRead,
) -> Result<Map<String, Value>, AppError> {
    let Some(input) = input else {
        return Ok(Map::new());
    };
    let text = if input == "-" {
        let mut text = String::new();
        stdin
            .read_to_string(&mut text)
            .map_err(|error| AppError::other(format!("Failed to read standard input: {error}")))?;
        without_byte_order_mark(text)
    } else if let Some(path) = input.strip_prefix('@') {
        read_file(path)?
    } else {
        input.to_owned()
    };
    let arguments: Map<String, Value> = serde_json::from_str(&text).map_err(|error| {
        let error = AppError::other(format!("--input must be a JSON object: {error}"));
        if Path::new(input).is_file() {
            error.with_hint(format!("To read the file, use `--input \"@{input}\"`."))
        } else {
            error
        }
    })?;
    if arguments.contains_key(TAB_FIELD) {
        return Err(use_tab_option());
    }
    Ok(arguments)
}

/// Read the text of each `--field` value: the value itself, or the content of `@file`.
pub(super) fn read_fields(fields: &[(String, String)]) -> Result<Vec<(&str, String)>, AppError> {
    fields
        .iter()
        .map(|(name, value)| {
            let text = match value.strip_prefix('@') {
                Some(literal) if literal.starts_with('@') => literal.to_owned(),
                Some(path) => read_file(path)?,
                None => value.clone(),
            };
            Ok((name.as_str(), text))
        })
        .collect()
}

/// Add each `--field` and the `--tab` value to `arguments`.
pub(super) fn add_fields(
    tool: &Tool,
    arguments: &mut Map<String, Value>,
    fields: Vec<(&str, String)>,
    tab: Option<&str>,
) -> Result<(), AppError> {
    let properties = properties(tool);
    for (name, text) in fields {
        if name == TAB_FIELD {
            return Err(use_tab_option());
        }
        let schema = properties
            .and_then(|properties| properties.get(name))
            .ok_or_else(|| unknown_field(tool, name))?;
        let value = convert(schema, text).map_err(|expected| {
            AppError::other(format!("--field {name}: the value must be {expected}"))
        })?;
        arguments.insert(name.to_owned(), value);
    }
    if let Some(tab) = tab {
        if !properties.is_some_and(|properties| properties.contains_key(TAB_FIELD)) {
            return Err(AppError::other(format!(
                "{} does not act on a tab. Remove --tab.",
                short_name(&tool.name)
            )));
        }
        arguments.insert(TAB_FIELD.to_owned(), tab.into());
    }
    Ok(())
}

/// The inputs that the tool's schema defines.
pub(super) fn properties(tool: &Tool) -> Option<&Map<String, Value>> {
    tool.input_schema.get("properties")?.as_object()
}

/// The types that a schema allows. Empty when the schema has no `type`.
pub(super) fn schema_types(schema: &Value) -> Vec<&str> {
    match schema.get("type") {
        Some(Value::String(name)) => vec![name],
        Some(Value::Array(names)) => names.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    }
}

/// Convert a field's text to the type in its schema, or return a description of that type.
fn convert(schema: &Value, text: String) -> Result<Value, &'static str> {
    let types = schema_types(schema);
    if types.contains(&"string") {
        return Ok(Value::String(text));
    }
    let value: Option<Value> = serde_json::from_str(&text).ok();
    let (expected, valid): (_, fn(&Value) -> bool) = match types.as_slice() {
        ["integer"] => ("an integer", |value| value.is_i64() || value.is_u64()),
        ["number"] => ("a number", Value::is_number),
        ["boolean"] => ("true or false", Value::is_boolean),
        _ => ("JSON", |_| true),
    };
    value.filter(valid).ok_or(expected)
}

fn read_file(path: &str) -> Result<String, AppError> {
    std::fs::read_to_string(path)
        .map(without_byte_order_mark)
        .map_err(|error| AppError::other(format!("Failed to read {path}: {error}")))
}

/// Windows editors and PowerShell can put a byte order mark before the text.
fn without_byte_order_mark(text: String) -> String {
    match text.strip_prefix('\u{feff}') {
        Some(rest) => rest.to_owned(),
        None => text,
    }
}

fn use_tab_option() -> AppError {
    AppError::other(format!("Use --tab to choose the app tab, not {TAB_FIELD}."))
}

fn unknown_field(tool: &Tool, name: &str) -> AppError {
    let names = properties(tool)
        .into_iter()
        .flat_map(Map::keys)
        .filter(|name| *name != TAB_FIELD)
        .map(String::as_str)
        .collect::<Vec<_>>();
    let tool = short_name(&tool.name);
    AppError::other(if names.is_empty() {
        format!("{tool} has no input {name:?}. It takes no inputs.")
    } else {
        format!(
            "{tool} has no input {name:?}. Its inputs are: {}.",
            names.join(", ")
        )
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::convert;

    #[test]
    fn field_text_is_converted_to_the_schema_type() {
        for (schema, text, expected) in [
            (json!({"type": "string"}), "12", Ok(json!("12"))),
            (
                json!({"type": ["string", "null"]}),
                "null",
                Ok(json!("null")),
            ),
            (json!({"type": "integer"}), "12", Ok(json!(12))),
            (json!({"type": "integer"}), "1.5", Err("an integer")),
            (json!({"type": "number"}), "-1.5", Ok(json!(-1.5))),
            (json!({"type": "number"}), "\"1\"", Err("a number")),
            (json!({"type": "boolean"}), "true", Ok(json!(true))),
            (json!({"type": "boolean"}), "yes", Err("true or false")),
            (json!({"type": "array"}), "[1]", Ok(json!([1]))),
            (json!({"anyOf": []}), "{\"a\":1}", Ok(json!({"a": 1}))),
            (json!({"type": "object"}), "a", Err("JSON")),
        ] {
            assert_eq!(
                convert(&schema, text.to_owned()),
                expected,
                "{schema} {text}"
            );
        }
    }
}
