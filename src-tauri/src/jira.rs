//! Jira sync: the page decides what to fetch and send; this side holds the
//! login and makes the requests (the webview can't call other sites itself).
//!
//! The login is kept in jira.json in the app data folder: readable only by this
//! user on macOS and Linux, and on Windows with the token encrypted for this
//! user (DPAPI), as app data can roam to a server there.
//! With an email it's a Jira Cloud API token (basic auth); without one it's a
//! personal access token for Jira Server / Data Center (bearer auth).
//!
//! The page can read anything, but it can only change two things: move an
//! issue (a transition) and log time on it (a worklog), and only on issues
//! assigned to you: before each change this side asks Jira who the issue is
//! assigned to. Every other change, deleting included, and any change to
//! someone else's issue is refused here, whatever the page asks for. What is
//! sent is put together here too, so a move can't carry other field changes.

use std::{fs, sync::{Mutex, OnceLock}, time::Duration};
use serde_json::{json, Value};
use tauri::AppHandle;

fn file(app: &AppHandle) -> Result<std::path::PathBuf, String> {
    Ok(crate::data_dir(app)?.join("jira.json"))
}

struct Login {
    /// Base address, e.g. "https://team.atlassian.net" or "https://company.com/jira".
    site: String,
    email: String,
    token: String,
}

fn read_login(app: &AppHandle) -> Option<Login> {
    let v: Value = serde_json::from_str(&fs::read_to_string(file(app).ok()?).ok()?).ok()?;
    let s = |k: &str| v[k].as_str().unwrap_or_default().to_owned();
    let site = clean_site(&s("site")).unwrap_or_default();
    let token = match v["protected"].as_str() {
        Some(p) => secret::open(p)?,
        None => s("token"),
    };
    Some(Login { site, email: s("email"), token }).filter(|l| !l.site.is_empty() && !l.token.is_empty())
}

fn write_login(app: &AppHandle, l: &Login) -> Result<(), String> {
    use std::io::Write;
    let path = file(app)?;
    // A new file each time, so it always gets these permissions.
    let tmp = path.with_extension("tmp");
    let _ = fs::remove_file(&tmp);
    let mut o = fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let mut f = o.open(&tmp).map_err(|e| e.to_string())?;
    let text = match secret::seal(&l.token) {
        Some(p) => json!({ "site": l.site, "email": l.email, "protected": p }),
        None => json!({ "site": l.site, "email": l.email, "token": l.token }),
    };
    f.write_all(text.to_string().as_bytes()).map_err(|e| e.to_string())?;
    drop(f);
    fs::rename(tmp, path).map_err(|e| e.to_string())
}

/// Encrypts the token for this Windows user (DPAPI). seal gives None elsewhere,
/// or if Windows can't, and the token is then stored as it is.
#[cfg(windows)]
mod secret {
    use windows::Win32::{
        Foundation::{LocalFree, HLOCAL},
        Security::Cryptography::{CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB},
    };

    fn run(data: &[u8], seal: bool) -> Option<Vec<u8>> {
        let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
        let mut out = CRYPT_INTEGER_BLOB::default();
        unsafe {
            if seal {
                CryptProtectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out).ok()?;
            } else {
                CryptUnprotectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out).ok()?;
            }
            let bytes = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
            let _ = LocalFree(Some(HLOCAL(out.pbData as *mut core::ffi::c_void)));
            Some(bytes)
        }
    }

    pub fn seal(token: &str) -> Option<String> {
        Some(run(token.as_bytes(), true)?.iter().map(|b| format!("{b:02x}")).collect())
    }

    pub fn open(hex: &str) -> Option<String> {
        let bytes: Option<Vec<u8>> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok()).collect();
        String::from_utf8(run(&bytes?, false)?).ok()
    }
}

#[cfg(not(windows))]
mod secret {
    pub fn seal(_: &str) -> Option<String> {
        None
    }
    pub fn open(_: &str) -> Option<String> {
        None
    }
}

/// The first test builds shared their data folder with the regular app. If this
/// copy is new and one of those was connected to Jira, bring its boards along
/// (copied) and its login (moved, so the token isn't left behind).
pub fn adopt_test_data(app: &AppHandle) {
    let Ok(new) = crate::data_dir(app) else { return };
    let old = new.with_file_name("app.tinykanban");
    let adopted = old != new && adopt(&old, &new);
    // Saved again, so a login from an older build is protected like a new one.
    if adopted || cfg!(windows) && fs::read_to_string(new.join("jira.json")).is_ok_and(|t| t.contains("\"token\"")) {
        if let Some(l) = read_login(app) {
            let _ = write_login(app, &l);
        }
    }
}

fn adopt(old: &std::path::Path, new: &std::path::Path) -> bool {
    if new.join("board.json").exists() || new.join("jira.json").exists() || !old.join("jira.json").exists() {
        return false;
    }
    for f in ["board.json", "last-board"] {
        let _ = fs::copy(old.join(f), new.join(f));
    }
    let _ = fs::create_dir_all(new.join("boards"));
    for e in fs::read_dir(old.join("boards")).into_iter().flatten().flatten() {
        if e.path().extension().is_some_and(|x| x == "json") {
            let _ = fs::copy(e.path(), new.join("boards").join(e.file_name()));
        }
    }
    fs::rename(old.join("jira.json"), new.join("jira.json")).is_ok()
}

/// The base address of the Jira site, from whatever was pasted:
/// "team.atlassian.net/jira/software/projects/ABC/boards/7" -> "https://team.atlassian.net",
/// "jira.company.com:8443/jira/secure/Dashboard.jspa" -> "https://jira.company.com:8443/jira".
/// A self-hosted Jira can live under a path (the "context path"); it's kept,
/// up to the first part that belongs to a Jira page. Plain http only when typed.
fn clean_site(site: &str) -> Result<String, String> {
    let s = site.trim();
    let (scheme, rest) = match s.split_once("://") {
        Some((sc, r)) if sc.eq_ignore_ascii_case("http") => ("http", r),
        Some((sc, r)) if sc.eq_ignore_ascii_case("https") => ("https", r),
        Some(_) => return Err("The Jira address should start with https://".into()),
        None => ("https", s),
    };
    let rest = rest.split(['?', '#']).next().unwrap_or_default();
    let mut parts = rest.split('/');
    let host = parts.next().unwrap_or_default().to_lowercase();
    let host_ok = !host.is_empty() && !host.starts_with(['.', '-', ':']) && host.chars().all(|c| c.is_ascii_alphanumeric() || ".-:[]".contains(c));
    if !host_ok {
        return Err("That doesn't look like a Jira address".into());
    }
    // Where a Jira page starts, the base address ends. Cloud pages are under
    // "/jira/<area>/…"; elsewhere "/jira" is a server's context path.
    const PAGES: [&str; 8] = ["secure", "browse", "projects", "rest", "plugins", "issues", "servicedesk", "login.jsp"];
    const CLOUD: [&str; 10] = ["software", "servicedesk", "core", "your-work", "projects", "dashboards", "people", "plans", "filters", "for-you"];
    let parts: Vec<&str> = parts.collect();
    let mut path = String::new();
    for (i, p) in parts.iter().enumerate() {
        let low = p.to_ascii_lowercase();
        let next = parts.get(i + 1).map(|n| n.to_ascii_lowercase()).unwrap_or_default();
        let page = PAGES.contains(&low.as_str()) || (low == "jira" && CLOUD.contains(&next.as_str()));
        if p.is_empty() || page || low.ends_with(".jspa") || low.ends_with(".jsp") {
            break;
        }
        if !p.chars().all(|c| c.is_ascii_alphanumeric() || "-_.~".contains(c)) || p.starts_with('.') {
            return Err("That doesn't look like a Jira address".into());
        }
        path.push('/');
        path.push_str(p);
    }
    Ok(format!("{scheme}://{host}{path}"))
}

/// The only changes allowed: POST /rest/api/2/issue/{KEY}/transitions (move it)
/// and POST /rest/api/2/issue/{KEY}/worklog (log time). Returns the issue key.
fn allowed_write(path: &str) -> Option<&str> {
    let rest = path.strip_prefix("/rest/api/2/issue/")?;
    let (key, what) = rest.split_once('/')?;
    let key_ok = !key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    (key_ok && (what == "transitions" || what == "worklog")).then_some(key)
}

/// Same person? Cloud identifies people by accountId; Server by key and name.
fn same_user(me: &Value, other: &Value) -> bool {
    if let (Some(a), Some(b)) = (me["accountId"].as_str(), other["accountId"].as_str()) {
        return !a.is_empty() && a == b;
    }
    ["key", "name"].iter().any(|k| matches!((me[k].as_str(), other[k].as_str()), (Some(a), Some(b)) if !a.is_empty() && a == b))
}

/// What to send for a move or a worklog: only the parts Tiny Kanban uses, so a
/// move can't also set fields or add comments.
fn clean_body(path: &str, body: &str) -> Option<String> {
    let v: Value = serde_json::from_str(body).ok()?;
    if path.ends_with("/transitions") {
        return Some(json!({ "transition": { "id": v["transition"]["id"].as_str()? } }).to_string());
    }
    let (secs, started) = (v["timeSpentSeconds"].as_u64()?, v["started"].as_str()?);
    Some(json!({ "timeSpentSeconds": secs, "started": started, "comment": "Logged from Tiny Kanban" }).to_string())
}

/// Who the login belongs to. That can't change for a token, so it's asked once.
async fn myself(l: &Login) -> Result<Value, Fail> {
    static ME: Mutex<Option<(String, Value)>> = Mutex::new(None);
    let id = format!("{}\n{}\n{}", l.site, l.email, l.token);
    if let Some((k, me)) = &*ME.lock().unwrap() {
        if *k == id {
            return Ok(me.clone());
        }
    }
    let me: Value = serde_json::from_str(&send(l, reqwest::Method::GET, "/rest/api/2/myself", None).await?).unwrap_or_default();
    if !["accountId", "key", "name"].iter().any(|k| me[k].as_str().is_some_and(|s| !s.is_empty())) {
        return Err(Fail::no("That address answered, but not the way Jira does"));
    }
    *ME.lock().unwrap() = Some((id, me.clone()));
    Ok(me)
}

/// Refuses unless the issue is assigned to the logged-in user, asking Jira now.
async fn assigned_to_me(l: &Login, key: &str) -> Result<(), Fail> {
    let me = myself(l).await?;
    let issue: Value = serde_json::from_str(&send(l, reqwest::Method::GET, &format!("/rest/api/2/issue/{key}?fields=assignee"), None).await?).unwrap_or_default();
    let who = &issue["fields"]["assignee"];
    if who.is_null() {
        return Err(Fail::no(format!("{key} isn't assigned to anyone; Tiny Kanban only changes issues assigned to you")));
    }
    if !same_user(&me, who) {
        let name = who["displayName"].as_str().unwrap_or("someone else");
        return Err(Fail::no(format!("{key} is assigned to {name}; Tiny Kanban only changes issues assigned to you")));
    }
    Ok(())
}

/// A request that didn't work. kind tells the page what to do next:
/// "login": stop syncing until you reconnect (retrying a refused password can
/// lock the account); "net": try again later, and a change may or may not have
/// arrived; "no": Jira (or this app) said no.
#[derive(Debug, PartialEq)]
struct Fail {
    kind: &'static str,
    msg: String,
}

impl Fail {
    fn no(msg: impl Into<String>) -> Self {
        Fail { kind: "no", msg: msg.into() }
    }
}

fn client() -> &'static reqwest::Client {
    static C: OnceLock<reqwest::Client> = OnceLock::new();
    C.get_or_init(|| {
        if rustls::crypto::CryptoProvider::get_default().is_none() {
            let _ = rustls::crypto::ring::default_provider().install_default();
        }
        reqwest::Client::builder()
            .user_agent(concat!("tiny-kanban/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(20))
            .connect_timeout(Duration::from_secs(10))
            // A redirect is a login page or a wrong address, never an answer;
            // followed, it could make a change look done that wasn't.
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap_or_default()
    })
}

async fn request(l: &Login, method: &str, path: &str, body: Option<String>) -> Result<String, Fail> {
    // Only Jira's REST API on the site you connected to (%2e is an encoded dot).
    if !path.starts_with("/rest/") || path.contains("..") || path.to_ascii_lowercase().contains("%2e") || path.chars().any(|c| c.is_whitespace() || c == '#' || c == '\\') {
        return Err(Fail::no("not a Jira API path"));
    }
    // Reading is fine; the only writes are moving an issue and logging time,
    // on issues assigned to you. Never PUT or DELETE.
    match method {
        "GET" => send(l, reqwest::Method::GET, path, None).await,
        "POST" => {
            let (Some(key), Some(body)) = (allowed_write(path), body.and_then(|b| clean_body(path, &b))) else {
                return Err(Fail::no("Tiny Kanban only moves issues and logs time in Jira"));
            };
            assigned_to_me(l, key).await?;
            send(l, reqwest::Method::POST, path, Some(body)).await
        }
        _ => Err(Fail::no("Tiny Kanban only moves issues and logs time in Jira")),
    }
}

async fn send(l: &Login, method: reqwest::Method, path: &str, body: Option<String>) -> Result<String, Fail> {
    let reading = method == reqwest::Method::GET;
    let mut req = client()
        .request(method, format!("{}{}", l.site, path))
        .header("Accept", "application/json");
    req = if l.email.is_empty() { req.bearer_auth(&l.token) } else { req.basic_auth(&l.email, Some(&l.token)) };
    if let Some(b) = body {
        req = req.header("Content-Type", "application/json").body(b);
    }
    let res = req.send().await.map_err(unreachable)?;
    let status = res.status();
    let header = |k: &str| res.headers().get(k).and_then(|v| v.to_str().ok()).unwrap_or_default().to_owned();
    if status.is_redirection() {
        // Only where to, not the rest of the link: login links can carry tokens.
        let to = header("location");
        let to = to.split(['?', '#']).next().unwrap_or_default();
        return Err(Fail { kind: "login", msg: format!("Jira sent us to another address ({to}). If that's your company's login page, Jira needs a personal access token; otherwise connect with that address") });
    }
    // Jira Server asks for a CAPTCHA after several wrong passwords.
    let captcha = !header("x-authentication-denied-reason").is_empty();
    let text = res.text().await.map_err(unreachable)?;
    if status.is_success() {
        if reading && serde_json::from_str::<Value>(&text).is_err() {
            return Err(Fail { kind: "net", msg: "The answer didn't come from Jira (a login or proxy page, perhaps)".into() });
        }
        return Ok(text);
    }
    if captcha {
        return Err(Fail { kind: "login", msg: "Jira wants you to log in in your browser first (too many wrong passwords)".into() });
    }
    let kind = match status.as_u16() {
        401 => "login",
        408 | 429 | 500.. => "net",
        _ => "no",
    };
    Err(Fail { kind, msg: error_text(status.as_u16(), &text) })
}

/// In plain words, with the underlying cause (an untrusted certificate, an
/// unknown host): the top-level error only says that sending failed.
fn unreachable(e: reqwest::Error) -> Fail {
    if e.is_timeout() {
        return Fail { kind: "net", msg: "Jira didn't answer in time".into() };
    }
    let mut cause: &dyn std::error::Error = &e;
    while let Some(s) = cause.source() {
        cause = s;
    }
    Fail { kind: "net", msg: format!("Couldn't reach Jira ({cause})") }
}

/// Jira's own words where it gives them ("errorMessages" and "errors").
fn error_text(status: u16, body: &str) -> String {
    let mut msgs = Vec::new();
    if let Ok(v) = serde_json::from_str::<Value>(body) {
        for m in v["errorMessages"].as_array().into_iter().flatten() {
            msgs.extend(m.as_str().map(str::to_owned));
        }
        for (_, m) in v["errors"].as_object().into_iter().flatten() {
            msgs.extend(m.as_str().map(str::to_owned));
        }
    }
    if !msgs.is_empty() {
        return msgs.join(" ");
    }
    match status {
        401 => "Jira didn't accept the login (check the email and token)".into(),
        403 => "Your Jira account isn't allowed to do that".into(),
        404 => "Jira couldn't find that".into(),
        429 => "Jira asked us to slow down; try again in a minute".into(),
        _ => format!("Jira answered with error {status}"),
    }
}

/// Tests the login and saves it. Returns your name as Jira knows it.
#[tauri::command]
pub async fn jira_connect(app: AppHandle, site: String, email: String, token: String) -> Result<String, String> {
    let l = Login { site: clean_site(&site)?, email: email.trim().to_owned(), token: token.trim().to_owned() };
    if l.token.is_empty() {
        return Err("Paste an API token".into());
    }
    let me = myself(&l).await.map_err(|e| e.msg)?;
    write_login(&app, &l)?;
    Ok(me["displayName"].as_str().unwrap_or(&l.site).to_owned())
}

/// [base address, email] when connected (never the token).
#[tauri::command]
pub fn jira_account(app: AppHandle) -> Option<(String, String)> {
    read_login(&app).map(|l| (l.site, l.email))
}

#[tauri::command]
pub fn jira_disconnect(app: AppHandle) -> Result<(), String> {
    match fs::remove_file(file(&app)?) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
        _ => Ok(()),
    }
}

/// One Jira REST call, e.g. ("GET", "/rest/agile/1.0/board/12/configuration").
/// Returns the response body, or { kind, msg }: see Fail. msg is a short
/// sentence for the page to show.
#[tauri::command]
pub async fn jira(app: AppHandle, method: String, path: String, body: Option<String>) -> Result<String, Value> {
    let r = match read_login(&app) {
        Some(l) => request(&l, &method, &path, body).await,
        None => Err(Fail { kind: "login", msg: "Not connected to Jira".into() }),
    };
    r.map_err(|e| json!({ "kind": e.kind, "msg": e.msg }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sites() {
        let ok = |a: &str, b: &str| assert_eq!(clean_site(a).as_deref(), Ok(b), "{a}");
        ok("team.atlassian.net", "https://team.atlassian.net");
        ok("https://team.atlassian.net/jira/software/projects/ABC/boards/7", "https://team.atlassian.net");
        ok("https://team.atlassian.net/browse/ABC-1", "https://team.atlassian.net");
        ok("jira.company.com", "https://jira.company.com");
        ok("jira.company.com/secure/Dashboard.jspa", "https://jira.company.com");
        ok("https://company.com/jira/secure/RapidBoard.jspa?rapidView=3", "https://company.com/jira");
        ok("https://company.com/jira/browse/ABC-1", "https://company.com/jira");
        ok("company.com/tools/jira", "https://company.com/tools/jira");
        ok("https://company.com/jira", "https://company.com/jira");
        ok("http://jira.intra:8080/", "http://jira.intra:8080");
        ok("HTTPS://Jira.Company.com", "https://jira.company.com");
        assert!(clean_site("ftp://x").is_err());
        assert!(clean_site("").is_err());
        assert!(clean_site("a b").is_err());
        assert!(clean_site("x.com/a%2e%2e").is_err());
    }

    #[test]
    fn writes() {
        assert_eq!(allowed_write("/rest/api/2/issue/ABC-1/transitions"), Some("ABC-1"));
        assert_eq!(allowed_write("/rest/api/2/issue/ABC-1/worklog"), Some("ABC-1"));
        assert!(allowed_write("/rest/api/2/issue/ABC-1").is_none());
        assert!(allowed_write("/rest/api/2/issue/ABC-1/comment").is_none());
        assert!(allowed_write("/rest/api/2/issue/ABC-1/worklog/10").is_none());
        assert!(allowed_write("/rest/api/2/issue/ABC-1/transitions/x").is_none());
        assert!(allowed_write("/rest/api/2/issue").is_none());
        assert!(allowed_write("/rest/agile/1.0/sprint/1/issue").is_none());
        assert!(allowed_write("/rest/api/2/issue/ABC-1/worklog?adjustEstimate=new&newEstimate=0").is_none());
        assert!(allowed_write("/rest/api/2/issue/ABC%2F1/worklog").is_none());
    }

    #[test]
    fn bodies() {
        let t = "/rest/api/2/issue/ABC-1/transitions";
        let sneaky = r#"{"transition":{"id":"31"},"fields":{"assignee":null},"update":{"comment":[{"add":{"body":"x"}}]}}"#;
        assert_eq!(clean_body(t, sneaky).as_deref(), Some(r#"{"transition":{"id":"31"}}"#));
        assert!(clean_body(t, r#"{"fields":{}}"#).is_none());
        let w = clean_body("/rest/api/2/issue/ABC-1/worklog", r#"{"timeSpentSeconds":60,"started":"2026-01-01T10:00:00.000+0000","author":"bob"}"#).unwrap();
        assert!(w.contains("60") && !w.contains("bob"));
    }

    /// A tiny server that gives each connection the next canned answer and
    /// records what was asked.
    fn server(answers: Vec<&'static str>) -> (Login, std::thread::JoinHandle<Vec<String>>) {
        use std::io::{Read, Write};
        let s = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let site = format!("http://{}", s.local_addr().unwrap());
        let h = std::thread::spawn(move || {
            answers.into_iter().map(|a| {
                let (mut c, _) = s.accept().unwrap();
                let mut buf = [0u8; 4096];
                let n = c.read(&mut buf).unwrap();
                c.write_all(a.replace("LEN", &(a.len() - a.find("\r\n\r\n").unwrap() - 4).to_string()).as_bytes()).unwrap();
                String::from_utf8_lossy(&buf[..n]).lines().next().unwrap_or_default().to_owned()
            }).collect()
        });
        (Login { site, email: String::new(), token: "t".into() }, h)
    }
    const OK: &str = "HTTP/1.1 200 OK\r\nconnection: close\r\ncontent-length: LEN\r\n\r\n";

    #[test]
    fn requests() {
        let run = tauri::async_runtime::block_on::<std::pin::Pin<Box<dyn std::future::Future<Output = Result<String, Fail>>>>>;
        let me = Box::leak(format!(r#"{OK}{{"key":"U1","name":"me"}}"#).into_boxed_str());
        let mine = Box::leak(format!(r#"{OK}{{"fields":{{"assignee":{{"key":"U1"}}}}}}"#).into_boxed_str());
        let bobs = Box::leak(format!(r#"{OK}{{"fields":{{"assignee":{{"key":"U2","displayName":"Bob"}}}}}}"#).into_boxed_str());
        let t = "/rest/api/2/issue/ABC-1/transitions";
        let body = Some(r#"{"transition":{"id":"1"}}"#.to_owned());

        // Mine: checked, then moved. Bob's: checked, never sent.
        let (l, h) = server(vec![me, mine, "HTTP/1.1 204 No Content\r\nconnection: close\r\n\r\n", bobs]);
        assert!(run(Box::pin(request(&l, "POST", t, body.clone()))).is_ok());
        assert!(run(Box::pin(request(&l, "POST", t, body.clone()))).unwrap_err().msg.contains("Bob"));
        let asked = h.join().unwrap();
        assert_eq!(asked.iter().filter(|a| a.starts_with("POST")).count(), 1);

        // Never sent at all (nothing listens on this address).
        let l = Login { site: "http://127.0.0.1:1".into(), email: String::new(), token: "t".into() };
        for (m, p) in [("DELETE", "/rest/api/2/issue/ABC-1"), ("PUT", "/rest/api/2/issue/ABC-1"), ("POST", "/rest/api/2/issue"), ("GET", "/rest/%2e%2E/secure/x"), ("GET", "/secure/x")] {
            assert_eq!(run(Box::pin(request(&l, m, p, body.clone()))).unwrap_err().kind, "no", "{m} {p}");
        }

        // A login page isn't an answer, whether redirected to or shown directly.
        let (l, h) = server(vec!["HTTP/1.1 302 Found\r\nlocation: https://sso.example/login?token=secret\r\nconnection: close\r\n\r\n", "HTTP/1.1 200 OK\r\nconnection: close\r\ncontent-length: LEN\r\n\r\n<html>", "HTTP/1.1 401 No\r\nconnection: close\r\n\r\n"]);
        let e = run(Box::pin(request(&l, "GET", "/rest/api/2/myself", None))).unwrap_err();
        assert!(e.kind == "login" && e.msg.contains("sso.example/login") && !e.msg.contains("secret"), "{e:?}");
        assert_eq!(run(Box::pin(request(&l, "GET", "/rest/api/2/myself", None))).unwrap_err().kind, "net");
        assert_eq!(run(Box::pin(request(&l, "GET", "/rest/api/2/myself", None))).unwrap_err().kind, "login");
        h.join().unwrap();
    }

    #[test]
    fn adopting() {
        let dir = std::env::temp_dir().join(format!("tiny-kanban-adopt-{}", std::process::id()));
        let (old, new) = (dir.join("old"), dir.join("new"));
        fs::create_dir_all(old.join("boards")).unwrap();
        fs::create_dir_all(&new).unwrap();
        fs::write(old.join("board.json"), "a").unwrap();
        fs::write(old.join("boards/Work.json"), "b").unwrap();
        adopt(&old, &new);
        assert!(!new.join("board.json").exists()); // the regular app's own data stays its own
        fs::write(old.join("jira.json"), "c").unwrap();
        adopt(&old, &new);
        assert!(new.join("board.json").exists() && new.join("boards/Work.json").exists() && new.join("jira.json").exists());
        assert!(old.join("board.json").exists() && !old.join("jira.json").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn sealing() {
        let p = secret::seal("s3cret").unwrap();
        assert!(!p.contains("s3cret"));
        assert_eq!(secret::open(&p).as_deref(), Some("s3cret"));
    }

    #[test]
    fn users() {
        let cloud_me = json!({"accountId": "557058:abc", "displayName": "Me"});
        assert!(same_user(&cloud_me, &json!({"accountId": "557058:abc"})));
        assert!(!same_user(&cloud_me, &json!({"accountId": "557058:xyz"})));
        assert!(!same_user(&cloud_me, &json!({"accountId": ""})));
        let server_me = json!({"key": "JIRAUSER10100", "name": "anna"});
        assert!(same_user(&server_me, &json!({"key": "JIRAUSER10100", "name": "anna"})));
        assert!(same_user(&server_me, &json!({"name": "anna"})));
        assert!(!same_user(&server_me, &json!({"key": "JIRAUSER10200", "name": "bob"})));
        assert!(!same_user(&server_me, &json!({})));
        assert!(!same_user(&json!({}), &json!({})));
    }
}
