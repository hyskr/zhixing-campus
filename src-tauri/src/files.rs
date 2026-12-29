use super::*;
#[tauri::command]
// 参考来源：参考课程资源树和批量下载功能；目录遍历与路径保留由本项目实现。
// https://github.com/HFDLYS/BJTUselfService/blob/7d94f740efa99152456f5a2e72bb0948de4a2e7a/app/src/main/java/team/bjtuss/bjtuselfservice/screen/CoursewareScreen.kt
// https://github.com/HFDLYS/BJTUselfService/blob/7d94f740efa99152456f5a2e72bb0948de4a2e7a/app/src/main/java/team/bjtuss/bjtuselfservice/utils/DownloadUtil.kt
pub async fn download_resource_tree(
    username: String,
    course_id: String,
    parent_id: String,
    doc_type: Option<String>,
    folder_name: String,
    relative_path: Option<Vec<String>>,
    app: tauri::AppHandle,
    state: tauri::State<'_, CampusState>,
) -> Result<bool, String> {
    let session = get_session(&state, &username)?;
    let smart = smart_session(&session).await?;
    let course = smart
        .courses
        .iter()
        .find(|c| string(&c["id"]) == course_id)
        .ok_or("找不到该课程")?;
    let course_name = string(&course["name"]);
    let mut stack = Vec::new();
    if let Some(doc) = doc_type {
        stack.push((
            parent_id,
            doc,
            relative_path
                .filter(|path| !path.is_empty())
                .unwrap_or_else(|| vec![course_name.clone(), folder_name]),
        ));
    } else {
        for (id, name) in parsers::RESOURCE_TYPES {
            stack.push((
                "0".into(),
                id.into(),
                vec![course_name.clone(), name.into()],
            ));
        }
    }
    let mut items = vec![];
    while let Some((parent, doc, path)) = stack.pop() {
        progress(
            &app,
            &username,
            &format!("正在读取资料目录 · {}", path.join(" / ")),
        );
        let children = fetch_children(&session, &smart, &course_id, &parent, &doc).await?;
        for node in children {
            if node["kind"] == "folder" {
                let mut path = path.clone();
                path.push(string(&node["name"]));
                stack.push((string(&node["sourceId"]), doc.clone(), path));
            } else {
                items.push(json!({"id":format!("tree-{}-{}",std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos(),items.len()),"name":node["name"],"courseId":course_id,"rpId":node["rpId"],"url":node.get("url"),"downloadAllowed":node.get("downloadAllowed"),"relativePath":path,"kind":"resource"}));
            }
        }
    }
    if items.is_empty() {
        return Err("此目录暂无可下载文件".into());
    }
    media::download_items(
        username,
        serde_json::from_value(json!(items)).map_err(|e| e.to_string())?,
        app,
        state,
    )
    .await
}
// 学生课程空间内的通知，按接口给出的 total 取全。
// https://github.com/s1y4x1/BJTU-course-assistant/commit/2fb99b0ccb9b6fe2a7391204839f2b0bff77612a
#[tauri::command]
pub async fn course_notices(
    username: String,
    course_id: String,
    state: tauri::State<'_, CampusState>,
) -> Result<Vec<Value>, String> {
    let session = get_session(&state, &username)?;
    let smart = smart_session(&session).await?;
    let result = match notice_data(&session, &smart, &course_id).await {
        Err(error) if error == AUTH_EXPIRED => {
            let fresh = prepare_smart(&session).await?;
            notice_data(&session, &fresh, &course_id).await?
        }
        result => result?,
    };
    save_session(&state, &username, &session)?;
    Ok(result)
}

async fn notice_data(
    session: &Session,
    smart: &SmartSession,
    course_id: &str,
) -> Result<Vec<Value>, String> {
    if !smart.courses.iter().any(|c| string(&c["id"]) == course_id) {
        return Err("该课程不在当前账号的课程列表中，请同步课程列表".into());
    }
    let mut requested_size = None::<usize>;
    loop {
        let root = notice_page(session, smart, course_id, requested_size).await?;
        let error = parsers::smart_error_message(&root);
        if error.contains("未登录") || error.contains("重新登录") || error.contains("不合法")
        {
            return Err(AUTH_EXPIRED.into());
        }
        // 无通知时可能返回非零 STATUS 和空字符串 result。
        if root["result"].as_str() == Some("") {
            return Ok(Vec::new());
        }
        let total = string(&root["total"]).parse::<usize>().unwrap_or(0);
        let rows = parsers::list(&root, "result")?;
        if rows.len() < total {
            if requested_size.is_none() {
                requested_size = Some(total);
                continue;
            }
            return Err("课程通知列表不完整，请刷新重试".into());
        }
        return Ok(rows
            .iter()
            .map(|row| {
                json!({
                    "id": string(&row["id"]),
                    "title": string(&row["name"]),
                    "author": string(&row["user_name"]),
                    "date": string(&row["createDate"]),
                    "content": string(&row["content"]),
                })
            })
            .collect());
    }
}

pub(super) const NOTICE_DOWNLOAD: &str = "http://123.121.147.7:88/ve/download.shtml";

fn notice_filename(disposition: &str) -> String {
    static PARAM: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r#"(?i)(?:^|;)\s*(filename\*?)\s*=\s*(?:"([^"]*)"|([^;]*))"#).unwrap()
    });
    let mut name = None;
    for param in PARAM.captures_iter(disposition) {
        let extended = param[1].ends_with('*');
        let raw = param
            .get(2)
            .or_else(|| param.get(3))
            .unwrap()
            .as_str()
            .trim();
        let raw = if extended {
            raw.splitn(3, '\'')
                .nth(2)
                .unwrap_or(raw)
                .replace('+', "%2B")
        } else {
            raw.to_owned()
        };
        let mut url = Url::parse(NOTICE_DOWNLOAD).unwrap();
        // 将整个文件名作为单个字段解码，保留名称中的 & 和 =。
        url.set_query(Some(&raw.replace('&', "%26").replace('=', "%3D")));
        let Some((decoded, _)) = url.query_pairs().next() else {
            continue;
        };
        let decoded = decoded.trim();
        if !decoded.is_empty() {
            if extended {
                return decoded.to_owned();
            }
            name = Some(decoded.to_owned());
        }
    }
    name.unwrap_or_else(|| "通知附件".into())
}

pub(super) async fn notice_login(response: &mut reqwest::Response) -> Result<bool, String> {
    if response.status().as_u16() == 401 || is_smart_login_url(response.url()) {
        return Ok(true);
    }
    if response.status().is_redirection() {
        return Ok(response
            .headers()
            .get("location")
            .and_then(|location| response.url().join(location.to_str().ok()?).ok())
            .is_some_and(|url| {
                // 保留附件接口的旧登录路由，CommonLogin.aspx 必须通过门户地址校验。
                let path = url.path().to_ascii_lowercase();
                is_smart_login_url(&url)
                    || (path.contains("login") && !path.contains("commonlogin.aspx"))
            }));
    }
    // 附件保持流式下载，只读取被识别为非附件的错误页。
    if is_notice_file(response) {
        return Ok(false);
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(network_error)? {
        body.extend_from_slice(&chunk);
    }
    Ok(parsers::expired_bytes(&body))
}

pub(super) fn is_notice_file(response: &reqwest::Response) -> bool {
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_ascii_lowercase();
    response.status().is_success()
        && response.content_length() != Some(0)
        && (response.headers().contains_key("content-disposition")
            || !content_type.contains("html") && !content_type.contains("json"))
}

// https://github.com/s1y4x1/BJTU-course-assistant/commit/8f3ca65a
async fn probe_notice(
    client: &Client,
    endpoint: &str,
    notice_id: &str,
) -> Result<Option<Value>, String> {
    for key in ["fileId", "id"] {
        let mut response = client
            .get(endpoint)
            .query(&[("p", "courseNotice"), (key, notice_id)])
            .header("Referer", "http://123.121.147.7:88/ve/")
            .send()
            .await
            .map_err(network_error)?;
        if notice_login(&mut response).await? {
            return Err(AUTH_EXPIRED.into());
        }
        if response.status().is_redirection() || response.status().as_u16() == 404 {
            continue;
        }
        response = response.error_for_status().map_err(network_error)?;
        if !is_notice_file(&response) {
            continue;
        }
        let name = notice_filename(
            response
                .headers()
                .get("content-disposition")
                .and_then(|v| std::str::from_utf8(v.as_bytes()).ok())
                .unwrap_or_default(),
        );
        if response
            .chunk()
            .await
            .map_err(network_error)?
            .is_some_and(|data| !data.is_empty())
        {
            return Ok(Some(json!({"url":response.url().as_str(), "name":name})));
        }
    }
    Ok(None)
}

#[tauri::command]
pub async fn course_notice_attachment(
    username: String,
    course_id: String,
    notice_id: String,
    state: tauri::State<'_, CampusState>,
) -> Result<Option<Value>, String> {
    let notice_id = notice_id.trim();
    if notice_id.is_empty() {
        return Err("通知编号不能为空".into());
    }
    let session = get_session(&state, &username)?;
    let smart = smart_session(&session).await?;
    if !smart.courses.iter().any(|c| string(&c["id"]) == course_id) {
        return Err("该课程不在当前账号的课程列表中，请同步课程列表".into());
    }
    probe_notice(&session.notice_client, NOTICE_DOWNLOAD, notice_id).await
}

async fn notice_page(
    session: &Session,
    smart: &SmartSession,
    course_id: &str,
    requested_size: Option<usize>,
) -> Result<Value, String> {
    let mut form = vec![("cIds", course_id.to_owned())];
    if let Some(size) = requested_size {
        form.push(("pageSize", size.to_string()));
    }
    let response = session
        .client
        .post(format!(
            "{SMART}/course/courseInfo.shtml?method=queryAnnounceForCourseList"
        ))
        .header("sessionid", &smart.id)
        .header("X-Requested-With", "XMLHttpRequest")
        .form(&form)
        .send()
        .await
        .map_err(network_error)?;
    let raw = smart_text(response, "utf-8").await?;
    parsers::smart_response(&raw)
}

#[tauri::command]
// 参考来源：参考课程上下文、iframe#pdfIframe 和静态 PDF 地址解析。
// https://github.com/fish2lab/bjtu-cli/blob/8a39d48d326ac195360c3564c9576d8a067aad03/Sources/bjtu/Services/SmartCurriculumService.swift
// https://github.com/HFDLYS/BJTUselfService/blob/7d94f740efa99152456f5a2e72bb0948de4a2e7a/app/src/main/java/team/bjtuss/bjtuselfservice/repository/SmartCurriculumPlatformRepository.kt
pub async fn teaching_calendar(
    username: String,
    course_id: String,
    state: tauri::State<'_, CampusState>,
) -> Result<Value, String> {
    let session = get_session(&state, &username)?;
    let smart = smart_session(&session).await?;
    let result = calendar_data(&session, &smart, &course_id).await?;
    save_session(&state, &username, &session)?;
    Ok(result)
}
pub(super) async fn calendar_data(
    session: &Session,
    smart: &SmartSession,
    course_id: &str,
) -> Result<Value, String> {
    let course = smart
        .courses
        .iter()
        .find(|c| string(&c["id"]) == course_id)
        .ok_or("找不到该课程")?;
    let response = session
        .client
        .get(format!("{SMART}/coursePlatform/coursePlatform.shtml"))
        .query(&[
            ("method", "toCoursePlatform"),
            ("courseId", string(&course["course_num"]).as_str()),
            ("dataSource", "1"),
            ("cId", course_id),
            ("xkhId", string(&course["fz_id"]).as_str()),
            ("xqCode", smart.term.as_str()),
        ])
        .header("sessionid", &smart.id)
        .send()
        .await
        .map_err(network_error)?
        .text()
        .await
        .map_err(network_error)?;
    let first = calendar_source(&response);
    let source = if let Some(source) = first {
        source
    } else {
        let page = session
            .client
            .get(format!("{SMART}/coursePlatform/coursePlatform.shtml"))
            .header("sessionid", &smart.id)
            .send()
            .await
            .map_err(network_error)?
            .text()
            .await
            .map_err(network_error)?;
        calendar_source(&page).ok_or("该课程尚未提供教学日历 PDF")?
    };
    let url = media::resource_url(&source, Some(false), &*session.preferences.lock().unwrap());
    Ok(
        json!({"id":format!("calendar-{course_id}"),"name":format!("{}_教学日历.pdf",string(&course["name"])),"url":url,"courseId":course_id}),
    )
}
fn calendar_source(page: &str) -> Option<String> {
    let doc = Html::parse_document(page);
    let src = doc
        .select(&selector("iframe#pdfIframe"))
        .next()?
        .value()
        .attr("src")?;
    let url = Url::parse(&learning::absolute_url(src)).ok()?;
    Some(
        url.query_pairs()
            .find(|(k, _)| k == "file")
            .map(|(_, v)| v.into_owned())
            .unwrap_or_else(|| url.to_string()),
    )
}
#[tauri::command]
pub async fn file_bytes(
    username: String,
    url: String,
    state: tauri::State<'_, CampusState>,
) -> Result<tauri::ipc::Response, String> {
    let session = get_session(&state, &username)?;
    let url = learning::absolute_url(&url);
    let mut request = session.client.get(&url);
    if Url::parse(&url).is_ok_and(|u| u.host_str() == Some("mail.bjtu.edu.cn")) {
        let sid = campus::mail_session(&session).await?;
        request = request.header(
            "Referer",
            format!("https://mail.bjtu.edu.cn/coremail/main.jsp?sid={sid}"),
        );
    }
    if Url::parse(&url).is_ok_and(|u| {
        u.host_str() == Some("123.121.147.7")
            && u.port() == Some(88)
            && u.path().starts_with("/ve/")
    }) {
        let smart = smart_session(&session).await?;
        request = request.header("sessionid", smart.id);
    }
    let response = request
        .timeout(Duration::from_secs(120))
        .send()
        .await
        .map_err(network_error)?;
    if is_login_url(response.url()) {
        return Err(AUTH_EXPIRED.into());
    }
    let bytes = response
        .error_for_status()
        .map_err(network_error)?
        .bytes()
        .await
        .map_err(network_error)?;
    Ok(tauri::ipc::Response::new(bytes.to_vec()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notice_names_prefer_extended_filename_and_decode_both_forms() {
        assert_eq!(
            notice_filename("attachment; filename=fallback; filename*=UTF-8'zh'%E8%AF%BE+%20A.pdf"),
            "课+ A.pdf"
        );
        assert_eq!(
            notice_filename(r#"attachment; Filename="a;b&c+%E8%AF%BE.zip""#),
            "a;b&c 课.zip"
        );
        assert_eq!(
            notice_filename("attachment; filename=%E8%AF%BE%20A.doc"),
            "课 A.doc"
        );
        assert_eq!(notice_filename("attachment"), "通知附件");
    }

    async fn fixture(responses: Vec<&'static str>) -> Result<Option<Value>, String> {
        use std::io::{BufRead, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!(
            "http://{}/ve/download.shtml",
            listener.local_addr().unwrap()
        );
        std::thread::spawn(move || {
            for (key, response) in ["fileId", "id"].into_iter().zip(responses) {
                let (mut stream, _) = listener.accept().unwrap();
                let mut lines = BufReader::new(&stream).lines().map(Result::unwrap);
                assert_eq!(
                    lines.next().unwrap(),
                    format!("GET /ve/download.shtml?p=courseNotice&{key}=a%26id%3Db HTTP/1.1")
                );
                assert!(lines
                    .take_while(|l| !l.is_empty())
                    .any(|l| l.eq_ignore_ascii_case("Referer: http://123.121.147.7:88/ve/")));
                write!(stream, "HTTP/1.1 {response}").unwrap();
            }
        });
        let client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        probe_notice(&client, &endpoint, "a&id=b").await
    }

    #[tokio::test]
    async fn notice_probe_skips_empty_or_non_file_responses_and_falls_back_to_id() {
        for first in [
            "404 Not Found\r\n\r\n",
            "200 OK\r\nContent-Length: 0\r\n\r\n",
            "200 OK\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n",
            "200 OK\r\nContent-Type: text/HTML\r\n\r\n<body>",
            "200 OK\r\nContent-Type: application/json\r\n\r\n{}",
            "302 Found\r\nLocation: https://example.org/path\r\n\r\n",
            "302 Found\r\nLocation: https://example.org/CommonLogin.aspx\r\n\r\n",
        ] {
            let value = fixture(vec![first, "200 OK\r\nContent-Disposition: attachment; filename=A.pdf\r\nContent-Type: text/html\r\nContent-Length: 100\r\n\r\nabc"]).await.unwrap().unwrap();
            assert!(string(&value["url"]).ends_with("?p=courseNotice&id=a%26id%3Db"));
            assert_eq!(value["name"], "A.pdf");
        }
        let file = fixture(vec!["200 OK\r\nContent-Length: 3\r\n\r\nabc"])
            .await
            .unwrap()
            .unwrap();
        assert_eq!(file["name"], "通知附件");
        assert!(string(&file["url"]).contains("fileId="));
        assert!(fixture(vec!["404 Not Found\r\n\r\n"; 2])
            .await
            .unwrap()
            .is_none());
    }

    #[tokio::test]
    async fn notice_probe_stops_on_login_redirects_and_unauthorized() {
        for response in [
            "401 Unauthorized\r\n\r\n",
            "200 OK\r\nContent-Type: text/html\r\n\r\n会话结束",
            "302 Found\r\nLocation: /ve/Timeout.jsp;jsessionid=expired\r\n\r\n",
            "302 Found\r\nLocation: /ve/s.shtml?loginType=2\r\n\r\n",
            "302 Found\r\nLocation: /ve/login.shtml\r\n\r\n",
            "302 Found\r\nLocation: /ve/Login.jsp\r\n\r\n",
            "302 Found\r\nLocation: https://bksycenter.bjtu.edu.cn/CommonLogin.aspx?from=notice\r\n\r\n",
            "302 Found\r\nLocation: https://cas.bjtu.edu.cn/auth/login\r\n\r\n",
        ] {
            assert_eq!(fixture(vec![response]).await.unwrap_err(), AUTH_EXPIRED);
        }
    }
}
