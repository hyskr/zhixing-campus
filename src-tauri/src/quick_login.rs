use super::*;
pub async fn current_user(session: &Session) -> Result<bool, String> {
    let id = course_session_id(session).await?;
    let response = session.client
        .get(format!("{SMART}/coursePlatform/coursePlatform.shtml?method=getUserInfo"))
        .header("sessionid", id)
        .header("Accept", "application/json, text/javascript, */*; q=0.01")
        .header("X-Requested-With", "XMLHttpRequest")
        .header("Referer", "http://123.121.147.7:88/ve/")
        .timeout(Duration::from_secs(30))
        .send()
        .await
        .map_err(network_error)?;
    #[cfg(test)]
    if std::env::var("CAMPUS_PROBE_MODULE").as_deref() == Ok("learning") {
        eprintln!(
            "VE user response status={} path={}",
            response.status(),
            response.url().path()
        );
    }
    let body = smart_text(response, "utf-8").await?;
    let Ok(root) = parsers::smart_response(&body) else {
        return Ok(false);
    };
    let info = &root["result"];
    let login = string(&info["loginName"]);
    let identity = if login.trim().is_empty() { string(&info["userId"]) } else { login };
    let matches = identity.trim() == session.username;
    #[cfg(test)]
    if std::env::var("CAMPUS_PROBE_MODULE").as_deref() == Ok("learning") {
        eprintln!(
            "VE identity match={matches} keys={:?}",
            root.as_object().map(|v| v.keys().collect::<Vec<_>>())
        );
    }
    Ok(matches)
}
// 参考来源：参考 quickUsername 恢复及失效处理；仅保存当前账号经 MIS 跳转取得的值。
// https://github.com/s1y4x1/BJTU-course-assistant/blob/3a7748fb558667b7d2e27ce4e502e1c350b5a553/modules/ve/login-service.js
// https://github.com/s1y4x1/BJTU-course-assistant/blob/3a7748fb558667b7d2e27ce4e502e1c350b5a553/modules/ve/login-utils.js
pub async fn restore(session: &Session) -> Result<bool, String> {
    restore_with(session, async |token| verify_token(session, token).await).await
}

pub(super) async fn restore_with(
    session: &Session,
    verify: impl AsyncFnOnce(&str) -> Result<bool, String>,
) -> Result<bool, String> {
    if !session
        .preferences
        .lock()
        .map_err(|e| e.to_string())?
        .quick_login
    {
        return Ok(false);
    }
    let cached = session.quick.lock().map_err(|e| e.to_string())?.clone();
    let token = match cached {
        Some(token) => token,
        None => match session.credentials.quick(&session.username)? {
            Some(token) => token,
            None => return Ok(false),
        },
    };
    let valid = verify(&token).await?;
    *session.quick.lock().map_err(|e| e.to_string())? = valid.then_some(token);
    if !valid {
        session.credentials.invalidate_quick(&session.username);
    }
    Ok(valid)
}

async fn verify_token(session: &Session, token: &str) -> Result<bool, String> {
    session
        .client
        .get("http://123.121.147.7:88/ve/s.shtml")
        .query(&[
            ("loginType", "2"),
            ("login", "main_2"),
            ("username", token),
        ])
        .send()
        .await
        .map_err(network_error)?
        .error_for_status()
        .map_err(network_error)?;
    current_user(session).await
}
// 主入口失败后经本科教学平台连接智慧课程；登录过期直接交由 SSO 续期。
// https://github.com/JasonZhang1225/BJTUselfService-KMP-Refreshed/blob/4046df747c51436aeb3432ef21f7e449736d660d/multiplatform/shared/src/commonMain/kotlin/team/bjtuss/bjtuselfservice/shared/data/homework/SmartPlatformHandshake.kt
#[cfg(test)]
const PORTAL_HOME: &str = "https://bksy.bjtu.edu.cn/login_introduce_t.html";
const PORTAL_BRIDGE: &str =
    "https://bksycenter.bjtu.edu.cn/NoMasterJumpPage.aspx?URL=jwcZhjx&FPC=page:jwcZhjx";
pub(super) fn is_portal_login_url(url: &Url) -> bool {
    url.scheme() == "https"
        && url.host_str() == Some("bksycenter.bjtu.edu.cn")
        && url.port_or_known_default() == Some(443)
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
        && url.path().eq_ignore_ascii_case("/CommonLogin.aspx")
}

// 握手会经过 OAuth 授权和 /ve/s.shtml 登录入口，业务请求才将它们视为过期。
fn requires_login(url: &Url) -> bool {
    is_smart_login_url(url)
        && !smart_login_path(url).eq_ignore_ascii_case("/ve/s.shtml")
        && !(url.host_str() == Some("sso.bjtu.edu.cn")
            && url.path().trim_end_matches('/') == "/o/authorize")
}
fn entry_target(target: Url) -> Result<Option<Url>, String> {
    if requires_login(&target) {
        return Err(AUTH_EXPIRED.into());
    }
    if target
        .path()
        .split('/')
        .nth(1)
        .is_some_and(|part| part.eq_ignore_ascii_case("CommonLogin.aspx"))
    {
        return Err("本科教学平台登录跳转地址无效".into());
    }
    Ok(Some(target))
}

fn next_url(
    url: &Url,
    location: Option<&str>,
    body: &str,
    portal: bool,
) -> Result<Option<Url>, String> {
    if let Some(location) = location {
        let mut target = url.join(location).map_err(|_| "学校登录跳转地址无效")?;
        if target.host_str() == Some("bksycenter.bjtu.edu.cn")
            && target.path() == "/oauth2.ashx"
            && target.scheme() == "http"
        {
            let _ = target.set_scheme("https");
        }
        #[cfg(test)]
        if std::env::var("CAMPUS_PROBE_MODULE").as_deref() == Ok("learning") {
            eprintln!(
                "VE redirect host={} path={} login={}",
                target.host_str().unwrap_or(""),
                target.path(),
                requires_login(&target)
            );
        }
        return entry_target(target);
    }
    if url.host_str() == Some("123.121.147.7") && url.path() == "/ve/back/coursePlatform/coursePlatform.shtml" {
        // 已到课程首页，页面中的退出按钮也含 location.href。
        return Ok(None);
    }
    if parsers::expired_page(body) {
        return Err(AUTH_EXPIRED.into());
    }
    if portal
        && url.scheme() == "https"
        && url.host_str() == Some("bksy.bjtu.edu.cn")
        && url.path() == "/login_introduce_t.html"
    {
        return Ok(Some(Url::parse(PORTAL_BRIDGE).unwrap()));
    }
    if url.host_str() == Some("123.121.147.7") && url.path() == "/ve/back/core/main/qx_kl.jsp" {
        return Ok(Some(
            url.join("index.shtml?method=index&type=qxkt").unwrap(),
        ));
    }
    let doc = Html::parse_document(body);
    if let Some(action) = doc
        .select(&selector("form#redirect"))
        .next()
        .and_then(|e| e.value().attr("action"))
    {
        let target = url.join(action).map_err(|_| "智慧课程跳转地址无效")?;
        return entry_target(target);
    }
    if url.host_str() == Some("123.121.147.7") && matches!(url.path(), "/ve/s.shtml" | "/ve/back/core/main/index.shtml") {
        return script_redirect(url, body);
    }
    Ok(None)
}
fn script_redirect(url: &Url, body: &str) -> Result<Option<Url>, String> {
    let source = regex::Regex::new(r"(?s)<!--.*?-->").unwrap().replace_all(body, "");
    let redirect = regex::Regex::new(r#"(?i)(?:location(?:\.href)?\s*=\s*|location\.(?:replace|assign)\s*\(\s*)["']([^"']+)["']"#).unwrap();
    let Some(captures) = redirect.captures(&source) else { return Ok(None) };
    let target = url.join(&captures[1].replace("&amp;", "&")).map_err(|_| "智慧课程跳转地址无效")?;
    if requires_login(&target) {
        return Err(AUTH_EXPIRED.into());
    }
    if target.origin() != url.origin() || !target.path().starts_with("/ve/") {
        return Err("智慧课程首页跳转地址不属于课程平台".into());
    }
    Ok(Some(target))
}

// 首页导航 sessionId 与课程 API 请求头不同，读取 getCourseList 中实际使用的值。
// https://github.com/s1y4x1/BJTU-course-assistant/commit/c952ff339f8d852dd90b2d145c2f7a5e2542c651
pub async fn course_session_id(session: &Session) -> Result<String, String> {
    let mut url = Url::parse(&format!("{SMART}/core/main/index.shtml?method=index&type=qxkt")).unwrap();
    let header = regex::Regex::new(r#"(?i)setRequestHeader\s*\(\s*["']sessionId["']\s*,\s*["']([^"']+)["']\s*\)"#).unwrap();
    let comments = regex::Regex::new(r"(?s)<!--.*?-->").unwrap();
    let function = regex::Regex::new(r"function\s+getCourseList\s*\(").unwrap();
    for _ in 0..15 {
        let response = session
            .client
            .get(url.clone())
            .send()
            .await
            .map_err(network_error)?;
        let destination = response.url().clone();
        let body = smart_text(response, "utf-8").await?;
        let source = comments.replace_all(&body, "");
        if let Some(start) = function.find(&source) {
            if let Some(value) = header.captures(&source[start.start()..]) {
                return Ok(value[1].to_string());
            }
        }
        let Some(next) = next_url(&destination, None, &body, false)? else {
            break;
        };
        if is_smart_login_url(&next) {
            return Err(AUTH_EXPIRED.into());
        }
        if next == destination {
            break;
        }
        url = next;
    }
    Err("智慧课程首页未返回课程接口会话，请重新登录后重试".into())
}

async fn follow_entry(
    client: &Client,
    start: &str,
    portal: bool,
) -> Result<Option<String>, String> {
    let mut url = Url::parse(start).map_err(|_| "智慧课程入口地址无效")?;
    let mut referer = format!("{MIS}/home/");
    let mut candidate = None;
    for _ in 0..15 {
        if url.host_str() == Some("123.121.147.7") && url.path() == "/ve/s.shtml" {
            let fields: HashMap<_, _> = url.query_pairs().into_owned().collect();
            if fields.get("loginType").map(String::as_str) == Some("2") {
                candidate = fields.get("username").cloned();
            }
        }
        let response = client
            .get(url.clone())
            .header("Referer", &referer)
            .send()
            .await
            .map_err(network_error)?;
        #[cfg(test)]
        if std::env::var("CAMPUS_PROBE_MODULE").as_deref() == Ok("learning") {
            eprintln!(
                "VE entry status={} host={} path={}",
                response.status(),
                url.host_str().unwrap_or(""),
                url.path()
            );
        }
        if requires_login(response.url()) {
            return Err(AUTH_EXPIRED.into());
        }
        let location = if response.status().is_redirection() {
            Some(
                response
                    .headers()
                    .get("location")
                    .and_then(|v| v.to_str().ok())
                    .ok_or("学校登录跳转缺少地址")?
                    .to_string(),
            )
        } else {
            None
        };
        let body = if location.is_none() {
            response
                .error_for_status()
                .map_err(network_error)?
                .text()
                .await
                .map_err(network_error)?
        } else {
            String::new()
        };
        if let Some(next) = next_url(&url, location.as_deref(), &body, portal)? {
            url.set_query(None);
            url.set_fragment(None);
            referer = url.to_string();
            url = next;
            continue;
        }
        return Ok(candidate);
    }
    Err("学校登录跳转次数过多，请稍后重试".into())
}
pub async fn enter_from_mis(session: &Session) -> Result<(), String> {
    let client = tls::campus_client_builder()
        .cookie_provider(session.cookies.clone())
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(35))
        .user_agent(USER_AGENT)
        .build()
        .map_err(network_error)?;
    let primary = follow_entry(&client, &format!("{MIS}/module/module/28/"), false).await;
    let token = match primary {
        Err(error) if error.contains(AUTH_EXPIRED) => return Err(error),
        Ok(token) if current_user(session).await.unwrap_or(false) => token,
        _ => {
            let token = follow_entry(&client, &format!("{MIS}/module/module/104/"), true).await?;
            if !current_user(session).await? {
                return Err("备用入口未能建立当前账号的智慧课程会话，请重试".into());
            }
            token
        }
    };
    if let Some(token) = token {
        session.credentials.put_quick(&session.username, &token)?;
        *session.quick.lock().map_err(|e| e.to_string())? = Some(token);
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn portal_common_login_redirect_expires_session_strictly() {
        let base = Url::parse(PORTAL_BRIDGE).unwrap();
        for location in [
            "https://bksycenter.bjtu.edu.cn/CommonLogin.aspx",
            "/CommonLogin.aspx?returnUrl=x",
            "/commonlogin.ASPX",
            "/ve/Timeout.jsp;jsessionid=expired",
            "/ve/Login_2.jsp",
        ] {
            assert_eq!(
                next_url(&base, Some(location), "", true).unwrap_err(),
                AUTH_EXPIRED
            );
        }
        for location in [
            "http://bksycenter.bjtu.edu.cn/CommonLogin.aspx",
            "https://bksycenter.bjtu.edu.cn:444/CommonLogin.aspx",
            "https://bksycenter.bjtu.edu.cn.evil.test/CommonLogin.aspx",
            "https://attacker@bksycenter.bjtu.edu.cn/CommonLogin.aspx",
            "https://a:b@bksycenter.bjtu.edu.cn/CommonLogin.aspx",
            "/CommonLogin.aspx/other",
            "/CommonLogin.aspx#fragment",
        ] {
            assert!(!requires_login(&base.join(location).unwrap()), "{location}");
            assert_ne!(
                next_url(&base, Some(location), "", true).unwrap_err(),
                AUTH_EXPIRED
            );
        }
        let entry = "http://123.121.147.7:88/ve/s.shtml?loginType=2&username=example";
        assert!(is_smart_login_url(&Url::parse(entry).unwrap()));
        assert!(!requires_login(&Url::parse(entry).unwrap()));
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream.read(&mut [0; 2048]).unwrap();
            stream.write_all(b"HTTP/1.1 302 Found\r\nLocation: https://bksycenter.bjtu.edu.cn/CommonLogin.aspx\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
        });
        let client = Client::builder()
            .proxy(reqwest::Proxy::all(format!("http://{address}")).unwrap())
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        assert_eq!(
            follow_entry(&client, entry, true).await.unwrap_err(),
            AUTH_EXPIRED
        );
        server.join().unwrap();
    }

    #[test]
    fn course_home_is_terminal_even_with_a_logout_handler() {
        let page = Url::parse("http://123.121.147.7:88/ve/back/coursePlatform/coursePlatform.shtml?method=toCoursePlatformIndex").unwrap();
        let body = r#"<button onclick="location.href='/ve/Exit_2.jsp'">退出</button>"#;
        assert!(next_url(&page, None, body, false).unwrap().is_none());
    }

    #[tokio::test]
    async fn portal_home_with_query_continues_to_bridge_and_strips_referer_query() {
        let home = Url::parse(&format!("{PORTAL_HOME}?from=sso")).unwrap();
        assert_eq!(
            next_url(&home, None, "", true).unwrap().unwrap().as_str(),
            PORTAL_BRIDGE
        );
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let worker = std::thread::spawn(move || {
            let mut paths = Vec::new();
            for stage in 0..3 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut bytes = [0; 4096];
                let size = stream.read(&mut bytes).unwrap();
                let request = String::from_utf8_lossy(&bytes[..size]);
                if stage > 0 {
                    let path = if stage == 1 { "module" } else { "bridge" };
                    let expected = format!("Referer: http://{address}/{path}");
                    assert!(request
                        .lines()
                        .any(|line| line.eq_ignore_ascii_case(&expected)));
                }
                paths.push(request.lines().next().unwrap().to_string());
                let response=match stage{
                    0=>{let body="<form id='redirect' action='/bridge?new=2'></form>";format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len())},
                    1=>"HTTP/1.1 302 Found\r\nLocation: /landed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
                    _=>"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nOK".into()
                };
                stream.write_all(response.as_bytes()).unwrap();
            }
            paths
        });
        let client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        assert!(follow_entry(
            &client,
            &format!("http://{address}/module?old=1#ticket"),
            true
        )
        .await
        .unwrap()
        .is_none());
        let paths = worker.join().unwrap();
        assert_eq!(
            paths,
            vec![
                "GET /module?old=1 HTTP/1.1",
                "GET /bridge?new=2 HTTP/1.1",
                "GET /landed HTTP/1.1"
            ]
        );
    }
    #[test]
    fn portal_bridge_and_script_landing_follow_known_routes() {
        let home = Url::parse(PORTAL_HOME).unwrap();
        assert_eq!(
            next_url(&home, None, "", true).unwrap().unwrap().as_str(),
            PORTAL_BRIDGE
        );
        let oauth = next_url(
            &home,
            Some("http://bksycenter.bjtu.edu.cn/oauth2.ashx?code=test"),
            "",
            true,
        )
        .unwrap()
        .unwrap();
        assert_eq!(oauth.scheme(), "https");
        let landing = Url::parse("http://123.121.147.7:88/ve/back/core/main/qx_kl.jsp").unwrap();
        assert_eq!(
            next_url(&landing, None, "", true)
                .unwrap()
                .unwrap()
                .as_str(),
            "http://123.121.147.7:88/ve/back/core/main/index.shtml?method=index&type=qxkt"
        );
    }
    #[test]
    fn relative_redirect_replaces_old_query_and_authorization_continues() {
        let url = Url::parse("https://mis.bjtu.edu.cn/module/module/28/?old=1").unwrap();
        assert_eq!(
            next_url(
                &url,
                None,
                r#"<form id="redirect" action="/bridge?new=2"></form>"#,
                false
            )
            .unwrap()
            .unwrap()
            .as_str(),
            "https://mis.bjtu.edu.cn/bridge?new=2"
        );
        let authorize = next_url(
            &url,
            Some("https://sso.bjtu.edu.cn/o/authorize/?state=1"),
            "",
            true,
        )
        .unwrap()
        .unwrap();
        assert!(!requires_login(&authorize));
        assert_eq!(authorize.query(), Some("state=1"));
        let callback = next_url(
            &authorize,
            Some("http://123.121.147.7/oauth/token/callBack?code=test"),
            "",
            false,
        )
        .unwrap()
        .unwrap();
        assert_eq!(callback.path(), "/oauth/token/callBack");
        for login in [
            "https://sso.bjtu.edu.cn/sso/login",
            "https://cas.bjtu.edu.cn/auth/login",
        ] {
            assert_eq!(
                next_url(&url, Some(login), "", true).unwrap_err(),
                AUTH_EXPIRED
            );
        }
        assert_eq!(
            next_url(
                &authorize,
                None,
                "<input type='password' name='password'>",
                false
            )
            .unwrap_err(),
            AUTH_EXPIRED
        );
    }
}
