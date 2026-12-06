//! Recognizes what is behind a listening port from its process name, executable, and arguments.

/// Broad category used for grouping, icons, and default actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Web frameworks, dev servers, and static file servers.
    Web,
    /// Databases, caches, queues, and search engines.
    Database,
    /// Docker / OrbStack / Podman port forwards.
    Container,
    /// Language runtimes and other developer tools.
    Service,
    /// Servers embedded in regular macOS apps.
    App,
    /// Built-in macOS services (AirPlay, Continuity, ...).
    System,
}

impl Kind {
    /// Whether this listener belongs to the user's own development work.
    pub fn is_dev(self) -> bool {
        matches!(
            self,
            Self::Web | Self::Database | Self::Container | Self::Service
        )
    }

    /// Sort order: dev servers first, then apps, then macOS services.
    pub fn group_rank(self) -> u8 {
        match self {
            Self::Web | Self::Database | Self::Container | Self::Service => 0,
            Self::App => 1,
            Self::System => 2,
        }
    }

    /// Host icon token rendered in the row's icon tile.
    pub fn icon(self) -> &'static str {
        match self {
            Self::Web => "globe",
            Self::Database => "database",
            Self::Container => "container",
            Self::Service => "server",
            Self::App => "window",
            Self::System => "gear",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Web => "Web server",
            Self::Database => "Database",
            Self::Container => "Container",
            Self::Service => "Service",
            Self::App => "App",
            Self::System => "macOS service",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Detection {
    /// Human-friendly name (e.g. `"Next.js"`, `"PostgreSQL"`, `"Spotify"`).
    pub label: String,
    pub kind: Kind,
    /// URL scheme for client connection strings (e.g. `"postgresql"`).
    pub scheme: Option<&'static str>,
    /// Short explanation for opaque macOS services (e.g. `"AirPlay Receiver"`).
    pub note: Option<&'static str>,
}

impl Detection {
    fn new(label: impl Into<String>, kind: Kind) -> Self {
        Self {
            label: label.into(),
            kind,
            scheme: None,
            note: None,
        }
    }
}

/// A recognizer: every needle must match. Needles starting with `~` match as substrings of the
/// full lowercased command line; all others must equal a whole token.
struct Signature {
    needles: &'static [&'static str],
    label: &'static str,
    kind: Kind,
    scheme: Option<&'static str>,
}

const fn sig(needles: &'static [&'static str], label: &'static str, kind: Kind) -> Signature {
    Signature {
        needles,
        label,
        kind,
        scheme: None,
    }
}

const fn db(
    needles: &'static [&'static str],
    label: &'static str,
    scheme: &'static str,
) -> Signature {
    Signature {
        needles,
        label,
        kind: Kind::Database,
        scheme: Some(scheme),
    }
}

use Kind::{Container, Service, Web};

/// Most specific first: meta-frameworks before the bundlers they wrap.
const SIGNATURES: &[Signature] = &[
    // JavaScript meta-frameworks
    sig(&["next-server"], "Next.js", Web),
    sig(&["next", "dev"], "Next.js", Web),
    sig(&["next", "start"], "Next.js", Web),
    sig(&["nuxt"], "Nuxt", Web),
    sig(&["nuxi"], "Nuxt", Web),
    sig(&["astro"], "Astro", Web),
    sig(&["remix"], "Remix", Web),
    sig(&["react-router", "dev"], "React Router", Web),
    sig(&["svelte-kit"], "SvelteKit", Web),
    sig(&["vitepress"], "VitePress", Web),
    sig(&["storybook"], "Storybook", Web),
    sig(&["docusaurus"], "Docusaurus", Web),
    sig(&["gatsby"], "Gatsby", Web),
    sig(&["eleventy"], "Eleventy", Web),
    sig(&["expo"], "Expo", Web),
    sig(&["react-native", "start"], "Metro", Web),
    sig(&["react-scripts"], "Create React App", Web),
    sig(&["ng", "serve"], "Angular", Web),
    sig(&["wrangler"], "Wrangler", Web),
    sig(&["vercel"], "Vercel Dev", Web),
    sig(&["netlify"], "Netlify Dev", Web),
    // Bundlers & static servers
    sig(&["vitest"], "Vitest", Web),
    sig(&["vite"], "Vite", Web),
    sig(&["webpack-dev-server"], "webpack", Web),
    sig(&["webpack"], "webpack", Web),
    sig(&["rspack"], "Rspack", Web),
    sig(&["rsbuild"], "Rsbuild", Web),
    sig(&["parcel"], "Parcel", Web),
    sig(&["esbuild"], "esbuild", Web),
    sig(&["live-server"], "Live Server", Web),
    sig(&["http-server"], "http-server", Web),
    sig(&["browser-sync"], "Browsersync", Web),
    sig(&["code-server"], "code-server", Web),
    // Python
    sig(&["manage.py", "runserver"], "Django", Web),
    sig(&["daphne"], "Daphne", Web),
    sig(&["uvicorn"], "Uvicorn", Web),
    sig(&["gunicorn"], "Gunicorn", Web),
    sig(&["hypercorn"], "Hypercorn", Web),
    sig(&["granian"], "Granian", Web),
    sig(&["fastapi"], "FastAPI", Web),
    sig(&["flask"], "Flask", Web),
    sig(&["streamlit"], "Streamlit", Web),
    sig(&["gradio"], "Gradio", Web),
    sig(&["jupyter-lab"], "JupyterLab", Web),
    sig(&["jupyter-notebook"], "Jupyter", Web),
    sig(&["jupyter"], "Jupyter", Web),
    sig(&["http.server"], "Python HTTP Server", Web),
    sig(&["mkdocs"], "MkDocs", Web),
    // Ruby, PHP, Elixir, JVM, Rust, Go
    sig(&["rails"], "Rails", Web),
    sig(&["puma"], "Puma", Web),
    sig(&["jekyll"], "Jekyll", Web),
    sig(&["artisan", "serve"], "Laravel", Web),
    sig(&["php", "-s"], "PHP Server", Web),
    sig(&["phx.server"], "Phoenix", Web),
    sig(&["~spring-boot"], "Spring Boot", Web),
    sig(&["bootrun"], "Spring Boot", Web),
    sig(&["trunk"], "Trunk", Web),
    sig(&["dx", "serve"], "Dioxus", Web),
    sig(&["cargo-leptos"], "Leptos", Web),
    sig(&["hugo"], "Hugo", Web),
    sig(&["zola"], "Zola", Web),
    sig(&["caddy"], "Caddy", Web),
    sig(&["nginx"], "nginx", Web),
    // Databases, caches, queues, search
    db(&["postgres"], "PostgreSQL", "postgresql"),
    db(&["postmaster"], "PostgreSQL", "postgresql"),
    db(&["cockroach"], "CockroachDB", "postgresql"),
    db(&["mysqld"], "MySQL", "mysql"),
    db(&["mariadbd"], "MariaDB", "mysql"),
    db(&["redis-server"], "Redis", "redis"),
    db(&["valkey-server"], "Valkey", "redis"),
    db(&["mongod"], "MongoDB", "mongodb"),
    db(&["nats-server"], "NATS", "nats"),
    db(&["memcached"], "Memcached", "memcached"),
    db(&["clickhouse"], "ClickHouse", "clickhouse"),
    db(&["surreal"], "SurrealDB", "ws"),
    db(&["influxd"], "InfluxDB", "http"),
    db(&["etcd"], "etcd", "http"),
    db(&["meilisearch"], "Meilisearch", "http"),
    db(&["typesense-server"], "Typesense", "http"),
    db(&["qdrant"], "Qdrant", "http"),
    db(&["pocketbase"], "PocketBase", "http"),
    db(&["~dynamodblocal"], "DynamoDB Local", "http"),
    db(&["~org.elasticsearch"], "Elasticsearch", "http"),
    db(&["~org.opensearch"], "OpenSearch", "http"),
    db(&["~kafka.kafka"], "Kafka", "kafka"),
    db(&["~rabbitmq"], "RabbitMQ", "amqp"),
    // Container runtimes
    sig(&["com.docker.backend"], "Docker", Container),
    sig(&["com.docker.vpnkit"], "Docker", Container),
    sig(&["vpnkit-bridge"], "Docker", Container),
    sig(&["docker-proxy"], "Docker", Container),
    sig(&["orbstack"], "OrbStack", Container),
    sig(&["colima"], "Colima", Container),
    sig(&["limactl"], "Lima", Container),
    sig(&["gvproxy"], "Podman", Container),
    sig(&["podman"], "Podman", Container),
    // Developer tools
    sig(&["ollama"], "Ollama", Service),
    sig(&["ngrok"], "ngrok", Service),
    sig(&["cloudflared"], "Cloudflare Tunnel", Service),
    sig(&["mailpit"], "Mailpit", Service),
    sig(&["mailhog"], "MailHog", Service),
    sig(&["mitmweb"], "mitmproxy", Service),
    sig(&["mitmproxy"], "mitmproxy", Service),
    sig(&["temporal"], "Temporal", Service),
    sig(&["adb"], "Android Debug Bridge", Service),
    sig(&["flutter"], "Flutter", Service),
    sig(&["~go-build"], "Go", Service),
    sig(&["target", "debug"], "Rust", Service),
    sig(&["target", "release"], "Rust", Service),
];

/// Language runtimes matched against the executable name only.
const RUNTIMES: &[(&str, &str)] = &[
    ("node", "Node.js"),
    ("bun", "Bun"),
    ("deno", "Deno"),
    ("ruby", "Ruby"),
    ("java", "Java"),
    ("php", "PHP"),
    ("beam.smp", "Elixir"),
    ("dotnet", ".NET"),
    ("python", "Python"),
];

/// Friendly descriptions for macOS daemons that commonly hold ports.
const SYSTEM_NOTES: &[(&str, &str)] = &[
    ("controlcenter", "AirPlay Receiver"),
    ("airplayxpchelper", "AirPlay"),
    ("rapportd", "Continuity & Handoff"),
    ("sharingd", "AirDrop & Sharing"),
    ("screensharingd", "Screen Sharing"),
    ("mdnsresponder", "Bonjour"),
    ("cupsd", "Printing"),
    ("remoted", "Remote Device Services"),
    ("identityservicesd", "iCloud Identity"),
];

/// Identifies the listener behind a port.
pub fn detect(command: &str, exe: &str, args: &str, _port: u16) -> Detection {
    let haystack = format!("{command} {exe} {args}").to_lowercase();
    let tokens = tokenize(&haystack);

    if let Some(sig) = SIGNATURES.iter().find(|sig| {
        sig.needles
            .iter()
            .all(|needle| match needle.strip_prefix('~') {
                Some(fragment) => haystack.contains(fragment),
                None => tokens.iter().any(|t| t == needle),
            })
    }) {
        return Detection {
            label: sig.label.to_string(),
            kind: sig.kind,
            scheme: sig.scheme,
            note: None,
        };
    }

    let bundle = app_bundle_name(exe);
    let toolchain = is_toolchain_path(exe);

    if bundle.is_none() || toolchain {
        let exe_name = basename(exe).to_lowercase();
        let names = [exe_name.as_str(), &command.to_lowercase()];
        if let Some(label) = names.iter().find_map(|name| runtime_label(name)) {
            return Detection::new(label, Service);
        }
    }

    if is_system_path(exe) && !toolchain {
        let key = command.to_lowercase();
        let mut detection = Detection::new(command, Kind::System);
        detection.note = SYSTEM_NOTES
            .iter()
            .find(|(name, _)| key == *name)
            .map(|(_, note)| *note);
        return detection;
    }

    if let Some(app) = bundle {
        return Detection::new(app, Kind::App);
    }

    // Some tools retitle their process to a bare version (e.g. `2.1.334`); prefer the binary.
    let fallback = if command.chars().any(|c| c.is_ascii_alphabetic()) || exe.is_empty() {
        command
    } else {
        basename(exe)
    };
    Detection::new(fallback, Service)
}

/// Outermost `.app` bundle name in an executable path
/// (`"/Applications/Ghostty.app/Contents/MacOS/ghostty"` → `"Ghostty"`).
pub fn app_bundle_name(exe: &str) -> Option<String> {
    let idx = exe.find(".app/")?;
    let name = exe[..idx].rsplit('/').next()?;
    (!name.is_empty()).then(|| name.to_string())
}

fn runtime_label(name: &str) -> Option<&'static str> {
    RUNTIMES.iter().find_map(|(runtime, label)| {
        let matches = if *runtime == "python" {
            name.strip_prefix("python")
                .is_some_and(|v| v.chars().all(|c| c.is_ascii_digit() || c == '.'))
        } else {
            name == *runtime
        };
        matches.then_some(*label)
    })
}

fn tokenize(haystack: &str) -> Vec<String> {
    const EXTENSIONS: &[&str] = &[".js", ".mjs", ".cjs", ".ts", ".py", ".rb"];
    let mut tokens = Vec::new();
    for raw in haystack.split(|c: char| c.is_whitespace() || matches!(c, '/' | '\\' | '=')) {
        if raw.is_empty() {
            continue;
        }
        tokens.push(raw.to_string());
        if let Some(stem) = EXTENSIONS.iter().find_map(|ext| raw.strip_suffix(ext))
            && !stem.is_empty()
            && raw != "manage.py"
        {
            tokens.push(stem.to_string());
        }
    }
    tokens
}

fn basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn is_system_path(exe: &str) -> bool {
    [
        "/System/",
        "/usr/libexec/",
        "/usr/sbin/",
        "/sbin/",
        "/usr/bin/",
    ]
    .iter()
    .any(|prefix| exe.starts_with(prefix))
}

/// Interpreters bundled inside Xcode / Command Line Tools still count as dev runtimes.
fn is_toolchain_path(exe: &str) -> bool {
    [
        "/Contents/Developer/",
        "/CommandLineTools/",
        "Python.framework/",
        "Python.app/",
    ]
    .iter()
    .any(|marker| exe.contains(marker))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn label(command: &str, exe: &str, args: &str) -> (String, Kind) {
        let d = detect(command, exe, args, 3000);
        (d.label, d.kind)
    }

    #[test]
    fn recognizes_frameworks_over_their_runtimes() {
        assert_eq!(
            label(
                "node",
                "/opt/homebrew/bin/node",
                "node /Users/me/web/node_modules/.bin/vite --port 5173"
            ),
            ("Vite".into(), Web)
        );
        assert_eq!(
            label(
                "next-server (v15.1.0)",
                "/opt/homebrew/bin/node",
                "next-server (v15.1.0)"
            ),
            ("Next.js".into(), Web)
        );
        assert_eq!(
            label(
                "node",
                "/opt/homebrew/bin/node",
                "node /x/node_modules/astro/astro.js dev"
            ),
            ("Astro".into(), Web)
        );
        assert_eq!(
            label("Python", "/usr/bin/python3", "python3 manage.py runserver"),
            ("Django".into(), Web)
        );
        assert_eq!(
            label(
                "python3.12",
                "/opt/homebrew/bin/python3.12",
                "python3.12 -m http.server 8000"
            ),
            ("Python HTTP Server".into(), Web)
        );
    }

    #[test]
    fn does_not_confuse_node_modules_with_node_or_vite_with_invite() {
        assert_eq!(
            label(
                "node",
                "/usr/local/bin/node",
                "node server.js --invite-only"
            ),
            ("Node.js".into(), Service)
        );
    }

    #[test]
    fn recognizes_databases_with_connection_schemes() {
        let pg = detect(
            "postgres",
            "/opt/homebrew/opt/postgresql@16/bin/postgres",
            "/opt/homebrew/opt/postgresql@16/bin/postgres -D /opt/homebrew/var/postgresql@16",
            5432,
        );
        assert_eq!(pg.label, "PostgreSQL");
        assert_eq!(pg.kind, Kind::Database);
        assert_eq!(pg.scheme, Some("postgresql"));
        assert_eq!(
            label(
                "redis-server",
                "/opt/homebrew/bin/redis-server",
                "redis-server *:6379"
            )
            .0,
            "Redis"
        );
    }

    #[test]
    fn classifies_containers_apps_and_system_services() {
        assert_eq!(
            label(
                "com.docker.backend",
                "/Applications/Docker.app/Contents/MacOS/com.docker.backend",
                ""
            ),
            ("Docker".into(), Container)
        );
        assert_eq!(
            label(
                "Spotify",
                "/Applications/Spotify.app/Contents/MacOS/Spotify",
                "/Applications/Spotify.app/Contents/MacOS/Spotify"
            ),
            ("Spotify".into(), Kind::App)
        );
        let cc = detect(
            "ControlCenter",
            "/System/Library/CoreServices/ControlCenter.app/Contents/MacOS/ControlCenter",
            "",
            5000,
        );
        assert_eq!(cc.kind, Kind::System);
        assert_eq!(cc.note, Some("AirPlay Receiver"));
        assert_eq!(
            label("rapportd", "/usr/libexec/rapportd", "/usr/libexec/rapportd").1,
            Kind::System
        );
    }

    #[test]
    fn keeps_toolchain_interpreters_as_dev_runtimes() {
        let exe = "/Applications/Xcode.app/Contents/Developer/Library/Frameworks/Python3.framework/Versions/3.9/Resources/Python.app/Contents/MacOS/Python";
        assert_eq!(
            label("Python", exe, "python3 app.py"),
            ("Python".into(), Service)
        );
    }

    #[test]
    fn falls_back_to_process_name() {
        assert_eq!(
            label("my-api", "/Users/me/dev/api/bin/my-api", "./bin/my-api"),
            ("my-api".into(), Service)
        );
        assert_eq!(
            label(
                "2.1.334",
                "/Users/me/.local/share/tool/2.1.334/tool",
                "tool --serve"
            ),
            ("tool".into(), Service)
        );
        assert_eq!(
            app_bundle_name("/Applications/Google Chrome.app/Contents/Frameworks/Helper.app/x"),
            Some("Google Chrome".into())
        );
    }
}
