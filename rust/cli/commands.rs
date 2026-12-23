//! Command definitions shared by argument parsing and help. Keep per-command
//! ordering and aliases stable, including the context-dependent short -c.
use super::{Command, Handler, OptionSpec, option};

const HELP: OptionSpec = option("help", "Show this help.").short('h');
const VERSION: OptionSpec =
    option("version", "Show the version number for this program.").short('V');
const CONFIG: OptionSpec = option(
    "config",
    "Path to config file (default: .nsite/config.json)",
)
.short('c')
.value("path");
const CREATED_AT: OptionSpec = option(
    "created-at",
    "Override created_at on nostr events (Unix epoch seconds or ISO \
                8601 datetime)",
)
.value("timestamp");
pub(super) const GLOBALS: &[OptionSpec] = &[HELP, CONFIG, CREATED_AT];
const SERVERS: OptionSpec = option("servers", "The blossom servers to use (comma separated).")
    .short('s')
    .value("servers");
const RELAYS: OptionSpec = option("relays", "The nostr relays to use (comma separated).")
    .short('r')
    .value("relays");
const SEC: OptionSpec = option(
    "sec",
    "Secret for signing (auto-detects format: nsec, nbunksec, bunker:// \
                URL, or 64-char hex).",
)
.value("secret");
const PROMPT_SEC: OptionSpec = option(
    "prompt-sec",
    "Prompt for the signing secret (nsec/nbunksec) at runtime instead \
                of passing it via --sec (keeps it out of shell history).",
);
const VERBOSE: OptionSpec = option("verbose", "Verbose output.")
    .short('v')
    .default("false");
const NO_CONFIG: OptionSpec = option(
    "no-config",
    "Ignore config file and use only CLI arguments.",
)
.default("false");
const PUBKEY: OptionSpec = option(
    "pubkey",
    "The public key to list files for (npub, hex, or NIP-05 identifier \
                like name@domain.com).",
)
.short('p')
.value("npub");
const USE_FALLBACK_RELAYS: OptionSpec = option(
    "use-fallback-relays",
    "Include default nsyte relays in addition to configured/user relays.",
);
const USE_FALLBACKS: OptionSpec = option(
    "use-fallbacks",
    "Enable all fallbacks (currently only relays for this command).",
);
const DRY_RUN_OUTPUT: OptionSpec = option(
    "dry-run-output",
    "Directory to write dry-run event JSON files.",
)
.value("dir");
const DRY_RUN_SHOW_KINDS: OptionSpec = option(
    "dry-run-show-kinds",
    "Also print events of these kinds to stdout (comma-separated kind \
                numbers).",
)
.value("kinds");
const DELETE_RELAYS: OptionSpec = option("relays", "The nostr relays to use (comma separated)")
    .short('r')
    .value("relays");
const DELETE_SERVERS: OptionSpec = option(
    "servers",
    "The blossom servers to delete blobs from (comma separated)",
)
.short('s')
.value("servers");
const YES: OptionSpec = option("yes", "Skip confirmation prompts")
    .short('y')
    .default("false");
pub(super) const ROOT: Command = Command {
    name: "nsyte",
    handler: Handler::Help,
    aliases: &[],
    description: "Publish your site to nostr and blossom servers",
    usage: "",
    options: &[HELP, VERSION, CONFIG, CREATED_AT],
    children: COMMANDS,
};
const COMMANDS: &[Command] = &[
    COMMANDS_INIT,
    COMMANDS_DEPLOY,
    COMMANDS_LIST,
    COMMANDS_STATUS,
    COMMANDS_SNAPSHOT,
    COMMANDS_SITES,
    COMMANDS_BROWSE,
    COMMANDS_DOWNLOAD,
    COMMANDS_GET,
    COMMANDS_CI,
    COMMANDS_PUT,
    COMMANDS_RUN,
    COMMANDS_SERVE,
    COMMANDS_DELETE,
    COMMANDS_UNDEPLOY,
    COMMANDS_VALIDATE,
    COMMANDS_DEBUG,
    COMMANDS_ANNOUNCE,
    COMMANDS_CONFIG,
    COMMANDS_BUNKER,
    COMMANDS_SCAN,
];
const COMMANDS_INIT: Command = Command {
    name: "init",
    handler: Handler::Config,
    aliases: &[],
    description: "Initialize a new nsyte project",
    usage: "",
    options: &[],
    children: &[],
};
const COMMANDS_DEPLOY: Command = Command {
    name: "deploy",
    handler: Handler::Deploy,
    aliases: &["upload", "dpl"],
    description: "Deploy files from a directory",
    usage: "<folder>",
    options: &[
        option(
            "force",
            "Force re-upload all files, bypassing server preflight checks.",
        )
        .short('f')
        .default("false"),
        SERVERS,
        RELAYS,
        SEC,
        PROMPT_SEC,
        option("sync", "Check all servers and upload missing blobs.").default("false"),
        option(
            "use-fallback-relays",
            "Include default nsyte relays in addition to configured relays when \
                fetching/publishing.",
        )
        .default("false"),
        option(
            "use-fallback-servers",
            "Include default blossom servers in addition to configured servers.",
        )
        .default("false"),
        option(
            "use-fallbacks",
            "Enable both fallback relays and servers (same as enabling both \
                fallback flags).",
        )
        .default("false"),
        VERBOSE,
        option("concurrency", "Number of parallel uploads.")
            .short('c')
            .number("number")
            .default("4"),
        option(
            "publish-app-handler",
            "Publish NIP-89 app handler announcement (Kind 31990).",
        )
        .default("false"),
        option(
            "handler-kinds",
            "Event kinds this nsite can handle (comma separated).",
        )
        .value("kinds"),
        option(
            "publish-profile",
            "Publish profile metadata (Kind 0) - root sites only.",
        )
        .default("false"),
        option(
            "publish-relay-list",
            "Publish relay list (Kind 10002) - root sites only.",
        )
        .default("false"),
        option(
            "publish-server-list",
            "Publish Blossom server list (Kind 10063) - root sites only.",
        )
        .default("false"),
        option(
            "fallback",
            "An HTML file to reference as 404.html (creates path mapping with \
                same hash)",
        )
        .value("file"),
        option(
            "name",
            "The site identifier for named sites (kind 35128). If not provided, \
                deploys root site (kind 15128).",
        )
        .short('d')
        .value("name"),
        NO_CONFIG,
        option("non-interactive", "Run in non-interactive mode")
            .short('i')
            .default("false"),
        option(
            "dry-run",
            "Preview what would be deployed without uploading or publishing.",
        )
        .default("false"),
        option(
            "dry-run-output",
            "Output directory for dry-run event previews (default: \
                /tmp/nsyte-dry-run-{timestamp}/).",
        )
        .value("dir"),
        option(
            "dry-run-show-kinds",
            "Also print events of these kinds to stdout (comma-separated kind \
                numbers, e.g. '35128,31990').",
        )
        .value("kinds"),
        option("skip-secrets-scan", "Skip the pre-deploy secrets scan.").default("false"),
        option(
            "scan-level",
            "Secrets scan sensitivity level (low, medium, high).",
        )
        .value("level")
        .default("\"medium\""),
    ],
    children: &[],
};
const COMMANDS_LIST: Command = Command {
    name: "list",
    handler: Handler::Listing,
    aliases: &["ls"],
    description: "List files from a site manifest. Optionally filter by path.",
    usage: "[path]",
    options: &[
        RELAYS,
        SEC,
        PROMPT_SEC,
        PUBKEY,
        option(
            "name",
            "The site identifier for named sites (kind 35128). If not provided, \
                lists root site (kind 15128).",
        )
        .short('d')
        .value("name"),
        USE_FALLBACK_RELAYS,
        USE_FALLBACKS,
    ],
    children: &[],
};
const COMMANDS_STATUS: Command = Command {
    name: "status",
    handler: Handler::Status,
    aliases: &[],
    description: "Show relay, server, and manifest history details for a site.",
    usage: "[path]",
    options: &[
        RELAYS,
        SEC,
        PROMPT_SEC,
        option(
            "pubkey",
            "The public key to inspect (npub, hex, or NIP-05 identifier like \
                name@domain.com).",
        )
        .short('p')
        .value("npub"),
        option(
            "name",
            "The site identifier for named sites (kind 35128). If not provided, \
                inspects root site (kind 15128).",
        )
        .short('d')
        .value("name"),
        NO_CONFIG,
        option(
            "full",
            "Show the full file list instead of the per-server file summary.",
        )
        .default("false"),
        USE_FALLBACK_RELAYS,
        USE_FALLBACKS,
    ],
    children: &[],
};
const COMMANDS_SNAPSHOT: Command = Command {
    name: "snapshot",
    handler: Handler::Snapshot,
    aliases: &[],
    description: "Create an immutable snapshot event for the current root or named \
                site.",
    usage: "",
    options: &[
        RELAYS,
        SEC,
        PROMPT_SEC,
        option(
            "name",
            "The site identifier for named sites (kind 35128). If not provided, \
                snapshots the root site (kind 15128).",
        )
        .short('d')
        .value("name"),
        option(
            "title",
            "Title for this snapshot. Defaults to the source manifest's title.",
        )
        .value("title"),
        option(
            "no-title",
            "Omit the title inherited from the source manifest.",
        ),
        option(
            "description",
            "Description for this snapshot. Defaults to the source manifest's \
                description.",
        )
        .value("description"),
        option(
            "no-description",
            "Omit the description inherited from the source manifest.",
        ),
        option(
            "dry-run",
            "Preview the snapshot event without signing or publishing it.",
        ),
        DRY_RUN_OUTPUT,
        DRY_RUN_SHOW_KINDS,
        NO_CONFIG,
        option(
            "use-fallback-relays",
            "Include default nsyte relays in addition to configured relays.",
        ),
        USE_FALLBACKS,
    ],
    children: &[],
};
const COMMANDS_SITES: Command = Command {
    name: "sites",
    handler: Handler::Listing,
    aliases: &[],
    description: "List all root and named sites published by a pubkey, showing \
                titles, descriptions, and update times.",
    usage: "",
    options: &[
        RELAYS,
        SEC,
        PROMPT_SEC,
        option(
            "pubkey",
            "The public key to list sites for (npub, hex, or NIP-05 identifier \
                like name@domain.com).",
        )
        .short('p')
        .value("npub"),
        USE_FALLBACK_RELAYS,
        USE_FALLBACKS,
    ],
    children: &[],
};
const COMMANDS_BROWSE: Command = Command {
    name: "browse",
    handler: Handler::Browse,
    aliases: &[],
    description: "Interactive TUI browser for files on the nostr network",
    usage: "",
    options: &[
        RELAYS,
        SEC,
        PROMPT_SEC,
        PUBKEY,
        USE_FALLBACK_RELAYS,
        USE_FALLBACKS,
    ],
    children: &[],
};
const COMMANDS_DOWNLOAD: Command = Command {
    name: "download",
    handler: Handler::Transfer,
    aliases: &["dl"],
    description: "Download files from the nostr network",
    usage: "",
    options: &[
        option("output", "The output directory to save files to.")
            .short('o')
            .value("dir")
            .default("\"./downloads\""),
        RELAYS,
        SERVERS,
        SEC,
        PROMPT_SEC,
        option(
            "pubkey",
            "The public key to download files from (npub, hex, or NIP-05 \
                identifier like name@domain.com).",
        )
        .short('p')
        .value("npub"),
        option(
            "name",
            "The site identifier for named sites (kind 35128). If not provided, \
                downloads from root site (kind 15128).",
        )
        .short('d')
        .value("name"),
        option("overwrite", "Overwrite existing files.").default("false"),
        VERBOSE,
    ],
    children: &[],
};
const COMMANDS_GET: Command = Command {
    name: "get",
    handler: Handler::Transfer,
    aliases: &[],
    description: "Download one file from a site manifest",
    usage: "<remote-path>",
    options: &[
        option(
            "output",
            "Write the downloaded file to disk instead of stdout.",
        )
        .short('o')
        .value("file"),
        RELAYS,
        option(
            "servers",
            "The blossom servers to try first (comma separated).",
        )
        .short('s')
        .value("servers"),
        option(
            "pubkey",
            "The public key to download from (npub, hex, or NIP-05 identifier \
                like name@domain.com).",
        )
        .short('p')
        .value("npub"),
        option(
            "name",
            "The site identifier for named sites (kind 35128). If not provided, \
                uses the root site (kind 15128).",
        )
        .short('d')
        .value("name"),
    ],
    children: &[],
};
const COMMANDS_CI: Command = Command {
    name: "ci",
    handler: Handler::Bunker,
    aliases: &[],
    description: "Create an nbunksec string for CI/CD use (ephemeral, never stored \
                to disk)",
    usage: "[url]",
    options: &[],
    children: &[],
};
const COMMANDS_PUT: Command = Command {
    name: "put",
    handler: Handler::Transfer,
    aliases: &[],
    description: "Upload one file and update an existing site manifest",
    usage: "<local-file> <remote-path>",
    options: &[
        SEC,
        PROMPT_SEC,
        option(
            "name",
            "The site identifier for named sites (kind 35128). If not provided, \
                updates the root site (kind 15128).",
        )
        .short('n')
        .value("name"),
        option(
            "dry-run",
            "Preview the upload and manifest update without uploading or \
                publishing.",
        )
        .default("false"),
        DRY_RUN_OUTPUT,
        DRY_RUN_SHOW_KINDS,
    ],
    children: &[],
};
const COMMANDS_RUN: Command = Command {
    name: "run",
    handler: Handler::Gateway,
    aliases: &["rn"],
    description: "Run a local resolver server that serves nsites",
    usage: "[npub]",
    options: &[
        RELAYS,
        option("port", "Port number for the resolver server.")
            .short('p')
            .number("port")
            .default("6798"),
        SEC,
        PROMPT_SEC,
        option(
            "cache-dir",
            "Directory to cache downloaded files (default: /tmp/nsyte)",
        )
        .short('c')
        .value("dir"),
        option("no-cache", "Disable file caching entirely"),
        USE_FALLBACK_RELAYS,
        option(
            "use-fallback-servers",
            "Include default blossom servers in addition to configured/user \
                servers.",
        ),
        option("use-fallbacks", "Enable both fallback relays and servers."),
        option("no-open", "Don't automatically open the browser"),
    ],
    children: &[],
};
const COMMANDS_SERVE: Command = Command {
    name: "serve",
    handler: Handler::Gateway,
    aliases: &["srv"],
    description: "Build and serve your local nsite files",
    usage: "",
    options: &[
        option("port", "Port number for the local server.")
            .short('p')
            .number("port")
            .default("8080"),
        option("dir", "Directory to serve (defaults to current directory).")
            .short('d')
            .value("dir")
            .default("\".\""),
    ],
    children: &[],
};
const COMMANDS_DELETE: Command = Command {
    name: "delete",
    handler: Handler::Remove,
    aliases: &["purge", "prg"],
    description: "Selectively delete nsite events from relays and optionally blobs \
                from servers",
    usage: "",
    options: &[
        DELETE_RELAYS,
        DELETE_SERVERS,
        option("include-blobs", "Also delete blobs from blossom servers").default("false"),
        SEC,
        PROMPT_SEC,
        option(
            "name",
            "The site identifier for named sites (kind 35128). If not provided, \
                deletes root site (kind 15128).",
        )
        .short('d')
        .value("name"),
        option(
            "dry-run",
            "Preview delete events without publishing or deleting blobs.",
        )
        .default("false"),
        DRY_RUN_OUTPUT,
        DRY_RUN_SHOW_KINDS,
        YES,
    ],
    children: &[],
};
const COMMANDS_UNDEPLOY: Command = Command {
    name: "undeploy",
    handler: Handler::Remove,
    aliases: &[],
    description: "Completely remove a deployed site: delete all blobs from blossom \
                servers and remove the site manifest from relays",
    usage: "",
    options: &[
        DELETE_RELAYS,
        DELETE_SERVERS,
        SEC,
        PROMPT_SEC,
        option(
            "name",
            "The site identifier for named sites (kind 35128). If not provided, \
                undeploys root site (kind 15128).",
        )
        .short('d')
        .value("name"),
        option(
            "dry-run",
            "Preview undeploy events without publishing or deleting blobs.",
        )
        .default("false"),
        DRY_RUN_OUTPUT,
        DRY_RUN_SHOW_KINDS,
        YES,
    ],
    children: &[],
};
const COMMANDS_VALIDATE: Command = Command {
    name: "validate",
    handler: Handler::Config,
    aliases: &["val"],
    description: "Validate nsyte configuration file",
    usage: "",
    options: &[
        option("file", "Path to config file (default: .nsite/config.json)")
            .short('f')
            .value("path"),
        option("schema", "Show the JSON schema location")
            .short('s')
            .default("false"),
    ],
    children: &[],
};
const COMMANDS_DEBUG: Command = Command {
    name: "debug",
    handler: Handler::Listing,
    aliases: &[],
    description: "Debug an nsite by checking relays, blossom servers, and event kinds",
    usage: "[npub]",
    options: &[
        option("relays", "Comma-separated list of relay URLs")
            .short('r')
            .value("relays"),
        option("verbose", "Show detailed debug information")
            .short('v')
            .default("false"),
        option(
            "show-events",
            "Pretty print events (kind 0, 10002, server list, and index.html \
                nsite event)",
        )
        .default("false"),
    ],
    children: &[],
};
const COMMANDS_ANNOUNCE: Command = Command {
    name: "announce",
    handler: Handler::Announce,
    aliases: &["annc"],
    description: "Publish app handlers to Nostr",
    usage: "",
    options: &[
        option(
            "publish-app-handler",
            "Publish app handler information (Kind 31990)",
        ),
        option(
            "publish-app-recommendation",
            "Publish app recommendation (Kind 31989)",
        ),
        option("all", "Publish all available data"),
        SEC,
        PROMPT_SEC,
        option(
            "dry-run",
            "Preview what would be announced without publishing.",
        )
        .default("false"),
        DRY_RUN_OUTPUT,
        DRY_RUN_SHOW_KINDS,
    ],
    children: &[],
};
const COMMANDS_CONFIG: Command = Command {
    name: "config",
    handler: Handler::Config,
    aliases: &[],
    description: "Interactive configuration editor for nsyte project settings",
    usage: "",
    options: &[
        option("path", "Path to config file (default: .nsite/config.json)")
            .short('p')
            .value("path"),
    ],
    children: &[],
};
const COMMANDS_BUNKER: Command = Command {
    name: "bunker",
    handler: Handler::Help,
    aliases: &[],
    description: "Manage NIP-46 bunker connections and nbunks",
    usage: "",
    options: &[],
    children: BUNKER,
};
const COMMANDS_SCAN: Command = Command {
    name: "scan",
    handler: Handler::Scan,
    aliases: &[],
    description: "Scan directory for secrets before deploying",
    usage: "[folder]",
    options: &[
        option("scan-level", "Scan sensitivity level (low, medium, high)")
            .value("level")
            .default("\"medium\""),
        option(
            "quiet",
            "Show the summary only, without the list of findings",
        )
        .short('q')
        .default("false"),
        option(
            "verbose",
            "List every finding, with all the places each one appears",
        )
        .short('v')
        .default("false"),
    ],
    children: &[],
};
const BUNKER: &[Command] = &[
    BUNKER_LIST,
    BUNKER_IMPORT,
    BUNKER_EXPORT,
    BUNKER_CONNECT,
    BUNKER_USE,
    BUNKER_REMOVE,
    BUNKER_MIGRATE,
];
const BUNKER_LIST: Command = Command {
    name: "list",
    handler: Handler::Bunker,
    aliases: &[],
    description: "List all stored bunkers in the system",
    usage: "",
    options: &[],
    children: &[],
};
const BUNKER_IMPORT: Command = Command {
    name: "import",
    handler: Handler::Bunker,
    aliases: &[],
    description: "Import a bunker from an nbunksec string",
    usage: "[nbunksec]",
    options: &[],
    children: &[],
};
const BUNKER_EXPORT: Command = Command {
    name: "export",
    handler: Handler::Bunker,
    aliases: &[],
    description: "Export a bunker as an nbunksec string (hex, npub, nprofile, or \
                NIP-05)",
    usage: "[pubkey]",
    options: &[],
    children: &[],
};
const BUNKER_CONNECT: Command = Command {
    name: "connect",
    handler: Handler::Bunker,
    aliases: &[],
    description: "Connect to a bunker URL and store as nbunksec",
    usage: "[url]",
    options: &[
        option("pubkey", "Bunker public key").value("pubkey"),
        option(
            "relay",
            "Relay URL(s), comma separated (defaults to wss://)",
        )
        .value("relay"),
        option("secret", "Connection secret").value("secret"),
        option("persist", "Store the nbunksec (default behavior)").default("true"),
        option(
            "force-encrypted-storage",
            "Force use of encrypted file storage instead of OS keychain",
        )
        .default("false"),
    ],
    children: &[],
};
const BUNKER_USE: Command = Command {
    name: "use",
    handler: Handler::Bunker,
    aliases: &[],
    description: "Configure current project to use a bunker (hex, npub, nprofile, or \
                NIP-05)",
    usage: "[pubkey]",
    options: &[],
    children: &[],
};
const BUNKER_REMOVE: Command = Command {
    name: "remove",
    handler: Handler::Bunker,
    aliases: &[],
    description: "Remove a bunker from storage (hex, npub, nprofile, or NIP-05)",
    usage: "[pubkey]",
    options: &[],
    children: &[],
};
const BUNKER_MIGRATE: Command = Command {
    name: "migrate",
    handler: Handler::Bunker,
    aliases: &[],
    description: "Rebuild index for existing keychain bunkers (hex, npub, nprofile, \
                or NIP-05)",
    usage: "[pubkeys...]",
    options: &[],
    children: &[],
};
