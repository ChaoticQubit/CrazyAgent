use super::*;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

const WORKSPACE: &str = "/p q/crazyagent.code-workspace";
const OPENED: &str = "workspace=%2Fp+q%2Fcrazyagent.code-workspace";
const TOKEN: &str = "0123456789abcdef";
const PAGE: &str =
    "<meta id=\"vscode-workbench-web-configuration\" data-settings=\"{&quot;a&quot;:1}\">";

struct Stand {
    port: u16,
    seen: Arc<Mutex<Vec<String>>>,
    held: Arc<AtomicBool>,
    folder: tempfile::TempDir,
}

async fn stand_in() -> (Stand, tokio::task::JoinSet<()>) {
    let bind = || kernel_processes::spawn_gate::bind_tcp(("127.0.0.1", 0));
    let (front, back) = (bind().await.unwrap(), bind().await.unwrap());
    let port = front.local_addr().unwrap().port();
    let upstream = back.local_addr().unwrap().port();
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let held = Arc::new(AtomicBool::new(true));
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(folder.path().join("fake.html"), "fake").unwrap();
    std::os::unix::fs::symlink("/etc/hosts", folder.path().join("index.html")).unwrap();
    let asked = Arc::clone(&held);
    let site = Site {
        port,
        upstream,
        pre: folder.path().to_path_buf(),
        token: TOKEN.into(),
        workspace: WORKSPACE.into(),
        defaults: serde_json::json!({ "k": "<v>" }),
        served: Box::new(move || asked.load(Ordering::SeqCst)),
    };
    let mut tasks = tokio::task::JoinSet::new();
    tasks.spawn(serve(front, site));
    let heard = Arc::clone(&seen);
    tasks.spawn(async move {
        loop {
            let (mut stream, _) = kernel_processes::spawn_gate::accept_tcp(&back)
                .await
                .unwrap();
            let Ok((head, _)) = read_head(&mut stream).await else {
                continue;
            };
            heard.lock().unwrap().push(String::from_utf8(head).unwrap());
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Security-Policy: script-src 'self'; connect-src *\r\nContent-Length: {}\r\n\r\n{PAGE}",
                PAGE.len()
            );
            send(stream, reply.as_bytes()).await;
        }
    });
    let stand = Stand {
        port,
        seen,
        held,
        folder,
    };
    (stand, tasks)
}

impl Stand {
    async fn ask(&self, head: &str) -> String {
        let mut stream = kernel_processes::spawn_gate::connect_tcp(("127.0.0.1", self.port))
            .await
            .unwrap();
        stream.write_all(head.as_bytes()).await.unwrap();
        let mut reply = Vec::new();
        let _ = stream.read_to_end(&mut reply).await;
        String::from_utf8(reply).unwrap()
    }

    async fn get(&self, target: &str, host: &str, extra: &str) -> String {
        let host = host.replace("PORT", &self.port.to_string());
        self.ask(&format!(
            "GET {target} HTTP/1.1\r\nHost: {host}\r\n{extra}\r\n"
        ))
        .await
    }

    async fn page(&self, target: &str) -> String {
        let cookie = format!("Cookie: other=1; vscode-tkn={TOKEN}\r\n");
        self.get(target, "127.0.0.1:PORT", &cookie).await
    }
}

fn status(reply: &str) -> &str {
    reply.split(' ').nth(1).unwrap_or("closed")
}

fn run(test: impl Future<Output = ()>) {
    tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .enable_time()
        .build()
        .unwrap()
        .block_on(test);
}

#[test]
fn no_token_another_host_or_another_workspace_is_refused() {
    run(async {
        let (stand, _tasks) = stand_in().await;
        let pinned = format!("/?{OPENED}");
        let none = stand.get(&pinned, "127.0.0.1:PORT", "").await;
        let wrong = stand
            .get("/?tkn=0123456789abcdee", "127.0.0.1:PORT", "")
            .await;
        let cookie = format!("Cookie: vscode-tkn={TOKEN}\r\n");
        let other = stand.get(&pinned, "evil.localhost:PORT", &cookie).await;
        let two = stand
            .get(&pinned, "127.0.0.1:PORT", "Host: example.invalid\r\n")
            .await;
        assert_eq!(
            [&none, &wrong, &other, &two].map(|reply| status(reply).to_owned()),
            ["403", "403", "403", "400"]
        );
        for target in ["/", "/?folder=%2Fetc", "/?workspace=%2Fother"] {
            let reply = stand.page(target).await;
            assert_eq!(status(&reply), "302", "{target}");
            assert!(
                reply.contains(&format!("Location: /?{OPENED}\r\n")),
                "{reply}"
            );
        }
        let both = stand.page(&format!("/?{OPENED}&folder=%2Fetc")).await;
        assert_eq!(status(&both), "302");
        assert_eq!(status(&stand.page("/stable-abc/?folder=%2F").await), "404");
        assert!(stand.seen.lock().unwrap().is_empty());
    });
}

#[test]
fn the_token_opens_the_workspace_page_with_a_tighter_policy() {
    run(async {
        let (stand, _tasks) = stand_in().await;
        let first = stand
            .get(&format!("/?tkn={TOKEN}"), "127.0.0.1:PORT", "")
            .await;
        assert!(first.contains(&format!("Location: /?tkn={TOKEN}&{OPENED}\r\n")));
        let reply = stand.page(&format!("/?{OPENED}")).await;
        assert_eq!(status(&reply), "200");
        assert!(reply.contains(&format!(
            "&quot;webviewEndpoint&quot;:&quot;http://{{{{uuid}}}}.localhost:{}/&quot;",
            stand.port
        )));
        assert!(reply.contains("&quot;k&quot;:&quot;&lt;v&gt;&quot;"));
        assert!(reply.contains(&format!("connect-src 'self' ws://127.0.0.1:{}", stand.port)));
        assert!(reply.contains("script-src 'self'"));
        assert!(!reply.contains("connect-src *"));
        let sent = stand.seen.lock().unwrap()[0].clone();
        assert!(sent.starts_with(&format!("GET /?{OPENED} HTTP/1.0\r\n")));
    });
}

#[test]
fn a_webview_host_gets_the_webview_files_and_nothing_else() {
    run(async {
        let (stand, _tasks) = stand_in().await;
        let host = format!("{}.localhost:PORT", "a1".repeat(26));
        let fake = stand.get("/fake.html?x=1", &host, "").await;
        assert!(fake.ends_with("\r\n\r\nfake"));
        for target in [
            "/index.html",
            "/",
            "/vscode-remote-resource?path=/etc/hosts",
        ] {
            assert_eq!(
                status(&stand.get(target, &host, "").await),
                "404",
                "{target}"
            );
        }
        assert!(stand.seen.lock().unwrap().is_empty());
        drop(stand.folder);
    });
}

#[test]
fn nothing_is_sent_once_the_port_is_no_longer_the_servers() {
    run(async {
        let (stand, _tasks) = stand_in().await;
        stand.held.store(false, Ordering::SeqCst);
        assert_eq!(status(&stand.page("/static/a.js").await), "502");
        assert_eq!(status(&stand.page(&format!("/?{OPENED}")).await), "502");
        let own = format!(
            "Cookie: vscode-tkn={TOKEN}\r\nUpgrade: websocket\r\nOrigin: http://127.0.0.1:{}\r\n",
            stand.port
        );
        assert_eq!(status(&stand.get("/", "127.0.0.1:PORT", &own).await), "502");
        let foreign = format!(
            "Cookie: vscode-tkn={TOKEN}\r\nUpgrade: websocket\r\nOrigin: http://127.0.0.1:1\r\n"
        );
        assert_eq!(
            status(&stand.get("/", "127.0.0.1:PORT", &foreign).await),
            "403"
        );
        assert!(stand.seen.lock().unwrap().iter().all(String::is_empty));
    });
}
