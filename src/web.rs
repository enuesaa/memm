//! プロジェクトの Markdown をブラウザで読むためのビューアー。できる操作は、memm の終了だけ。
//! ファイルには書き込まない。
//!
//! 安全面:
//! - 127.0.0.1 だけで待ち受ける(同じネットワークの他人から読まれない)
//! - Host ヘッダーを確かめる(DNS リバインディングで外部サイトから読まれない)
//! - 終了の依頼は Origin ヘッダーも確かめる(ほかのサイトが送るものは断る)
//! - 返すのはプロジェクト直下の .md だけ。ファイル名を URL で受け取らないので、外のファイルは指定できない
//! - Markdown 内の生の HTML は文字として表示し、CSP でスクリプトと外部の読み込みを止める

use crate::frontmatter;
use pulldown_cmark::{Event, Options, Parser};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::time::UNIX_EPOCH;
use tiny_http::Method;

/// 待ち受けるポート。開発サーバーがよく使う番号(3000, 8080 など)と、
/// OS が自動で割り当てる範囲(Linux は 32768 から、macOS は 49152 から)を避けている。
const PORT: u16 = 28417;
/// ビューアーの URL。見せていなければ空
static URL: OnceLock<String> = OnceLock::new();
/// ビューアーから、memm を終わらせるように頼まれたか
static EXIT: AtomicBool = AtomicBool::new(false);

const README: &str = "README.md";
const ARTIFACT: &str = "ARTIFACT.md";
const NOTE: &str = "NOTE.md";
const TIMELINE: &str = "TIMELINE.md";
const HTML: &str = "text/html; charset=utf-8";
const TEXT: &str = "text/plain; charset=utf-8";
const CSS: &str = "text/css; charset=utf-8";
const JS: &str = "text/javascript; charset=utf-8";

/// (パス, 種類, 内容)。バイナリに埋め込み、外部からは読み込まない。
const ASSETS: [(&str, &str, &str); 2] = [
    ("/assets/page.css", CSS, include_str!("../assets/page.css")),
    ("/assets/app.js", JS, include_str!("../assets/app.js")),
];

#[derive(Debug)]
struct Reply {
    status: u16,
    content_type: &'static str,
    body: String,
}

impl Reply {
    fn ok(content_type: &'static str, body: String) -> Reply {
        Reply {
            status: 200,
            content_type,
            body,
        }
    }
    fn error(status: u16, msg: &str) -> Reply {
        Reply {
            status,
            content_type: TEXT,
            body: msg.to_string(),
        }
    }
}

/// 見せるプロジェクトと、できる操作(テストで差し替える)。
struct Site {
    dir: PathBuf,
    project: String,
    port: u16,
    /// この memm の番号。前に同じポートで開いた画面から、別の memm を終わらせないために確かめる
    pid: u32,
    /// memm を終わらせる(request_exit)
    exit: fn(),
}

struct Req<'a> {
    method: &'a Method,
    host: Option<&'a str>,
    origin: Option<&'a str>,
    url: &'a str,
}

/// サーバーを別スレッドで起動し、ブラウザで開く。ポートが使用中なら次の空きを使う。
pub fn serve(dir: &Path, project: &str) -> Result<(), String> {
    let port = PORT;
    let mut last_err = String::new();
    let last = port.saturating_add(19);
    for p in port..=last {
        match tiny_http::Server::http(("127.0.0.1", p)) {
            Ok(server) => {
                let site = Site {
                    dir: dir.to_path_buf(),
                    project: project.to_string(),
                    port: p,
                    pid: std::process::id(),
                    exit: request_exit,
                };
                std::thread::spawn(move || {
                    for rq in server.incoming_requests() {
                        respond(rq, &site);
                    }
                });
                let _ = URL.set(format!("http://127.0.0.1:{p}/"));
                return Ok(());
            }
            Err(e) => last_err = e.to_string(),
        }
    }
    Err(format!(
        "cannot start viewer (ports {port}-{last} are in use): {last_err}"
    ))
}

pub fn is_open() -> bool {
    URL.get().is_some()
}

/// ブラウザで開く。
pub fn browse() {
    if let Some(url) = URL.get() {
        open_browser(url);
    }
}

fn request_exit() {
    EXIT.store(true, SeqCst);
}

pub fn exiting() -> bool {
    EXIT.load(SeqCst)
}

fn open_browser(url: &str) {
    let prog = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let mut cmd = Command::new(prog);
    cmd.arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // ブラウザが終わるまで戻らない環境でも、エージェントの起動を待たせない
    std::thread::spawn(move || cmd.status());
}

fn respond(rq: tiny_http::Request, site: &Site) {
    let value = |name: &'static str| {
        let header = rq.headers().iter().find(|h| h.field.equiv(name));
        header.map(|h| h.value.as_str())
    };
    let reply = site.route(&Req {
        method: rq.method(),
        host: value("Host"),
        origin: value("Origin"),
        url: rq.url(),
    });

    let header = |k: &str, v: &str| tiny_http::Header::from_bytes(k.as_bytes(), v.as_bytes()).ok();
    let mut resp = tiny_http::Response::from_string(reply.body).with_status_code(reply.status);
    let headers = [
        header("Content-Type", reply.content_type),
        header("Cache-Control", "no-store"),
        header("X-Content-Type-Options", "nosniff"),
        header("Referrer-Policy", "no-referrer"),
        header(
            "Content-Security-Policy",
            "default-src 'none'; script-src 'self'; connect-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
        ),
    ];
    for h in headers.into_iter().flatten() {
        resp.add_header(h);
    }
    let _ = rq.respond(resp);
}

impl Site {
    fn route(&self, rq: &Req) -> Reply {
        let port = self.port;
        let allowed = [format!("localhost:{port}"), format!("127.0.0.1:{port}")];
        let Some(host) = rq.host.filter(|h| allowed.iter().any(|a| a == h)) else {
            return Reply::error(403, "forbidden");
        };
        let path = rq.url.split(['?', '#']).next().unwrap_or("");
        match (rq.method, path) {
            (Method::Get, "/") => Reply::ok(HTML, self.page()),
            (Method::Get, "/api/state") => Reply::ok(TEXT, self.state(&md_files(&self.dir))),
            (Method::Get, _) => match ASSETS.iter().find(|(p, _, _)| *p == path) {
                Some((_, kind, body)) => Reply::ok(kind, body.to_string()),
                None => Reply::error(404, "not found"),
            },
            (Method::Post, "/api/exit") if rq.origin != Some(format!("http://{host}").as_str()) => {
                Reply::error(403, "forbidden")
            }
            (Method::Post, "/api/exit") => {
                let pid = rq.url.split_once('?').and_then(|(_, id)| id.parse().ok());
                if pid != Some(self.pid) {
                    return Reply::error(409, "not this memm");
                }
                (self.exit)();
                Reply::ok(TEXT, String::new())
            }
            _ => Reply::error(405, "method not allowed"),
        }
    }
}

/// プロジェクト直下の .md(通常のファイルだけ。シンボリックリンクは除く)。
/// README, ARTIFACT, NOTE を先に、残りは名前順。
fn md_files(dir: &Path) -> Vec<(String, u128)> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return vec![];
    };
    let mut files: Vec<(String, u128)> = rd
        .flatten()
        .filter_map(|e| {
            let meta = std::fs::symlink_metadata(e.path()).ok()?;
            let name = e.file_name().into_string().ok()?;
            let is_md = name.to_ascii_lowercase().ends_with(".md") && !name.starts_with('.');
            if !meta.is_file() || !is_md {
                return None;
            }
            let modified = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
            Some((name, modified.as_millis()))
        })
        .collect();
    let rank = |n: &str| {
        let order = [README, ARTIFACT, NOTE];
        order.iter().position(|o| *o == n).unwrap_or(order.len())
    };
    files.sort_by(|(a, _), (b, _)| rank(a).cmp(&rank(b)).then(a.cmp(b)));
    files
}

impl Site {
    /// この memm の番号と、ファイルの一覧と更新時刻。ブラウザは、前と違うかどうかだけを見る。
    fn state(&self, files: &[(String, u128)]) -> String {
        let files: String = files.iter().map(|(n, t)| format!("{n} {t}\n")).collect();
        format!("{}\n{files}", self.pid)
    }

    /// README を左に、ARTIFACT と NOTE と、畳んだ残りのファイルを右に置く。TIMELINE と README の frontmatter は、隅のボタンで開く。
    fn page(&self) -> String {
        let (mut header, mut files_html) = (String::new(), String::new());
        let (mut timeline, mut meta) = (String::new(), String::new());
        // 読む前の状態を渡す。読んだ直後の変更も、次の確認で見つけられる
        let files = md_files(&self.dir);
        let state = html_escape(&self.state(&files));
        for (name, _) in files {
            let Ok(bytes) = std::fs::read(self.dir.join(&name)) else {
                continue;
            };
            let text = String::from_utf8_lossy(&bytes);
            if name == TIMELINE {
                timeline = timeline_popover(&text);
                continue;
            }
            if name != README && frontmatter::first_body_line(&text).is_none() {
                continue;
            }
            let (frontmatter, body) = render_markdown(&text);
            if name == README {
                meta = readme_frontmatter(&text);
                // 見出しがプロジェクトの名前のままなら、端末の画面と同じ形にする
                let heading = |name: &str| format!("<h1>{}</h1>", html_escape(name));
                let title = heading(&crate::pane::title(&self.project));
                let body = body.replacen(&heading(&self.project), &title, 1);
                header = format!("<header><article>{body}</article></header>");
                continue;
            }
            let label = html_escape(&name[..name.len() - ".md".len()]);
            // ファイル名と同じ見出しは繰り返さない
            let title = format!("<h1>{label}</h1>");
            let body = body.trim_start();
            let body = body.strip_prefix(&title).unwrap_or(body).trim_start();
            let file = html_escape(&name);
            files_html.push_str(&match name.as_str() {
                // 見出しごとに畳むのは app.js
                ARTIFACT => format!("<div data-file=\"{file}\">{frontmatter}{body}</div>"),
                NOTE => format!(
                    "<div data-file=\"{file}\">{frontmatter}{body}</div>"
                ),
                _ => format!(
                    "<details data-file=\"{file}\"><summary><h2>{label}</h2></summary>{frontmatter}{body}</details>"
                ),
            });
        }
        if header.is_empty() && files_html.is_empty() {
            files_html = "<p>Markdown がありません</p>".to_string();
        }
        let head: String = ASSETS
            .iter()
            .map(|(path, kind, _)| match *kind {
                CSS => format!("<link rel=\"stylesheet\" href=\"{path}\">"),
                _ => format!("<script defer src=\"{path}\"></script>"),
            })
            .collect();
        let title = html_escape(&crate::pane::title(&self.project));
        format!(
            "<!doctype html><html lang=\"ja\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width\"><title>{title}</title>{head}</head>\
         <body data-state=\"{state}\"><div id=\"status\"><button class=\"exit\" data-pid=\"{}\">exit</button></div>{header}<main><section>{files_html}</section></main>{timeline}{meta}</body></html>",
            self.pid
        )
    }
}

/// 右下の隅のボタンで開く、これまでの履歴。まだなければ、開いたときにそう伝える。
fn timeline_popover(text: &str) -> String {
    let body = match frontmatter::first_body_line(text) {
        Some(_) => render_markdown(text).1,
        None => "<p>まだ履歴はありません</p>".to_string(),
    };
    popover(
        "timeline",
        "<circle cx=\"12\" cy=\"12\" r=\"9\"/><path d=\"M12 7v5l3.5 2\"/>",
        &body,
    )
}

/// 隅のボタンと、押すと開く中身。
fn popover(id: &str, icon: &str, body: &str) -> String {
    format!(
        "<button class=\"corner\" popovertarget=\"{id}\" title=\"{id}\" aria-label=\"{id}\">\
         <svg viewBox=\"0 0 24 24\" aria-hidden=\"true\">{icon}</svg></button>\
         <article id=\"{id}\" popover>{body}</article>"
    )
}

/// README の frontmatter のうち、人が読むもの。`files` はエージェント向けで、どのプロジェクトでも同じ。
fn readme_frontmatter(text: &str) -> String {
    let mut skip = false;
    let kept: Vec<&str> = frontmatter::split(text)
        .0
        .unwrap_or_default()
        .lines()
        .filter(|line| {
            if !line.starts_with([' ', '\t']) {
                skip = line.starts_with("files:");
            }
            !skip
        })
        .collect();
    match kept.is_empty() {
        true => String::new(),
        false => popover(
            "yaml",
            "<path d=\"M9 4c-5 0-1 7-5 8 4 1 0 8 5 8M15 4c5 0 1 7 5 8-4 1 0 8-5 8\"/>",
            &format!(
                "<pre class=\"fm\"><code>{}</code></pre>",
                html_escape(&kept.join("\n"))
            ),
        ),
    }
}

/// (frontmatter, 本文) の HTML。frontmatter がなければ空。
fn render_markdown(text: &str) -> (String, String) {
    let (fm, body) = frontmatter::split(text);
    let fm = fm.map(|fm| format!("<pre class=\"fm\"><code>{}</code></pre>", html_escape(fm)));
    let opts = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let parser = Parser::new_ext(body, opts).map(|ev| match ev {
        Event::Html(s) | Event::InlineHtml(s) => Event::Text(s),
        e => e,
    });
    let mut out = String::new();
    pulldown_cmark::html::push_html(&mut out, parser);
    (fm.unwrap_or_default(), out)
}

fn html_escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&#39;"),
            c => o.push(c),
        }
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const PORT: u16 = 3000;
    const HOST: Option<&str> = Some("localhost:3000");

    fn project_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("memm-web-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        fs::write(
            d.join("README.md"),
            "---\nlookup: []\n---\n\n# p\n\n指示です\n",
        )
        .unwrap();
        fs::write(d.join("NOTE.md"), "# NOTE\n<script>alert(1)</script>\n").unwrap();
        fs::write(d.join("メモ.md"), "日本語\n").unwrap();
        fs::write(d.join("ARTIFACT.md"), "# ARTIFACT\n\n成果\n").unwrap();
        fs::write(d.join("TIMELINE.md"), "# TIMELINE\n").unwrap();
        fs::write(d.join("secret.txt"), "himitsu").unwrap();
        d
    }

    fn site(dir: &Path) -> Site {
        Site {
            dir: dir.to_path_buf(),
            project: "p".to_string(),
            port: PORT,
            pid: 9,
            exit: || {},
        }
    }

    fn send(dir: &Path, method: Method, host: Option<&str>, url: &str) -> Reply {
        let method = &method;
        site(dir).route(&Req {
            method,
            host,
            origin: None,
            url,
        })
    }

    fn get(dir: &Path, url: &str) -> Reply {
        send(dir, Method::Get, HOST, url)
    }

    fn post(dir: &Path, url: &str, origin: Option<&str>) -> u16 {
        let method = &Method::Post;
        site(dir)
            .route(&Req {
                method,
                host: HOST,
                origin,
                url,
            })
            .status
    }

    #[test]
    fn rejects_foreign_host_and_other_methods() {
        let d = project_dir("host");
        let status = |method, host, url| send(&d, method, host, url).status;
        assert_eq!(
            status(Method::Get, Some("evil.example:3000"), "/api/state"),
            403
        );
        assert_eq!(status(Method::Get, None, "/"), 403);
        assert_eq!(status(Method::Get, Some("localhost:3001"), "/"), 403);
        assert_eq!(
            status(Method::Get, Some("127.0.0.1:3000"), "/api/state"),
            200
        );
        assert_eq!(status(Method::Post, HOST, "/"), 405);
        assert_eq!(status(Method::Options, HOST, "/api/exit"), 405);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn artifact_and_note_are_open_and_the_rest_are_folded() {
        let d = project_dir("page");
        let body = get(&d, "/").body;
        let at = |s: &str| body.find(s).unwrap_or_else(|| panic!("{s} not in {body}"));
        let order = [
            "<div id=\"status\"><button class=\"exit\"",
            "<header><article><h1>P</h1>",
            "<main><section><div data-file=\"ARTIFACT.md\"><p>成果",
            "<div data-file=\"NOTE.md\">",
            "<details data-file=\"メモ.md\"><summary><h2>メモ</h2></summary>",
            "<article id=\"yaml\" popover><pre class=\"fm\"><code>lookup: []",
        ];
        assert!(order.windows(2).all(|w| at(w[0]) < at(w[1])));
        assert!(!body.contains(">NOTE</h") && !body.contains("<h1>ARTIFACT</h1>"));
        assert!(!body.contains("himitsu"));
        let state = html_escape(&get(&d, "/api/state").body);
        assert!(body.contains(&format!("data-state=\"{state}\"")));
        // 見出しだけのファイルは出さない
        fs::write(d.join("NOTE.md"), "# NOTE\n").unwrap();
        assert!(!get(&d, "/").body.contains("NOTE.md\">"));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn timeline_is_a_popover_not_a_tab() {
        let d = project_dir("timeline");
        let body = get(&d, "/").body;
        assert!(
            !body.contains("#TIMELINE.md") && body.contains("popover><p>まだ履歴はありません</p>")
        );
        fs::write(d.join("TIMELINE.md"), "# TIMELINE\n\n- 決めた <b>\n").unwrap();
        let body = get(&d, "/").body;
        assert!(body.contains("popover><h1>TIMELINE</h1>\n<ul>\n<li>決めた &lt;b&gt;</li>"));
        fs::remove_file(d.join("TIMELINE.md")).unwrap();
        assert!(!get(&d, "/").body.contains("id=\"timeline\""));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn only_this_page_can_exit() {
        let d = project_dir("exit");
        let own = Some("http://localhost:3000");
        assert!(get(&d, "/").body.contains("class=\"exit\" data-pid=\"9\""));
        assert_eq!(post(&d, "/api/exit?9", own), 200);
        assert_eq!(post(&d, "/api/exit?8", own), 409);
        assert_eq!(post(&d, "/api/exit", own), 409);
        assert_eq!(post(&d, "/api/exit?9", None), 403);
        assert_eq!(post(&d, "/api/exit?9", Some("https://evil.example")), 403);
        assert_eq!(get(&d, "/api/exit").status, 404);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn page_without_files() {
        let d = project_dir("few");
        for f in ["NOTE.md", "ARTIFACT.md", "TIMELINE.md", "メモ.md"] {
            fs::remove_file(d.join(f)).unwrap();
        }
        assert!(!get(&d, "/").body.contains("<details"));
        fs::remove_file(d.join("README.md")).unwrap();
        assert!(get(&d, "/").body.contains("Markdown がありません"));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn files_cannot_be_requested_by_name() {
        let d = project_dir("files");
        for url in [
            "/README.md",
            "/secret.txt",
            "/../README.md",
            "/view/README.md",
            "/%2e%2e%2fx",
        ] {
            assert_eq!(get(&d, url).status, 404, "{url}");
        }
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn symlinks_are_not_served() {
        let d = project_dir("link");
        let outside = d
            .join("..")
            .join(format!("memm-web-outside-{}.md", std::process::id()));
        fs::write(&outside, "外のファイル").unwrap();
        std::os::unix::fs::symlink(&outside, d.join("link.md")).unwrap();
        assert!(!get(&d, "/").body.contains("外のファイル"));
        assert!(!get(&d, "/api/state").body.contains("link.md"));
        let _ = fs::remove_file(&outside);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn assets_are_served_and_linked() {
        let d = project_dir("assets");
        let page = get(&d, "/").body;
        for (path, kind, _) in ASSETS {
            let r = get(&d, path);
            assert_eq!((r.status, r.content_type), (200, kind));
            assert!(page.contains(path));
        }
        assert_eq!(get(&d, "/assets/nope.js").status, 404);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn raw_html_is_not_rendered() {
        let d = project_dir("html");
        fs::write(d.join("\"><img src=x>.md"), "x").unwrap();
        let body = get(&d, "/").body;
        assert!(!body.contains("<script>alert"));
        assert!(body.contains("&lt;script&gt;"));
        assert!(!body.contains("<img"));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn splits_frontmatter_from_body() {
        let (fm, body) = render_markdown("---\na: <b>\n---\n\n# p\n\n本文 **太字**\n");
        assert_eq!(fm, "<pre class=\"fm\"><code>a: &lt;b&gt;\n</code></pre>");
        assert!(body.contains("<h1>p</h1>") && body.contains("<strong>太字</strong>"));
        assert_eq!(render_markdown("---\nfoo\n").0, "");
    }

    #[test]
    fn state_changes_when_files_change() {
        let d = project_dir("state");
        let before = get(&d, "/api/state").body;
        assert!(before.starts_with("9\nREADME.md "));
        assert!(!before.contains("secret.txt"));
        fs::write(d.join("TODO.md"), "# TODO\n").unwrap();
        assert_ne!(before, get(&d, "/api/state").body);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn escaping_helpers() {
        assert_eq!(
            html_escape("<a href=\"x\">&'"),
            "&lt;a href=&quot;x&quot;&gt;&amp;&#39;"
        );
    }
}
