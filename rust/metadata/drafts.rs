//! Unsigned metadata shared by live publication and signer-free previews.

use anyhow::{Result, ensure};
use serde_json::{Map, Value};

use crate::{Args, Config, Template, config, dry_run, resolve};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Item {
    Handler,
    Recommendation,
    Profile,
    RelayList,
    ServerList,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Mode {
    Preview,
    Publish,
}

/// Which metadata to include after a deploy's site manifest, in publication order.
pub(super) fn deploy_items(args: &Args, config: &Config) -> Vec<Item> {
    [
        (
            Item::Handler,
            "publish-app-handler",
            config.publish_app_handler,
        ),
        (Item::Profile, "publish-profile", config.publish_profile),
        (
            Item::RelayList,
            "publish-relay-list",
            config.publish_relay_list,
        ),
        (
            Item::ServerList,
            "publish-server-list",
            config.publish_server_list,
        ),
    ]
    .into_iter()
    .filter_map(|(item, flag, enabled)| (enabled || args.flag(flag)).then_some(item))
    .collect()
}

/// Build metadata for a deploy preview. Missing item data omits only that item.
pub fn templates(args: &Args, config: &Config, pubkey: &str) -> Result<Vec<Template>> {
    check_endpoints(args, config)?;
    let mut events = Vec::new();
    for item in deploy_items(args, config) {
        if let Ok(drafts) = item.events(args, config, pubkey, Mode::Preview) {
            events.extend(drafts);
        }
    }
    Ok(events)
}

/// Check the original values before normalization can remove credentials.
/// A list containing private URLs must never become public NIP-65 or Blossom tags.
pub(super) fn check_endpoints(args: &Args, config: &Config) -> Result<()> {
    let configured = config
        .relays
        .iter()
        .chain(&config.servers)
        .map(String::as_str);
    let overrides = ["relays", "servers"]
        .into_iter()
        .filter_map(|key| args.get(key))
        .flat_map(|values| values.split(','))
        .map(str::trim);
    ensure!(
        !configured.chain(overrides).any(config::has_url_credentials),
        "Relay and Blossom server URLs must not contain credentials."
    );
    Ok(())
}

impl Item {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Handler => "app handler",
            Self::Recommendation => "app recommendation",
            Self::Profile => "profile",
            Self::RelayList => "relay list",
            Self::ServerList => "server list",
        }
    }

    pub(super) fn title(self) -> &'static str {
        match self {
            Self::Handler => "App handler",
            Self::Recommendation => "App recommendation",
            Self::Profile => "Profile",
            Self::RelayList => "Relay list",
            Self::ServerList => "Blossom server list",
        }
    }

    pub(super) fn events(
        self,
        args: &Args,
        config: &Config,
        pubkey: &str,
        mode: Mode,
    ) -> Result<Vec<Template>> {
        let created_at = args.timestamp();
        let event = match self {
            Self::Handler | Self::Recommendation => {
                let app = config.app_handler.as_ref().unwrap_or(&Value::Null);
                let kinds = handler_kinds(app, args.get("handler-kinds"));
                ensure!(
                    !kinds.is_empty(),
                    "No event kinds specified for {}",
                    self.name()
                );
                let Some(id) =
                    field(app, "id").or(config.id.as_deref().filter(|id| !id.is_empty()))
                else {
                    anyhow::bail!(
                        "{} requires 'id' field when site is a root site (no site id configured)",
                        self.title()
                    );
                };

                if self == Self::Recommendation {
                    let address = format!("31990:{pubkey}:{id}");
                    return Ok(kinds
                        .into_iter()
                        .map(|kind| Template {
                            kind: 31989,
                            created_at,
                            tags: vec![
                                vec!["d".into(), kind],
                                vec!["a".into(), address.clone(), String::new()],
                                vec!["client".into(), "nsyte".into()],
                            ],
                            content: String::new(),
                        })
                        .collect());
                }
                handler(app, id, kinds, created_at)
            }
            Self::Profile => {
                let Some(profile) = &config.profile else {
                    anyhow::bail!("No profile data configured");
                };
                // The preview retains the original JSON. The signed event uses
                // the NIP-01 fields in a fixed order and omits empty strings.
                let content = if mode == Mode::Preview {
                    profile.to_string()
                } else {
                    ensure!(
                        profile.as_object().is_some_and(|p| !p.is_empty()),
                        "No profile data configured"
                    );
                    let mut fields = Map::new();
                    for key in [
                        "name",
                        "display_name",
                        "about",
                        "picture",
                        "banner",
                        "website",
                        "nip05",
                        "lud16",
                        "lud06",
                    ] {
                        if let Some(value) = field(profile, key) {
                            fields.insert(key.into(), value.into());
                        }
                    }
                    Value::Object(fields).to_string()
                };
                Template {
                    kind: 0,
                    created_at,
                    tags: vec![],
                    content,
                }
            }
            Self::RelayList => {
                // Deployment destinations can differ from the user's saved outboxes.
                let overrides = args
                    .get("relays")
                    .filter(|s| mode == Mode::Preview && !s.is_empty())
                    .map(resolve::parse_relays);
                let relays = overrides.as_ref().unwrap_or(&config.relays);
                ensure!(!relays.is_empty(), "No relays configured");
                Template {
                    kind: 10002,
                    created_at,
                    tags: relays
                        .iter()
                        .map(|r| vec!["r".into(), r.clone(), "write".into()])
                        .collect(),
                    content: String::new(),
                }
            }
            Self::ServerList => {
                let servers = match mode {
                    Mode::Preview => resolve::servers(args, config),
                    Mode::Publish => config.servers.clone(),
                };
                ensure!(!servers.is_empty(), "No Blossom servers configured");
                Template {
                    kind: 10063,
                    created_at,
                    tags: servers
                        .into_iter()
                        .map(|s| vec!["server".into(), s])
                        .collect(),
                    content: String::new(),
                }
            }
        };
        Ok(vec![event])
    }
}

fn field<'a>(object: &'a Value, name: &str) -> Option<&'a str> {
    object[name].as_str().filter(|s| !s.is_empty())
}

// NIP-89 k tags contain the decimal string produced by JavaScript's
// Number.toString, including for CLI kinds outside the normal u16 range.
fn kind_text(value: f64) -> String {
    if value == 0.0 {
        "0".into()
    } else if value == f64::INFINITY {
        "Infinity".into()
    } else if value == f64::NEG_INFINITY {
        "-Infinity".into()
    } else if value.abs() >= 1e21 {
        format!("{value:e}").replace('e', "e+")
    } else {
        value.to_string()
    }
}

fn handler_kinds(app: &Value, cli: Option<&str>) -> Vec<String> {
    if let Some(value) = cli.filter(|s| !s.is_empty()) {
        return value
            .split(',')
            .filter_map(dry_run::parse_int)
            .map(kind_text)
            .collect();
    }
    app["kinds"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_f64)
        .map(kind_text)
        .collect()
}

fn handler(app: &Value, id: &str, kinds: Vec<String>, created_at: u64) -> Template {
    let mut tags = vec![
        vec!["d".into(), id.into()],
        vec!["client".into(), "nsyte".into()],
    ];
    tags.extend(kinds.into_iter().map(|kind| vec!["k".into(), kind]));

    let platforms = &app["platforms"];
    // A web URL is never inferred from gatewayHostnames or a legacy web.url.
    for pattern in platforms["web"]["patterns"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let Some(url) = field(pattern, "url") else {
            continue;
        };
        match pattern["entities"].as_array() {
            Some(entities) if !entities.is_empty() => {
                for entity in entities.iter().filter_map(Value::as_str) {
                    tags.push(vec!["web".into(), url.into(), entity.into()]);
                }
            }
            _ => tags.push(vec!["web".into(), url.into()]),
        }
    }
    for platform in ["android", "ios", "macos", "windows", "linux"] {
        if let Some(value) = field(platforms, platform) {
            tags.push(vec![platform.into(), value.into()]);
        }
    }

    let mut profile = Map::new();
    for (from, to) in [
        ("name", "name"),
        ("description", "about"),
        ("icon", "picture"),
    ] {
        if let Some(value) = field(app, from) {
            profile.insert(to.into(), value.into());
        }
    }
    let content = if profile.is_empty() {
        String::new()
    } else {
        Value::Object(profile).to_string()
    };
    Template {
        kind: 31990,
        created_at,
        tags,
        content,
    }
}
