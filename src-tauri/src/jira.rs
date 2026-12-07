//! Jira sync: the page decides what to fetch and send; this side holds the
//! login and makes the requests (the webview can't call other sites itself).
//!
//! The login is kept in jira.json in the app data folder, readable only by
//! this user on macOS and Linux (Windows keeps app data per user already).
//! With an email it's a Jira Cloud API token (basic auth); without one it's a
//! personal access token for Jira Server / Data Center (bearer auth).
//!
//! The page can read anything, but it can only change two things: move an
//! issue (a transition) and log time on it (a worklog), and only on issues
//! assigned to you: before each change this side asks Jira who the issue is
//! assigned to. Every other change, deleting included, and any change to
//! someone else's issue is refused here, whatever the page asks for.

use std::{fs, sync::OnceLock, time::Duration};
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
    Some(Login { site, email: s("email"), token: s("token") }).filter(|l| !l.site.is_empty() && !l.token.is_empty())
}

fn write_login(app: &AppHandle, l: &Login) -> Result<(), String> {
    use std::io::Write;
    let path = file(app)?;
    let mut o = fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let mut f = o.open(&path).map_err(|e| e.to_string())?;
    let text = json!({ "site": l.site, "email": l.email, "token": l.token }).to_string();
    f.write_all(text.as_bytes()).map_err(|e| e.to_string())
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

/// Refuses unless the issue is assigned to the logged-in user, asking Jira now.
async fn assigned_to_me(l: &Login, key: &str) -> Result<(), String> {
    let me: Value = serde_json::from_str(&send(l, reqwest::Method::GET, "/rest/api/2/myself", None).await?).unwrap_or_default();
    let issue: Value = serde_json::from_str(&send(l, reqwest::Method::GET, &format!("/rest/api/2/issue/{key}?fields=assignee"), None).await?).unwrap_or_default();
    let who = &issue["fields"]["assignee"];
    if who.is_null() {
        return Err(format!("{key} isn't assigned to anyone; Tiny Kanban only changes issues assigned to you"));
    }
    if !same_user(&me, who) {
        let name = who["displayName"].as_str().unwrap_or("someone else");
        return Err(format!("{key} is assigned to {name}; Tiny Kanban only changes issues assigned to you"));
    }
    Ok(())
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
            .build()
            .unwrap_or_default()
    })
}

async fn request(l: &Login, method: &str, path: &str, body: Option<String>) -> Result<String, String> {
    // Only Jira's REST API on the site you connected to.
    if !path.starts_with("/rest/") || path.contains("..") || path.chars().any(|c| c.is_whitespace() || c == '#' || c == '\\') {
        return Err("not a Jira API path".into());
    }
    // Reading is fine; the only writes are moving an issue and logging time,
    // on issues assigned to you. Never PUT or DELETE.
    match method {
        "GET" => send(l, reqwest::Method::GET, path, body).await,
        "POST" => {
            let Some(key) = allowed_write(path.split('?').next().unwrap_or_default()) else {
                return Err("Tiny Kanban only moves issues and logs time in Jira".into());
            };
            assigned_to_me(l, key).await?;
            send(l, reqwest::Method::POST, path, body).await
        }
        _ => Err("Tiny Kanban only moves issues and logs time in Jira".into()),
    }
}

async fn send(l: &Login, method: reqwest::Method, path: &str, body: Option<String>) -> Result<String, String> {
    let mut req = client()
        .request(method, format!("{}{}", l.site, path))
        .header("Accept", "application/json");
    req = if l.email.is_empty() { req.bearer_auth(&l.token) } else { req.basic_auth(&l.email, Some(&l.token)) };
    if let Some(b) = body {
        req = req.header("Content-Type", "application/json").body(b);
    }
    let res = req.send().await.map_err(|e| {
        if e.is_timeout() { "Jira didn't answer in time".to_owned() } else { format!("Couldn't reach Jira ({e})") }
    })?;
    let status = res.status();
    let text = res.text().await.unwrap_or_default();
    if status.is_success() {
        return Ok(text);
    }
    Err(error_text(status.as_u16(), &text))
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
    let me: Value = serde_json::from_str(&request(&l, "GET", "/rest/api/2/myself", None).await?).unwrap_or_default();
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
/// Returns the response body; errors are short sentences for the page to show.
#[tauri::command]
pub async fn jira(app: AppHandle, method: String, path: String, body: Option<String>) -> Result<String, String> {
    let l = read_login(&app).ok_or("Not connected to Jira")?;
    request(&l, &method, &path, body).await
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
