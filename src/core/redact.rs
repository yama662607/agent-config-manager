//! Removes credentials from anything shown to a person or written to a report.
use serde_json::{json, Value};

/// Names that mark a value as secret, as regular expressions. Field names also match
/// "credential", which is too common in provider error messages to hide there.
const SECRET_WORDS: [&str; 7] = [
    "token",
    "password",
    "secret",
    "api[_-]?key",
    "authorization",
    "access[_-]?token",
    "client[_-]?secret",
];

pub fn redact_text(text: &str) -> String {
    use std::sync::OnceLock;
    static PATTERNS: OnceLock<Vec<regex::Regex>> = OnceLock::new();
    let text = if let Ok(value) = serde_json::from_str::<Value>(text) {
        if value.is_object() || value.is_array() {
            redact_value(&value).to_string()
        } else {
            text.to_owned()
        }
    } else {
        text.to_owned()
    };
    let patterns = PATTERNS.get_or_init(|| { let words = SECRET_WORDS.join("|"); [
        r#"(?is)["']?(?:env|headers)["']?\s*[:=]\s*\{[^}]*\}"#,
        r"(?i)(?:sk-[a-z0-9_-]{16,}|gh[pousr]_[a-z0-9]{16,}|github_pat_[a-z0-9_]{16,}|npm_[a-z0-9]{16,}|AKIA[A-Z0-9]{16})",
        r#"(?i)(?:bearer\s+)[^\s"']+"#,
        &format!(r#"(?i)["']?(?:{words})["']?\s*[:=]\s*(?:"[^"]*"|'[^']*'|[^\s,;}}]+)"#),
        &format!(r#"(?i)--(?:{words})\s+(?:"[^"]*"|'[^']*'|[^\s]+)"#),
        r"(?i)https?://[^\s/]+:[^\s/@]+@",
    ].iter().map(|pattern| regex::Regex::new(pattern).expect("redaction expression")).collect() });
    patterns.iter().fold(text, |result, pattern| {
        pattern.replace_all(&result, "[REDACTED]").into_owned()
    })
}

pub fn redact_value(value: &Value) -> Value {
    match value {
        Value::Object(fields) => Value::Object(
            fields
                .iter()
                .map(|(key, value)| {
                    (
                        key.clone(),
                        if protected_field(key) {
                            json!("[REDACTED]")
                        } else {
                            redact_value(value)
                        },
                    )
                })
                .collect(),
        ),
        Value::Array(values) => {
            let mut hide_next = false;
            Value::Array(
                values
                    .iter()
                    .map(|value| {
                        if hide_next {
                            hide_next = false;
                            return json!("[REDACTED]");
                        }
                        if let Some(text) = value.as_str() {
                            if text.starts_with('-')
                                && !text.contains('=')
                                && sensitive_name(&compact(text))
                            {
                                hide_next = true;
                                return json!(text);
                            }
                        }
                        redact_value(value)
                    })
                    .collect(),
            )
        }
        Value::String(text) => json!(redact_text(text)),
        _ => value.clone(),
    }
}

fn compact(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn protected_field(key: &str) -> bool {
    let name = compact(key);
    name == "env" || name == "headers" || sensitive_name(&name)
}

fn sensitive_name(name: &str) -> bool {
    name.contains("credential")
        || SECRET_WORDS
            .iter()
            .any(|word| name.contains(&word.replace("[_-]?", "")))
}

pub fn redact_command_output(text: &str, args: &[String]) -> String {
    fn collect(value: &Value, protected: bool, secrets: &mut Vec<String>) {
        match value {
            Value::Object(fields) => {
                for (key, value) in fields {
                    collect(value, protected || protected_field(key), secrets);
                }
            }
            Value::Array(values) => {
                let mut next = false;
                for value in values {
                    collect(value, protected || next, secrets);
                    next = value.as_str().is_some_and(|value| {
                        value.starts_with('-') && sensitive_name(&value.to_lowercase())
                    });
                }
            }
            Value::String(value) if protected && !value.is_empty() => secrets.push(value.clone()),
            _ => {}
        }
    }
    let mut secrets = Vec::new();
    let mut next = false;
    for arg in args {
        if next && !arg.is_empty() {
            secrets.push(arg.clone());
        }
        next = arg.starts_with('-') && sensitive_name(&arg.to_lowercase());
        if let Ok(value) = serde_json::from_str::<Value>(arg) {
            collect(&value, false, &mut secrets);
        }
        if next {
            if let Some((_, value)) = arg.split_once('=') {
                if !value.is_empty() {
                    secrets.push(value.to_owned());
                }
                next = false;
            }
        }
    }
    secrets.sort_by_key(|secret| std::cmp::Reverse(secret.len()));
    let mut result = text.to_owned();
    for secret in secrets {
        // Providers commonly echo the serialized request, including escaped newlines/quotes.
        let encoded = serde_json::to_string(&secret).expect("string serialization");
        result = result.replace(&encoded[1..encoded.len() - 1], "[REDACTED]");
        result = result.replace(&secret, "[REDACTED]");
    }
    redact_text(&result)
}
