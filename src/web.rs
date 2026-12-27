//! プロジェクトの Markdown を読むためのビューアー。読み取り専用。
//!
//! 安全面:
//! - 127.0.0.1 だけで待ち受ける(同じネットワークの他人から読まれない)
//! - Host ヘッダーを確かめる(DNS リバインディングで外部サイトから読まれない)
//! - 返すのはプロジェクト直下の .md の一覧にあるものだけ(`..` やリンクで外に出られない)
//! - Markdown 内の生の HTML は文字として表示し、CSP でスクリプトと外部の読み込みを止める

use pulldown_cmark::{Event, Options, Parser};
use std::path::Path;
use std::time::UNIX_EPOCH;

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
    location: Option<String>,
}

impl Reply {
    fn ok(content_type: &'static str, body: String) -> Reply {
        Reply {
            status: 200,
            content_type,
            body,
            location: None,
        }
    }
    fn error(status: u16, msg: &str) -> Reply {
        Reply {
            status,
            content_type: TEXT,
            body: msg.to_string(),
            location: None,
        }
    }
    fn redirect(to: String) -> Reply {
        Reply {
            status: 302,
            content_type: TEXT,
            body: String::new(),
            location: Some(to),
        }
    }
}

/// サーバーを別スレッドで起動し、ブラウザで開く。ポートが使用中なら次の空きを使う。
pub fn serve(dir: &Path, project: &str, port: u16) -> Result<(), String> {
    let mut last_err = String::new();
    let last = port.saturating_add(19);
    for p in port..=last {
        match tiny_http::Server::http(("127.0.0.1", p)) {
            Ok(server) => {
                let dir = dir.to_path_buf();
                let project = project.to_string();
                std::thread::spawn(move || {
                    for rq in server.incoming_requests() {
                        respond(rq, &dir, &project, p);
                    }
                });
                let url = format!("http://localhost:{p}/");
                crate::ui::link("viewer", &url);
                open_browser(&url);
                return Ok(());
            }
            Err(e) => last_err = e.to_string(),
        }
    }
    Err(format!(
        "cannot start viewer (ports {port}-{last} are in use): {last_err}"
    ))
}

fn open_browser(url: &str) {
    let prog = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let _ = std::process::Command::new(prog)
        .arg(url)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}

fn respond(rq: tiny_http::Request, dir: &Path, project: &str, port: u16) {
    let is_get = *rq.method() == tiny_http::Method::Get;
    let host = rq
        .headers()
        .iter()
        .find(|h| h.field.equiv("Host"))
        .map(|h| h.value.as_str().to_string());
    let reply = route(is_get, host.as_deref(), rq.url(), dir, project, port);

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
        reply
            .location
            .as_deref()
            .and_then(|l| header("Location", l)),
    ];
    for h in headers.into_iter().flatten() {
        resp.add_header(h);
    }
    let _ = rq.respond(resp);
}

fn route(
    is_get: bool,
    host: Option<&str>,
    url: &str,
    dir: &Path,
    project: &str,
    port: u16,
) -> Reply {
    let allowed = [format!("localhost:{port}"), format!("127.0.0.1:{port}")];
    if !host.is_some_and(|h| allowed.iter().any(|a| a == h)) {
        return Reply::error(403, "forbidden");
    }
    if !is_get {
        return Reply::error(405, "method not allowed");
    }
    let path = url.split(['?', '#']).next().unwrap_or("");
    if let Some((_, kind, body)) = ASSETS.iter().find(|(p, _, _)| *p == path) {
        return Reply::ok(kind, body.to_string());
    }
    let files = md_files(dir);
    match path {
        "/" => match files.first() {
            Some((name, _)) => Reply::redirect(format!("/view/{}", percent_encode(name))),
            None => Reply::ok(
                HTML,
                page(project, &files, None, "<p>Markdown がありません</p>"),
            ),
        },
        "/api/state" => Reply::ok("application/json", state_json(&files)),
        _ => match path.strip_prefix("/view/") {
            Some(encoded) => view(encoded, &files, dir, project),
            None => Reply::error(404, "not found"),
        },
    }
}

fn view(encoded: &str, files: &[(String, u128)], dir: &Path, project: &str) -> Reply {
    let Some(name) = percent_decode(encoded) else {
        return Reply::error(400, "bad request");
    };
    // 一覧にある名前だけを開く。`..` や `/` を含む名前は一覧に出ないので、ここで弾かれる
    if !files.iter().any(|(n, _)| *n == name) {
        return Reply::error(404, "not found");
    }
    match std::fs::read_to_string(dir.join(&name)) {
        Ok(text) => Reply::ok(
            HTML,
            page(project, files, Some(&name), &render_markdown(&text)),
        ),
        Err(_) => Reply::error(404, "not found"),
    }
}

/// プロジェクト直下の .md(通常のファイルだけ。シンボリックリンクは除く)。
/// README, RESULTS, NOTES を先に、残りは名前順。
fn md_files(dir: &Path) -> Vec<(String, u128)> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return vec![];
    };
    let mut files: Vec<(String, u128)> = rd
        .flatten()
        .filter_map(|e| {
            let meta = std::fs::symlink_metadata(e.path()).ok()?;
            if !meta.is_file() {
                return None;
            }
            let name = e.file_name().into_string().ok()?;
            if !name.to_ascii_lowercase().ends_with(".md") || name.starts_with('.') {
                return None;
            }
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis())
                .unwrap_or(0);
            Some((name, mtime))
        })
        .collect();
    let rank = |n: &str| match n {
        "README.md" => 0,
        "RESULTS.md" => 1,
        "NOTES.md" => 2,
        _ => 3,
    };
    files.sort_by(|a, b| rank(&a.0).cmp(&rank(&b.0)).then(a.0.cmp(&b.0)));
    files
}

fn state_json(files: &[(String, u128)]) -> String {
    let items: Vec<String> = files
        .iter()
        .map(|(n, t)| format!("[\"{}\",{t}]", json_escape(n)))
        .collect();
    format!("[{}]", items.join(","))
}

fn page(project: &str, files: &[(String, u128)], current: Option<&str>, content: &str) -> String {
    let nav: String = files
        .iter()
        .map(|(n, _)| {
            let cls = if Some(n.as_str()) == current {
                " class=\"cur\""
            } else {
                ""
            };
            let shown = &n[..n.len() - ".md".len()];
            format!(
                "<a href=\"/view/{}\"{cls}>{}</a>",
                percent_encode(n),
                html_escape(shown)
            )
        })
        .collect();
    let title = match current {
        Some(c) => format!("{} - {}", html_escape(c), html_escape(project)),
        None => html_escape(project),
    };
    let head: String = ASSETS
        .iter()
        .map(|(path, kind, _)| match *kind {
            CSS => format!("<link rel=\"stylesheet\" href=\"{path}\">"),
            _ => format!("<script defer src=\"{path}\"></script>"),
        })
        .collect();
    format!(
        "<!doctype html><html lang=\"ja\"><head><meta charset=\"utf-8\"><title>{title}</title>{head}</head>\
         <body><nav>{nav}</nav><main>{content}</main></body></html>"
    )
}

fn render_markdown(text: &str) -> String {
    let (fm, body) = crate::frontmatter::split(text);
    let mut out = String::new();
    if let Some(fm) = fm {
        out.push_str(&format!(
            "<pre class=\"fm\"><code>{}</code></pre>",
            html_escape(fm)
        ));
    }
    let opts = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let parser = Parser::new_ext(body, opts).map(|ev| match ev {
        Event::Html(s) | Event::InlineHtml(s) => Event::Text(s),
        e => e,
    });
    pulldown_cmark::html::push_html(&mut out, parser);
    out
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

fn json_escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o
}

fn percent_encode(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

fn percent_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = s.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    const PORT: u16 = 3000;
    const HOST: Option<&str> = Some("localhost:3000");

    fn project_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("memm-web-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        fs::write(
            d.join("README.md"),
            "---\nlookupDirs: []\n---\n\n# p\n\n指示です\n",
        )
        .unwrap();
        fs::write(d.join("NOTES.md"), "# NOTES\n<script>alert(1)</script>\n").unwrap();
        fs::write(d.join("メモ.md"), "日本語\n").unwrap();
        fs::write(d.join("secret.txt"), "no").unwrap();
        d
    }

    fn get(dir: &Path, url: &str) -> Reply {
        route(true, HOST, url, dir, "p", PORT)
    }

    #[test]
    fn rejects_foreign_host_and_non_get() {
        let d = project_dir("host");
        assert_eq!(
            route(true, Some("evil.example:3000"), "/api/state", &d, "p", PORT).status,
            403
        );
        assert_eq!(route(true, None, "/", &d, "p", PORT).status, 403);
        assert_eq!(
            route(true, Some("localhost:3001"), "/", &d, "p", PORT).status,
            403
        );
        assert_eq!(
            route(true, Some("127.0.0.1:3000"), "/api/state", &d, "p", PORT).status,
            200
        );
        assert_eq!(route(false, HOST, "/", &d, "p", PORT).status, 405);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn root_redirects_to_readme() {
        let d = project_dir("root");
        let r = get(&d, "/");
        assert_eq!(r.status, 302);
        assert_eq!(r.location.as_deref(), Some("/view/README.md"));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn only_listed_markdown_files_are_served() {
        let d = project_dir("files");
        assert_eq!(get(&d, "/view/README.md").status, 200);
        assert_eq!(get(&d, "/view/secret.txt").status, 404);
        assert_eq!(get(&d, "/view/..%2F..%2Fetc%2Fpasswd").status, 404);
        assert_eq!(get(&d, "/view/../README.md").status, 404);
        assert_eq!(get(&d, "/view/%2e%2e%2fREADME.md").status, 404);
        assert_eq!(get(&d, "/view/%zz").status, 400);
        assert_eq!(get(&d, "/other").status, 404);
        let r = get(&d, &format!("/view/{}", percent_encode("メモ.md")));
        assert_eq!(r.status, 200);
        assert!(r.body.contains("日本語"));
        let _ = fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_are_not_served() {
        let d = project_dir("link");
        let outside = d
            .join("..")
            .join(format!("memm-web-outside-{}.md", std::process::id()));
        fs::write(&outside, "外のファイル").unwrap();
        std::os::unix::fs::symlink(&outside, d.join("link.md")).unwrap();
        assert_eq!(get(&d, "/view/link.md").status, 404);
        assert!(!get(&d, "/api/state").body.contains("link.md"));
        let _ = fs::remove_file(&outside);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn assets_are_served_and_linked() {
        let d = project_dir("assets");
        let page = get(&d, "/view/README.md").body;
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
        let r = get(&d, "/view/NOTES.md");
        assert!(!r.body.contains("<script>alert"));
        assert!(r.body.contains("&lt;script&gt;"));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn renders_frontmatter_and_body() {
        let html = render_markdown("---\nlookupDirs: []\n---\n\n# p\n\n本文 **太字**\n");
        assert!(html.starts_with("<pre class=\"fm\"><code>lookupDirs: []\n</code></pre>"));
        assert!(html.contains("<h1>p</h1>"));
        assert!(html.contains("<strong>太字</strong>"));
        assert!(render_markdown("# a\n").contains("<h1>a</h1>"));
        assert!(!render_markdown("---\nfoo\n").contains("class=\"fm\""));
    }

    #[test]
    fn state_changes_when_files_change() {
        let d = project_dir("state");
        let before = get(&d, "/api/state").body;
        assert!(before.starts_with("[[\"README.md\","));
        assert!(!before.contains("secret.txt"));
        fs::write(d.join("RESULTS.md"), "# RESULTS\n").unwrap();
        let after = get(&d, "/api/state").body;
        assert_ne!(before, after);
        assert!(after.contains("RESULTS.md"));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn escaping_helpers() {
        assert_eq!(
            percent_decode(&percent_encode("メモ a/b.md")).as_deref(),
            Some("メモ a/b.md")
        );
        assert_eq!(
            html_escape("<a href=\"x\">&'"),
            "&lt;a href=&quot;x&quot;&gt;&amp;&#39;"
        );
        assert_eq!(json_escape("a\"b\\c\n"), "a\\\"b\\\\c\\u000a");
    }
}
