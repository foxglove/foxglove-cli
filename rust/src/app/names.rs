//! Tool names without the prefix that the app uses.
//!
//! In the app, the prefix separates these tools from cloud tools. The CLI has no cloud tools, so
//! it shows no prefix. Requests to the app keep the full name.

use serde_json::Value;

const PREFIX: &str = "client__";
/// These tools return text that Foxglove wrote, which names other tools.
const SKILL_TOOLS: [&str; 2] = ["get_skill", "get_skills"];

pub(super) fn short_name(name: &str) -> &str {
    name.strip_prefix(PREFIX).unwrap_or(name)
}

/// Shorten each tool name in `text`.
pub(super) fn shorten(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(index) = rest.find(PREFIX) {
        let (before, name) = (&rest[..index], &rest[index + PREFIX.len()..]);
        result.push_str(before);
        let starts_word = !before.ends_with(|c: char| c.is_alphanumeric() || c == '_');
        if !(starts_word && name.starts_with(|c: char| c.is_ascii_lowercase())) {
            result.push_str(PREFIX);
        }
        rest = name;
    }
    result.push_str(rest);
    result
}

/// Shorten each tool name in the strings of `value`.
pub(super) fn shorten_all(value: &mut Value) {
    match value {
        Value::String(text) => *text = shorten(text),
        Value::Array(items) => items.iter_mut().for_each(shorten_all),
        Value::Object(fields) => fields.values_mut().for_each(shorten_all),
        _ => {}
    }
}

/// Shorten the tool names in the text that Foxglove wrote in the result of `tool`. The other
/// strings, such as the source of a script, belong to the user and stay as they are.
pub(super) fn shorten_result(tool: &str, data: &mut Value) {
    if SKILL_TOOLS.contains(&short_name(tool)) {
        shorten_all(data);
        return;
    }
    for (key, value) in data.as_object_mut().into_iter().flatten() {
        if matches!(key.as_str(), "error" | "hints" | "note" | "warnings") || key.ends_with("Hint")
        {
            shorten_all(value);
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{shorten, shorten_result};

    #[test]
    fn only_whole_tool_names_are_shortened() {
        for (text, expected) in [
            (
                "Call client__status, or `client__navigate`'s view.",
                "Call status, or `navigate`'s view.",
            ),
            ("client__a/client__b", "a/b"),
            (
                "my_client__a client__ client__9",
                "my_client__a client__ client__9",
            ),
            ("é client__é", "é client__é"),
        ] {
            assert_eq!(shorten(text), expected);
        }
    }

    #[test]
    fn text_of_the_user_is_not_changed() {
        let text = "client__status";
        let result = |shown: &str| {
            json!({
                "settingsHint": shown,
                "warnings": [shown],
                "sourceCode": text,
                "variables": { "note": text },
            })
        };
        let mut data = result(text);
        shorten_result("client__get_user_script", &mut data);
        assert_eq!(data, result("status"));

        let mut skill = json!({ "body": text });
        shorten_result("client__get_skill", &mut skill);
        assert_eq!(skill, json!({ "body": "status" }));
    }
}
