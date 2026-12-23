//! Shared project, file and NIP-01 wire types. Event kinds are unsigned 16-bit
//! integers on the wire. Reject wider relay values at the Applesauce boundary.
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::num::TryFromIntError;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Config {
    #[serde(rename = "$schema", skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bunker_pubkey: Option<String>,
    pub relays: Vec<String>,
    pub servers: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub gateway_hostnames: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fallback: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub publish_app_handler: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub publish_profile: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub publish_relay_list: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub publish_server_list: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app_handler: Option<Value>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileEntry {
    pub path: String,
    pub sha256: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub content_type: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Template {
    pub kind: u16,
    pub created_at: u64,
    pub tags: Vec<Vec<String>>,
    pub content: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    pub id: String,
    pub pubkey: String,
    pub created_at: u64,
    pub kind: u16,
    pub tags: Vec<Vec<String>>,
    pub content: String,
    pub sig: String,
}

impl Event {
    /// First value of the named tag, if present.
    pub fn tag(&self, name: &str) -> Option<&str> {
        self.tags
            .iter()
            .find(|t| t.first().is_some_and(|k| k == name))
            .and_then(|t| t.get(1))
            .map(String::as_str)
    }

    /// Collect all values in the order in which the author signed them.
    pub fn values(&self, name: &str) -> Vec<String> {
        self.tags
            .iter()
            .filter_map(|t| match &t[..] {
                [key, value, ..] if key == name => Some(value.clone()),
                _ => None,
            })
            .collect()
    }

    /// Read complete path tags. Callers must validate paths and content
    /// hashes before using either as a filesystem or URL component.
    pub fn files(&self) -> Vec<FileEntry> {
        self.tags
            .iter()
            .filter_map(|t| match &t[..] {
                [key, path, sha256, ..]
                    if key == "path" && !path.is_empty() && !sha256.is_empty() =>
                {
                    Some(FileEntry {
                        path: path.clone(),
                        sha256: sha256.clone(),
                        ..Default::default()
                    })
                }
                _ => None,
            })
            .collect()
    }

    /// Copy the signed fields that can be used to prepare a new event.
    pub fn template(&self) -> Template {
        Template {
            kind: self.kind,
            created_at: self.created_at,
            tags: self.tags.clone(),
            content: self.content.clone(),
        }
    }
}

impl From<&Event> for rustic_applesauce::Event {
    fn from(e: &Event) -> Self {
        Self {
            id: e.id.clone(),
            pubkey: e.pubkey.clone(),
            created_at: e.created_at,
            kind: e.kind.into(),
            tags: e.tags.clone(),
            content: e.content.clone(),
            sig: e.sig.clone(),
        }
    }
}

impl TryFrom<rustic_applesauce::Event> for Event {
    type Error = TryFromIntError;
    fn try_from(e: rustic_applesauce::Event) -> Result<Self, Self::Error> {
        Ok(Self {
            id: e.id,
            pubkey: e.pubkey,
            created_at: e.created_at,
            kind: e.kind.try_into()?,
            tags: e.tags,
            content: e.content,
            sig: e.sig,
        })
    }
}

impl From<&Template> for rustic_applesauce::EventTemplate {
    fn from(t: &Template) -> Self {
        Self {
            kind: t.kind.into(),
            created_at: t.created_at,
            tags: t.tags.clone(),
            content: t.content.clone(),
        }
    }
}

impl TryFrom<rustic_applesauce::EventTemplate> for Template {
    type Error = TryFromIntError;
    fn try_from(t: rustic_applesauce::EventTemplate) -> Result<Self, Self::Error> {
        Ok(Self {
            kind: t.kind.try_into()?,
            created_at: t.created_at,
            tags: t.tags,
            content: t.content,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn project_keys_keep_existing_spelling() {
        let config = json!({
            "$schema":"https://nsyte.run/schemas/config.schema.json",
            "bunkerPubkey":"f".repeat(64), "relays":["ws://localhost:3333"], "servers":[],
            "id":"demo", "title":"Demo", "source":"https://example.org", "description":"test",
            "gatewayHostnames":["localhost"], "fallback":"index.html",
            "publishAppHandler":true, "publishRelayList":true, "publishServerList":true,
            "publishProfile":true, "profile":{"display_name":"Demo"},
            "appHandler":{"kinds":[1]}, "futureField":42
        });
        let model: Config = serde_json::from_value(config.clone()).unwrap();
        assert_eq!(model.extra.len(), 1);
        assert_eq!(serde_json::to_value(model).unwrap(), config);
        assert_eq!(
            serde_json::to_value(Config::default()).unwrap(),
            json!({"relays":[],"servers":[]})
        );
        let root: Config = serde_json::from_value(json!({"id":null})).unwrap();
        assert!(root.id.is_none());
    }

    #[test]
    fn files_require_both_a_path_and_a_hash_on_path_tags() {
        let event = Event {
            tags: serde_json::from_value(json!([
                ["d", "site", "ignored"],
                ["path", "/index.html", "first"],
                ["path", "", "missing-name"],
                ["path", "/missing-hash", ""],
                ["path", "/truncated"],
                ["path", "/style.css", "second", "text/css"]
            ]))
            .unwrap(),
            ..Default::default()
        };
        let files = event.files();
        let paths: Vec<_> = files
            .iter()
            .map(|file| (file.path.as_str(), file.sha256.as_str()))
            .collect();
        assert_eq!(paths, [("/index.html", "first"), ("/style.css", "second")]);
    }

    #[test]
    fn signed_and_unsigned_wire_round_trip() {
        let event: Event = serde_json::from_value(json!({
            "id":"id","sig":"signature","pubkey":"author","created_at":123,"kind":35128,
            "content":"body","tags":[[], ["d","docs"],["path"],["path","/a","1"],["path","/b","2","ignored"],["path","",""],["server","A"],["server","B"]]
        })).unwrap();
        assert_eq!(event.tag("d"), Some("docs"));
        assert_eq!(event.tag("missing"), None);
        assert_eq!(event.values("server"), ["A", "B"]);
        assert_eq!(
            event
                .files()
                .iter()
                .map(|f| f.path.as_str())
                .collect::<Vec<_>>(),
            ["/a", "/b"]
        );
        let mut wire = rustic_applesauce::Event::from(&event);
        assert_eq!(Event::try_from(wire.clone()).unwrap(), event);
        wire.kind = 65536;
        assert!(Event::try_from(wire).is_err());
        let template = event.template();
        let mut wire = rustic_applesauce::EventTemplate::from(&template);
        assert_eq!(Template::try_from(wire.clone()).unwrap(), template);
        wire.kind = u64::MAX;
        assert!(Template::try_from(wire).is_err());
    }
}
