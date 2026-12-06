//! Jira sync: the page decides what to fetch and send; this side holds the
//! login and makes the requests (the webview can't call other sites itself).
//!
//! The login is kept in jira.json in the app data folder, readable only by
//! this user on macOS and Linux (Windows keeps app data per user already).
//! With an email it's a Jira Cloud API token (basic auth); without one it's a
//! personal access token for Jira Server / Data Center (bearer auth).

use std::{fs, sync::OnceLock, time::Duration};
use serde_json::{json, Value};
use tauri::AppHandle;

fn file(app: &AppHandle) -> Result<std::path::PathBuf, String> {
    Ok(crate::data_dir(app)?.join("jira.json"))
}

struct Login {
    site: String,
    email: String,
    token: String,
}

fn read_login(app: &AppHandle) -> Option<Login> {
    let v: Value = serde_json::from_str(&fs::read_to_string(file(app).ok()?).ok()?).ok()?;
    let s = |k: &str| v[k].as_str().unwrap_or_default().to_owned();
    Some(Login { site: s("site"), email: s("email"), token: s("token") }).filter(|l| !l.site.is_empty() && !l.token.is_empty())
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

/// "https://team.atlassian.net/jira/software/..." -> "team.atlassian.net".
fn clean_site(site: &str) -> Result<String, String> {
    let s = site.trim().trim_start_matches("https://").trim_start_matches("http://");
    let host = s.split('/').next().unwrap_or_default().to_lowercase();
    let ok = !host.is_empty() && !host.starts_with(['.', '-']) && host.chars().all(|c| c.is_ascii_alphanumeric() || ".-:".contains(c));
    if ok { Ok(host) } else { Err("That doesn't look like a Jira address".into()) }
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
    let method = match method {
        "GET" => reqwest::Method::GET,
        "POST" => reqwest::Method::POST,
        "PUT" => reqwest::Method::PUT,
        _ => return Err("unsupported method".into()),
    };
    // Only Jira's REST API on the site you connected to.
    if !path.starts_with("/rest/") || path.contains("..") || path.chars().any(|c| c.is_whitespace() || c == '#') {
        return Err("not a Jira API path".into());
    }
    let mut req = client()
        .request(method, format!("https://{}{}", l.site, path))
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

/// [site, email] when connected (never the token).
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
