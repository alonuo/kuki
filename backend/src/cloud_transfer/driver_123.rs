//! 123 云盘驱动：签名 / 转存 / 直链 / 删除 / 创建分享。
use super::*;

pub(crate) fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &byte in data {
        crc ^= byte as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// 123 云盘网页端请求签名：返回 (query 名, query 值)。
/// 与 AList / PowerList 的 `signPath(path, "web", "3")` 完全一致。
pub(crate) fn sign_123(path: &str, os: &str, version: &str) -> (String, String) {
    const TABLE: [u8; 26] = *b"adefghlmyijnopkqrstubcvwsz";
    let random = format!("{:.0}", rand::random::<f64>() * 1e7);
    let now = Utc::now() + ChronoDuration::hours(8);
    let timestamp = now.timestamp().to_string();
    let now_str = now.format("%Y%m%d%H%M").to_string();
    let mapped: Vec<u8> = now_str.bytes().map(|b| TABLE[(b - b'0') as usize]).collect();
    let time_sign = crc32_ieee(&mapped).to_string();
    let data = format!("{timestamp}|{random}|{path}|{os}|{version}|{time_sign}");
    let data_sign = crc32_ieee(data.as_bytes()).to_string();
    (time_sign, format!("{timestamp}-{random}-{data_sign}"))
}

pub(crate) fn signed_url_123(url: &str) -> String {
    let path = {
        let after_scheme = url.split("://").nth(1).unwrap_or(url);
        let start = after_scheme.find('/').unwrap_or(after_scheme.len());
        let rest = &after_scheme[start..];
        rest.split('?').next().unwrap_or("").to_string()
    };
    let (k, v) = sign_123(&path, "web", "3");
    let sep = if url.contains('?') { '&' } else { '?' };
    format!("{url}{sep}{k}={v}")
}

/// 从 123 云盘 CK 中取登录令牌，作为 `Authorization: Bearer`。
/// 真实浏览器登录后令牌在 `user.123pan.cn` 的 `sso-token`（JWT）；兼容旧版 `authorToken` / `accessToken`。
pub(crate) fn token_123(cookie: &str) -> Result<String, ApiError> {
    let pairs = cloud::parse_cookie_pairs(cookie);
    for name in ["sso-token", "authorToken", "accessToken"] {
        if let Some((_, value)) = pairs.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)) {
            let value = value.trim().trim_start_matches("Bearer ").trim().to_string();
            if !value.is_empty() {
                return Ok(value);
            }
        }
    }
    Err(ApiError::bad_request(
        "123 云盘 CK 中缺少登录令牌（sso-token / authorToken / accessToken），请重新从已登录的 123 云盘网页复制完整 Cookie",
    ))
}

pub(crate) async fn request_123(
    client: &reqwest::Client,
    method: reqwest::Method,
    url: &str,
    token: &str,
    body: Option<Value>,
) -> Result<Value, ApiError> {
    let signed = signed_url_123(url);
    let mut req = client
        .request(method, &signed)
        .header("origin", "https://yun.123pan.com")
        .header("referer", "https://yun.123pan.com/")
        .header("authorization", format!("Bearer {token}"))
        .header("user-agent", UA_123)
        .header("platform", "web")
        .header("app-version", "3")
        .header("accept", "application/json,text/plain,*/*");
    if let Some(payload) = body {
        req = req
            .header("content-type", "application/json;charset=UTF-8")
            .json(&payload);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| ApiError::BadGateway(format!("请求 123 云盘接口失败：{e}")))?;
    let status = resp.status();
    if status.as_u16() == 401 {
        return Err(ApiError::BadGateway(
            "123 云盘登录令牌已失效（401），请重新绑定 CK".to_string(),
        ));
    }
    if !status.is_success() {
        return Err(ApiError::BadGateway(format!(
            "123 云盘接口返回 HTTP {}（Cookie 可能已失效）",
            status.as_u16()
        )));
    }
    let body: Value = resp
        .json()
        .await
        .map_err(|e| ApiError::BadGateway(format!("解析 123 云盘响应失败：{e}")))?;
    let code = body.get("code").and_then(|v| v.as_i64()).unwrap_or(0);
    if code != 0 && code != 200 {
        let msg = api_message(&body, &format!("错误码 {code}"));
        return Err(ApiError::BadGateway(format!("123 云盘接口错误：{msg}")));
    }
    Ok(body)
}

/// 取 123 分享里的第一个文件条目（跳过目录）。
pub(crate) async fn fetch_123_share_first(
    client: &reqwest::Client,
    token: &str,
    share_code: &str,
    share_pwd: &str,
) -> Result<Value, ApiError> {
    let url = format!(
        "{API_123_B}/share/get?limit=100&next=0&orderBy=file_id&orderDirection=desc&parentFileId=0&Page=1&shareKey={}&SharePwd={}",
        url_encode(share_code),
        url_encode(share_pwd)
    );
    let body = request_123(client, reqwest::Method::GET, &url, token, None).await?;
    let list = body
        .pointer("/data/InfoList")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    list.iter()
        .find(|item| item.get("Type").and_then(|v| v.as_i64()).unwrap_or(0) != 1)
        .or_else(|| list.first())
        .cloned()
        .ok_or_else(|| {
            ApiError::BadGateway("123 分享内容为空或接口字段已调整，无法转存".to_string())
        })
}

pub(crate) async fn list_123_root(client: &reqwest::Client, token: &str) -> Result<Vec<Value>, ApiError> {
    const MAX_PAGES: usize = 100;
    let mut out: Vec<Value> = Vec::new();
    let mut next = "0".to_string();
    for page in 1..=MAX_PAGES {
        let url = format!(
            "{API_123_B}/file/list/new?driveId=0&limit=100&next={}&orderBy=file_id&orderDirection=desc&parentFileId=0&trashed=false&SearchData=&Page={page}&OnlyLookAbnormalFile=0&event=homeListFile&operateType=4&inDirectSpace=false",
            url_encode(&next)
        );
        let body = request_123(client, reqwest::Method::GET, &url, token, None).await?;
        let items = body
            .pointer("/data/InfoList")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        let page_len = items.len();
        out.extend(items);
        let next_val = body
            .pointer("/data/Next")
            .or_else(|| body.pointer("/Data/Next"))
            .and_then(value_to_string)
            .unwrap_or_default();
        let next_trimmed = next_val.trim();
        if next_trimmed.is_empty() || next_trimmed == "0" {
            if page_len >= 100 && next_trimmed.is_empty() {
                return Err(ApiError::BadGateway(
                    "123 云盘分页标记缺失，无法确认目录是否完整".to_string(),
                ));
            }
            return Ok(out);
        }
        next = next_trimmed.to_string();
    }
    Err(ApiError::BadGateway(
        "123 云盘目录条目超过分页上限（10000 条），已中止以避免误判文件被删除".to_string(),
    ))
}

/// 列出 123 指定父目录（支持根目录 0 与任意目录 ID），自动翻页。达到上限时报错避免不完整结果。
pub(crate) async fn list_123_dir(
    client: &reqwest::Client,
    token: &str,
    parent: &str,
) -> Result<Vec<Value>, ApiError> {
    const MAX_PAGES: usize = 100;
    let parent_id: i64 = parent.trim().parse().map_err(|_| {
        ApiError::bad_request("123 云盘的目录 ID 必须为数字（根目录为 0）")
    })?;
    let mut out: Vec<Value> = Vec::new();
    let mut next = "0".to_string();
    for page in 1..=MAX_PAGES {
        let url = format!(
            "{API_123_B}/file/list/new?driveId=0&limit=100&next={}&orderBy=file_id&orderDirection=desc&parentFileId={}&trashed=false&SearchData=&Page={}&OnlyLookAbnormalFile=0&event=homeListFile&operateType=4&inDirectSpace=false",
            url_encode(&next),
            parent_id,
            page
        );
        let body = request_123(client, reqwest::Method::GET, &url, token, None).await?;
        let items = body
            .pointer("/data/InfoList")
            .or_else(|| body.pointer("/Data/InfoList"))
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        let page_len = items.len();
        out.extend(items);
        let next_val = body
            .pointer("/data/Next")
            .or_else(|| body.pointer("/Data/Next"))
            .and_then(value_to_string)
            .unwrap_or_default();
        let next_trimmed = next_val.trim();
        if next_trimmed.is_empty() || next_trimmed == "0" {
            if page_len >= 100 && next_trimmed.is_empty() {
                return Err(ApiError::BadGateway(
                    "123 云盘分页标记缺失，无法确认目录是否完整".to_string(),
                ));
            }
            return Ok(out);
        }
        next = next_trimmed.to_string();
    }
    Err(ApiError::BadGateway(
        "123 云盘目录条目超过分页上限（10000 条），已中止".to_string(),
    ))
}

fn folder_id_named_123(items: &[Value], name: &str) -> Option<String> {
    items.iter().find_map(|item| {
        let is_dir = item.get("Type").and_then(|v| v.as_i64()).unwrap_or(0) == 1;
        if !is_dir || item.get("FileName").and_then(value_to_string).as_deref() != Some(name) {
            return None;
        }
        item.get("FileId")
            .and_then(value_to_string)
            .filter(|s| !s.is_empty())
    })
}

/// 在任意 123 父目录下确保子目录存在，返回目录 ID。
pub(crate) async fn ensure_123_folder_in(
    client: &reqwest::Client,
    token: &str,
    parent: &str,
    name: &str,
) -> Result<String, ApiError> {
    let parent = if parent.trim().is_empty() { "0" } else { parent.trim() };
    let parent_id: i64 = parent
        .parse()
        .map_err(|_| ApiError::bad_request("123 云盘的目录 ID 必须为数字（根目录为 0）"))?;
    if let Ok(items) = list_123_dir(client, token, parent).await {
        if let Some(id) = folder_id_named_123(&items, name) {
            return Ok(id);
        }
    }
    let payload = json!({
        "driveId": 0,
        "etag": "",
        "fileName": name,
        "parentFileId": parent_id,
        "size": 0,
        "type": 1
    });
    let body = request_123(
        client,
        reqwest::Method::POST,
        &format!("{API_123_B}/file/upload_request"),
        token,
        Some(payload),
    )
    .await?;
    if let Some(id) = body
        .pointer("/data/FileId")
        .or_else(|| body.pointer("/data/fileId"))
        .and_then(value_to_string)
        .filter(|s| !s.is_empty())
    {
        return Ok(id);
    }
    let items = list_123_dir(client, token, parent).await?;
    folder_id_named_123(&items, name)
        .ok_or_else(|| ApiError::BadGateway("123 创建目录后未能在父目录中确认该目录".to_string()))
}

pub(crate) async fn rename_123_file(
    client: &reqwest::Client,
    token: &str,
    file_id: &str,
    new_name: &str,
) -> Result<(), ApiError> {
    let fid: i64 = file_id
        .trim()
        .parse()
        .map_err(|_| ApiError::bad_request("123 云盘的文件 ID 必须为数字"))?;
    let payload = json!({
        "driveId": 0,
        "fileId": fid,
        "fileName": new_name
    });
    request_123(
        client,
        reqwest::Method::POST,
        &format!("{API_123_B}/file/rename"),
        token,
        Some(payload),
    )
    .await?;
    Ok(())
}

pub(crate) async fn move_123_file(
    client: &reqwest::Client,
    token: &str,
    file_id: &str,
    dest_dir: &str,
) -> Result<(), ApiError> {
    let fid: i64 = file_id
        .trim()
        .parse()
        .map_err(|_| ApiError::bad_request("123 云盘的文件 ID 必须为数字"))?;
    let pid: i64 = dest_dir
        .trim()
        .parse()
        .map_err(|_| ApiError::bad_request("123 云盘的目录 ID 必须为数字"))?;
    let payload = json!({
        "fileIdList": [{ "FileId": fid }],
        "parentFileId": pid
    });
    request_123(
        client,
        reqwest::Method::POST,
        &format!("{API_123_B}/file/mod_pid"),
        token,
        Some(payload),
    )
    .await?;
    Ok(())
}

pub(crate) async fn transfer_123(
    cookie: &str,
    share_code: &str,
    access_code: &str,
) -> Result<TransferResult, ApiError> {
    let client = http_client()?;
    let token = token_123(cookie)?;
    let item = fetch_123_share_first(&client, &token, share_code, access_code).await?;
    let file_id = item
        .get("FileId")
        .and_then(value_to_string)
        .ok_or_else(|| ApiError::BadGateway("123 分享条目缺少 FileId".to_string()))?;
    let file_name = item
        .get("FileName")
        .and_then(value_to_string)
        .unwrap_or_else(|| format!("123_{share_code}"));
    let file_size = item.get("Size").and_then(|v| v.as_i64()).unwrap_or(0);
    let etag = item
        .get("Etag")
        .and_then(value_to_string)
        .unwrap_or_default();
    let file_type = item.get("Type").and_then(|v| v.as_i64()).unwrap_or(0);
    let file_id_num: i64 = file_id.trim().parse().unwrap_or(0);

    let before: HashSet<String> = list_123_root(&client, &token)
        .await?
        .iter()
        .filter_map(|i| i.get("FileId").and_then(value_to_string))
        .collect();

    // 1) 提交转存任务（分享站「保存到网盘」同款 goapi copy/save）
    let mut payload = json!({
        "fileList": [{
            "fileID": file_id_num,
            "size": file_size,
            "etag": etag,
            "type": file_type,
            "parentFileID": 0,
            "fileName": file_name,
            "driveID": 0
        }],
        "shareKey": share_code,
        "currentLevel": 0,
        "superAdmin": Value::Null
    });
    if !access_code.trim().is_empty() {
        payload["sharePwd"] = Value::String(access_code.to_string());
    }
    let submit = request_123(
        &client,
        reqwest::Method::POST,
        API_123_SAVE,
        &token,
        Some(payload),
    )
    .await?;
    let task_id = submit
        .pointer("/data/taskID")
        .and_then(value_to_string)
        .or_else(|| submit.pointer("/data/taskId").and_then(value_to_string))
        .ok_or_else(|| {
            ApiError::BadGateway(format!(
                "123 转存提交未返回任务 ID：{}",
                api_message(&submit, "未知错误")
            ))
        })?;

    // 2) 轮询任务：完成后 status=2 且 errorCode=0
    let mut done = false;
    for _ in 0..20 {
        tokio::time::sleep(Duration::from_millis(1500)).await;
        let url = format!("{API_123_SAVE_TASK}?taskID={}", url_encode(&task_id));
        let status = request_123(&client, reqwest::Method::GET, &url, &token, None).await?;
        let error_code = status
            .pointer("/data/errorCode")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        if error_code != 0 {
            let reason = status
                .pointer("/data/reason")
                .and_then(value_to_string)
                .unwrap_or_default();
            return Err(ApiError::BadGateway(format!(
                "123 转存任务失败（{error_code}）：{reason}"
            )));
        }
        if status.pointer("/data/status").and_then(|v| v.as_i64()) == Some(2) {
            done = true;
            break;
        }
    }
    if !done {
        return Err(ApiError::BadGateway(
            "123 转存任务超时未完成，请稍后重试".to_string(),
        ));
    }

    // 3) 任务不回报新文件 ID：对根目录做前后差集解析
    let after = list_123_root(&client, &token).await?;
    let mut new_item: Option<Value> = None;
    for item in after {
        let id = item
            .get("FileId")
            .and_then(value_to_string)
            .unwrap_or_default();
        if id.is_empty() || before.contains(&id) {
            continue;
        }
        let same_name =
            item.get("FileName").and_then(value_to_string).as_deref() == Some(file_name.as_str());
        if same_name {
            new_item = Some(item);
            break;
        }
        if new_item.is_none() {
            new_item = Some(item);
        }
    }
    let new_item = new_item.ok_or_else(|| {
        ApiError::BadGateway("123 转存已完成，但未能在根目录定位到新文件".to_string())
    })?;
    let new_id = new_item
        .get("FileId")
        .and_then(value_to_string)
        .unwrap_or(file_id);
    let new_name = new_item
        .get("FileName")
        .and_then(value_to_string)
        .unwrap_or(file_name);
    Ok(TransferResult {
        remote_file_id: new_id,
        remote_name: new_name,
        remote_pickcode: String::new(),
    })
}

pub(crate) fn percent_decode(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok()?;
                let value = u8::from_str_radix(hex, 16).ok()?;
                out.push(value);
                i += 3;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

/// DownloadUrl 可能形如 `https://.../x?params=<base64(真实直链)>`，解包出真实直链。
pub(crate) fn unwrap_123_download(raw: &str) -> String {
    if let Some(idx) = raw.find("params=") {
        let rest = &raw[idx + "params=".len()..];
        let value = rest.split('&').next().unwrap_or("");
        if let Some(param) = percent_decode(value) {
            if let Ok(bytes) = B64.decode(param.trim()) {
                if let Ok(text) = String::from_utf8(bytes) {
                    if text.starts_with("http") {
                        return text;
                    }
                }
            }
        }
    }
    raw.to_string()
}

pub(crate) async fn play_123(
    cookie: &str,
    file_id: &str,
    meta: Option<&FileMeta>,
) -> Result<PlayInfo, ApiError> {
    let client = http_client()?;
    let token = token_123(cookie)?;
    let fid: i64 = file_id
        .trim()
        .parse()
        .map_err(|_| ApiError::bad_request("123 云盘的文件 ID 必须为数字"))?;
    let payload = if let Some(m) = meta {
        json!({
            "driveId": 0,
            "etag": m.etag,
            "fileId": fid,
            "fileName": m.file_name,
            "s3keyFlag": m.s3key_flag,
            "size": m.size,
            "type": 0
        })
    } else {
        let items = list_123_root(&client, &token).await?;
        let found = items
            .into_iter()
            .find(|i| i.get("FileId").and_then(|v| v.as_i64()) == Some(fid));
        match found {
            Some(item) => json!({
                "driveId": 0,
                "etag": item.get("Etag").and_then(value_to_string).unwrap_or_default(),
                "fileId": fid,
                "fileName": item.get("FileName").and_then(value_to_string).unwrap_or_default(),
                "s3keyFlag": item.get("S3KeyFlag").and_then(value_to_string).unwrap_or_default(),
                "size": item.get("Size").and_then(|v| v.as_i64()).unwrap_or(0),
                "type": 0
            }),
            None => json!({
                "driveId": 0,
                "etag": "",
                "fileId": fid,
                "fileName": "",
                "s3keyFlag": "",
                "size": 0,
                "type": 0
            }),
        }
    };
    let body = request_123(
        &client,
        reqwest::Method::POST,
        &format!("{API_123_B}/file/download_info"),
        &token,
        Some(payload),
    )
    .await?;
    let raw_url = body
        .pointer("/data/DownloadUrl")
        .and_then(|v| v.as_str())
        .or_else(|| body.pointer("/data/DownloadURL").and_then(|v| v.as_str()))
        .map(|s| s.to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            ApiError::BadGateway("123 未返回可用的下载直链（接口字段可能已调整）".to_string())
        })?;
    Ok(PlayInfo {
        url: unwrap_123_download(&raw_url),
        expires_hint: "123 直链约 15 分钟有效，过期请重新获取".to_string(),
        mock: false,
    })
}

pub(crate) async fn delete_123(cookie: &str, file_id: &str) -> Result<(), ApiError> {
    let client = http_client()?;
    let token = token_123(cookie)?;
    let fid: i64 = file_id
        .trim()
        .parse()
        .map_err(|_| ApiError::bad_request("123 云盘的文件 ID 必须为数字"))?;
    let items = list_123_root(&client, &token).await?;
    let found = items
        .into_iter()
        .find(|i| i.get("FileId").and_then(|v| v.as_i64()) == Some(fid));
    let Some(item) = found else {
        // 找不到目标时不能当成已删除：否则调用方会把清理收据误标为 cleaned
        return Err(ApiError::BadGateway(
            "123 云盘根目录未找到要清理的文件（文件可能已被移动/删除，请到 123 网盘确认）".to_string(),
        ));
    };
    let payload = json!({
        "driveId": 0,
        "operation": true,
        "fileTrashInfoList": [item]
    });
    request_123(
        &client,
        reqwest::Method::POST,
        &format!("{API_123_B}/file/trash"),
        &token,
        Some(payload),
    )
    .await?;
    Ok(())
}

/// 123 创建分享：`POST www.123pan.com/api/share/create`（JSON：shareName / expiration / fileIds / shareType）。
pub(crate) async fn create_share_123(
    cookie: &str,
    file_id: &str,
    file_name: &str,
) -> Result<ShareResult, ApiError> {
    let client = http_client()?;
    let token = token_123(cookie)?;
    let fid: i64 = file_id
        .trim()
        .parse()
        .map_err(|_| ApiError::bad_request("123 云盘的文件 ID 必须为数字"))?;
    let name = if file_name.trim().is_empty() {
        "STRM 资源分享"
    } else {
        file_name.trim()
    };
    let payload = json!({
        "shareName": name,
        "expiration": 0,
        "fileIds": [fid],
        "shareType": 1
    });
    let body = request_123(
        &client,
        reqwest::Method::POST,
        "https://www.123pan.com/api/share/create",
        &token,
        Some(payload),
    )
    .await?;
    let data = body.get("data").cloned().unwrap_or(Value::Null);
    let share_key = data
        .get("ShareKey")
        .and_then(value_to_string)
        .or_else(|| data.get("shareKey").and_then(value_to_string))
        .unwrap_or_default();
    if share_key.trim().is_empty() {
        return Err(ApiError::BadGateway(
            "123 云盘未返回分享码（接口可能已调整），请稍后重试或改用手工分享".to_string(),
        ));
    }
    let pwd = data
        .get("SharePwd")
        .and_then(value_to_string)
        .or_else(|| data.get("sharePwd").and_then(value_to_string))
        .unwrap_or_default();
    Ok(ShareResult {
        share_url: format!("https://www.123pan.com/s/{}.html", share_key.trim()),
        access_code: pwd.trim().to_string(),
    })
}
