//! プロジェクトの Markdown を読むためのビューアー。できる操作は、エージェントの終了、memm の終了と、
//! 登録済みの action のうち、やり取りをしないものの実行だけ。ファイルには書き込まない。
//!
//! 安全面:
//! - 127.0.0.1 だけで待ち受ける(同じネットワークの他人から読まれない)
//! - Host ヘッダーを確かめる(DNS リバインディングで外部サイトから読まれない)
//! - 終了の依頼は Origin ヘッダーも確かめる(ほかのサイトが送るものは断る)
//! - 返すのはプロジェクト直下の .md だけ。ファイル名を URL で受け取らないので、外のファイルは指定できない
//! - Markdown 内の生の HTML は文字として表示し、CSP でスクリプトと外部の読み込みを止める

use crate::launch::{self, Current, Job};
use crate::{action, frontmatter, term};
use pulldown_cmark::{Event, Options, Parser};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::UNIX_EPOCH;
use tiny_http::Method;

const README: &str = "README.md";
const ARTIFACT: &str = "ARTIFACT.md";
const NOTE: &str = "NOTE.md";
const TIMELINE: &str = "TIMELINE.md";
const SLIDES: &str = "SLIDE.md";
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
    /// 進行中の会話(launch::current_talk)
    current: fn(&str) -> Option<Current>,
    /// 番号の会話を終わらせる(launch::request_stop)
    stop: fn(u32) -> bool,
    /// ビューアーから実行できる action(launch::list_jobs)
    jobs: fn() -> Vec<Job>,
    /// 番号の会話を終わらせて、action を実行する(launch::request_run)
    run: fn(u32, &str) -> bool,
    /// この memm の番号。前に同じポートで開いた画面から、別の memm を終わらせないために確かめる
    pid: u32,
    /// memm を終わらせる(term::request_exit)
    exit: fn(),
}

struct Req<'a> {
    method: &'a Method,
    host: Option<&'a str>,
    origin: Option<&'a str>,
    url: &'a str,
}

/// サーバーを別スレッドで起動し、ブラウザで開く。ポートが使用中なら次の空きを使う。
pub fn serve(dir: &Path, project: &str, port: u16) -> Result<(), String> {
    let mut last_err = String::new();
    let last = port.saturating_add(19);
    for p in port..=last {
        match tiny_http::Server::http(("127.0.0.1", p)) {
            Ok(server) => {
                let site = Site {
                    dir: dir.to_path_buf(),
                    project: project.to_string(),
                    port: p,
                    current: launch::current_talk,
                    stop: launch::request_stop,
                    jobs: launch::list_jobs,
                    run: launch::request_run,
                    pid: std::process::id(),
                    exit: term::request_exit,
                };
                std::thread::spawn(move || {
                    for rq in server.incoming_requests() {
                        respond(rq, &site);
                    }
                });
                let url = format!("http://127.0.0.1:{p}/");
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
            (Method::Post, "/api/stop" | "/api/exit" | "/api/run")
                if rq.origin != Some(format!("http://{host}").as_str()) =>
            {
                Reply::error(403, "forbidden")
            }
            // 古い画面から、後に始めた別の会話を終わらせないように、番号を確かめる
            (Method::Post, "/api/stop") => {
                let id = rq.url.split_once('?').and_then(|(_, id)| id.parse().ok());
                match id.is_some_and(self.stop) {
                    true => Reply::ok(TEXT, String::new()),
                    false => Reply::error(409, "not running"),
                }
            }
            (Method::Post, "/api/run") => {
                let query = rq.url.split_once('?').and_then(|(_, q)| q.split_once('&'));
                let asked = query.and_then(|(id, name)| Some((id.parse().ok()?, name)));
                match asked.is_some_and(|(id, name)| (self.run)(id, name)) {
                    true => Reply::ok(TEXT, String::new()),
                    false => Reply::error(409, "cannot run"),
                }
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
    /// 1行目は進行中の会話、続けてファイルの一覧と更新時刻。ブラウザは、前と違うかどうかだけを見る。
    fn state(&self, files: &[(String, u128)]) -> String {
        let talk = (self.current)(&self.project)
            .map(|c| format!("{} {} {}", c.id, c.action, c.stopping))
            .unwrap_or_default();
        let files: String = files.iter().map(|(n, t)| format!("{n} {t}\n")).collect();
        format!("{talk}\n{files}")
    }

    /// README を上に、TIMELINE を隅のボタンに、SLIDE を `:slide` の印に、ARTIFACT と NOTE を続けて、残りのファイルを畳んで、1ページにまとめる。
    fn page(&self) -> String {
        let (mut header, mut files_html) = (String::new(), String::new());
        let mut timeline = String::new();
        let mut slides = None;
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
            if name == SLIDES {
                slides = Some(text.into_owned());
                continue;
            }
            if name != README && frontmatter::first_body_line(&text).is_none() {
                continue;
            }
            let (frontmatter, body) = render_markdown(&text);
            if name == README {
                let frontmatter = readme_frontmatter(&text);
                header = format!(
                    "<header><article>{body}</article><aside>{frontmatter}</aside></header>"
                );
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
                    "<div data-file=\"{file}\"><h2>{label}</h2>{frontmatter}{body}</div>"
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
        let title = html_escape(&self.project);
        let current = (self.current)(&self.project);
        let mut jobs = (self.jobs)();
        for job in jobs.iter_mut().filter(|j| j.name == action::SLIDE) {
            job.answer = slides.take();
        }
        let status = status_bar(current.as_ref(), &jobs);
        format!(
            "<!doctype html><html lang=\"ja\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width\"><title>{title}</title>{head}</head>\
         <body data-state=\"{state}\"><div id=\"status\"><button class=\"exit\" data-pid=\"{}\">exit</button>{status}</div>{header}<main><section>{files_html}</section></main>{timeline}</body></html>",
            self.pid
        )
    }
}

/// 画面の上端に出す操作。いつも同じ順に並べ、動いているものだけ、その場で赤くする。
/// 赤いものは押して終了でき、ほかは `discuss` の間だけ押せる。会話がない間も、押せないまま残す。
fn status_bar(current: Option<&Current>, jobs: &[Job]) -> String {
    let idle = format!(
        "<span><button class=\"run\" disabled>{}</button></span>",
        action::DISCUSS
    );
    let Some(c) = current else {
        let jobs = jobs.iter().map(|j| job_buttons(None, j));
        return idle + &jobs.collect::<String>();
    };
    let live = |name: &str| {
        let disabled = if c.stopping { " disabled" } else { "" };
        format!(
            "<span class=\"live\"><button class=\"stop\" data-talk=\"{}\"{disabled}>{}</button></span>",
            c.id,
            html_escape(&action::label(name))
        )
    };
    let discuss = match c.action == action::DISCUSS {
        true => live(action::DISCUSS),
        false => idle,
    };
    let jobs_html = jobs.iter().map(|j| match j.name == c.action {
        true => live(&j.name),
        false => job_buttons(Some(c), j),
    });
    // ふだん並べないもの(apply など)は、ほかを動かさないように左に足す
    let listed = c.action == action::DISCUSS || jobs.iter().any(|j| j.name == c.action);
    let extra = if listed {
        String::new()
    } else {
        live(&c.action)
    };
    format!("{extra}{discuss}{}", jobs_html.collect::<String>())
}

/// 実行するボタンと、前の返事を開くボタン。
fn job_buttons(current: Option<&Current>, j: &Job) -> String {
    let label = html_escape(&action::label(&j.name));
    let name = html_escape(&j.name);
    let ready = current.filter(|c| !c.stopping && c.action == action::DISCUSS);
    let disabled = if ready.is_some() { "" } else { " disabled" };
    let id = ready.map(|c| c.id).unwrap_or_default();
    let run = format!(
        "<button class=\"run\" data-talk=\"{id}\" data-action=\"{name}\"{disabled}>{label}</button>"
    );
    let result = j.answer.as_ref().map(|text| {
        let body = render_markdown(text).1;
        let article = match j.name == action::SLIDE {
            // 1枚ずつに分けるのは app.js
            true => format!("class=\"slides\" popover>{body}"),
            false => format!(
                "class=\"result\" popover>\
                 <button class=\"copy\" data-text=\"{}\">copy</button>{body}",
                html_escape(text)
            ),
        };
        format!(
            "<button class=\"mark\" popovertarget=\"result-{name}\"{disabled}>✓</button>\
             <article id=\"result-{name}\" {article}</article>"
        )
    });
    format!("<span>{run}{}</span>", result.unwrap_or_default())
}

/// 右下の隅のボタンで開く、これまでの履歴。まだなければ、ボタンも出さない。
fn timeline_popover(text: &str) -> String {
    if frontmatter::first_body_line(text).is_none() {
        return String::new();
    }
    let body = render_markdown(text).1;
    format!(
        "<button class=\"corner\" popovertarget=\"timeline\" title=\"timeline\" aria-label=\"timeline\">\
         <svg viewBox=\"0 0 24 24\" aria-hidden=\"true\"><circle cx=\"12\" cy=\"12\" r=\"9\"/><path d=\"M12 7v5l3.5 2\"/></svg></button>\
         <article id=\"timeline\" popover>{body}</article>"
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
        false => format!(
            "<pre class=\"fm\"><code>{}</code></pre>",
            html_escape(&kept.join("\n"))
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

    fn talk(action: &str) -> Current {
        Current {
            id: 7,
            action: action.to_string(),
            stopping: false,
        }
    }

    fn job(answer: Option<String>) -> Job {
        Job {
            name: "refine".to_string(),
            answer,
        }
    }

    fn site(dir: &Path) -> Site {
        Site {
            dir: dir.to_path_buf(),
            project: "p".to_string(),
            port: PORT,
            current: |_| Some(talk("review")),
            stop: |id| id == 7,
            jobs: || vec![job(None)],
            run: |id, name| id == 7 && name == "refine",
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
        assert_eq!(status(Method::Options, HOST, "/api/stop"), 405);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn artifact_and_note_are_open_and_the_rest_are_folded() {
        let d = project_dir("page");
        let body = get(&d, "/").body;
        let at = |s: &str| body.find(s).unwrap_or_else(|| panic!("{s} not in {body}"));
        let order = [
            "<div id=\"status\"><button class=\"exit\"",
            "<header><article><h1>p</h1>",
            "<aside><pre class=\"fm\"><code>lookup: []",
            "<main><section><div data-file=\"ARTIFACT.md\"><p>成果",
            "<div data-file=\"NOTE.md\"><h2>NOTE</h2>",
            "<details data-file=\"メモ.md\"><summary><h2>メモ</h2></summary>",
        ];
        assert!(order.windows(2).all(|w| at(w[0]) < at(w[1])));
        assert!(!body.contains("<h1>NOTE</h1>") && !body.contains("<h1>ARTIFACT</h1>"));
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
        assert!(!body.contains("#TIMELINE.md") && !body.contains("popover"));
        fs::write(d.join("TIMELINE.md"), "# TIMELINE\n\n- 決めた <b>\n").unwrap();
        let body = get(&d, "/").body;
        assert!(body.contains("popover><h1>TIMELINE</h1>\n<ul>\n<li>決めた &lt;b&gt;</li>"));
        fs::remove_file(d.join("TIMELINE.md")).unwrap();
        assert!(!get(&d, "/").body.contains("popover"));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn quick_actions_replace_the_talk() {
        let d = project_dir("run");
        let own = Some("http://localhost:3000");
        assert_eq!(post(&d, "/api/run?7&refine", own), 200);
        for url in ["/api/run?6&refine", "/api/run?7&x", "/api/run?refine"] {
            assert_eq!(post(&d, url, own), 409, "{url}");
        }
        assert_eq!(post(&d, "/api/run?7&refine", None), 403);
        let _ = fs::remove_dir_all(&d);

        let bar = |action, answer: Option<&str>| {
            status_bar(Some(&talk(action)), &[job(answer.map(String::from))])
        };
        assert!(bar("discuss", None).contains("data-action=\"refine\">:refine</button></span>"));
        assert!(bar("discuss", None).contains("data-talk=\"7\">discuss</button></span><span>"));
        let other = bar("review", Some("a"));
        assert!(other.contains("disabled>discuss</button>"));
        assert!(other.contains("data-action=\"refine\" disabled>:refine</button>"));
        assert!(other.contains(" disabled>✓</button>"));
        assert!(!bar("refine", None).contains("data-action"));
        // 動いているものが変わっても、並びは変わらない
        let order =
            |html: String| html.find(">discuss<").unwrap() < html.find(">:refine<").unwrap();
        assert!(
            ["discuss", "refine", "review"]
                .iter()
                .all(|a| order(bar(a, None)))
        );
        let done = bar("discuss", Some("- **a**"));
        assert!(done.contains("popovertarget=\"result-refine\">✓</button>"));
        assert!(done.contains("<strong>a</strong>"));
        assert!(done.contains("data-text=\"- **a**\">copy</button>"));
        let slide = Job {
            name: "slide".into(),
            answer: Some("## a\n".into()),
        };
        let slides = status_bar(Some(&talk("discuss")), &[slide]);
        assert!(slides.contains("id=\"result-slide\" class=\"slides\" popover><h2>a</h2>"));
        assert!(!slides.contains("copy"));
    }

    #[test]
    fn only_the_current_talk_can_be_stopped() {
        let stopped = status_bar(None, &[job(None)]);
        assert!(stopped.contains("disabled>discuss</button>"));
        assert!(stopped.contains("disabled>:refine</button>"));
        assert!(!stopped.contains("class=\"stop\""));
        let running = status_bar(Some(&talk("<x>")), &[]);
        assert!(running.starts_with("<span class=\"live\">"));
        assert!(running.contains("data-talk=\"7\"") && running.contains(">:&lt;x&gt;</button>"));
        let stopping = Current {
            stopping: true,
            ..talk("review")
        };
        assert!(status_bar(Some(&stopping), &[]).contains(" disabled>:review</button>"));

        let d = project_dir("stop");
        let own = Some("http://localhost:3000");
        assert_eq!(post(&d, "/api/stop?7", own), 200);
        for url in ["/api/stop?6", "/api/stop?x", "/api/stop"] {
            assert_eq!(post(&d, url, own), 409, "{url}");
        }
        assert_eq!(post(&d, "/api/stop?7", Some("https://evil.example")), 403);
        assert_eq!(post(&d, "/api/stop?7", None), 403);
        assert_eq!(get(&d, "/api/stop").status, 404);

        assert!(get(&d, "/").body.contains("class=\"exit\" data-pid=\"9\""));
        assert_eq!(post(&d, "/api/exit?9", own), 200);
        assert_eq!(post(&d, "/api/exit?8", own), 409);
        assert_eq!(post(&d, "/api/exit", own), 409);
        assert_eq!(post(&d, "/api/exit?9", None), 403);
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
        assert!(before.starts_with("7 review false\nREADME.md "));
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
