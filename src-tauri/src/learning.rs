use super::*;
use serde::Deserialize;

pub fn absolute_url(raw: &str) -> String {
    let raw = raw.trim();
    if raw.is_empty() {
        return String::new();
    }
    if raw.starts_with("http://") || raw.starts_with("https://") {
        return raw.into();
    }
    let path = raw.trim_start_matches("W:\\Root").replace('\\', "/");
    if path.starts_with("/rp/") || path.starts_with("rp/") {
        format!("http://123.121.147.7:8081/{}", path.trim_start_matches('/'))
    } else {
        Url::parse("http://123.121.147.7:88/ve/")
            .unwrap()
            .join(&path)
            .map(|v| v.to_string())
            .unwrap_or_default()
    }
}
fn encode(raw: &str) -> String {
    Url::parse_with_params("http://localhost/", &[("v", raw)])
        .unwrap()
        .query()
        .unwrap()[2..]
        .replace('+', "%20")
}
fn attachment(item: &Value, index: usize) -> Value {
    json!({"id":string(&item["id"]),"name":if string(&item["file_name"]).is_empty(){format!("附件 {}",index+1)}else{string(&item["file_name"]).replace('+'," ")},"convertUrl":absolute_url(&string(&item["convert_url"])),"size":item["pic_size"].as_u64().unwrap_or_else(||string(&item["pic_size"]).parse().unwrap_or(0)),"url":absolute_url(&string(&item["url"]))})
}
pub fn review_html(body: &str) -> Value {
    let doc = Html::parse_document(body);
    let score = doc
        .select(&selector("#oldScore,input[name=oldScore]"))
        .next()
        .and_then(|e| e.value().attr("value"))
        .unwrap_or("");
    let comment = doc
        .select(&selector("#pigaiContent,textarea[name=pigaiContent]"))
        .next()
        .map(|e| e.text().collect::<String>())
        .unwrap_or_default();
    let content=doc.select(&selector("#stuContent,#workContent,#homeworkContent,.stuWorkContent,.studentContent,.markContentLeftNew,.markContentLeft")).next().map(|e|e.inner_html()).unwrap_or_default();
    let pattern = regex::Regex::new(r"\('([^']*)',\s*'([^']*)',\s*'([^']*)'\)").unwrap();
    let attachments: Vec<_> = doc
        .select(&selector("div.homeworkContent"))
        .filter_map(|e| {
            let m = pattern.captures(e.value().attr("onclick")?)?;
            let mut url = Url::parse("http://123.121.147.7:88/ve/downloadZyFj.shtml").unwrap();
            url.query_pairs_mut().extend_pairs([
                ("path", &m[1]),
                ("filename", &m[2]),
                ("id", &m[3]),
            ]);
            Some(json!({"id":&m[3],"name":m[2].replace('+'," "),"url":url.as_str(),"size":0}))
        })
        .collect();
    let available =
        !score.is_empty() || !comment.is_empty() || !content.is_empty() || !attachments.is_empty();
    json!({"content":content,"attachments":attachments,"score":score,"comment":comment,"available":available})
}
async fn raw_homework(
    session: &Session,
    smart: &SmartSession,
    course_id: &str,
    source_id: &str,
    kind: usize,
) -> Result<Value, String> {
    let c = smart
        .courses
        .iter()
        .find(|v| string(&v["id"]) == course_id)
        .ok_or("找不到该课程，请同步后重试")?;
    let root = smart_json(
        session,
        "coursePlatform/homeWork.shtml",
        &[
            ("method", "getHomeWorkList".into()),
            ("cId", course_id.into()),
            ("subType", kind.to_string()),
            ("page", "1".into()),
            ("pagesize", "100".into()),
        ],
        Some(&smart.id),
    )
    .await?;
    let total = string(&root["total"])
        .parse::<usize>()
        .unwrap_or(0)
        .max(100);
    let mut found = parsers::homework_rows(&root)?
        .iter()
        .find(|h| string(&h["id"]) == source_id)
        .cloned();
    if found.is_none() && total > 100 {
        let root = smart_json(
            session,
            "coursePlatform/homeWork.shtml",
            &[
                ("method", "getHomeWorkList".into()),
                ("cId", string(&c["id"])),
                ("subType", kind.to_string()),
                ("page", "1".into()),
                ("pagesize", total.to_string()),
            ],
            Some(&smart.id),
        )
        .await?;
        found = parsers::homework_rows(&root)?
            .iter()
            .find(|h| string(&h["id"]) == source_id)
            .cloned();
    }
    found.ok_or("该作业已变更，请刷新课程作业".into())
}
#[tauri::command]
pub async fn homework_detail(
    username: String,
    course_id: String,
    source_id: String,
    kind: usize,
    state: tauri::State<'_, CampusState>,
) -> Result<Value, String> {
    let session = get_session(&state, &username)?;
    let smart = smart_session(&session).await?;
    let result = match detail_data(&session, &smart, &course_id, &source_id, kind).await {
        Err(error) if error == AUTH_EXPIRED => {
            let fresh = prepare_smart(&session).await?;
            detail_data(&session, &fresh, &course_id, &source_id, kind).await?
        }
        result => result?,
    };
    save_session(&state, &username, &session)?;
    Ok(result)
}
// 参考来源：参考作业详情与提交记录接口；正文、附件、分数和批语映射为本项目结构。
// https://github.com/s1y4x1/BJTU-course-assistant/blob/3a7748fb558667b7d2e27ce4e502e1c350b5a553/modules/ve/homework-core.js
// https://github.com/JasonZhang1225/BJTUselfService-KMP-Refreshed/blob/6a72b1c4a18d5c6ff6d6f62518f995eb8bcdb865/multiplatform/shared/src/commonMain/kotlin/team/bjtuss/bjtuselfservice/shared/data/homework/HomeworkSubmissionHtmlParser.kt
pub(super) async fn detail_data(
    session: &Session,
    smart: &SmartSession,
    course_id: &str,
    source_id: &str,
    kind: usize,
) -> Result<Value, String> {
    let raw = raw_homework(&session, &smart, &course_id, &source_id, kind).await?;
    let course = smart
        .courses
        .iter()
        .find(|c| string(&c["id"]) == course_id)
        .unwrap();
    let root = smart_json(
        &session,
        "coursePlatform/homeWork.shtml",
        &[
            ("method", "queryStudentCourseNote".into()),
            ("id", source_id.into()),
            ("courseId", course_id.into()),
            ("teacherId", string(&course["teacher_id"])),
        ],
        Some(&smart.id),
    )
    .await?;
    if !string(&root["STATUS"]).is_empty() && string(&root["STATUS"]) != "0" {
        return Err("学校未返回作业详情，请重试".into());
    }
    let detail = &root["homeWork"];
    let mut result = json!({"content":resolve_homework_content(&detail["content"], &raw["content"]),"attachments":root["picList"].as_array().unwrap_or(&Vec::new()).iter().enumerate().map(|(i,v)|attachment(v,i)).collect::<Vec<_>>(),"submittedContent":"","submittedAttachments":[],"submittedAt":string(&raw["subTime"]),"status":string(&raw["subStatus"]),"score":string(&raw["stu_score"]),"comment":string(&raw["returnContent"]),"openedAt":string(&raw["open_date"]),"deadline":string(&raw["end_time"]),"repeatAllowed":string(&raw["is_repeat"])!="0","submitCount":raw["submitCount"],"allCount":raw["allCount"],"reviewStatus":if string(&raw["pyNum"]).parse::<u64>().unwrap_or(0)>0{"已批改"}else{"未批改"},"reviewError":""});
    let sn = string(&raw["snId"]);
    if !sn.is_empty() {
        let response=session.client.get(format!("{SMART}/course/courseWorkInfo.shtml"))
            .query(&[("method","piGaiDiv"),("upId",source_id),("id",sn.as_str()),("uLevel","1"),("type",kind.to_string().as_str()),("score",string(&raw["score"]).as_str()),("sessionId",smart.id.as_str())])
            .header("sessionid",&smart.id).header("Referer",format!("{SMART}/coursePlatform/coursePlatform.shtml?method=toCoursePlatform&cId={course_id}"))
            .send().await.map_err(network_error)?;
        let body = smart_text(response, "gb18030").await?;
        let parsed = review_html(&body);
        if parsed["available"] == true {
            result["submittedContent"] = parsed["content"].clone();
            result["submittedAttachments"] = parsed["attachments"].clone();
            if !string(&parsed["score"]).is_empty() {
                result["score"] = parsed["score"].clone()
            }
            if !string(&parsed["comment"]).is_empty() {
                result["comment"] = parsed["comment"].clone()
            }
        } else {
            result["reviewError"] = json!("学校暂未返回提交详情与批改信息，可稍后重试");
        }
    }
    Ok(result)
}
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UploadedFile {
    pub name: String,
    pub size: u64,
    pub visit_name: String,
    #[serde(default)]
    pub url: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum UploadUrlStatus {
    Valid,
    Expired,
    Unknown,
}

impl UploadUrlStatus {
    fn as_str(self) -> &'static str {
        match self {
            Self::Valid => "valid",
            Self::Expired => "expired",
            Self::Unknown => "unknown",
        }
    }
}

const UNKNOWN_ATTACHMENT: &str = "无法确认作业附件是否有效，请检查网络后重试";

fn upload_probe_builder(session: Option<&Session>) -> reqwest::ClientBuilder {
    // 重定向可能指向登录页或校外主机，探测只判断原地址的状态码。
    let builder = tls::campus_client_builder()
        .user_agent(USER_AGENT)
        .redirect(reqwest::redirect::Policy::none());
    match session {
        Some(session) => builder.cookie_provider(session.cookies.clone()),
        None => builder,
    }
}

async fn probe_upload_url(client: &Client, url: &str) -> UploadUrlStatus {
    let Ok(url) = Url::parse(url) else {
        return UploadUrlStatus::Unknown;
    };
    if !matches!(url.scheme(), "http" | "https")
        || !url
            .host_str()
            .is_some_and(|host| host == "123.121.147.7" || host.ends_with(".bjtu.edu.cn"))
    {
        return UploadUrlStatus::Unknown;
    }
    let Ok(response) = client
        .get(url)
        .header("Cache-Control", "no-cache")
        .timeout(Duration::from_secs(15))
        .send()
        .await
    else {
        return UploadUrlStatus::Unknown;
    };
    let status = response.status();
    drop(response);
    if status.is_success() {
        UploadUrlStatus::Valid
    } else if status == reqwest::StatusCode::NOT_FOUND {
        UploadUrlStatus::Expired
    } else {
        UploadUrlStatus::Unknown
    }
}

async fn probe_upload_urls(client: &Client, urls: &[String]) -> HashMap<String, UploadUrlStatus> {
    let mut statuses: HashMap<_, _> = urls
        .iter()
        .cloned()
        .map(|url| (url, UploadUrlStatus::Unknown))
        .collect();
    let mut pending = tokio::task::JoinSet::new();
    let mut urls = statuses.keys().cloned().collect::<Vec<_>>().into_iter();
    loop {
        while pending.len() < 6 {
            let Some(url) = urls.next() else { break };
            let client = client.clone();
            pending.spawn(async move {
                let status = probe_upload_url(&client, &url).await;
                (url, status)
            });
        }
        match pending.join_next().await {
            Some(Ok((url, status))) => {
                statuses.insert(url, status);
            }
            Some(Err(_)) => continue,
            None => return statuses,
        }
    }
}

async fn verify_submission_attachments(
    client: &Client,
    files: &[UploadedFile],
) -> Result<(), String> {
    let urls: Vec<_> = files
        .iter()
        .map(|file| {
            if file.url.trim().is_empty() {
                absolute_url(&file.visit_name)
            } else {
                file.url.trim().to_owned()
            }
        })
        .collect();
    let statuses = probe_upload_urls(client, &urls).await;
    let expired: Vec<_> = files
        .iter()
        .zip(&urls)
        .filter(|(_, url)| statuses[*url] == UploadUrlStatus::Expired)
        .map(|(file, _)| file.name.as_str())
        .collect();
    if !expired.is_empty() {
        return Err(format!(
            "附件已失效，请重新上传后再提交：{}",
            expired.join("、")
        ));
    }
    if statuses
        .values()
        .any(|status| *status == UploadUrlStatus::Unknown)
    {
        return Err(UNKNOWN_ATTACHMENT.into());
    }
    Ok(())
}

#[tauri::command]
pub async fn check_upload_urls(
    username: String,
    urls: Vec<String>,
    state: tauri::State<'_, CampusState>,
) -> Result<HashMap<String, String>, String> {
    let session = get_session(&state, &username).ok();
    let Ok(client) = upload_probe_builder(session.as_ref()).build() else {
        return Ok(urls
            .into_iter()
            .map(|url| (url, "unknown".into()))
            .collect());
    };
    Ok(probe_upload_urls(&client, &urls)
        .await
        .into_iter()
        .map(|(url, status)| (url, status.as_str().to_owned()))
        .collect())
}

pub fn upload_item(file: &UploadedFile) -> Value {
    let (stem, ext) = file
        .name
        .rsplit_once('.')
        .filter(|(stem, ext)| !stem.is_empty() && !ext.is_empty())
        .unwrap_or((&file.name, ""));
    json!({"fileNameNoExt":encode(stem),"fileExtName":ext,"fileSize":file.size.to_string(),"visitName":file.visit_name,"pid":"","ftype":"insert"})
}
#[tauri::command]
pub async fn upload_file(
    username: String,
    name: String,
    data: String,
    state: tauri::State<'_, CampusState>,
) -> Result<Value, String> {
    let session = get_session(&state, &username)?;
    let result = upload_data(&session, &name, &data).await?;
    save_session(&state, &username, &session)?;
    Ok(result)
}
// https://github.com/s1y4x1/BJTU-course-assistant/blob/84bf92733a9e13a45f9129b9a3a707a07cff2599/modules/ve/uploader/upload-common.js
async fn upload_data(session: &Session, name: &str, data: &str) -> Result<Value, String> {
    let bytes = STANDARD.decode(data).map_err(|_| "无法读取所选文件")?;
    upload_bytes(session, name, bytes).await
}

fn upload_rejection(root: &Value) -> String {
    let message = parsers::smart_error_message(root);
    if message.is_empty() {
        return "学校未返回上传地址".into();
    }
    if [
        "未登录",
        "请先登录",
        "请重新登录",
        "会话已过期",
        "登录已失效",
    ]
    .iter()
    .any(|marker| message.contains(marker))
    {
        AUTH_EXPIRED.into()
    } else {
        message
    }
}

pub(super) async fn upload_bytes(
    session: &Session,
    name: &str,
    bytes: Vec<u8>,
) -> Result<Value, String> {
    {
        let _gate = session.smart_gate.lock().await;
        ensure_smart_account(session).await.map_err(|e| {
            format!("上传前未能连接当前账号的智慧课程平台，文件尚未发送：{e}")
        })?;
    }
    let size = bytes.len();
    let body = reqwest::multipart::Form::new().part(
        "file",
        reqwest::multipart::Part::bytes(bytes)
            .file_name(name.to_string())
            .mime_str(mime_guess::from_path(name).first_or_octet_stream().essence_str())
            .map_err(|_| "无法设置上传文件类型")?,
    );
    let response = session
        .client
        .post(format!("{SMART}/rp/common/homeworkUpload.shtml?noteId=1"))
        .header("Origin", "http://123.121.147.7:88")
        .header("Referer", "http://123.121.147.7:88/ve/")
        .header("X-Requested-With", "XMLHttpRequest")
        .header("Upgrade-Insecure-Requests", "1")
        .multipart(body)
        .timeout(Duration::from_secs(3600))
        .send()
        .await
        .map_err(|e| format!("文件已发起上传，未收到学校确认：{}", network_error(e)))?;
    let text = smart_text(response, "utf-8").await?;
    let root = parsers::smart_response(&text).map_err(|_| {
        let message = text.trim();
        if message.is_empty() || message.starts_with('<') {
            "上传接口未返回有效结果".to_string()
        } else {
            message.chars().take(300).collect()
        }
    })?;
    let visit = string(&root["visitName"]).trim().to_owned();
    if visit.is_empty() {
        return Err(upload_rejection(&root));
    }
    let normalized = visit.replace('\\', "/");
    let path = normalized
        .get(..7)
        .filter(|prefix| prefix.eq_ignore_ascii_case("W:/Root"))
        .map_or(normalized.as_str(), |_| &normalized[7..]);
    Ok(
        json!({"id":format!("upload-{}",std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()),"name":name,"size":size,"visitName":visit,"url":format!("http://123.121.147.7:8081/{}",path.trim_start_matches('/'))}),
    )
}
#[tauri::command]
// 参考来源：参考提交接口、正文及 fileList 附件字段。
// https://github.com/s1y4x1/BJTU-course-assistant/blob/3a7748fb558667b7d2e27ce4e502e1c350b5a553/modules/ve/homework-core.js
// https://github.com/s1y4x1/BJTU-course-assistant/blob/3a7748fb558667b7d2e27ce4e502e1c350b5a553/modules/ve/uploader/upload-common.js
pub async fn submit_homework(
    username: String,
    course_id: String,
    source_id: String,
    kind: usize,
    content: String,
    files: Vec<UploadedFile>,
    state: tauri::State<'_, CampusState>,
) -> Result<bool, String> {
    let session = get_session(&state, &username)?;
    let smart = smart_session(&session).await?;
    submit_data(
        &session, &smart, &course_id, &source_id, kind, &content, &files,
    )
    .await?;
    save_session(&state, &username, &session)?;
    Ok(true)
}
pub(super) async fn submit_data(
    session: &Session,
    smart: &SmartSession,
    course_id: &str,
    source_id: &str,
    kind: usize,
    content: &str,
    files: &[UploadedFile],
) -> Result<(), String> {
    let raw = raw_homework(session, smart, course_id, source_id, kind).await?;
    if string(&raw["subStatus"]) == "已提交" && string(&raw["is_repeat"]) == "0" {
        return Err("该作业不允许重复提交".into());
    }
    if !files.is_empty() {
        let client = upload_probe_builder(Some(session))
            .build()
            .map_err(|_| UNKNOWN_ATTACHMENT)?;
        verify_submission_attachments(&client, files).await?;
    }
    let file_list = serde_json::to_string(&files.iter().map(upload_item).collect::<Vec<_>>())
        .map_err(|e| e.to_string())?;
    let response = session
        .client
        .post(format!("{SMART}/course/courseWorkInfo.shtml"))
        .header("sessionid", &smart.id)
        .form(&[
            ("method", "sendStuHomeWorks"),
            ("content", encode(&content).as_str()),
            ("groupName", ""),
            ("groupId", ""),
            ("courseId", course_id),
            ("contentType", kind.to_string().as_str()),
            ("fz", &string(&raw["is_fz"])),
            ("jxrl_id", ""),
            ("fileList", &file_list),
            ("upId", source_id),
            ("return_num", &string(&raw["return_num"])),
            ("isTeacher", "0"),
        ])
        .send()
        .await
        .map_err(network_error)?;
    let body = smart_text(response, "utf-8").await?;
    let root = parsers::smart_response(&body)?;
    if root["flag"] != true && string(&root["flag"]) != "success" {
        let message = parsers::smart_error_message(&root);
        return Err(if !message.is_empty() {
            message
        } else {
            "学校未确认提交成功，请刷新作业状态后再操作".into()
        });
    }
    Ok(())
}
#[tauri::command]
// https://github.com/s1y4x1/BJTU-course-assistant/blob/84bf92733a9e13a45f9129b9a3a707a07cff2599/modules/ve/platform.js#L162-L199
pub async fn resource_space(
    username: String,
    query: String,
    state: tauri::State<'_, CampusState>,
) -> Result<Vec<Value>, String> {
    let session = get_session(&state, &username)?;
    let result = match space_data(&session, &query).await {
        Err(error) if error == AUTH_EXPIRED => {
            let smart = prepare_smart(&session).await?;
            space_list(&session, &query, &smart.id).await?
        }
        result => result?,
    };
    save_session(&state, &username, &session)?;
    Ok(result)
}
pub(super) async fn space_data(session: &Session, query: &str) -> Result<Vec<Value>, String> {
    let session_id = {
        let _gate = session.smart_gate.lock().await;
        ensure_smart_account(session).await?;
        quick_login::course_session_id(session).await?
    };
    space_list(session, query, &session_id).await
}

async fn space_list(
    session: &Session,
    query: &str,
    session_id: &str,
) -> Result<Vec<Value>, String> {
    let mut root = json!({});
    for rows in [10usize, 0] {
        let rows = if rows == 0 {
            string(&root["total"]).parse::<usize>().unwrap_or(0)
        } else {
            rows
        };
        if rows == 0 {
            break;
        }
        let response = session
            .client
            .post(format!(
                "{SMART}/resourceSpace.shtml?method=resourceSpaceList"
            ))
            .header("sessionid", session_id)
            .header("X-Requested-With", "XMLHttpRequest")
            .header("Accept", "application/json, text/javascript, */*; q=0.01")
            .form(&[
                ("type", "1"),
                ("rows", rows.to_string().as_str()),
                ("searchName", encode(query.trim()).as_str()),
            ])
            .send()
            .await
            .map_err(network_error)?;
        let body = smart_text(response, "utf-8").await?;
        root = parsers::smart_response(&body)?;
        let message = parsers::smart_error_message(&root);
        if message.contains("登录") || message.contains("不合法") {
            return Err(AUTH_EXPIRED.into());
        }
        if string(&root["total"]).parse::<usize>().unwrap_or(0) <= rows {
            break;
        }
    }
    if root.as_object().is_some_and(|object| object.is_empty()) {
        return Ok(Vec::new());
    }
    if root["flag"] == false {
        return Err("学校未能读取个人资源空间，请稍后刷新".into());
    }
    if root.get("result").is_none()
        && string(&root["total"]) == "0"
        && matches!(string(&root["STATUS"]).as_str(), "" | "0" | "2")
    {
        return Ok(Vec::new());
    }
    let rows = parsers::list(&root, "result")?;
    Ok(rows.iter().enumerate().filter_map(|(index, row)| {
        let field = |first: &str, second: &str| {
            let value = string(&row[first]);
            if value.trim().is_empty() { string(&row[second]) } else { value }
        };
        let url = absolute_url(&field("resUrl", "downloadUrl"));
        if url.is_empty() { return None; }
        let rp_id = field("rpId", "id");
        let name = field("rpName", "name");
        let id = if rp_id.is_empty() { format!("space-{index}") } else { rp_id.clone() };
        Some(json!({"id":id,"rpId":rp_id,"name":if name.is_empty() {"未命名文件"} else {&name},
            "url":url,"size":parsers::resource_size(&row["rpSize"]),"inputTime":field("inputTime","createTime")}))
    }).collect())
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkItem {
    pub id: String,
    pub name: String,
    pub url: Option<String>,
    pub rp_id: Option<String>,
    pub course_id: Option<String>,
    pub download_allowed: Option<bool>,
}
#[tauri::command]
pub async fn resource_links(
    username: String,
    items: Vec<LinkItem>,
    state: tauri::State<'_, CampusState>,
) -> Result<Vec<Value>, String> {
    let session = get_session(&state, &username)?;
    let result = resource_link_data(&session, items).await?;
    save_session(&state, &username, &session)?;
    Ok(result)
}

async fn resource_link_data(session: &Session, items: Vec<LinkItem>) -> Result<Vec<Value>, String> {
    let mut result = Vec::new();
    for item in items {
        let url = if let Some(url) = item.url.filter(|u| !u.is_empty()) {
            absolute_url(&url)
        } else {
            let smart = smart_session(session).await?;
            let rp = item.rp_id.as_deref().ok_or("此资源缺少下载标识")?;
            let course_id = item.course_id.as_deref().unwrap_or("");
            // 未开放下载的资源：预览与复制同样改用学校提供的 PDF 转换版地址。
            if item.download_allowed == Some(false) {
                match media::stream_open_path(session, &smart, course_id, rp, "").await {
                    Ok(path) if !path.is_empty() => absolute_url(&path),
                    Err(error) if error.contains("登录状态已失效") => return Err(error),
                    _ => {
                        let ticket = media::ticket(session, &smart, course_id, rp, "").await?;
                        absolute_url(media::ticket_url(&ticket)?)
                    }
                }
            } else {
                let ticket = media::ticket(session, &smart, course_id, rp, "").await?;
                absolute_url(media::ticket_url(&ticket)?)
            }
        };
        let url = media::resource_url(
            &url,
            item.download_allowed,
            &*session.preferences.lock().map_err(|e| e.to_string())?,
        );
        result.push(json!({"id":item.id,"name":item.name,"url":url}));
    }
    Ok(result)
}
#[tauri::command]
pub async fn learning_status(
    username: String,
    state: tauri::State<'_, CampusState>,
) -> Result<Value, String> {
    let session = get_session(&state, &username)?;
    let started = std::time::Instant::now();
    let ok = quick_login::current_user(&session).await.unwrap_or(false);
    Ok(
        json!({"connected":ok,"quickAvailable":session.quick.lock().map_err(|e|e.to_string())?.is_some(),"elapsedMs":started.elapsed().as_millis()}),
    )
}
#[tauri::command]
pub async fn inline_image(
    username: String,
    url: String,
    state: tauri::State<'_, CampusState>,
) -> Result<String, String> {
    let session = get_session(&state, &username)?;
    let response = session
        .client
        .get(absolute_url(&url))
        .send()
        .await
        .map_err(network_error)?
        .error_for_status()
        .map_err(network_error)?;
    let mime = response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("image/png")
        .to_string();
    if !mime.starts_with("image/") {
        return Err("学校未返回图片".into());
    }
    let bytes = response.bytes().await.map_err(network_error)?;
    Ok(format!("data:{mime};base64,{}", STANDARD.encode(bytes)))
}

fn resolve_homework_content(
    detail_content: &serde_json::Value,
    list_content: &serde_json::Value,
) -> String {
    let primary = string(detail_content);
    if primary.trim().is_empty() {
        string(list_content)
    } else {
        primary
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::http_session;

    #[tokio::test]
    async fn resource_links_reports_empty_success_without_relogin() {
        for body in [
            br#"{"flag":true,"rpUrl":""}"#.as_slice(),
            br#"{"STATUS":"0","rpUrl":"  "}"#,
        ] {
            let (session, requests) = http_session(&[(200, "", body)]);
            let item = serde_json::from_value(json!({"id":"1","name":"课件","rpId":"r"})).unwrap();
            assert_eq!(
                resource_link_data(&session, vec![item]).await.unwrap_err(),
                "学校暂未提供该资源的下载链接"
            );
            assert_eq!(requests.try_iter().count(), 1);
        }
    }

    #[tokio::test]
    async fn detail_data_detects_expired_review_and_decodes_chinese() {
        for (status, headers, body, expected) in [
            (
                200,
                "",
                b"<title>\xbb\xe1\xbb\xb0\xbd\xe1\xca\xf8</title>".as_slice(),
                "",
            ),
            (302, "Location: /ve/Timeout.jsp\r\n", b"", ""),
            (
                200,
                "",
                b"<div id='stuContent'>\xd6\xd0\xce\xc4</div>",
                "中文",
            ),
            (
                200,
                "Content-Type: text/html; charset=utf-8\r\n",
                "<div id='stuContent'>批改</div>".as_bytes(),
                "批改",
            ),
        ] {
            let mut replies = vec![
                (200, "", br#"{"list":[{"id":"h","snId":"sn"}]}"#.as_slice()),
                (200, "", b"{}"),
                (status, headers, body),
            ];
            if status == 302 {
                replies.push((200, "", b""));
            }
            let (session, requests) = http_session(&replies);
            let smart = smart_session(&session).await.unwrap();
            let result = detail_data(&session, &smart, "c", "h", 0).await;
            assert!(requests
                .try_iter()
                .nth(2)
                .unwrap()
                .contains("method=piGaiDiv"));
            if expected.is_empty() {
                assert_eq!(result.unwrap_err(), AUTH_EXPIRED);
            } else {
                assert_eq!(result.unwrap()["submittedContent"], expected);
            }
        }
    }

    #[tokio::test]
    async fn homework_submission_does_not_replay_transient_failures() {
        let (session, requests) =
            http_session(&[(200, "", br#"{"list":[{"id":"h"}]}"#), (503, "", b"")]);
        let smart = smart_session(&session).await.unwrap();
        let error = submit_data(&session, &smart, "c", "h", 0, "answer", &[])
            .await
            .unwrap_err();
        assert!(error.contains("503"));
        assert_eq!(
            requests
                .try_iter()
                .filter(|r| r.starts_with("POST "))
                .count(),
            1
        );
    }

    #[test]
    fn resolve_homework_content_falls_back_on_null_or_blank() {
        let fallback = serde_json::json!("<p>列表正文</p>");
        assert_eq!(
            resolve_homework_content(&serde_json::Value::Null, &fallback),
            "<p>列表正文</p>"
        );
        assert_eq!(
            resolve_homework_content(&serde_json::json!(""), &fallback),
            "<p>列表正文</p>"
        );
        assert_eq!(
            resolve_homework_content(&serde_json::json!("  \n\t "), &fallback),
            "<p>列表正文</p>"
        );
        assert_eq!(
            resolve_homework_content(&serde_json::json!("<p>详情正文</p>"), &fallback),
            "<p>详情正文</p>"
        );
    }
    #[test]
    fn upload_preserves_school_file_errors() {
        assert_eq!(
            upload_rejection(&json!({"MSG":"文件类型不合法","ERRMSG":"其他"})),
            "文件类型不合法"
        );
        assert_eq!(
            upload_rejection(&json!({"MSG":"请先登录智慧课程平台","message":"其他"})),
            AUTH_EXPIRED
        );
    }
    #[tokio::test]
    async fn attachment_checks_use_only_headers_and_preserve_error_priority() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let client = upload_probe_builder(None)
            .no_proxy()
            .resolve("uploads.bjtu.edu.cn", addr)
            .build()
            .unwrap();
        let server = tokio::spawn(async move {
            loop {
                let (stream, _) = listener.accept().await.unwrap();
                tokio::spawn(async move {
                    let mut request = BufReader::new(stream);
                    let mut line = String::new();
                    request.read_line(&mut line).await.unwrap();
                    let status = match line.split_whitespace().nth(1).unwrap() {
                        "/ok" => "200 OK",
                        "/gone" => "404 Not Found",
                        "/redirect" => "302 Found\r\nLocation: /ok",
                        _ => "500 Internal Server Error",
                    };
                    let response = format!("HTTP/1.1 {status}\r\nContent-Length: 10000000\r\n\r\n");
                    request
                        .get_mut()
                        .write_all(response.as_bytes())
                        .await
                        .unwrap();
                    // 等客户端释放连接；响应体始终未发送。
                    while request.read_line(&mut String::new()).await.unwrap_or(0) > 0 {}
                });
            }
        });
        let file = |path: &str| UploadedFile {
            url: format!("http://uploads.bjtu.edu.cn:{}/{path}", addr.port()),
            name: path.into(),
            size: 1,
            visit_name: String::new(),
        };
        tokio::time::timeout(Duration::from_secs(3), async {
            let legacy: UploadedFile = serde_json::from_value(json!({
                "name":"旧记录","size":1,"visitName":file("ok").url
            }))
            .unwrap();
            assert!(verify_submission_attachments(&client, &[legacy])
                .await
                .is_ok());
            let err = verify_submission_attachments(&client, &[file("error"), file("gone")])
                .await
                .unwrap_err();
            assert_eq!(err, "附件已失效，请重新上传后再提交：gone");
            for path in ["error", "redirect"] {
                assert_eq!(
                    verify_submission_attachments(&client, &[file(path)])
                        .await
                        .unwrap_err(),
                    UNKNOWN_ATTACHMENT
                );
            }
            assert_eq!(
                probe_upload_url(&client, &format!("http://{addr}/ok"))
                    .await
                    .as_str(),
                "unknown"
            );
        })
        .await
        .expect("仅探测响应头");
        server.abort();
    }

    #[test]
    fn submitted_review_keeps_text_score_comment_and_download_filename() {
        let page = r#"<div class="markContentLeft"><p>我的实验结论</p></div><input id="oldScore" value="92"><textarea id="pigaiContent">分析完整</textarea><div class="homeworkContent" onclick="downloadFile('/rp/test.pdf','实验报告.pdf','17')"></div>"#;
        let result = review_html(page);
        assert!(string(&result["content"]).contains("我的实验结论"));
        assert_eq!(result["score"], "92");
        assert_eq!(result["comment"], "分析完整");
        assert_eq!(result["attachments"][0]["name"], "实验报告.pdf");
        assert!(string(&result["attachments"][0]["url"]).contains("downloadZyFj.shtml"));
        assert_eq!(
            review_html("<html><div class=courseTitleBox>提交时间</div></html>")["available"],
            false
        );
    }
    #[test]
    fn uploaded_filenames_match_the_school_double_encoded_form() {
        let file = UploadedFile {
            name: "实验 + 报告.pdf".into(),
            size: 28,
            visit_name: "/rp/test.pdf".into(),
            url: String::new(),
        };
        let item = upload_item(&file);
        assert_eq!(
            item["fileNameNoExt"],
            "%E5%AE%9E%E9%AA%8C%20%2B%20%E6%8A%A5%E5%91%8A"
        );
        assert_eq!(item["fileExtName"], "pdf");
        assert_eq!(item["ftype"], "insert");
        assert_eq!(
            absolute_url("/rp/test.pdf"),
            "http://123.121.147.7:8081/rp/test.pdf"
        );
    }
    #[tokio::test]
    #[ignore = "使用本人登录跳转凭据验证学校只读数据和一个上传文件，不提交作业"]
    async fn live_learning_integration() {
        let directory = PathBuf::from(std::env::var("CAMPUS_PROBE_DIR").expect("CAMPUS_PROBE_DIR"));
        let auth: Value =
            serde_json::from_slice(&fs::read(directory.join("own-jump.json")).unwrap()).unwrap();
        let mut prefs = settings::Preferences::default();
        prefs.quick_login = true;
        let session = new_session(
            CookieStore::default(),
            &string(&auth["username"]),
            Arc::new(Mutex::new(prefs)),
            Arc::new(credentials::Store::default()),
        )
        .unwrap();
        *session.quick.lock().unwrap() = Some(string(&auth["quick"]));
        assert!(quick_login::restore(&session).await.unwrap());
        let smart = prepare_smart(&session).await.unwrap();
        assert!(!smart.courses.is_empty());
        let mut found = None;
        for c in &smart.courses {
            let items = fetch_homework_type(&session, &smart, c, 2).await.unwrap();
            if let Some(item) = items.first() {
                found = Some(item.clone());
                break;
            }
        }
        let item = found.unwrap();
        let detail = detail_data(
            &session,
            &smart,
            &string(&item["courseId"]),
            &string(&item["sourceId"]),
            2,
        )
        .await
        .unwrap();
        assert!(!string(&detail["content"]).is_empty());
        let closed: Value =
            serde_json::from_slice(&fs::read(directory.join("closed-resource.json")).unwrap())
                .unwrap();
        let ticket = media::ticket(&session, &smart, "", &string(&closed["rpId"]), "")
            .await
            .unwrap();
        assert!(!string(&ticket["rpUrl"]).is_empty());
        let h = smart_json(
            &session,
            "coursePlatform/homeWork.shtml",
            &[
                ("method", "getHomeWorkList".into()),
                ("cId", string(&item["courseId"])),
                ("subType", "2".into()),
                ("page", "1".into()),
                ("pagesize", "100".into()),
            ],
            Some(&smart.id),
        )
        .await
        .unwrap();
        assert!(h["courseNoteList"].is_array());
        let uploaded = upload_data(
            &session,
            "知行上传验证.txt",
            &STANDARD.encode("知行文件上传与下载验证。\n"),
        )
        .await
        .unwrap();
        let bytes = session
            .client
            .get(string(&uploaded["url"]))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .bytes()
            .await
            .unwrap();
        assert_eq!(bytes.as_ref(), "知行文件上传与下载验证。\n".as_bytes());
        fs::write(
            directory.join("verified-upload.json"),
            serde_json::to_vec(&uploaded).unwrap(),
        )
        .unwrap();
        eprintln!("live verified: {} courses, homework detail, closed resource URL, upload and file round trip; review available: {}",smart.courses.len(),string(&detail["reviewError"]).is_empty());
    }
}
