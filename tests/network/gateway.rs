use std::net::TcpListener;

use nostr::{Keys, ToBech32};
use reqwest::{Client, RequestBuilder, redirect::Policy};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, BufReader},
    process::Child,
    task::JoinHandle,
    time::sleep,
};

use super::*;

struct Server {
    port: u16,
    client: Client,
    child: Child,
    stdout: JoinHandle<String>,
}

enum Shutdown {
    Interrupt,
    Terminate,
}

impl Server {
    async fn start(project: &Project, args: &[&str]) -> Self {
        // Port zero means "use the default" in both CLI commands. Reserve an
        // ephemeral port instead, retrying if another process wins the bind.
        for _ in 0..3 {
            let port = TcpListener::bind("127.0.0.1:0")
                .unwrap()
                .local_addr()
                .unwrap()
                .port();
            let mut child = project
                .command(args)
                .arg("--port")
                .arg(port.to_string())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            // A verbose request can fill a Windows pipe before the server replies.
            let mut pipe = child.stdout.take().unwrap();
            let stdout = tokio::spawn(async move {
                let mut log = String::new();
                pipe.read_to_string(&mut log).await.unwrap();
                log
            });
            let mut lines = BufReader::new(child.stderr.as_mut().unwrap()).lines();
            let ready = timeout(Duration::from_secs(15), async {
                let mut errors = Vec::new();
                while let Some(line) = lines.next_line().await.unwrap() {
                    if line.contains(&format!("Listening on http://127.0.0.1:{port}/")) {
                        return true;
                    }
                    errors.push(line);
                }
                let message = errors.join("\n");
                assert!(
                    message.contains("Could not bind"),
                    "startup failed: {message}"
                );
                false
            })
            .await
            .expect("server did not start");
            if ready {
                let client = Client::builder()
                    .redirect(Policy::none())
                    .no_proxy()
                    .timeout(Duration::from_secs(10))
                    .build()
                    .unwrap();
                return Self {
                    port,
                    child,
                    client,
                    stdout,
                };
            }
            child.wait().await.unwrap();
            stdout.await.unwrap();
        }
        panic!("no available port for nsyte {}", args[0]);
    }

    fn get(&self, path: &str) -> RequestBuilder {
        self.client
            .get(format!("http://127.0.0.1:{}{path}", self.port))
    }

    async fn stop(self, signal: Shutdown) -> String {
        drop(self.client);
        #[cfg(unix)]
        {
            use rustix::process::{Pid, Signal, kill_process};
            // Minimal containers need not provide an external kill utility.
            let pid = Pid::from_raw(self.child.id().unwrap() as i32).unwrap();
            let signal = match signal {
                Shutdown::Interrupt => Signal::INT,
                Shutdown::Terminate => Signal::TERM,
            };
            kill_process(pid, signal).unwrap();
        }
        #[cfg(not(unix))]
        let _ = signal;
        #[cfg(not(unix))]
        let child = {
            let mut child = self.child;
            child.start_kill().unwrap();
            child
        };
        #[cfg(unix)]
        let child = self.child;
        let output = timeout(Duration::from_secs(10), child.wait_with_output())
            .await
            .expect("server did not stop")
            .unwrap();
        if cfg!(unix) {
            assert!(output.status.success(), "{output:?}");
        }
        self.stdout.await.unwrap()
    }
}

#[tokio::test]
async fn serve_reports_an_occupied_loopback_port_without_switching_ports() {
    let project = Project::new().await;
    let held = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = held.local_addr().unwrap();
    let output = project
        .error(&["serve", "--port", &address.port().to_string()])
        .await;
    assert!(
        output.contains(&format!("Could not bind to {address}")),
        "{output}"
    );
    assert!(!output.contains("Listening on"));
}

#[tokio::test]
async fn serve_handles_directory_errors_and_serves_content_from_the_requested_root() {
    let p = Project::new().await;
    contains(
        &p.error(&["serve", "--dir", "missing"]).await,
        &["Directory not found:", "missing"],
    );
    p.write("dist/index.html", PAGE);
    p.write("dist/assets/logo.bin", ASSET);
    let server = Server::start(&p, &["srv", "-d", "dist"]).await;
    let home = server.get("/").send().await.unwrap();
    assert_eq!(home.status(), 200);
    assert_eq!(home.bytes().await.unwrap(), PAGE);
    let asset = server
        .get("/assets/logo.bin")
        .header("Range", "bytes=1-2")
        .send()
        .await
        .unwrap();
    assert_eq!(asset.status(), 206);
    assert_eq!(asset.bytes().await.unwrap(), &ASSET[1..3]);
    assert_eq!(
        server
            .get("/.nsite/config.json")
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
    let output = server.stop(Shutdown::Interrupt).await;
    contains(
        &output,
        &[
            "Starting local nsite server",
            "Serving directory:",
            "Press Ctrl+C to stop the server",
        ],
    );
    assert!(p.relay.state.lock().unwrap().frames.is_empty());
}

#[tokio::test]
async fn run_redirects_to_the_selected_site_and_serves_verified_blobs() {
    let p = Project::new().await;
    let source = p.seed_site(None);
    let owner = Keys::parse(SEC).unwrap().public_key().to_bech32().unwrap();
    let server = Server::start(&p, &["run", &owner, "--cache-dir", "cache", "--no-open"]).await;
    let redirect = server.get("/?via=test").send().await.unwrap();
    assert_eq!(redirect.status(), 302);
    let host = format!("{owner}.localhost:{}", server.port);
    assert_eq!(
        redirect.headers()["location"],
        format!("http://{host}/?via=test")
    );
    let home = timeout(Duration::from_secs(15), async {
        loop {
            let response = server.get("/").header("host", &host).send().await.unwrap();
            if !response.headers().contains_key("refresh") {
                break response;
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("resolver never left loading state");
    assert_eq!(home.status(), 200);
    assert_eq!(home.headers()["etag"], format!("\"{}\"", hash(PAGE)));
    assert!(home.text().await.unwrap().contains("<h1>Home</h1>"));
    let asset = server
        .get("/assets/picture.bin")
        .header("host", host)
        .send()
        .await
        .unwrap();
    assert_eq!(asset.bytes().await.unwrap(), ASSET);
    assert_eq!(p.server.calls(Method::GET), [hash(PAGE), hash(ASSET)]);
    let cached: Value =
        serde_json::from_slice(&p.read(&format!("cache/{}/root/manifest.json", pubkey()))).unwrap();
    assert_eq!(cached, source);
    let output = server.stop(Shutdown::Terminate).await;
    contains(
        &output,
        &[
            "Starting nsyte resolver server",
            "Using cache directory: cache",
            &p.relay.url,
            &p.server.url,
        ],
    );
    assert!(!output.contains("Browser opened") && !output.contains("Could not auto-open"));
    #[cfg(unix)]
    contains(&output, &["Shutting down server..."]);
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test]
async fn run_opens_the_loopback_url_via_an_isolated_browser_stub() {
    use std::os::unix::fs::PermissionsExt;
    let p = Project::new().await;
    let stub = if cfg!(target_os = "macos") {
        "bin/open"
    } else {
        "bin/xdg-open"
    };
    p.write(
        stub,
        "#!/bin/sh\nprintf '%s' \"$1\" > \"$HOME/browser-url\"\n",
    );
    fs::set_permissions(p.dir.path().join(stub), fs::Permissions::from_mode(0o700)).unwrap();
    p.configure(json!({"bunkerPubkey":pubkey(),"id":"docs"}));
    let server = Server::start(&p, &["rn", "--no-cache", "--use-fallbacks"]).await;
    let expected = format!("http://localhost:{}", server.port);
    timeout(Duration::from_secs(10), async {
        while fs::read_to_string(p.dir.path().join("browser-url")).unwrap_or_default() != expected {
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("nsyte did not open the expected local URL");
    let redirect = server.get("/").send().await.unwrap();
    assert!(
        redirect.headers()["location"]
            .to_str()
            .unwrap()
            .contains("docs.localhost:")
    );
    let output = server.stop(Shutdown::Terminate).await;
    contains(
        &output,
        &[
            "Using site from .nsite/config.json",
            "Caching disabled",
            "Shutting down server...",
        ],
    );
}
