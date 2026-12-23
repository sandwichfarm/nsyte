//! Evaluate the rules in the bundled draft-07 schema. The CLI reports every
//! issue in schema order and uses the same JSON pointers/messages as Ajv.
use std::{collections::HashMap, sync::LazyLock};

use fluent_uri::Uri;
use regex::Regex;
use serde_json::Value;

pub(super) static SCHEMA: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../src/schemas/config.schema.json"))
        .expect("bundled config schema")
});

#[derive(Debug, PartialEq)]
pub(super) struct Issue {
    pub path: String,
    pub message: String,
}

impl Issue {
    fn new(path: &str, message: impl Into<String>) -> Self {
        Self {
            path: if path.is_empty() { "/" } else { path }.to_owned(),
            message: message.into(),
        }
    }

    fn suggestion(&self) -> Option<&'static str> {
        let path = self.path.as_str();
        let message = self.message.as_str();
        if message.contains("pattern") {
            if path.starts_with("/relays/") {
                return Some("Relay URLs must start with 'wss://' or 'ws://'");
            }
            if path.starts_with("/servers/") {
                return Some("Server URLs must start with 'https://' or 'http://'");
            }
            if path == "/bunkerPubkey" {
                return Some("Bunker public key must be a 64-character hex string");
            }
        }
        match message {
            "must have required property 'relays'" => {
                Some("Add at least one relay URL to the 'relays' array")
            }
            "must have required property 'servers'" => {
                Some("Add at least one Blossom server URL to the 'servers' array")
            }
            "must be equal to one of the allowed values" if path.contains("/platforms/") => {
                Some("Valid platforms are: web, linux, windows, macos, android, ios")
            }
            "must be <= 65535" | "must be >= 0" if path.contains("/kinds/") => {
                Some("Event kinds must be between 0 and 65535")
            }
            _ => None,
        }
    }
}

pub(super) fn suggestions(issues: &[Issue]) -> Vec<&'static str> {
    let mut result = Vec::new();
    for tip in issues.iter().filter_map(Issue::suggestion) {
        if !result.contains(&tip) {
            result.push(tip);
        }
    }
    result
}

/// URLs included in public events and terminal previews must not expose
/// HTTP user information, API credentials or signed download URLs. Accept
/// bare relay hosts here as well, before they are normalized by the CLI.
pub fn has_url_credentials(input: &str) -> bool {
    let input = input.trim();
    let input = input.split('#').next().unwrap();
    let (address, query) = input.split_once('?').unwrap_or((input, ""));
    let authority = address
        .split_once("://")
        .map_or(address, |(_, host)| host)
        .trim_start_matches(['/', '\\'])
        .split(['/', '\\'])
        .next()
        .unwrap();
    if authority
        .rsplit_once('@')
        .is_some_and(|(user, _)| !user.is_empty() && user != ":")
    {
        return true;
    }
    url::form_urlencoded::parse(query.as_bytes()).any(|(name, value)| {
        !value.is_empty()
            && matches!(
                name.to_ascii_lowercase().replace(['-', '_'], "").as_str(),
                "token"
                    | "accesstoken"
                    | "refreshtoken"
                    | "idtoken"
                    | "sessiontoken"
                    | "apikey"
                    | "xapikey"
                    | "secret"
                    | "clientsecret"
                    | "privatekey"
                    | "password"
                    | "passwd"
                    | "auth"
                    | "authorization"
                    | "bearer"
                    | "jwt"
                    | "sig"
                    | "signature"
                    | "xamzsignature"
                    | "xamzsecuritytoken"
                    | "xamzcredential"
                    | "xgoogsignature"
                    | "xgoogcredential"
                    | "xgoogapikey"
            )
    })
}

pub(super) const CREDENTIALS_ERROR: &str = "URLs must not contain credentials";

fn valid_uri(value: &str) -> bool {
    // Ajv requires a nonempty hierarchical part and also permits a leading
    // double slash to be interpreted as a path after the scheme.
    let Some((scheme, rest)) = value.split_once(':') else {
        return false;
    };
    !rest.is_empty()
        && !rest.starts_with(['?', '#'])
        && (Uri::parse(value).is_ok()
            || rest
                .strip_prefix("//")
                .is_some_and(|path| Uri::parse(format!("{scheme}:/{path}").as_str()).is_ok()))
}

fn valid_hostname(value: &str) -> bool {
    let host = value.strip_suffix('.').unwrap_or(value);
    host.len() <= 253
        && host.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        })
}

fn type_matches(value: &Value, kind: &str) -> bool {
    match kind {
        "string" => value.is_string(),
        "array" => value.is_array(),
        "object" => value.is_object(),
        "boolean" => value.is_boolean(),
        "integer" => value.as_f64().is_some_and(|v| v.fract() == 0.0),
        "null" => value.is_null(),
        _ => false,
    }
}

fn check_string(text: &str, rule: &Value, path: &str, issues: &mut Vec<Issue>) {
    let before = issues.len();
    if let Some(max) = rule["maxLength"].as_u64()
        && text.chars().count() > max as usize
    {
        issues.push(Issue::new(
            path,
            format!("must NOT have more than {max} characters"),
        ));
    }
    if let Some(min) = rule["minLength"].as_u64()
        && text.chars().count() < min as usize
    {
        issues.push(Issue::new(
            path,
            format!("must NOT have fewer than {min} characters"),
        ));
    }
    if let Some(pattern) = rule["pattern"].as_str()
        && !Regex::new(pattern)
            .expect("bundled schema pattern")
            .is_match(text)
    {
        issues.push(Issue::new(
            path,
            format!("must match pattern \"{pattern}\""),
        ));
    }
    match rule["format"].as_str() {
        Some("uri") if !valid_uri(text) => {
            issues.push(Issue::new(path, "must match format \"uri\""))
        }
        Some("hostname") if !valid_hostname(text) => {
            issues.push(Issue::new(path, "must match format \"hostname\""))
        }
        _ => {}
    }
    let published_url = (rule["format"] == "uri" && path != "/$schema")
        || (path.starts_with("/appHandler/platforms/") && text.contains("://"));
    if published_url && issues.len() == before && has_url_credentials(text) {
        issues.push(Issue::new(path, CREDENTIALS_ERROR));
    }
}

fn check_schema(value: &Value, rule: &Value, path: &str, issues: &mut Vec<Issue>) {
    if let Some(choices) = rule["oneOf"].as_array() {
        let start = issues.len();
        let mut matches = 0;
        for choice in choices {
            let before = issues.len();
            check_schema(value, choice, path, issues);
            matches += usize::from(before == issues.len());
        }
        if matches == 1 {
            issues.truncate(start);
        } else {
            issues.push(Issue::new(path, "must match exactly one schema in oneOf"));
        }
        return;
    }
    if let Some(kind) = rule["type"].as_str()
        && !type_matches(value, kind)
    {
        issues.push(Issue::new(path, format!("must be {kind}")));
    }
    if let Some(allowed) = rule["enum"].as_array()
        && !allowed.contains(value)
    {
        issues.push(Issue::new(
            path,
            "must be equal to one of the allowed values",
        ));
    }
    match value {
        Value::Object(object) => {
            if let Some(required) = rule["required"].as_array() {
                for key in required.iter().filter_map(Value::as_str) {
                    if !object.contains_key(key) {
                        issues.push(Issue::new(
                            path,
                            format!("must have required property '{key}'"),
                        ));
                    }
                }
            }
            if let Some(properties) = rule["properties"].as_object() {
                if rule["additionalProperties"] == false {
                    for key in object.keys() {
                        if !properties.contains_key(key) {
                            issues.push(Issue::new(path, "must NOT have additional properties"));
                        }
                    }
                }
                for (key, schema) in properties {
                    if let Some(child) = object.get(key) {
                        check_schema(child, schema, &format!("{path}/{key}"), issues);
                    }
                }
            }
        }
        Value::Array(values) if rule.get("items").is_some() => {
            let items = &rule["items"];
            for (i, child) in values.iter().enumerate() {
                check_schema(child, items, &format!("{path}/{i}"), issues);
            }
            if rule["uniqueItems"] == true {
                // All unique arrays in the schema contain strings or integer kinds.
                // Ajv checks from the end and reports the first matching pair.
                let mut index = HashMap::new();
                for (i, child) in values.iter().enumerate().rev() {
                    let key = match (items["type"].as_str(), child) {
                        (Some("string"), Value::String(s)) => s.clone(),
                        (Some("integer"), Value::Number(n)) if type_matches(child, "integer") => {
                            (n.as_f64().unwrap() as i128).to_string()
                        }
                        _ => continue,
                    };
                    if let Some(prev) = index.insert(key, i) {
                        issues.push(Issue::new(path, format!("must NOT have duplicate items (items ## {prev} and {i} are identical)")));
                        break;
                    }
                }
            }
        }
        Value::String(text) => check_string(text, rule, path, issues),
        Value::Number(number) => {
            let n = number.as_f64().unwrap();
            if let Some(max) = rule["maximum"].as_f64()
                && n > max
            {
                issues.push(Issue::new(path, format!("must be <= {max}")));
            }
            if let Some(min) = rule["minimum"].as_f64()
                && n < min
            {
                issues.push(Issue::new(path, format!("must be >= {min}")));
            }
        }
        _ => {}
    }
}

fn truthy(value: &Value) -> bool {
    !value.is_null() && value != false && value != "" && value.as_f64() != Some(0.0)
}

/// Check publication rules that depend on the site type after shape validation.
pub(super) fn validate(config: &Value) -> Vec<Issue> {
    let mut issues = Vec::new();
    check_schema(config, &SCHEMA, "", &mut issues);
    let root = config["id"].is_null() || config["id"] == "";
    if root
        && config["publishAppHandler"] == true
        && truthy(&config["appHandler"])
        && !truthy(&config["appHandler"]["id"])
    {
        issues.push(Issue::new("/appHandler/id",
            "is required for root sites (sites without an 'id' field). Root sites must specify 'appHandler.id' to publish app handlers."));
    }
    let metadata = ["publishProfile", "publishRelayList", "publishServerList"];
    if !root && metadata.iter().any(|key| config[*key] == true) {
        let requested: Vec<_> = metadata
            .into_iter()
            .filter(|key| truthy(&config[*key]))
            .collect();
        issues.push(Issue::new(&format!("/{}", requested[0]), format!(
            "Publishing profile, relay list, and server list is only allowed for root sites. Named sites cannot override user-level metadata. Remove {} from your config or set 'id' to null/empty string to make this a root site.",
            requested.join(", ")
        )));
    }
    let profile = &config["profile"];
    if truthy(&config["publishProfile"])
        && match profile {
            Value::Object(fields) => fields.is_empty(),
            Value::Array(fields) => fields.is_empty(),
            Value::String(text) => text.is_empty(),
            _ => true,
        }
    {
        issues.push(Issue::new("/profile",
            "is required when 'publishProfile' is true. Add a 'profile' object with at least one field (name, about, picture, etc.)."));
    }
    issues
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn numeric_constraints_without_a_type_do_not_imply_event_kinds() {
        // A JSON Schema range applies to numbers even when no type is specified.
        // Ports share the kind range but should never trigger a kind-specific tip.
        let range = json!({"minimum": 0, "maximum": 65535});
        let mut issues = Vec::new();
        for port in [json!(0), json!(65535), json!(65536), json!(-1)] {
            check_schema(&port, &range, "/port", &mut issues);
        }
        assert_eq!(
            issues,
            [
                Issue::new("/port", "must be <= 65535"),
                Issue::new("/port", "must be >= 0")
            ]
        );
        assert!(suggestions(&issues).is_empty());
    }

    #[test]
    fn unexpected_types_fail_instead_of_skipping_a_rule() {
        assert!(!type_matches(&Value::Null, "unsupported"));
        let issues = validate(&json!({"relays":[{}],"servers":[]}));
        assert_eq!(issues, [Issue::new("/relays/0", "must be string")]);
    }
}
