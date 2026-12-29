#[cfg(all(feature = "cli", not(target_os = "android")))]
mod cli;
mod cli_install;
#[cfg(all(feature = "cli", not(target_os = "android")))]
pub use cli::run as run_cli;
mod campus;
mod classrooms;
mod credentials;
mod devices;
mod exports;
mod files;
mod learning;
#[cfg(test)]
mod live_api;
mod mailbox;
mod media;
#[cfg(target_os = "android")]
mod mobile;
mod parsers;
mod quick_login;
mod reminders;
mod settings;
mod sso;
mod tls;
#[cfg(desktop)]
mod tray;
mod updates;
mod android_updates;
use base64::{engine::general_purpose::STANDARD, Engine};
use parsers::{selector, string, text};
use reqwest::{Client, Url};
use reqwest_cookie_store::{CookieStore, CookieStoreMutex};
use scraper::Html;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    fs,
    io::{BufReader, BufWriter},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};
use tauri::{Emitter, Manager};

const MIS: &str = "https://mis.bjtu.edu.cn";
const AA: &str = "https://aa.bjtu.edu.cn";
const SMART: &str = "http://123.121.147.7:88/ve/back";
const AUTH_EXPIRED: &str = "登录状态已失效，请重新登录校园账号";
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/142.0.0.0 Safari/537.36 Edg/142.0.0.0";

#[derive(Clone)]
struct Session {
    username: String,
    quick: Arc<Mutex<Option<String>>>,
    preferences: Arc<Mutex<settings::Preferences>>,
    credentials: Arc<credentials::Store>,
    client: Client,
    notice_client: Client,
    cookies: Arc<CookieStoreMutex>,
    smart: Arc<Mutex<Option<SmartSession>>>,
    academic_gate: Arc<tokio::sync::RwLock<()>>,
    academic_last_request: Arc<tokio::sync::Mutex<Option<std::time::Instant>>>,
    smart_gate: Arc<tokio::sync::Mutex<()>>,
    mail_gate: Arc<tokio::sync::Mutex<()>>,
}
#[derive(Clone)]
struct SmartSession {
    id: String,
    courses: Vec<Value>,
    term: String,
}
struct Pending {
    session: Session,
    url: String,
    csrf: String,
    captcha_id: String,
}
struct CampusState {
    directory: PathBuf,
    preferences: Arc<Mutex<settings::Preferences>>,
    credentials: Arc<credentials::Store>,
    sessions: Mutex<HashMap<String, Session>>,
    pending: Mutex<HashMap<String, Pending>>,
}

fn valid_username(username: &str) -> Result<(), String> {
    if username.is_empty()
        || !username
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return Err("请输入有效的学号".into());
    }
    Ok(())
}
fn new_session(
    cookies: CookieStore,
    username: &str,
    preferences: Arc<Mutex<settings::Preferences>>,
    credentials: Arc<credentials::Store>,
) -> Result<Session, String> {
    let cookies = Arc::new(CookieStoreMutex::new(cookies));
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(
        reqwest::header::ACCEPT_LANGUAGE,
        "zh-CN,zh;q=0.9,en;q=0.8".parse().unwrap(),
    );
    let client = tls::campus_client_builder()
        .cookie_provider(cookies.clone())
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(35))
        .user_agent(USER_AGENT)
        .default_headers(headers)
        .build()
        .map_err(|_| "无法初始化校园连接".to_string())?;
    let notice_client = tls::campus_client_builder()
        .cookie_provider(cookies.clone())
        .user_agent(USER_AGENT)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(35))
        .build()
        .map_err(network_error)?;
    let quick = None;
    Ok(Session {
        credentials,
        preferences,
        username: username.into(),
        quick: Arc::new(Mutex::new(quick)),
        client,
        notice_client,
        cookies,
        smart: Arc::new(Mutex::new(None)),
        academic_gate: Arc::new(tokio::sync::RwLock::new(())),
        academic_last_request: Arc::new(tokio::sync::Mutex::new(None)),
        smart_gate: Arc::new(tokio::sync::Mutex::new(())),
        mail_gate: Arc::new(tokio::sync::Mutex::new(())),
    })
}
fn get_session(state: &CampusState, username: &str) -> Result<Session, String> {
    valid_username(username)?;
    if let Some(session) = state
        .sessions
        .lock()
        .map_err(|e| e.to_string())?
        .get(username)
        .cloned()
    {
        return Ok(session);
    }
    let file = fs::File::open(state.directory.join(format!("{username}.cookies.json")))
        .map_err(|_| AUTH_EXPIRED.to_string())?;
    let cookies = cookie_store::serde::json::load(BufReader::new(file))
        .map_err(|_| AUTH_EXPIRED.to_string())?;
    let session = new_session(
        cookies,
        username,
        state.preferences.clone(),
        state.credentials.clone(),
    )?;
    state
        .sessions
        .lock()
        .map_err(|e| e.to_string())?
        .insert(username.into(), session.clone());
    Ok(session)
}
fn save_session(state: &CampusState, username: &str, session: &Session) -> Result<(), String> {
    if state.credentials.mode(username) == "session" {
        return Ok(());
    }
    let path = state.directory.join(format!("{username}.cookies.json"));
    let file = fs::File::create(&path).map_err(|e| format!("登录状态保存失败：{e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).map_err(|e| e.to_string())?;
    }
    let cookies = session.cookies.lock().map_err(|e| e.to_string())?;
    cookie_store::serde::json::save_incl_expired_and_nonpersistent(
        &cookies,
        &mut BufWriter::new(file),
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}
fn network_error(error: reqwest::Error) -> String {
    if error.is_timeout() {
        return "学校系统响应超时，请稍后重试".into();
    }
    if let Some(status) = error.status() {
        return format!("学校系统返回 HTTP {}，请稍后重试", status.as_u16());
    }
    "无法连接学校系统，请检查网络或校园 VPN".into()
}
fn is_login_url(url: &Url) -> bool {
    url.host_str() == Some("cas.bjtu.edu.cn") && url.path().starts_with("/auth/")
        || url.host_str() == Some("sso.bjtu.edu.cn")
            && (url.path().starts_with("/o/authorize") || url.path().starts_with("/sso/login"))
        || url.path().contains("/login/")
}
const HTTP_BLOCKED: &str = "请求被学校平台暂时拦截（HTTP 403），请稍后再试";

fn smart_login_path(url: &Url) -> &str {
    url.path()
        .split_once(';')
        .map_or(url.path(), |(path, _)| path)
}

pub(crate) fn is_smart_login_url(url: &Url) -> bool {
    let path = smart_login_path(url);
    is_login_url(url)
        || quick_login::is_portal_login_url(url)
        || [
            "/ve/timeout.jsp",
            "/ve/login_2.jsp",
            "/ve/s.shtml",
            "/timeout.jsp",
        ]
        .iter()
        .any(|login| path.eq_ignore_ascii_case(login))
}

// 先检查原始字节，再沿用服务器声明的字符集或接口默认编码（批改页为 GB18030）。
async fn smart_text(response: reqwest::Response, charset: &str) -> Result<String, String> {
    if is_smart_login_url(response.url()) || response.status().as_u16() == 401 {
        return Err(AUTH_EXPIRED.into());
    }
    let status = response.status().as_u16();
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .cloned();
    let bytes = response.bytes().await.map_err(network_error)?;
    if parsers::expired_bytes(&bytes) {
        return Err(AUTH_EXPIRED.into());
    }
    if status == 403 {
        return Err(HTTP_BLOCKED.into());
    }
    if status >= 400 {
        return Err(format!("学校系统返回 HTTP {status}，请稍后重试"));
    }
    let mut buffered = tauri::http::Response::new(bytes);
    if let Some(value) = content_type {
        buffered
            .headers_mut()
            .insert(reqwest::header::CONTENT_TYPE, value);
    }
    reqwest::Response::from(buffered)
        .text_with_charset(charset)
        .await
        .map_err(network_error)
}

async fn get(
    session: &Session,
    url: &str,
    referer: Option<&str>,
) -> Result<reqwest::Response, String> {
    let _reading = if Url::parse(url).is_ok_and(|url| url.host_str() == Some("aa.bjtu.edu.cn")) {
        Some(session.academic_gate.read().await)
    } else {
        None
    };
    get_uncoordinated(session, url, referer).await
}
async fn get_uncoordinated(
    session: &Session,
    url: &str,
    referer: Option<&str>,
) -> Result<reqwest::Response, String> {
    get_with_backoff(
        session,
        url,
        referer,
        350,
        &[1000, 2000, 4000],
        &[400, 800, 1500, 2500, 4000],
    )
    .await
}

fn academic_retry_ms(backoff: u64, retry_after: Option<&str>) -> u64 {
    let seconds = retry_after
        .map(str::trim)
        .filter(|value| value.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(0);
    backoff.max(seconds.saturating_mul(1000)).min(10_000)
}

// https://github.com/JasonZhang1225/BJTUselfService-KMP-Refreshed/commit/8be7433a
async fn get_with_backoff(
    session: &Session,
    url: &str,
    referer: Option<&str>,
    interval_ms: u64,
    unavailable_ms: &[u64],
    missing_ms: &[u64],
) -> Result<reqwest::Response, String> {
    let academic = Url::parse(url)
        .ok()
        .filter(|u| u.host_str() == Some("aa.bjtu.edu.cn"));
    let mut unavailable = unavailable_ms.iter();
    let mut missing = missing_ms.iter();
    loop {
        let mut request = session.client.get(url);
        if let Some(referer) = referer {
            request = request.header("Referer", referer);
        }
        if academic.is_some() && interval_ms > 0 {
            let mut last = session.academic_last_request.lock().await;
            if let Some(previous) = *last {
                let wait = Duration::from_millis(interval_ms).saturating_sub(previous.elapsed());
                if !wait.is_zero() {
                    tokio::time::sleep(wait).await;
                }
            }
            *last = Some(std::time::Instant::now());
        }
        let response = request.send().await.map_err(network_error)?;
        let status = response.status().as_u16();
        if academic.is_some() || response.url().host_str() == Some("aa.bjtu.edu.cn") {
            if status == 401 || (status >= 400 && is_login_url(response.url())) {
                return Err(AUTH_EXPIRED.into());
            }
            if status == 403 {
                let bytes = response.bytes().await.map_err(network_error)?;
                return Err(if parsers::expired_bytes(&bytes) {
                    AUTH_EXPIRED
                } else {
                    HTTP_BLOCKED
                }
                .into());
            }
        }
        // 认证跳转由原会话处理，只有教务原地址可以重发。
        if academic.as_ref() != Some(response.url()) {
            return response.error_for_status().map_err(network_error);
        }
        let delay = match status {
            429 | 502 | 503 | 504 => unavailable.next(),
            404 => missing.next(),
            _ => None,
        };
        if let Some(ms) = delay {
            let retry_after = response
                .headers()
                .get("Retry-After")
                .and_then(|v| v.to_str().ok());
            let wait = academic_retry_ms(*ms, retry_after);
            drop(response);
            if wait > 0 {
                tokio::time::sleep(Duration::from_millis(wait)).await;
            }
        } else if matches!(status, 429 | 503) {
            return Err(format!(
                "学校平台当前繁忙或触发限流（HTTP {status}），请稍后重试"
            ));
        } else {
            return response.error_for_status().map_err(network_error);
        }
    }
}
async fn data_text(session: &Session, url: &str) -> Result<String, String> {
    let response = get(session, url, Some(&format!("{AA}/notice/item/"))).await?;
    data_response_text(response).await
}
async fn data_response_text(response: reqwest::Response) -> Result<String, String> {
    if is_login_url(response.url()) {
        return Err(AUTH_EXPIRED.into());
    }
    let body = response.text().await.map_err(network_error)?;
    if parsers::expired_page(&body) {
        return Err(AUTH_EXPIRED.into());
    }
    Ok(body)
}
// 参考来源：参考 CAS 挑战获取、MIS 登录和教务模块跳转流程；HTTP 与会话管理以 Rust 实现。
// https://github.com/JasonZhang1225/BJTUselfService-KMP-Refreshed/blob/6a72b1c4a18d5c6ff6d6f62518f995eb8bcdb865/multiplatform/shared/src/commonMain/kotlin/team/bjtuss/bjtuselfservice/shared/auth/SchoolLoginProtocol.kt
// https://github.com/fish2lab/bjtu-cli/blob/8a39d48d326ac195360c3564c9576d8a067aad03/Sources/bjtu/Services/MISService.swift
async fn challenge(session: Session) -> Result<(Pending, Vec<u8>), String> {
    let sso = get(&session, &format!("{MIS}/auth/sso/?next=/"), None).await?;
    let url = sso.url().to_string();
    if !url.starts_with("https://cas.bjtu.edu.cn/auth/login/") {
        return Err("学校认证入口未返回登录页面，请稍后重试".into());
    }
    let page = get(&session, &url, Some(&format!("{MIS}/auth/sso/?next=/")))
        .await?
        .text()
        .await
        .map_err(network_error)?;
    let (csrf, captcha_id) = parsers::login_form(&page)?;
    let response = get(
        &session,
        &format!("https://cas.bjtu.edu.cn/image/{captcha_id}/"),
        Some(&url),
    )
    .await?;
    let image = response.bytes().await.map_err(network_error)?.to_vec();
    if image.is_empty() {
        return Err("学校未返回验证码图片，请刷新重试".into());
    }
    Ok((
        Pending {
            session,
            url,
            csrf,
            captcha_id,
        },
        image,
    ))
}
#[tauri::command]
async fn begin_login(
    username: String,
    state: tauri::State<'_, CampusState>,
) -> Result<Value, String> {
    valid_username(&username)?;
    let (pending, image) = challenge(new_session(
        CookieStore::default(),
        &username,
        state.preferences.clone(),
        state.credentials.clone(),
    )?)
    .await?;
    state
        .pending
        .lock()
        .map_err(|e| e.to_string())?
        .insert(username, pending);
    Ok(json!({"image":STANDARD.encode(image)}))
}
#[tauri::command]
async fn finish_login(
    username: String,
    password: String,
    answer: String,
    remember: bool,
    credential_mode: Option<String>,
    login_method: Option<String>,
    state: tauri::State<'_, CampusState>,
) -> Result<Value, String> {
    valid_username(&username)?;
    let pending = state
        .pending
        .lock()
        .map_err(|e| e.to_string())?
        .remove(&username)
        .ok_or("验证码已过期，请刷新重试")?;
    let response = pending
        .session
        .client
        .post(&pending.url)
        .header("Referer", &pending.url)
        .header("Origin", "https://cas.bjtu.edu.cn")
        .form(&[
            ("csrfmiddlewaretoken", pending.csrf.as_str()),
            ("captcha_0", pending.captcha_id.as_str()),
            ("captcha_1", answer.as_str()),
            ("loginname", username.as_str()),
            ("password", password.as_str()),
        ])
        .send()
        .await
        .map_err(network_error)?;
    let mut final_url = response.url().clone();
    let mut body = response.text().await.map_err(network_error)?;
    if !(final_url.host_str() == Some("mis.bjtu.edu.cn")
        && final_url.path().trim_end_matches('/') == "/home")
    {
        let message = Html::parse_document(&body)
            .select(&selector(".alert-danger,.errorlist,.form-error,.error"))
            .map(text)
            .collect::<Vec<_>>()
            .join(" ");
        if message.contains("密码") || message.contains("账号") || message.contains("用户") {
            return Err("账号或密码错误，请检查后重试".into());
        }
        if !message.is_empty() {
            return Err(format!("验证码未通过，请刷新后重试：{message}"));
        }
        let home = get(
            &pending.session,
            &format!("{MIS}/home/"),
            Some(&pending.url),
        )
        .await?;
        final_url = home.url().clone();
        body = home.text().await.map_err(network_error)?;
    }
    if final_url.host_str() != Some("mis.bjtu.edu.cn")
        || final_url.path().trim_end_matches('/') != "/home"
        || parsers::expired_page(&body)
    {
        return Err("验证码未通过，请刷新后重试".into());
    }
    let profile = parsers::student(&body, &username)?;
    let existing = state
        .credentials
        .records
        .lock()
        .unwrap()
        .get(&username)
        .cloned();
    let mode = credential_mode.unwrap_or_else(|| {
        existing
            .as_ref()
            .map(|r| r.mode.clone())
            .unwrap_or_else(|| {
                if remember {
                    "keychain".into()
                } else {
                    "session".into()
                }
            })
    });
    let method = login_method.unwrap_or_else(|| {
        existing
            .map(|r| r.login_method)
            .unwrap_or_else(|| "cas".into())
    });
    state
        .credentials
        .put(&username, &password, &mode, &method)?;
    if mode == "session" {
        let _ = fs::remove_file(state.directory.join(format!("{username}.cookies.json")));
    }
    if method == "sso" {
        let source = state.sessions.lock().unwrap().get(&username).cloned();
        if let Some(source) = source {
            sso::merge_sessions(&pending.session, &source)?;
        }
    }
    save_session(&state, &username, &pending.session)?;
    state
        .sessions
        .lock()
        .map_err(|e| e.to_string())?
        .insert(username, pending.session);
    Ok(profile)
}
fn authenticated_aa_page(url: &Url, body: &str) -> bool {
    let path = url.path().to_ascii_lowercase();
    url.host_str() == Some("aa.bjtu.edu.cn")
        && !is_login_url(url)
        && !["login", "timeout", "error"]
            .iter()
            .any(|part| path.contains(part))
        && !parsers::expired_page(body)
}
// 参考 AA 认证完成地址与 MIS 跳转表单：
// https://github.com/fish2lab/bjtu-cli/blob/8a39d48d326ac195360c3564c9576d8a067aad03/Sources/bjtu/Services/MISService.swift
async fn ensure_aa(session: &Session) -> Result<(), String> {
    // 认证独占，普通 AA 请求持读锁；等待中的认证先探测当前会话，避免重复登录。
    // https://github.com/s1y4x1/BJTU-course-assistant/commit/aa994da1f611fef29a5b51e989c527fe9f5592e5
    let _login = session.academic_gate.write().await;
    let existing = get_uncoordinated(session, &format!("{AA}/notice/item/"), None).await?;
    let existing_url = existing.url().clone();
    let success = existing.status().is_success();
    let existing_body = existing.text().await.map_err(network_error)?;
    if success && authenticated_aa_page(&existing_url, &existing_body) {
        return Ok(());
    }
    let module_url = format!("{MIS}/module/module/10/");
    let response = get_uncoordinated(session, &module_url, Some(&format!("{MIS}/home/"))).await?;
    let base = response.url().clone();
    let success = response.status().is_success();
    let body = response.text().await.map_err(network_error)?;
    if success && authenticated_aa_page(&base, &body) {
        return Ok(());
    }
    if is_login_url(&base) || parsers::expired_page(&body) {
        return Err(AUTH_EXPIRED.into());
    }
    let action = Html::parse_document(&body)
        .select(&selector("form#redirect"))
        .next()
        .and_then(|e| e.value().attr("action"))
        .map(str::to_string)
        .ok_or("教务系统未提供登录跳转，请稍后重试")?;
    let target = base.join(&action).map_err(|_| "教务跳转地址无效")?;
    let response = get_uncoordinated(session, target.as_str(), Some(&module_url)).await?;
    let final_url = response.url().clone();
    let success = response.status().is_success();
    let body = response.text().await.map_err(network_error)?;
    if !success || !authenticated_aa_page(&final_url, &body) {
        return Err(AUTH_EXPIRED.into());
    }
    Ok(())
}
async fn fetch_grades(session: &Session) -> Result<Vec<Value>, String> {
    let mut groups = Vec::new();
    for kind in ["ln", "lr"] {
        let body = data_text(
            session,
            &format!("{AA}/score/scores/stu/view/?page=1&perpage=500&ctype={kind}"),
        )
        .await?;
        groups.push(parsers::grades(&body)?);
    }
    Ok(parsers::merge_grades(groups))
}
async fn fetch_courses(session: &Session) -> Result<Vec<Value>, String> {
    fetch_courses_with(|path| async move {
        data_text(session, &format!("{AA}/course_selection/{path}")).await
    })
    .await
}

async fn fetch_courses_with<F>(read: impl Fn(String) -> F) -> Result<Vec<Value>, String>
where
    F: std::future::Future<Output = Result<String, String>>,
{
    let teachers = match read("courseselectabsent/absent_list/".into()).await {
        Ok(body) => parsers::teachers(&body),
        Err(error) if error == AUTH_EXPIRED => return Err(error),
        Err(_) => HashMap::new(),
    };
    let current_html = read("courseselect/stuschedule/".into()).await?;
    let mut items = parsers::schedule(&current_html, false, &teachers)?;
    let selection_html = read("courseselecttask/schedule/".into()).await?;
    let selection = match parsers::schedule(&selection_html, true, &teachers) {
        Ok(items) => items,
        Err(_) if parsers::is_selection_schedule_closed(&selection_html) => {
            if let Some(next) = parsers::next_semester_schedule_xnxq(&current_html) {
                // next 仅含经过校验的学期编号和可选后缀，使用固定的教务路径。
                match read(format!("courseselect/stuschedule/?xnxq={next}")).await {
                    Ok(html) => parsers::schedule_with_layout(&html, true, false, &teachers)
                        .unwrap_or_default(),
                    Err(error) if error == AUTH_EXPIRED => return Err(error),
                    Err(_) => Vec::new(),
                }
            } else {
                Vec::new()
            }
        }
        Err(error) => return Err(error),
    };
    items.extend(selection);
    let mut colors = HashMap::new();
    for item in &mut items {
        let next = ["blue", "purple", "teal", "orange", "rose"][colors.len() % 5];
        let color = colors.entry(string(&item["name"])).or_insert(next);
        item["color"] = json!(color);
    }
    Ok(items)
}
async fn smart_json(
    session: &Session,
    path: &str,
    query: &[(&str, String)],
    session_id: Option<&str>,
) -> Result<Value, String> {
    smart_json_with_backoff(session, path, query, session_id, &[800, 1600], 400).await
}

// 只有只读 GET 使用此重试策略。上传、提交作业和发信不重放。
async fn smart_json_with_backoff(
    session: &Session,
    path: &str,
    query: &[(&str, String)],
    session_id: Option<&str>,
    unavailable_ms: &[u64],
    server_error_ms: u64,
) -> Result<Value, String> {
    let mut unavailable = unavailable_ms.iter().copied();
    let mut server_error = Some(server_error_ms);
    let (body, fresh_session_id) = loop {
        let mut request = session
            .client
            .get(format!("{SMART}/{path}"))
            .query(query)
            .header("Accept", "application/json, text/javascript, */*; q=0.01")
            .header("X-Requested-With", "XMLHttpRequest")
            .header("Referer", "http://123.121.147.7:88");
        if let Some(id) = session_id {
            let current = session
                .smart
                .lock()
                .map_err(|e| e.to_string())?
                .as_ref()
                .map(|smart| smart.id.clone())
                .unwrap_or_else(|| id.into());
            request = request.header("sessionid", current);
        }
        let response = request.send().await.map_err(network_error)?;
        let status = response.status().as_u16();
        let fresh = response
            .headers()
            .get("sessionid")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let body = smart_text(response, "utf-8").await;
        if matches!(&body, Err(error) if error == AUTH_EXPIRED) {
            return Err(AUTH_EXPIRED.into());
        }
        let delay = match status {
            429 | 502 | 503 | 504 => unavailable.next(),
            500 => server_error.take(),
            _ => None,
        };
        if let Some(ms) = delay {
            if ms > 0 {
                tokio::time::sleep(Duration::from_millis(ms)).await;
            }
            continue;
        }
        break (body?, fresh);
    };
    if let Some(id) = &fresh_session_id {
        if let Some(smart) = session.smart.lock().map_err(|e| e.to_string())?.as_mut() {
            smart.id = id.clone();
        }
    }
    let mut value = parsers::smart_response(&body)?;
    if value.get("sessionId").is_none() {
        if let Some(id) = fresh_session_id {
            value["sessionId"] = json!(id);
        }
    }
    let message = parsers::smart_error_message(&value);
    if message.contains("未登录") || message.contains("重新登录") || message.contains("不合法")
    {
        return Err(AUTH_EXPIRED.into());
    }
    Ok(value)
}
async fn ensure_smart_account(session: &Session) -> Result<(), String> {
    if !quick_login::current_user(session).await.unwrap_or(false)
        && !quick_login::restore(session).await.unwrap_or(false)
    {
        quick_login::enter_from_mis(session).await?;
    }
    Ok(())
}
// 参考来源：参考 MIS 模块 28、sessionid、学期及课程列表的请求顺序。
// https://github.com/fish2lab/bjtu-cli/blob/8a39d48d326ac195360c3564c9576d8a067aad03/Sources/bjtu/Services/SmartCurriculumService.swift
// https://github.com/HFDLYS/BJTUselfService/blob/7d94f740efa99152456f5a2e72bb0948de4a2e7a/app/src/main/java/team/bjtuss/bjtuselfservice/repository/SmartCurriculumPlatformRepository.kt
async fn prepare_smart(session: &Session) -> Result<SmartSession, String> {
    let _login = session.smart_gate.lock().await;
    *session.smart.lock().map_err(|e| e.to_string())? = None;
    ensure_smart_account(session).await?;
    let mut id = quick_login::course_session_id(session).await?;
    let semester = smart_json(
        session,
        "rp/common/teachCalendar.shtml",
        &[("method", "queryCurrentXq".into())],
        Some(&id),
    )
    .await?;
    if !string(&semester["sessionId"]).is_empty() { id = string(&semester["sessionId"]); }
    let rows = parsers::list(&semester, "result")?;
    let code = parsers::current_term(rows);
    if !rows.is_empty() && code.is_empty() {
        return Err("智慧课程学期信息不完整，已保留上次数据".into());
    }
    let courses = if code.is_empty() {
        Vec::new()
    } else {
        // https://github.com/s1y4x1/BJTU-course-assistant/commit/6290eb2255d4eb3c44b06813f454ba21ce16088e
        let mut page_size = 100usize;
        loop {
            let object = smart_json(
                session, "coursePlatform/course.shtml",
                &[("method", "getCourseList".into()), ("pagesize", page_size.to_string()),
                  ("page", "1".into()), ("xqCode", code.clone())], Some(&id),
            ).await?;
            if !string(&object["sessionId"]).is_empty() { id = string(&object["sessionId"]); }
            let rows = parsers::smart_courses(&object)?;
            let total = string(&object["total"]).parse::<usize>().unwrap_or(rows.len());
            if total > page_size { page_size = total; continue; }
            if rows.len() < total { return Err("智慧课程列表未返回完整数据，已保留上次课程".into()); }
            break rows;
        }
    };
    let smart = SmartSession {
        id,
        courses,
        term: code,
    };
    *session.smart.lock().map_err(|e| e.to_string())? = Some(smart.clone());
    Ok(smart)
}
// 参考来源：参考 getHomeWorkList 的三类 subType 及按接口总数补齐列表。
// https://github.com/s1y4x1/BJTU-course-assistant/blob/3a7748fb558667b7d2e27ce4e502e1c350b5a553/modules/ve/homework-core.js
async fn fetch_homework_type(
    session: &Session,
    smart: &SmartSession,
    course: &Value,
    kind: usize,
) -> Result<Vec<Value>, String> {
    let mut page = 1usize;
    let page_size = 100usize;
    let mut seen = std::collections::HashSet::new();
    let mut all = Vec::new();
    loop {
        let object = smart_json(
            session,
            "coursePlatform/homeWork.shtml",
            &[
                ("method", "getHomeWorkList".into()),
                ("cId", string(&course["id"])),
                ("subType", kind.to_string()),
                ("page", page.to_string()),
                ("pagesize", page_size.to_string()),
            ],
            Some(&smart.id),
        )
        .await?;
        let items = parsers::homework(&object, kind, course)?;
        let total = string(&object["total"]).parse::<usize>().ok();
        let received = items.len();
        let before = all.len();
        all.extend(
            items
                .into_iter()
                .filter(|row| seen.insert(string(&row["sourceId"]))),
        );
        if total.is_some_and(|n| all.len() >= n) || (total.is_none() && received < page_size) {
            break;
        }
        if before == all.len() {
            return Err("学校作业列表不完整，保留上次数据，请重试该课程".into());
        }
        page += 1;
    }
    Ok(all)
}
async fn homework_patches(
    session: &Session,
    smart: &SmartSession,
    courses: &[Value],
    app: &tauri::AppHandle,
    username: &str,
) -> (Vec<Value>, Vec<Value>) {
    let mut patches = Vec::new();
    let mut errors = Vec::new();
    // 全量与单科同步共用此入口，每轮仅恢复一次，只重读中断的类别。
    let mut recovery_used = false;
    let mut refreshed = None;
    for course in courses {
        for (kind, label) in ["作业", "课程设计", "实验"].iter().enumerate() {
            let course_id = string(&course["id"]);
            let name = string(&course["name"]);
            progress(app, username, &format!("正在同步 {name} · {label}"));
            let active = refreshed.as_ref().unwrap_or(smart);
            let mut result = fetch_homework_type(session, active, course, kind).await;
            if !recovery_used && matches!(&result, Err(error) if error == AUTH_EXPIRED) {
                recovery_used = true;
                result = match prepare_smart(session).await {
                    Ok(new) => {
                        fetch_homework_type(session, refreshed.insert(new), course, kind).await
                    }
                    Err(error) => Err(error),
                };
            }
            match result {
                Ok(items) => {
                    let patch =
                        json!({"courseId":course_id,"course":name,"type":label,"items":items});
                    let _ = app.emit(
                        "campus-homework-patch",
                        json!({"accountId":username,"patch":patch}),
                    );
                    patches.push(patch);
                }
                Err(message) => errors.push(
                    json!({"courseId":course_id,"course":name,"type":label,"message":message}),
                ),
            }
        }
    }
    (patches, errors)
}
#[tauri::command]
async fn sync_homework_course(
    username: String,
    course_id: String,
    app: tauri::AppHandle,
    state: tauri::State<'_, CampusState>,
) -> Result<Value, String> {
    let session = get_session(&state, &username)?;
    let smart = smart_session(&session).await?;
    let course = smart
        .courses
        .iter()
        .find(|c| string(&c["id"]) == course_id)
        .ok_or("找不到该课程，请重新同步课程列表")?
        .clone();
    let (patches, errors) = homework_patches(&session, &smart, &[course], &app, &username).await;
    save_session(&state, &username, &session)?;
    Ok(
        json!({"homeworkPatches":patches,"homeworkErrors":errors,"retriedCourseId":course_id,"failures":errors.iter().map(|e|format!("{} · {}：{}",string(&e["course"]),string(&e["type"]),string(&e["message"]))).collect::<Vec<_>>()}),
    )
}
async fn smart_session(session: &Session) -> Result<SmartSession, String> {
    let cached = session.smart.lock().map_err(|e| e.to_string())?.clone();
    match cached {
        Some(smart) => Ok(smart),
        None => prepare_smart(session).await,
    }
}
// 参考来源：参考课程资源列表与父目录请求字段；扩展为五类目录。
// https://github.com/HFDLYS/BJTUselfService/blob/7d94f740efa99152456f5a2e72bb0948de4a2e7a/app/src/main/java/team/bjtuss/bjtuselfservice/repository/SmartCurriculumPlatformRepository.kt
// https://github.com/s1y4x1/BJTU-course-assistant/blob/3a7748fb558667b7d2e27ce4e502e1c350b5a553/modules/ve/platform.js
async fn fetch_children(
    session: &Session,
    smart: &SmartSession,
    course_id: &str,
    parent_id: &str,
    doc_type: &str,
) -> Result<Vec<Value>, String> {
    let course = smart
        .courses
        .iter()
        .find(|c| string(&c["id"]) == course_id)
        .ok_or("该课程不在当前账号的课程列表中，请重新同步")?;
    let number = parsers::required(course, "course_num")?;
    let group = parsers::required(course, "fz_id")?;
    let term = parsers::required(course, "xq_code")?;
    let scope = [
        ("courseId", number.clone()), ("cId", number), ("xkhId", group),
        ("xqCode", term), ("docType", doc_type.into()),
    ];
    let mut query = scope.to_vec();
    query.extend([
        ("method", "stuQueryUploadResourceForCourseList".into()),
        ("up_id", parent_id.into()),
        ("searchName", String::new()),
    ]);
    let path = "coursePlatform/courseResource.shtml";
    let mut root = smart_json(session, path, &query, Some(&smart.id)).await?;
    let needs_links = parsers::list(&root, "resList")?.iter().any(|row| {
        string(&row["stu_download"]) == "2"
            && string(&row["res_url"]).is_empty()
            && string(&row["resUrl"]).is_empty()
    });
    if needs_links {
        let mut direct_query = scope.to_vec();
        direct_query.push(("method", "queryMyUploadResourceForCourseList".into()));
        if let Ok(direct) = smart_json(session, path, &direct_query, Some(&smart.id)).await {
            parsers::fill_course_resource_links(&mut root, &direct);
        }
    }
    let mut children = parsers::resource_children(&root, course)?;
    for item in &mut children {
        item["docType"] = json!(doc_type);
        item["term"] = json!(smart.term);
        item["id"] = json!(format!("{}-{doc_type}", string(&item["id"])));
    }
    Ok(children)
}
#[tauri::command]
async fn courseware_children(
    username: String,
    course_id: String,
    parent_id: String,
    doc_type: Option<String>,
    state: tauri::State<'_, CampusState>,
) -> Result<Vec<Value>, String> {
    let session = get_session(&state, &username)?;
    let smart = smart_session(&session).await?;
    if doc_type.is_none() {
        let course = smart
            .courses
            .iter()
            .find(|c| string(&c["id"]) == course_id)
            .ok_or("找不到该课程，请重新同步")?;
        return Ok(parsers::resource_categories(
            &course_id,
            &string(&course["name"]),
        ));
    }
    let doc_type = doc_type.unwrap();
    if !parsers::RESOURCE_TYPES
        .iter()
        .any(|(id, _)| *id == doc_type)
    {
        return Err("未知的资源分类".into());
    }
    let result = match fetch_children(&session, &smart, &course_id, &parent_id, &doc_type).await {
        Err(error) if error.contains("登录状态已失效") => {
            let smart = prepare_smart(&session).await?;
            fetch_children(&session, &smart, &course_id, &parent_id, &doc_type).await
        }
        result => result,
    };
    save_session(&state, &username, &session)?;
    result
}
fn progress(app: &tauri::AppHandle, username: &str, label: &str) {
    let _ = app.emit(
        "campus-sync-progress",
        json!({"accountId":username,"label":label}),
    );
}
#[tauri::command]
async fn sync_account(
    username: String,
    scope: Option<String>,
    app: tauri::AppHandle,
    state: tauri::State<'_, CampusState>,
) -> Result<Value, String> {
    let scope = scope.unwrap_or_else(|| "all".into());
    if ![
        "all",
        "grades",
        "schedule",
        "homework",
        "resources",
        "mail",
        "services",
    ]
    .contains(&scope.as_str())
    {
        return Err("未知的同步范围".into());
    }
    let all = scope == "all";
    let session = get_session(&state, &username)?;
    let mut result = json!({"scope":scope});
    let mut failures = Vec::new();
    if all {
        progress(&app, &username, "正在恢复校园登录状态");
        let response = get(
            &session,
            &format!("{MIS}/home/"),
            Some(&format!("{MIS}/home/")),
        )
        .await?;
        if is_login_url(response.url()) || response.url().host_str() != Some("mis.bjtu.edu.cn") {
            return Err(AUTH_EXPIRED.into());
        }
        let body = response.text().await.map_err(network_error)?;
        if parsers::expired_page(&body) {
            return Err(AUTH_EXPIRED.into());
        }

        progress(&app, &username, "正在读取个人资料与邮件状态");
        match parsers::student(&body, &username) {
            Ok(profile) => result["profile"] = profile,
            Err(e) => failures.push(format!("个人资料：{e}")),
        }
    }
    // 参考来源：MIS 状态接口的 ecard_yuer、net_fee 和 newmail_count 字段。
    // https://github.com/HFDLYS/BJTUselfService/blob/7d94f740efa99152456f5a2e72bb0948de4a2e7a/app/src/main/java/team/bjtuss/bjtuselfservice/web/MisDataManager.java
    // https://github.com/fish2lab/bjtu-cli/blob/8a39d48d326ac195360c3564c9576d8a067aad03/Sources/bjtu/Services/MISService.swift
    if all || scope == "services" {
        match data_text(&session, &format!("{MIS}/osys_ajax_wrap/"))
            .await
            .and_then(|body| {
                serde_json::from_str::<Value>(&body).map_err(|_| "学校未返回有效邮件状态".into())
            })
            .and_then(|v| Ok(v))
        {
            Ok(status) => {
                if let Ok(count) = string(&status["newmail_count"]).parse::<u32>() {
                    result["mailCount"] = json!(count);
                }
                let mut balances = json!({});
                for (field, key, label) in [
                    ("ecard_yuer", "card", "校园卡"),
                    ("net_fee", "network", "校园网"),
                ] {
                    let value = string(&status[field]);
                    if value.parse::<f64>().is_ok_and(|n| n.is_finite()) {
                        balances[key] = json!(value);
                    } else {
                        failures.push(format!("{label}余额暂不可用"));
                    }
                }
                if balances.as_object().is_some_and(|o| !o.is_empty()) {
                    result["balances"] = balances;
                }
            }
            Err(e) => failures.push(format!("邮件：{e}")),
        }
    }
    if all || scope == "grades" || scope == "schedule" {
        match ensure_aa(&session).await {
            Ok(()) => {
                if all || scope == "grades" {
                    progress(&app, &username, "正在同步学业成绩");
                    match fetch_grades(&session).await {
                        Ok(items) => result["grades"] = json!(items),
                        Err(e) => failures.push(format!("成绩：{e}")),
                    }
                }
                if all || scope == "schedule" {
                    progress(&app, &username, "正在同步课程表");
                    match fetch_courses(&session).await {
                        Ok(items) => result["courses"] = json!(items),
                        Err(e) => failures.push(format!("课表：{e}")),
                    }
                }
            }
            Err(e) => failures.push(format!("教务：{e}")),
        }
    }
    if all || scope == "homework" || scope == "resources" {
        progress(&app, &username, "正在连接智慧课程平台");
        match prepare_smart(&session).await {
            Ok(smart) => {
                if all || scope == "resources" {
                    result["resources"] = json!(parsers::resource_roots(&smart.courses));
                }
                result["term"] = json!(smart.term);
                if all || scope == "homework" {
                    let (patches, errors) =
                        homework_patches(&session, &smart, &smart.courses, &app, &username).await;
                    for error in &errors {
                        failures.push(format!(
                            "{} · {}：{}",
                            string(&error["course"]),
                            string(&error["type"]),
                            string(&error["message"])
                        ));
                    }
                    result["homeworkPatches"] = json!(patches);
                    result["homeworkErrors"] = json!(errors);
                }
                if let Ok(week) = smart_json(
                    &session,
                    "coursePlatform/course.shtml",
                    &[("method", "getTimeList".into())],
                    Some(&smart.id),
                )
                .await
                {
                    let raw = if week.get("weekCode").is_some() {
                        &week["weekCode"]
                    } else {
                        &week["week_code"]
                    };
                    if let Ok(number) = string(raw).parse::<u32>() {
                        if (1..=30).contains(&number) {
                            result["currentWeek"] = json!(number);
                        }
                    }
                }
            }
            Err(e) => failures.push(format!("智慧课程：{e}")),
        }
    }
    if (all || scope == "schedule") && result.get("currentWeek").is_none() {
        if let Ok(response) = get(
            &session,
            &format!("{AA}/classroom/timeholdresult/room_view/"),
            None,
        )
        .await
        {
            if let Some(week) = response.url().query_pairs().find_map(|(key, value)| {
                if key == "zc" {
                    value.parse::<u32>().ok()
                } else {
                    None
                }
            }) {
                if (1..=30).contains(&week) {
                    result["currentWeek"] = json!(week);
                }
            }
        }
    }
    if all || scope == "mail" {
        progress(&app, &username, "正在读取邮箱收件箱");
        match campus::inbox(&session).await {
            Ok(mail) => {
                campus::record_scope_sync(&app, &username, "mail");
                result["mailInbox"] = mail["rows"].clone();
                result["mailCount"] = mail["unread"].clone();
                result["mailTotal"] = mail["total"].clone();
            }
            Err(e) => failures.push(format!("邮箱：{e}")),
        }
    }
    save_session(&state, &username, &session)?;
    if result.as_object().is_some_and(|o| o.len() == 1) {
        return Err(failures.join("；"));
    }
    if let Err(error) = reminders::record_sync(&app, &username, &result) {
        let _ = app.emit("campus-reminder-error", error);
    }
    result["authExpired"] = json!(failures.iter().any(|e| e.contains("登录状态已失效")));
    result["failures"] = json!(failures);
    progress(&app, &username, "同步完成");
    Ok(result)
}
#[tauri::command]
async fn saved_password(
    username: String,
    state: tauri::State<'_, CampusState>,
) -> Result<Option<String>, String> {
    valid_username(&username)?;
    state.credentials.password(&username)
}
#[tauri::command]
async fn remove_account(
    username: String,
    state: tauri::State<'_, CampusState>,
) -> Result<(), String> {
    valid_username(&username)?;
    if let Ok(session) = get_session(&state, &username) {
        sso::logout(&session).await;
    }
    let path = state.directory.join(format!("{username}.cookies.json"));
    if path.exists() {
        fs::remove_file(path).map_err(|e| e.to_string())?;
    }
    state
        .sessions
        .lock()
        .map_err(|e| e.to_string())?
        .remove(&username);
    state
        .pending
        .lock()
        .map_err(|e| e.to_string())?
        .remove(&username);
    state.credentials.forget(&username)
}
#[tauri::command]
fn supports_in_app_update() -> bool {
    cfg!(desktop) && (!cfg!(target_os = "linux") || std::env::var_os("APPIMAGE").is_some())
}

fn handle_startup_notification(app: &tauri::AppHandle, args: &[String]) {
    if let Some(index) = args.iter().position(|arg| arg == "--test-notification") {
        let kind = args.get(index + 1).cloned();
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            match reminders::test_notification(app, kind).await {
                Ok(()) => eprintln!("notification test: submitted to system"),
                Err(error) => eprintln!("notification test: {error}"),
            }
        });
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let mut context = tauri::generate_context!();
    let hot_update = tauri_plugin_hot_update::install(&mut context);
    let builder = tauri::Builder::default().plugin(tauri_plugin_hot_update::init(hot_update));
    #[cfg(desktop)]
    let builder = builder
        .plugin(tauri_plugin_single_instance::init(|app, args, _| {
            tray::show_main(app);
            handle_startup_notification(app, &args);
        }))
        .on_window_event(tray::on_window_event)
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_window_state::Builder::default().with_state_flags(tauri_plugin_window_state::StateFlags::SIZE | tauri_plugin_window_state::StateFlags::POSITION | tauri_plugin_window_state::StateFlags::MAXIMIZED).build());
    #[cfg(target_os = "android")]
    let builder = builder.plugin(mobile::init()).plugin(tauri_plugin_haptics::init()).plugin(tauri_plugin_android_installer::init());
    builder
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_process::init())
        .manage(campus::Features::default())
        .manage(reminders::Reminders::default())
        .manage(devices::DeviceJobs::default())
        .manage(sso::SsoState::default())
        .manage(media::DownloadState::default())
        .manage(android_updates::UpdateDownload::default())
        .setup(|app| {
            #[cfg(desktop)]
            tauri::async_runtime::spawn_blocking(|| {
                if let Err(error) = cli_install::refresh_installed() {
                    eprintln!("终端命令更新失败：{error}");
                }
            });
            let directory = app.path().app_data_dir()?.join("sessions");
            fs::create_dir_all(&directory)?;
            media::init_history(
                &app.state::<media::DownloadState>(),
                directory.parent().unwrap().join("downloads.json"),
            );
            app.manage(CampusState {
                credentials: Arc::new(credentials::Store::load(
                    directory.parent().unwrap().join("credentials.json"),
                )),
                preferences: Arc::new(Mutex::new(settings::read(&directory))),
                directory,
                sessions: Mutex::new(HashMap::new()),
                pending: Mutex::new(HashMap::new()),
            });
            {
                let feature = app.state::<campus::Features>();
                let dir = app.path().app_data_dir()?;
                let baseline = fs::read(dir.join("mail-baselines.json"))
                    .ok()
                    .and_then(|b| serde_json::from_slice(&b).ok())
                    .unwrap_or_default();
                *feature.baselines.lock().unwrap() = baseline;
                *feature.directory.lock().unwrap() = dir;
            }
            reminders::init(
                &app.state::<reminders::Reminders>(),
                app.path().app_data_dir()?.join("reminders.json"),
            );
            #[cfg(desktop)]
            if let Err(error) = tray::init(app) {
                eprintln!("系统托盘不可用：{error}");
            }
            reminders::start_background(app.handle().clone());
            campus::start_background(app.handle().clone());
            handle_startup_notification(app.handle(), &std::env::args().collect::<Vec<_>>());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            supports_in_app_update,
            cli_install::cli_info,
            cli_install::install_cli,
            updates::update_release,
            updates::restart_application,
            android_updates::download_android_update,
            android_updates::cancel_android_update,
            reminders::test_notification,
            reminders::cache_reminder_data,
            campus::open_school_page,
            mailbox::mail_detail,
            mailbox::mail_sent,
            mailbox::mail_mark_read,
            mailbox::mail_begin_compose,
            mailbox::mail_cancel_compose,
            mailbox::mail_send,
            mailbox::mail_upload,
            classrooms::classroom_occupancy,
            campus::network_credentials,
            campus::reconnect_network,
            campus::network_status,
            devices::network_devices,
            devices::logout_network_devices,
            devices::cancel_device_job,
            campus::prime_mail_baseline,
            campus::refresh_mailbox,
            campus::environment_diagnostics,
            files::download_resource_tree,
            files::course_notices,
            files::course_notice_attachment,
            files::teaching_calendar,
            exports::export_calendar,
            exports::archive_homework,
            files::file_bytes,
            sso::begin_sso,
            sso::finish_sso,
            sso::refresh_sso_captcha,
            credentials::credential_info,
            credentials::change_credential_storage,
            settings::get_preferences,
            settings::set_preferences,
            begin_login,
            finish_login,
            sync_account,
            courseware_children,
            sync_homework_course,
            media::course_replays,
            media::replay_links,
            media::download_items,
            media::pause_download,
            media::retry_download,
            learning::homework_detail,
            learning::submit_homework,
            learning::upload_file,
            learning::check_upload_urls,
            learning::resource_space,
            learning::resource_links,
            learning::learning_status,
            learning::inline_image,
            media::cancel_download,
            media::open_download,
            media::export_download,
            media::download_history,
            media::clear_download_history,
            saved_password,
            remove_account
        ])
        .build(context)
        .expect("无法启动知行校园")
        .run(|app, event| {
            #[cfg(target_os = "macos")]
            if matches!(event, tauri::RunEvent::Reopen { .. }) {
                tray::show_main(app);
            }
            #[cfg(not(target_os = "macos"))]
            let _ = (app, event);
        });
}

#[cfg(test)]
mod tests {
    // 通过本机代理保留真实请求路径和主机名，所有响应都来自内存夹具。
    pub(super) fn http_session(
        responses: &[(u16, &str, &[u8])],
    ) -> (Session, std::sync::mpsc::Receiver<String>) {
        use std::io::{BufRead, Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let replies: Vec<_> = responses
            .iter()
            .map(|(code, headers, body)| (*code, headers.to_string(), body.to_vec()))
            .collect();
        let (sent, requests) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for (code, headers, body) in replies {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(&stream);
                let mut request = String::new();
                let mut size = 0;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                        break;
                    }
                    if let Some(length) = line.to_ascii_lowercase().strip_prefix("content-length:")
                    {
                        size = length.trim().parse().unwrap();
                    }
                    request.push_str(&line);
                }
                reader.read_exact(&mut vec![0; size]).unwrap();
                let _ = sent.send(request);
                write!(stream, "HTTP/1.1 {code} Test\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n", body.len()).unwrap();
                stream.write_all(&body).unwrap();
            }
        });
        let mut session = new_session(
            CookieStore::default(),
            "10001",
            Arc::new(Mutex::new(settings::Preferences::default())),
            Arc::new(credentials::Store::default()),
        )
        .unwrap();
        session.client = tls::campus_client_builder()
            .proxy(reqwest::Proxy::all(format!("http://{address}")).unwrap())
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap();
        *session.smart.lock().unwrap() = Some(SmartSession {
            id: "offline".into(),
            term: "2026".into(),
            courses: vec![json!({"id":"c"})],
        });
        (session, requests)
    }

    async fn academic_fixture(host: &str, statuses: &[u16]) -> Result<reqwest::Response, String> {
        let replies: Vec<_> = statuses.iter().map(|code| (*code, "", &[][..])).collect();
        let (session, requests) = http_session(&replies);
        let result = get_with_backoff(
            &session,
            &format!("http://{host}/"),
            None,
            0,
            &[0; 3],
            &[0; 5],
        )
        .await;
        let seen: Vec<_> = requests.try_iter().collect();
        assert_eq!(seen.len(), statuses.len());
        assert!(seen.iter().all(|request| request.starts_with("GET ")));
        result
    }

    #[tokio::test]
    async fn academic_get_retries_429_502_504_and_five_404s_and_classifies_403_waf() {
        let host = "aa.bjtu.edu.cn";
        let response = academic_fixture(host, &[404, 429, 404, 502, 404, 504, 404, 404, 200])
            .await
            .unwrap();
        assert!(response.status().is_success());
        for code in [429, 503] {
            assert_eq!(
                academic_fixture(host, &[code; 4]).await.unwrap_err(),
                format!("学校平台当前繁忙或触发限流（HTTP {code}），请稍后重试")
            );
        }
        assert_eq!(
            academic_fixture(host, &[403]).await.unwrap_err(),
            HTTP_BLOCKED
        );
        let (session, _) = http_session(&[(403, "", b"<input type=password>")]);
        assert_eq!(
            get_with_backoff(
                &session,
                "http://aa.bjtu.edu.cn/",
                None,
                0,
                &[0; 3],
                &[0; 5]
            )
            .await
            .unwrap_err(),
            AUTH_EXPIRED
        );
        assert_eq!(academic_retry_ms(400, Some("2")), 2000);
        assert_eq!(academic_retry_ms(1500, Some("1")), 1500);
        assert_eq!(academic_retry_ms(400, Some("12")), 10_000);
        assert_eq!(academic_retry_ms(400, Some("+7")), 400);
        assert_eq!(academic_retry_ms(400, Some("1.5")), 400);
    }

    #[tokio::test]
    async fn fetch_courses_closed_selection_falls_back_to_next_semester_and_propagates_auth_expired(
    ) {
        let grid = |name: &str| {
            let cells = "<td></td>".repeat(6);
            let rows = format!("<tr>{}</tr>", "<td></td>".repeat(8)).repeat(6);
            format!(
                "<table><tr><th>课表</th></tr><tr><td></td>\
                 <td><div>A<br><span>{name}</span></div></td>{cells}</tr>{rows}</table>"
            )
        };
        let header = "<button>2026-2027-1</button><a href='?xnxq=2026-2027-1'>当前学期</a><a href='?xnxq=2026-2027-2-X'>下学期</a>";
        let closed = "<table><tr><td>导航</td></tr></table>选课课表已关闭";
        let next = grid("下学期");
        for (link, selection, fallback, expected) in [
            (true, closed, 200, "next"),
            (false, closed, 0, "current"),
            (true, closed, 404, "current"),
            (true, closed, 401, "expired"),
            (true, closed, 200, "malformed"),
            (true, "服务异常", 0, "error"),
        ] {
            let current = format!("{}{}", if link { header } else { "" }, grid("本学期"));
            let mut replies = vec![
                (200, "", &[][..]),
                (200, "", current.as_bytes()),
                (200, "", selection.as_bytes()),
            ];
            if fallback != 0 {
                let body = if expected == "next" {
                    next.as_bytes()
                } else {
                    &[]
                };
                replies.extend(vec![
                    (fallback, "", body);
                    if fallback == 404 { 6 } else { 1 }
                ]);
            }
            let (session, requests) = http_session(&replies);
            let session = &session;
            let result = fetch_courses_with(|path| async move {
                let url = format!("http://aa.bjtu.edu.cn/course_selection/{path}");
                let response = get_with_backoff(session, &url, None, 0, &[0; 3], &[0; 5]).await?;
                data_response_text(response).await
            })
            .await;
            let seen: Vec<_> = requests.try_iter().collect();
            assert_eq!(seen.len(), replies.len());
            if fallback != 0 {
                assert!(seen[3].contains("/courseselect/stuschedule/?xnxq=2026-2027-2-X HTTP/"));
            }
            match expected {
                "expired" => assert_eq!(result.unwrap_err(), AUTH_EXPIRED),
                "error" => assert!(result.unwrap_err().contains("未能读取课表")),
                _ => {
                    let items = result.unwrap();
                    assert_eq!(items[0]["name"], "本学期");
                    assert_eq!(items[0]["selection"], false);
                    if expected == "next" {
                        assert_eq!(items[1]["name"], "下学期");
                        assert_eq!(items[1]["selection"], true);
                        assert_eq!(items[1]["color"], "purple");
                    } else {
                        assert_eq!(items.len(), 1);
                    }
                }
            }
        }
    }

    #[tokio::test]
    async fn smart_json_retries_transient_503_and_single_500_and_detects_timeout_jsp_and_gbk() {
        async fn read(replies: &[(u16, &str, &[u8])]) -> Result<Value, String> {
            let (session, requests) = http_session(replies);
            let result =
                smart_json_with_backoff(&session, "test", &[], Some("offline"), &[0; 2], 0).await;
            assert_eq!(requests.try_iter().count(), replies.len());
            result
        }
        let success = read(&[
            (503, "", b""),
            (500, "", b""),
            (429, "", b""),
            (200, "sessionid: new\r\n", br#"{"flag":true}"#),
        ])
        .await
        .unwrap();
        assert_eq!(success["sessionId"], "new");
        for (status, count) in [(500, 2), (502, 3), (504, 3)] {
            let err = read(&vec![(status, "", &[][..]); count]).await.unwrap_err();
            assert!(err.contains(&format!("HTTP {status}")));
        }
        assert_eq!(
            read(&[(403, "", b"Access Denied")]).await.unwrap_err(),
            HTTP_BLOCKED
        );
        assert_eq!(read(&[(401, "", b"")]).await.unwrap_err(), AUTH_EXPIRED);
        assert_eq!(
            read(&[(500, "", b"<input type=password>")])
                .await
                .unwrap_err(),
            AUTH_EXPIRED
        );
        for status in [200, 403, 503] {
            assert_eq!(
                read(&[(status, "", b"\xbb\xe1\xbb\xb0\xbd\xe1\xca\xf8")])
                    .await
                    .unwrap_err(),
                AUTH_EXPIRED
            );
        }
        for path in [
            "/ve/Timeout.jsp",
            "/VE/Login_2.JSP;jsessionid=a",
            "/ve/s.shtml?loginType=2",
            "/timeout.jsp",
        ] {
            assert_eq!(
                read(&[
                    (302, &format!("Location: {path}\r\n"), b""),
                    (200, "", b"{}")
                ])
                .await
                .unwrap_err(),
                AUTH_EXPIRED
            );
        }
    }

    #[tokio::test]
    async fn academic_get_has_independent_404_and_503_budgets() {
        let response =
            academic_fixture("aa.bjtu.edu.cn", &[404, 503, 404, 503, 404, 503, 404, 200])
                .await
                .unwrap();
        assert_eq!(response.status().as_u16(), 200);
        for (status, count) in [(404, 6), (503, 4)] {
            let error = academic_fixture("aa.bjtu.edu.cn", &vec![status; count])
                .await
                .unwrap_err();
            assert!(error.contains(&format!("HTTP {status}")));
        }
    }

    #[tokio::test]
    async fn academic_get_stops_at_auth_redirect_and_non_academic_errors() {
        assert_eq!(
            academic_fixture("aa.bjtu.edu.cn", &[401])
                .await
                .unwrap_err(),
            AUTH_EXPIRED
        );
        assert_eq!(
            academic_fixture("aa.bjtu.edu.cn", &[302])
                .await
                .unwrap()
                .status()
                .as_u16(),
            302
        );
        for (host, status) in [
            ("aa.bjtu.edu.cn", 403),
            ("aa.bjtu.edu.cn", 500),
            ("mis.bjtu.edu.cn", 404),
            ("mis.bjtu.edu.cn", 503),
        ] {
            let error = academic_fixture(host, &[status]).await.unwrap_err();
            assert!(error.contains(&format!("HTTP {status}")));
        }
    }

    #[tokio::test]
    async fn academic_requests_wait_for_authentication_then_continue() {
        use std::{
            future::Future,
            io::{Read, Write},
            task::Poll,
        };
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let mut session = new_session(
            CookieStore::default(),
            "10001",
            Arc::new(Mutex::new(settings::Preferences::default())),
            Arc::new(credentials::Store::default()),
        )
        .unwrap();
        session.client = Client::builder()
            .proxy(reqwest::Proxy::all(format!("http://{address}")).unwrap())
            .build()
            .unwrap();
        let authentication = session.academic_gate.write().await;
        let request = get(&session, "http://aa.bjtu.edu.cn/notice/item/", None);
        tokio::pin!(request);
        let waiting = std::future::poll_fn(|cx| {
            Poll::Ready(matches!(request.as_mut().poll(cx), Poll::Pending))
        })
        .await;
        assert!(waiting);
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        listener.set_nonblocking(false).unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut bytes = [0; 2048];
            stream.read(&mut bytes).unwrap();
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nOK")
                .unwrap();
        });
        drop(authentication);
        assert_eq!(request.await.unwrap().text().await.unwrap(), "OK");
        server.join().unwrap();
    }
    #[test]
    fn authenticated_aa_page_accepts_non_login_aa_landing() {
        assert!(authenticated_aa_page(
            &Url::parse("https://aa.bjtu.edu.cn/").unwrap(),
            "教务首页"
        ));
        for path in ["LOGIN", "TimeOut.jsp", "server/Error"] {
            assert!(!authenticated_aa_page(
                &Url::parse(&format!("https://aa.bjtu.edu.cn/{path}")).unwrap(),
                ""
            ));
        }
        assert!(authenticated_aa_page(
            &Url::parse("https://aa.bjtu.edu.cn/notice/item/?page=1").unwrap(),
            "<h1>教务通知</h1>"
        ));
        assert!(!authenticated_aa_page(
            &Url::parse("https://aa.bjtu.edu.cn/login/").unwrap(),
            "<h1>登录</h1>"
        ));
        assert!(!authenticated_aa_page(
            &Url::parse("https://aa.bjtu.edu.cn/notice/item/").unwrap(),
            "<input type='password'>"
        ));
        assert!(!authenticated_aa_page(
            &Url::parse("https://mis.bjtu.edu.cn/home/").unwrap(),
            "<h1>MIS</h1>"
        ));
    }

    use super::*;
    #[test]
    fn session_cookies_survive_restart_and_accounts_stay_separate() {
        let directory =
            std::env::temp_dir().join(format!("zhixing-session-test-{}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        let state = CampusState {
            directory: directory.clone(),
            credentials: Arc::new(credentials::Store::default()),
            preferences: Arc::new(Mutex::new(settings::Preferences::default())),
            sessions: Mutex::new(HashMap::new()),
            pending: Mutex::new(HashMap::new()),
        };
        let session = new_session(
            CookieStore::default(),
            "10001",
            Arc::new(Mutex::new(settings::Preferences::default())),
            Arc::new(credentials::Store::default()),
        )
        .unwrap();
        let url = Url::parse("https://mis.bjtu.edu.cn/").unwrap();
        session
            .cookies
            .lock()
            .unwrap()
            .parse("sessionid=student-one; Path=/; Secure", &url)
            .unwrap();
        save_session(&state, "10001", &session).unwrap();
        let restored = get_session(&state, "10001").unwrap();
        assert_eq!(
            restored
                .cookies
                .lock()
                .unwrap()
                .get_request_values(&url)
                .collect::<Vec<_>>(),
            vec![("sessionid", "student-one")]
        );
        assert!(get_session(&state, "10002").is_err());
        fs::remove_dir_all(directory).unwrap();
    }
    #[test]
    fn student_identity_is_distinct_from_student_number() {
        let html = r#"<div class="name_right"><h3><a>测试同学，欢迎您</a></h3><div class="nr_con"><span>身份：本科生</span><span>部门：计算机学院</span></div></div>"#;
        let profile = parsers::student(html, "10001").unwrap();
        assert_eq!(profile["studentId"], "10001");
        assert_eq!(profile["identity"], "本科生");
    }
    #[tokio::test]
    #[ignore = "访问学校公开认证页，不提交账号密码"]
    async fn live_school_login_challenge() {
        let (_, image) = challenge(
            new_session(
                CookieStore::default(),
                "10001",
                Arc::new(Mutex::new(settings::Preferences::default())),
                Arc::new(credentials::Store::default()),
            )
            .unwrap(),
        )
        .await
        .unwrap();
        assert!(image.starts_with(b"\x89PNG") || image.starts_with(b"\xff\xd8"));
        println!("CAS 登录表单与验证码获取成功：{} bytes", image.len());
    }
}
