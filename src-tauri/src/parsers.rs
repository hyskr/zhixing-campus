use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

pub fn selector(value: &str) -> Selector {
    Selector::parse(value).expect("静态 CSS 选择器")
}
pub fn text(element: ElementRef<'_>) -> String {
    element
        .text()
        .collect::<Vec<_>>()
        .join(" ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}
pub fn string(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        _ => value.to_string(),
    }
}
pub fn required(value: &Value, field: &str) -> Result<String, String> {
    let result = string(&value[field]);
    if result.trim().is_empty() {
        Err(format!("学校响应缺少 {field}，已保留上次数据"))
    } else {
        Ok(result)
    }
}
pub fn smart_error_message(root: &Value) -> String {
    ["MSG", "ERRMSG", "message", "msg"]
        .iter()
        .filter_map(|key| root[*key].as_str())
        .map(str::trim)
        .find(|value| !value.is_empty())
        .unwrap_or_default()
        .to_owned()
}

fn is_empty_list_response(root: &Value, field: &str, require_zero_total: bool) -> bool {
    let empty = match root.get(field) {
        None | Some(Value::Null) => true,
        Some(Value::String(value)) => value.trim().is_empty(),
        Some(Value::Array(items)) => items.is_empty(),
        _ => false,
    };
    let zero = match root.get("total") {
        Some(Value::Number(n)) => n.as_u64() == Some(0),
        Some(Value::String(n)) => n.trim() == "0" || (!require_zero_total && n.trim().is_empty()),
        None | Some(Value::Null) => !require_zero_total,
        _ => false,
    };
    empty && zero
}

fn smart_list<'a>(
    root: &'a Value,
    field: &str,
    require_zero_total: bool,
) -> Result<&'a [Value], String> {
    let status = string(&root["STATUS"]);
    if status.is_empty() || status == "0" {
        return list(root, field);
    }
    let legacy_empty = status == "2";
    if (legacy_empty || smart_error_message(root) == "没有数据")
        && is_empty_list_response(root, field, require_zero_total && !legacy_empty)
    {
        return Ok(&[]);
    }
    Err("智慧课程平台返回失败，已保留上次数据".into())
}

pub fn list<'a>(root: &'a Value, field: &str) -> Result<&'a [Value], String> {
    let status = string(&root["STATUS"]);
    if status == "2" {
        return Ok(&[]);
    }
    if !status.is_empty() && status != "0" {
        return Err("智慧课程平台返回失败，已保留上次数据".into());
    }
    match root.get(field) {
        Some(Value::Array(items)) => Ok(items),
        Some(Value::String(value)) if value.trim().is_empty() => Ok(&[]),
        _ => Err(format!("学校响应缺少有效的 {field}，已保留上次数据")),
    }
}
pub fn expired_page(html: &str) -> bool {
    let doc = Html::parse_document(html);
    doc.select(&selector(
        "input[type=password], input[name=loginname], input#id_captcha_0",
    ))
    .next()
    .is_some()
        || html.contains("会话失效")
        || html.contains("会话结束")
        || html.contains("session timeout")
}
pub fn expired_bytes(bytes: &[u8]) -> bool {
    const GBK_MESSAGES: &[&[u8]] = &[
        b"\xbb\xe1\xbb\xb0\xbd\xe1\xca\xf8",         // 会话结束
        b"\xbb\xe1\xbb\xb0\xca\xa7\xd0\xa7",         // 会话失效
        b"\xc7\xeb\xd6\xd8\xd0\xc2\xb5\xc7\xc2\xbc", // 请重新登录
        b"\xc7\xeb\xcf\xc8\xb5\xc7\xc2\xbc",         // 请先登录
    ];
    expired_page(&String::from_utf8_lossy(bytes))
        || (bytes.len() <= 65536
            && GBK_MESSAGES
                .iter()
                .any(|msg| bytes.windows(msg.len()).any(|w| w == *msg)))
}
pub fn multiline(html: &str) -> String {
    let html = Regex::new(r"(?i)<br\s*/?>|</(?:p|div|li|tr)\s*>")
        .unwrap()
        .replace_all(html, "\n");
    Html::parse_fragment(&html)
        .root_element()
        .text()
        .collect::<String>()
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}
// 参考来源：参考隐藏字段和个人信息的 HTML 选择器。
// https://github.com/JasonZhang1225/BJTUselfService-KMP-Refreshed/blob/6a72b1c4a18d5c6ff6d6f62518f995eb8bcdb865/multiplatform/shared/src/commonMain/kotlin/team/bjtuss/bjtuselfservice/shared/auth/LoginHtmlParser.kt
pub fn login_form(html: &str) -> Result<(String, String), String> {
    let doc = Html::parse_document(html);
    let field = |query: &str| {
        doc.select(&selector(query))
            .next()
            .and_then(|e| e.value().attr("value"))
            .unwrap_or("")
            .to_string()
    };
    let csrf = field("input[name=csrfmiddlewaretoken]");
    let captcha = field("input#id_captcha_0");
    if csrf.is_empty() || captcha.is_empty() {
        return Err("学校登录页面未提供完整验证码，请刷新后重试".into());
    }
    Ok((csrf, captcha))
}
pub fn student(html: &str, username: &str) -> Result<Value, String> {
    let doc = Html::parse_document(html);
    let raw_name = doc
        .select(&selector(".name_right > h3 > a"))
        .next()
        .map(text)
        .filter(|s| !s.is_empty())
        .ok_or("未能读取学生资料，请重新登录")?;
    let spans = doc
        .select(&selector(".name_right .nr_con span"))
        .map(text)
        .collect::<Vec<_>>();
    let field = |label: &str| {
        spans
            .iter()
            .find(|s| s.contains(label))
            .map(|s| {
                s.replace(&format!("{label}："), "")
                    .replace(&format!("{label}:"), "")
                    .trim()
                    .to_string()
            })
            .unwrap_or_default()
    };
    Ok(
        json!({"id":username,"name":raw_name.split('，').next().unwrap_or(&raw_name),"studentId":username,"department":field("部门"),"identity":field("身份"),"demo":false,"color":"blue"}),
    )
}
// 参考来源：参考成绩表字段与 data-content 详情解析。
// https://github.com/JasonZhang1225/BJTUselfService-KMP-Refreshed/blob/6a72b1c4a18d5c6ff6d6f62518f995eb8bcdb865/multiplatform/shared/src/commonMain/kotlin/team/bjtuss/bjtuselfservice/shared/data/grade/GradeHtmlParser.kt
// https://github.com/HFDLYS/BJTUselfService/blob/7d94f740efa99152456f5a2e72bb0948de4a2e7a/app/src/main/java/team/bjtuss/bjtuselfservice/web/MisDataManager.java
pub fn grades(html: &str) -> Result<Vec<Value>, String> {
    let doc = Html::parse_document(html);
    let table = doc
        .select(&selector("table"))
        .next()
        .ok_or("未能读取成绩表，已保留上次成绩")?;
    let mut items = Vec::new();
    for row in table.select(&selector("tr")).skip(1) {
        let cols = row.select(&selector("td")).collect::<Vec<_>>();
        if cols.is_empty() {
            continue;
        }
        if cols.len() < 8 {
            return Err("成绩表结构不完整，已保留上次成绩".into());
        }
        let term = text(cols[1]);
        let name = text(cols[2]);
        if term.is_empty() || name.is_empty() {
            return Err("成绩记录缺少课程或学期，已保留上次成绩".into());
        }
        let detail = cols[7]
            .select(&selector("span[data-content]"))
            .next()
            .and_then(|e| e.value().attr("data-content"))
            .map(multiline)
            .unwrap_or_default();
        items.push(json!({"name":name,"teacher":text(cols[6]),"score":text(cols[4]),"credits":text(cols[3]),"term":term,"detail":detail}));
    }
    Ok(items)
}
pub fn merge_grades(groups: Vec<Vec<Value>>) -> Vec<Value> {
    let mut seen = HashSet::new();
    let mut occurrences = HashMap::<String, usize>::new();
    let mut result = Vec::new();
    for mut item in groups.into_iter().flatten() {
        let base = format!(
            "{}|{}|{}",
            string(&item["term"]),
            string(&item["name"]),
            string(&item["credits"])
        );
        if !seen.insert(format!("{base}|{}", string(&item["score"]))) {
            continue;
        }
        let occurrence = occurrences.entry(base.clone()).or_default();
        *occurrence += 1;
        item["id"] = json!(format!("{base}|{occurrence}"));
        result.push(item);
    }
    result
}
pub fn teachers(html: &str) -> HashMap<String, String> {
    let mut result = HashMap::new();
    let doc = Html::parse_document(html);
    for row in doc.select(&selector("table tr")).skip(2) {
        let cols = row.select(&selector("td")).collect::<Vec<_>>();
        if cols.len() >= 2 {
            let raw = text(cols[0]);
            let parts = raw.split_whitespace().collect::<Vec<_>>();
            let name = if parts.len() == 3 {
                parts[..2].join(" ")
            } else {
                raw
            };
            result.insert(name, text(cols[1]));
        }
    }
    result
}
fn is_schedule_grid_table(table: ElementRef<'_>) -> bool {
    let tr = selector("tr");
    let mut rows = table.select(&tr);
    let Some(header) = rows.next() else {
        return false;
    };
    let mut columns = 0;
    let mut weekdays = 0;
    for cell in header
        .child_elements()
        .filter(|cell| matches!(cell.value().name(), "th" | "td"))
    {
        columns += 1;
        let label = text(cell);
        if matches!(label.as_str(), "1" | "2" | "3" | "4" | "5" | "6" | "7")
            || [
                "星期", "周一", "周二", "周三", "周四", "周五", "周六", "周日", "周天",
            ]
            .iter()
            .any(|day| label.contains(day))
        {
            weekdays += 1;
        }
    }
    columns >= 8
        && weekdays >= 5
        && (0..7).all(|_| {
            rows.next().is_some_and(|row| {
                row.child_elements()
                    .filter(|cell| cell.value().name() == "td")
                    .count()
                    >= 8
            })
        })
}

pub fn is_selection_schedule_closed(html: &str) -> bool {
    let doc = Html::parse_document(html);
    let Some(body) = doc.select(&selector("body")).next() else {
        return false;
    };
    let content = body
        .descendants()
        .filter_map(|node| {
            let value = node.value().as_text()?;
            let parent = node.parent().and_then(ElementRef::wrap)?;
            (!matches!(parent.value().name(), "script" | "style")).then_some(value.as_ref())
        })
        .flat_map(str::split_whitespace)
        .collect::<String>();
    [
        "选课课表已关闭",
        "选课已关闭",
        "暂未开放选课",
        "选课未开放",
        "未开放选课",
    ]
    .iter()
    .any(|phrase| content.contains(phrase))
        || (content.contains("选课课表")
            && [
                "已关闭",
                "暂未开放",
                "未开放",
                "未开启",
                "尚未开放",
                "暂停开放",
            ]
            .iter()
            .any(|phrase| content.contains(phrase)))
}

pub fn next_semester_schedule_xnxq(current_schedule_html: &str) -> Option<String> {
    let doc = Html::parse_document(current_schedule_html);
    let header = doc
        .select(&selector(".widget-header"))
        .next()
        .or_else(|| doc.select(&selector("body")).next())?;
    let term = Regex::new(r"([0-9]{4})-([0-9]{4})-([12])(?:[^0-9]|$)").unwrap();
    let active = header
        .select(&selector("button, .widget-title"))
        .map(text)
        .find(|title| term.is_match(title))?;
    let current = term.captures(&active)?;
    let next = if &current[3] == "1" {
        format!("{}-{}-2", &current[1], &current[2])
    } else {
        let year = current[2].parse::<u32>().ok()?;
        format!("{year:04}-{:04}-1", year + 1)
    };
    let valid = Regex::new(r"^[0-9]{4}-[0-9]{4}-[12](?:-[A-Za-z0-9_]+)?$").unwrap();
    let base = reqwest::Url::parse(super::AA).ok()?;
    for link in header.select(&selector("a[href]")) {
        let Ok(url) = base.join(link.value().attr("href")?) else {
            continue;
        };
        for (key, value) in url.query_pairs() {
            if key == "xnxq" && valid.is_match(&value) && value.starts_with(&next) {
                return Some(value.into_owned());
            }
        }
    }
    None
}

// 参考来源：参考教务课表单元格、教学周及节次解析；输出本项目课程结构。
// https://github.com/JasonZhang1225/BJTUselfService-KMP-Refreshed/blob/6a72b1c4a18d5c6ff6d6f62518f995eb8bcdb865/multiplatform/shared/src/commonMain/kotlin/team/bjtuss/bjtuselfservice/shared/data/course/CourseScheduleHtmlParser.kt
pub fn schedule(
    html: &str,
    selection: bool,
    teachers: &HashMap<String, String>,
) -> Result<Vec<Value>, String> {
    schedule_with_layout(html, selection, selection, teachers)
}

pub fn schedule_with_layout(
    html: &str,
    selection: bool,
    use_selection_cell_layout: bool,
    teachers: &HashMap<String, String>,
) -> Result<Vec<Value>, String> {
    let doc = Html::parse_document(html);
    let tables = selector("table");
    let table = doc
        .select(&tables)
        .find(|table| is_schedule_grid_table(*table))
        .or_else(|| doc.select(&tables).next())
        .ok_or("未能读取课表，已保留上次课表")?;
    let rows = table
        .select(&selector("tr"))
        .skip(1)
        .take(7)
        .collect::<Vec<_>>();
    if rows.len() != 7 {
        return Err("课表结构不完整，已保留上次课表".into());
    }
    let breaks = Regex::new(r"(?i)<br\s*/?>").unwrap();
    let mut items = Vec::new();
    for (row_index, row) in rows.into_iter().enumerate() {
        let cols = row.select(&selector("td")).collect::<Vec<_>>();
        if cols.len() < 8 {
            return Err("课表结构不完整，已保留上次课表".into());
        }
        for (day_index, col) in cols.into_iter().skip(1).take(7).enumerate() {
            for child in col.children().filter_map(ElementRef::wrap) {
                let fragment = if use_selection_cell_layout {
                    child
                        .select(&selector("span"))
                        .next()
                        .map(|e| e.inner_html())
                        .unwrap_or_default()
                } else {
                    child.inner_html()
                };
                let segments = breaks.splitn(&fragment, 2).collect::<Vec<_>>();
                if segments.len() != 2 {
                    continue;
                }
                let id = text(Html::parse_fragment(segments[0]).root_element());
                let name_doc = Html::parse_fragment(segments[1]);
                let name = if use_selection_cell_layout {
                    text(name_doc.root_element())
                } else {
                    name_doc
                        .select(&selector("span"))
                        .next()
                        .map(text)
                        .unwrap_or_default()
                };
                if id.is_empty() || name.is_empty() {
                    continue;
                }
                let info = child.select(&selector("div[style^=max-width]")).next();
                let raw_weeks = info.map(text).unwrap_or_default();
                // 保留“周”之后的单双周及不连续区间。
                // https://github.com/HFDLYS/BJTUselfService/commit/6c6f856e90cb69670b91165b8d563840716a6bca
                let weeks = Regex::new(r"^[第0-9\s,，、\-－—~～至周()（）单双]+")
                    .unwrap().find(raw_weeks.trim())
                    .map(|m| m.as_str().split_whitespace().collect::<String>())
                    .filter(|value| value.contains('周'))
                    .unwrap_or_else(|| "未知".into());
                let embedded = info
                    .and_then(|e| e.select(&selector("i")).next())
                    .map(text)
                    .unwrap_or_default();
                let name_key = name.split_whitespace().next().unwrap_or(&name);
                let section = id
                    .split_whitespace()
                    .nth(1)
                    .map(|s| s.chars().skip(1).take(2).collect::<String>())
                    .unwrap_or_default();
                let lookup = if section.is_empty() {
                    name_key.into()
                } else {
                    format!("{name_key} {section}")
                };
                let teacher = if embedded.is_empty() {
                    teachers
                        .get(&lookup)
                        .cloned()
                        .unwrap_or_else(|| "未提供".into())
                } else {
                    embedded
                };
                let place = child
                    .select(&selector("span.text-muted"))
                    .next()
                    .map(text)
                    .unwrap_or_else(|| "未提供".into());
                items.push(json!({"id":format!("{id}|{day_index}|{row_index}|{selection}"),"name":name,"teacher":teacher,"place":place,"day":day_index+1,"period":row_index+1,"weeks":weeks,"selection":selection,"color":"blue"}));
            }
        }
    }
    Ok(items)
}
pub fn smart_courses(root: &Value) -> Result<Vec<Value>, String> {
    let mut result = Vec::new();
    for item in smart_list(root, "courseList", true)? {
        required(item, "id")?;
        required(item, "name")?;
        result.push(item.clone());
    }
    Ok(result)
}
pub fn homework_rows(root: &Value) -> Result<&[Value], String> {
    let field = if root["courseNoteList"].is_array()
        || (root.get("courseNoteList").is_some() && !root["list"].is_array())
    {
        "courseNoteList"
    } else {
        "list"
    };
    if !root[field].is_array() && string(&root["total"]) == "0" && string(&root["STATUS"]) == "0" {
        return Ok(&[]);
    }
    smart_list(root, field, false)
}

pub fn homework(root: &Value, kind: usize, fallback_course: &Value) -> Result<Vec<Value>, String> {
    let mut result = Vec::new();
    for item in homework_rows(root)? {
        let raw_id = required(item, "id")?;
        let course = string(&item["course_name"]);
        let title = required(item, "title")?;
        result.push(json!({"id":format!("{}|{kind}|{raw_id}",string(&fallback_course["id"])),"course":if course.is_empty(){string(&fallback_course["name"])}else{course},"title":title,"courseId":string(&fallback_course["id"]),"submittedAt":string(&item["subTime"]),"sourceId":raw_id,"snId":string(&item["snId"]),"userId":string(&item["user_id"]),"teacherId":string(&fallback_course["teacher_id"]),"openedAt":string(&item["open_date"]),"rawContent":string(&item["content"]),"submitCount":item["submitCount"],"allCount":item["allCount"],"reviewStatus":if string(&item["pyNum"]).parse::<u64>().unwrap_or(0)>0{"已批改"}else{"未批改"},"repeatAllowed":string(&item["is_repeat"])!="0","score":string(&item["stu_score"]),"totalScore":string(&item["score"]),"grouped":string(&item["is_fz"]),"type":(["作业","课程设计","实验"][kind]),"deadline":string(&item["end_time"]).replace(' ',"T"),"status":string(&item["subStatus"]),"content":multiline(&string(&item["content"]))}));
    }
    Ok(result)
}
pub fn resource_roots(courses: &[Value]) -> Vec<Value> {
    courses.iter().map(|c| json!({"id":format!("course-{}",string(&c["id"])),"courseId":string(&c["id"]),"sourceId":"0","name":string(&c["name"]),"course":string(&c["name"]),"kind":"course","term":string(&c["xq_code"]),"loaded":false,"children":[]})).collect()
}
// 学生目录决定可见文件与目录层级。第二个接口的 rpSize 使用字节。
pub fn fill_course_resource_links(student: &mut Value, direct: &Value) {
    let Ok(rows) = list(direct, "resList") else { return };
    let allowed: HashMap<String, &Value> = rows.iter()
        .filter(|row| string(&row["stu_download"]) == "2")
        .map(|row| (string(&row["rpId"]), row))
        .filter(|(id, _)| !id.is_empty())
        .collect();
    let Some(files) = student["resList"].as_array_mut() else { return };
    for file in files {
        if string(&file["stu_download"]) != "2"
            || !string(&file["res_url"]).is_empty() || !string(&file["resUrl"]).is_empty() {
            continue;
        }
        let id = string(&file["rpId"]);
        let Some(row) = allowed.get(id.as_str()) else { continue };
        let Some(url) = ["res_url", "resUrl"].iter().find_map(|key|
            row[*key].as_str().map(str::trim).filter(|s| !s.is_empty())) else { continue };
        file["resUrl"] = json!(crate::learning::absolute_url(url));
        if let Ok(bytes) = string(&row["rpSize"]).parse::<u64>() {
            if bytes == 0 {
                continue;
            }
            let size = if bytes >= 1024 * 1024 {
                format!("{:.2} MiB", bytes as f64 / (1024.0 * 1024.0))
            } else if bytes >= 1024 {
                format!("{:.1} KiB", bytes as f64 / 1024.0)
            } else {
                format!("{bytes} B")
            };
            file["rpSize"] = json!(size);
        }
    }
}
pub fn resource_children(root: &Value, course: &Value) -> Result<Vec<Value>, String> {
    let mut result = Vec::new();
    let course_id = required(course, "id")?;
    let name = required(course, "name")?;
    for folder in list(root, "bagList")? {
        let id = required(folder, "id")?;
        result.push(json!({"id":format!("bag-{course_id}-{id}"),"courseId":course_id,"sourceId":id,"name":required(folder,"bag_name")?,"course":name,"kind":"folder","loaded":false,"children":[]}));
    }
    for file in list(root, "resList")? {
        let id = required(file, "resId")?;
        let mut filename = required(file, "rpName")?;
        let ext = string(&file["extName"]);
        if !ext.is_empty()
            && !filename
                .to_lowercase()
                .ends_with(&format!(".{}", ext.to_lowercase()))
        {
            filename.push('.');
            filename.push_str(ext.trim_start_matches('.'));
        }
        result.push(json!({"id":format!("res-{course_id}-{id}"),"courseId":course_id,"sourceId":id,"name":filename,"course":name,"kind":"file","size":resource_size(&file["rpSize"]),"rpId":required(file,"rpId")?,"convertUrl":string(&file["convert_url"]),"url":if !string(&file["res_url"]).is_empty(){string(&file["res_url"])}else{string(&file["resUrl"])},"downloadAllowed":file.get("stu_download").map(|v|string(v)=="2").unwrap_or(true),"loaded":true,"children":[]}));
    }
    Ok(result)
}

pub const RESOURCE_TYPES: [(&str, &str); 5] = [
    ("1", "电子课件"),
    ("5", "教案设计"),
    ("10", "实验"),
    ("12", "教材教辅"),
    ("13", "MOOC 资源"),
];
// 参考来源：参考 docType 1、5、10、12、13 的分类映射。
// https://github.com/s1y4x1/BJTU-course-assistant/blob/3a7748fb558667b7d2e27ce4e502e1c350b5a553/modules/ve/platform.js
pub fn resource_categories(course_id: &str, course: &str) -> Vec<Value> {
    RESOURCE_TYPES.iter().map(|(id,name)|json!({"id":format!("category-{course_id}-{id}"),"courseId":course_id,"sourceId":"0","docType":id,"name":name,"course":course,"kind":"folder","loaded":false,"children":[]})).collect()
}
pub fn resource_size(value: &Value) -> String {
    let raw = string(value);
    match raw.parse::<f64>() {
        Ok(number) if number.is_finite() && number > 0.0 => format!("{number:.2} MB"),
        Ok(_) => String::new(),
        Err(_) => raw,
    }
}
pub fn smart_response(body: &str) -> Result<Value, String> {
    let source = body.trim().trim_start_matches('\u{feff}');
    let source = if source.starts_with("{}") && source.len() > 2 {
        &source[2..]
    } else {
        source
    };
    let value: Value =
        serde_json::from_str(source).map_err(|_| "智慧课程平台未返回有效数据，已保留上次缓存")?;
    Ok(if value["response"].is_object() {
        value["response"].clone()
    } else {
        value
    })
}
pub fn current_term(rows: &[Value]) -> String {
    rows.iter()
        .find(|row| string(&row["currentFlag"]) == "2" || string(&row["current_flag"]) == "2")
        .or_else(|| rows.first())
        .map(|row| {
            let code = string(&row["xqCode"]);
            if code.is_empty() {
                string(&row["xq_code"])
            } else {
                code
            }
        })
        .unwrap_or_default()
}
pub fn replay_list(root: &Value, course_id: &str) -> Result<Vec<Value>, String> {
    let items = list(root, "courseSchedList")?;
    let mut ids = HashSet::new();
    Ok(items.iter().enumerate().map(|(i, item)| {
        let video = [&item["videoId"], &item["params"]["videoId"]]
            .into_iter()
            .map(string)
            .find(|value| !value.trim().is_empty() && value != "null")
            .unwrap_or_default();
        let lesson = string(&item["id"]);
        let mut id = match (video.is_empty(), lesson.is_empty()) {
            (false, false) => format!("replay-{course_id}-{video}-{lesson}"),
            (false, true) => format!("replay-{course_id}-{video}-{i}"),
            (true, false) => format!("replay-{course_id}-lesson-{lesson}"),
            (true, true) => format!("replay-{course_id}-{i}"),
        };
        while !ids.insert(id.clone()) {
            id.push_str(&format!("-{i}"));
        }
        let title = string(&item["courseBetween"]);
        json!({
            "id": id, "lessonId": lesson, "videoId": video, "courseId": course_id,
            "name": if title.is_empty() { format!("第 {} 次课程", i + 1) } else { title },
            "startTime": string(&item["classBeginTime"]), "endTime": string(&item["classEndTime"]),
            "room": string(&item["classRoom"]), "teacher": string(&item["teacherName"]),
            "teacherId": string(&item["teacherId"]), "content": multiline(&string(&item["content"]))
        })
    }).collect())
}
pub fn replay_links(root: &Value) -> Result<Vec<Value>, String> {
    let views = [
        ("student", "学生视角"),
        ("teacher", "教师视角"),
        ("courseware", "课件视角"),
    ];
    let base = reqwest::Url::parse("http://123.121.147.7:88/ve/").unwrap();
    let resolve = |raw: &str| {
        let raw = raw.trim();
        if raw.is_empty() || raw.starts_with('#') {
            return None;
        }
        base.join(raw)
            .ok()
            .filter(|url| matches!(url.scheme(), "http" | "https"))
    };
    let html = string(&root["html"]);
    let doc = Html::parse_fragment(&html);
    let mut urls = [None, None, None];
    let mut positional = Vec::new();
    for (index, anchor) in doc.select(&selector("a[href]")).enumerate() {
        let Some(url) = resolve(anchor.value().attr("href").unwrap_or("")) else {
            continue;
        };
        let mut label = text(anchor);
        for attr in ["title", "class", "data-view", "data-type"] {
            label.push(' ');
            label.push_str(anchor.value().attr(attr).unwrap_or(""));
        }
        let label = label.to_lowercase();
        let view = [
            ["学生", "student"].as_slice(),
            &["教师", "老师", "teacher"],
            &["课件", "courseware", "slide", "ppt"],
        ]
        .iter()
        .position(|words| words.iter().any(|word| label.contains(*word)));
        if let Some(view) = view {
            urls[view].get_or_insert(url);
        } else if index < views.len() {
            positional.push((index, url));
        }
    }
    for (i, keys) in [
        ["studentUrl", "stuUrl", "student_url"].as_slice(),
        &["teacherUrl", "teaUrl", "teacher_url"],
        &["coursewareUrl", "courseUrl", "pptUrl", "courseware_url"],
    ]
    .iter()
    .enumerate()
    {
        if let Some(url) = keys
            .iter()
            .find_map(|k| root[*k].as_str().and_then(&resolve))
        {
            urls[i].get_or_insert(url);
        }
    }
    for (i, url) in positional {
        urls[i].get_or_insert(url);
    }
    let result: Vec<Value> = views
        .into_iter()
        .zip(urls)
        .filter_map(|((view, label), url)| {
            url.map(|u| json!({"view":view,"label":label,"url":u.as_str()}))
        })
        .collect();
    if result.is_empty() {
        return Err("此回放尚未提供可用的视频链接".into());
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn grid(body: &str) -> String {
        format!(
            "<table><tr><th>时间</th></tr>{}</table>",
            (0..7)
                .map(|i| format!(
                    "<tr><td>第{i}节</td><td>{}</td>{}</tr>",
                    if i == 0 { body } else { "" },
                    "<td></td>".repeat(6)
                ))
                .collect::<String>()
        )
    }
    #[test]
    fn selection_closed_with_or_without_navigation_table() {
        for page in [
            "选课课表已关闭：请耐心等待~",
            "<table><tr><td>导航</td></tr></table><h1>选课课表</h1>尚未开放",
            "<div>暂未开放<span>选课</span></div>",
            "选课已关闭",
            "选课未开放",
            "未开放选课",
            "选课课表暂停开放",
        ] {
            assert!(is_selection_schedule_closed(page), "{page}");
        }
        assert!(!is_selection_schedule_closed("<h1>500 服务异常</h1>"));
        assert!(!is_selection_schedule_closed(
            "<body>500<script>var msg = '选课已关闭';</script></body>"
        ));
        assert!(!is_selection_schedule_closed(&format!(
            "选课课表{}",
            grid("")
        )));
    }

    #[test]
    fn next_semester_uses_only_offered_valid_successors() {
        let page = r#"<div class="widget-header"><button>2026-2027-1 学期</button>
            <a href="?xnxq=2025-2026-2">历史</a><a href="?xnxq=2026-2027-1">当前</a>
            <a href="?a=1&amp;xnxq=2026-2027-2-A_1">下一学期</a></div>"#;
        assert_eq!(
            next_semester_schedule_xnxq(page).as_deref(),
            Some("2026-2027-2-A_1")
        );
        let spring = "<h3 class='widget-title'>2026-2027-2学期</h3>";
        let with_link = |value: &str| format!("{spring}<a href='?xnxq={value}'>学期</a>");
        assert_eq!(
            next_semester_schedule_xnxq(&with_link("2027-2028-1")).as_deref(),
            Some("2027-2028-1")
        );
        assert_eq!(next_semester_schedule_xnxq(spring), None);
        for value in [
            "2026-2027-2",
            "2026-2027-1",
            "2027-2028-2",
            "2027-2028-1-../",
            "2027-2028-1-%2F",
            "2027-2028-1-!",
            "2027-2028-1-",
            "2027-2028-10",
        ] {
            assert_eq!(next_semester_schedule_xnxq(&with_link(value)), None);
        }
    }

    #[test]
    fn next_semester_uses_regular_cells_and_skips_wide_details() {
        let details = grid("").replace("<th>时间</th>", &"<th>课程明细</th>".repeat(8));
        let cell = r#"<section>C1 (02)<br><span>数学</span><div style="max-width:180px">第2-4周 <i>李老师</i></div><span class="text-muted">逸夫201</span></section>"#;
        for labels in [
            ["周一", "周二", "周三", "周四", "周五", "周六", "周天"],
            ["1", "2", "3", "4", "5", "6", "7"],
        ] {
            let header = format!("<th>节次</th><th>{}</th>", labels.join("</th><th>"));
            let table = grid(cell).replace("<th>时间</th>", &header);
            let items = schedule_with_layout(
                &format!("{details}<table><tr><td>{table}</td></tr></table>"),
                true,
                false,
                &HashMap::new(),
            )
            .unwrap();
            assert_eq!(items.len(), 1);
            let item = &items[0];
            assert_eq!(item["selection"], true);
            assert_eq!(item["id"], "C1 (02)|0|0|true");
            assert_eq!(item["name"], "数学");
            assert_eq!(item["teacher"], "李老师");
            assert_eq!(item["weeks"], "第2-4周");
            assert_eq!(item["place"], "逸夫201");
        }
    }

    #[test]
    fn expired_bytes_checks_utf8_and_small_gbk_pages() {
        assert!(expired_bytes("会话结束".as_bytes()));
        assert!(expired_bytes(
            b"<title>\xbb\xe1\xbb\xb0\xbd\xe1\xca\xf8</title>"
        ));
        assert!(expired_bytes(b"\xbb\xe1\xbb\xb0\xca\xa7\xd0\xa7"));
        assert!(expired_bytes(b"\xc7\xeb\xd6\xd8\xd0\xc2\xb5\xc7\xc2\xbc"));
        assert!(expired_bytes(b"\xc7\xeb\xcf\xc8\xb5\xc7\xc2\xbc"));
        assert!(!expired_bytes(br#"{"STATUS":"0","result":[]}"#));
        let mut large = b"\xbb\xe1\xbb\xb0\xbd\xe1\xca\xf8".to_vec();
        large.resize(65537, b' ');
        assert!(!expired_bytes(&large));
    }

    #[test]
    fn resource_sizes_distinguish_unknown_from_formatted_values() {
        for value in [
            json!(0),
            json!("0.0"),
            json!(-1),
            json!("NaN"),
            json!("inf"),
        ] {
            assert_eq!(resource_size(&value), "");
        }
        assert_eq!(resource_size(&json!("1.20 MiB")), "1.20 MiB");
        assert_eq!(resource_size(&json!(2)), "2.00 MB");
    }
    #[test]
    fn zero_byte_link_metadata_preserves_student_size() {
        let mut student = json!({"resList":[{"rpId":"1","stu_download":"2","rpSize":"1.20 MiB"}]});
        let direct = json!({"resList":[{"rpId":"1","stu_download":"2","resUrl":"https://example.com/file","rpSize":0}]});
        fill_course_resource_links(&mut student, &direct);
        assert_eq!(student["resList"][0]["resUrl"], "https://example.com/file");
        assert_eq!(student["resList"][0]["rpSize"], "1.20 MiB");
    }
    #[test]
    fn current_course_name_excludes_week_and_place() {
        let items=schedule(&grid(r#"<div>C100 (01)<br/><span>离散数学</span><div style="max-width:180px">第1-3,5周 <i>张老师</i></div><span class="text-muted">思源101</span></div>"#),false,&HashMap::new()).unwrap();
        assert_eq!(items[0]["name"], "离散数学");
        assert_eq!(items[0]["teacher"], "张老师");
        assert_eq!(items[0]["weeks"], "第1-3,5周");
    }
    #[test]
    fn selection_teacher_uses_academic_teacher_table() {
        let map = HashMap::from([("程序设计 02".into(), "李老师".into())]);
        let items=schedule(&grid(r#"<div><span>C200 (02)<br>程序设计</span><div style="max-width:180px">第2-4周</div><span class="text-muted">逸夫201</span></div>"#),true,&map).unwrap();
        assert_eq!(items[0]["name"], "程序设计");
        assert_eq!(items[0]["teacher"], "李老师");
        assert!(schedule("<table><tr><th>header</th></tr></table>", false, &map).is_err());
    }
    #[test]
    fn smart_empty_and_failed_responses_are_distinct() {
        assert!(list(&json!({"STATUS":"0"}), "courseNoteList").is_err());
        assert!(list(&json!({"STATUS":"1","courseNoteList":[]}), "courseNoteList").is_err());
        assert!(list(&json!({"STATUS":"2"}), "courseNoteList")
            .unwrap()
            .is_empty());
        assert!(
            list(&json!({"STATUS":"0","courseNoteList":""}), "courseNoteList")
                .unwrap()
                .is_empty()
        );
    }
    #[test]
    fn smart_empty_lists_require_consistent_message_rows_and_total() {
        let empty_course = json!({"STATUS":"1","ERRMSG":"没有数据","total":0,"courseList":null});
        assert!(smart_courses(&empty_course).unwrap().is_empty());
        let empty_homework = json!({"STATUS":"1","MSG":"没有数据","courseNoteList":""});
        assert!(homework_rows(&empty_homework).unwrap().is_empty());
        assert!(smart_courses(&empty_homework).is_err());
        assert!(smart_courses(&json!({"STATUS":"2","total":3})).is_err());
        assert!(homework_rows(&json!({"STATUS":"1","MSG":"没有数据","total":3})).is_err());
        assert!(
            homework_rows(&json!({"STATUS":"1","MSG":"没有数据","courseNoteList":"错误"})).is_err()
        );
        assert!(homework_rows(&json!({"STATUS":"1","courseNoteList":[]})).is_err());
    }
    #[test]
    fn smart_status_two_accepts_only_consistent_empty_lists() {
        for root in [
            json!({"STATUS":"2"}),
            json!({"STATUS":"2","total":null,"courseList":null,"courseNoteList":""}),
            json!({"STATUS":"2","total":"","courseList":[],"courseNoteList":[]}),
            json!({"STATUS":"2","total":0}),
        ] {
            assert!(smart_courses(&root).unwrap().is_empty());
            assert!(homework_rows(&root).unwrap().is_empty());
        }
        for root in [
            json!({"STATUS":"2","total":3}),
            json!({"STATUS":"2","total":0,"courseList":[{}],"courseNoteList":[{}]}),
        ] {
            assert!(smart_courses(&root).is_err());
            assert!(homework_rows(&root).is_err());
        }
    }
    #[test]
    fn smart_null_total_is_optional_only_for_empty_homework() {
        let root = json!({"STATUS":"1","ERRMSG":"没有数据","total":null,"courseNoteList":null});
        assert!(homework_rows(&root).unwrap().is_empty());
        assert!(smart_courses(&root).is_err());
    }
    #[test]
    fn smart_message_prefers_first_nonblank_string() {
        assert_eq!(
            smart_error_message(&json!({"MSG":" 学校消息 ","ERRMSG":"其他"})),
            "学校消息"
        );
        assert_eq!(
            smart_error_message(&json!({"MSG":"  ","ERRMSG":1,"message":"原因","msg":"其他"})),
            "原因"
        );
    }

    #[test]
    fn grade_updates_keep_identity_and_retakes_are_not_dropped() {
        let grade = json!({"name":"高等数学","term":"2025-2026-1","credits":"5","score":"80"});
        let mut retake = grade.clone();
        retake["score"] = json!("90");
        let items = merge_grades(vec![
            vec![grade.clone()],
            vec![grade.clone(), retake.clone()],
        ]);
        assert_eq!(items.len(), 2);
        assert_ne!(items[0]["id"], items[1]["id"]);
        let updated = merge_grades(vec![vec![retake]]);
        assert_eq!(updated[0]["id"], items[0]["id"]);
    }
    #[test]
    fn resources_have_account_course_scoped_ids() {
        let root = json!({"STATUS":"0","bagList":[{"id":"1","bag_name":"讲义"}],"resList":[{"resId":2,"rpId":"rp-2","rpName":"概述","extName":"pdf","rpSize":"2 MB"}]});
        let a = resource_children(&root, &json!({"id":17,"name":"程序设计"})).unwrap();
        let b = resource_children(&root, &json!({"id":18,"name":"数据库"})).unwrap();
        assert_ne!(a[1]["id"], b[1]["id"]);
        assert_eq!(a[1]["name"], "概述.pdf");
        assert_eq!(a[0]["loaded"], false);
    }
    #[test]
    fn chooses_current_flag_instead_of_first_semester() {
        assert_eq!(
            current_term(&[
                json!({"xqCode":"old","currentFlag":1}),
                json!({"xqCode":"current","currentFlag":"2"})
            ]),
            "current"
        );
    }
    #[test]
    fn accepts_known_smart_response_wrappers() {
        let value = smart_response(r#"{}{"response":{"STATUS":"0","courseList":[]}}"#).unwrap();
        assert_eq!(value["STATUS"], "0");
        assert!(smart_response("<html>login</html>").is_err());
    }
    #[test]
    fn categories_cover_the_supported_resource_types() {
        let nodes = resource_categories("17", "课程");
        assert_eq!(nodes.len(), 5);
        assert_eq!(
            nodes
                .iter()
                .map(|v| string(&v["docType"]))
                .collect::<Vec<_>>(),
            vec!["1", "5", "10", "12", "13"]
        );
    }
    #[test]
    fn replay_links_keep_view_labels_and_decode_html_entities() {
        let links=replay_links(&json!({"html":"<a href='https://example.edu/video.mp4?a=1&amp;b=2'>教师视角</a><a href='https://example.edu/slides.mp4'>课件视角</a>"})).unwrap();
        assert_eq!(links[0]["view"], "teacher");
        assert_eq!(links[0]["url"], "https://example.edu/video.mp4?a=1&b=2");
        assert_eq!(links[1]["view"], "courseware");
    }
    #[test]
    fn replay_ids_distinguish_shared_videos_and_missing_lessons() {
        let list = replay_list(
            &json!({"STATUS":"0","courseSchedList":[
                {"id": 12, "videoId": "v", "teacherName": "王"},
                {"id": 13, "params": {"videoId": "v"}, "teacherName": "陆"},
                {"id": 13, "videoId": "v"}, {"videoId": "v"},
                {"id": 14, "params": {"videoId": "null"}}, {}
            ]}),
            "17",
        )
        .unwrap();
        assert_eq!(list[0]["id"], "replay-17-v-12");
        assert_eq!(list[1]["id"], "replay-17-v-13");
        assert_eq!(list[3]["id"], "replay-17-v-3");
        assert_eq!(list[4]["id"], "replay-17-lesson-14");
        assert_eq!(list[5]["id"], "replay-17-5");
        assert_eq!(
            list.iter()
                .map(|r| string(&r["id"]))
                .collect::<HashSet<_>>()
                .len(),
            6
        );
    }
    #[test]
    fn replay_schedule_preserves_unpublished_sessions() {
        let list=replay_list(&json!({"STATUS":"0","courseSchedList":[{"classBeginTime":"2026-10-13 08:00","courseBetween":"课堂一","videoId":"v1"},{"classBeginTime":"2026-10-20 08:00","courseBetween":"课堂二"}]}),"17").unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[1]["videoId"], "");
    }
}
