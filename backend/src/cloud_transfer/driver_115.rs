//! 115 网盘驱动：分享快照 / 转存 / 直链 / 删除 / 创建分享。
use super::*;

/// 拉取 115 分享快照（先试 115cdn.com 的新域名，失败回退 webapi.115.com）。
pub(crate) async fn fetch_115_share_snap(
    client: &reqwest::Client,
    cookie: &str,
    share_code: &str,
    receive_code: &str,
) -> Result<Value, ApiError> {
    let referer = format!("https://115cdn.com/s/{share_code}?password={receive_code}&");
    let query = format!(
        "share_code={}&receive_code={}&cid=0&limit=100&offset=0&format=json&asc=0",
        url_encode(share_code),
        url_encode(receive_code)
    );
    let mut last_err = String::from("未知错误");
    for host in [
        "https://115cdn.com/webapi/share/snap",
        "https://webapi.115.com/share/snap",
    ] {
        let url = format!("{host}?{query}");
        let resp = match client
            .get(&url)
            .header("Cookie", cookie)
            .header("User-Agent", UA_115)
            .header("Referer", &referer)
            .header("Accept", "application/json;charset=UTF-8")
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) => {
                last_err = format!("{e}");
                continue;
            }
        };
        let status = resp.status();
        if !status.is_success() {
            last_err = format!("HTTP {}", status.as_u16());
            continue;
        }
        let body: Value = match resp.json().await {
            Ok(b) => b,
            Err(e) => {
                last_err = format!("解析响应失败：{e}");
                continue;
            }
        };
        if !is_state_ok(&body) {
            return Err(ApiError::BadGateway(format!(
                "115 获取分享信息失败：{}",
                api_message(&body, "未知错误")
            )));
        }
        let has_items = body
            .pointer("/data/list")
            .and_then(|v| v.as_array())
            .map(|a| !a.is_empty())
            .unwrap_or(false);
        if has_items {
            return Ok(body);
        }
        last_err = "分享内容为空".to_string();
    }
    Err(ApiError::BadGateway(format!("115 获取分享信息失败：{last_err}")))
}

pub(crate) async fn get_115_json(
    client: &reqwest::Client,
    url: &str,
    cookie: &str,
) -> Result<Value, ApiError> {
    let resp = client
        .get(url)
        .header("Cookie", cookie)
        .header("User-Agent", UA_115)
        .header("Accept", "application/json;charset=UTF-8")
        .send()
        .await
        .map_err(|e| ApiError::BadGateway(format!("请求 115 接口失败：{e}")))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(ApiError::BadGateway(format!(
            "115 接口返回 HTTP {}（Cookie 可能已失效）",
            status.as_u16()
        )));
    }
    resp.json::<Value>()
        .await
        .map_err(|e| ApiError::BadGateway(format!("解析 115 响应失败：{e}")))
}

/// 列出 115 本人网盘目录（`cid=0` 为根目录），自动翻页；超过 10000 条时报错而不是返回不完整列表。
pub(crate) async fn list_115_dir(
    client: &reqwest::Client,
    cookie: &str,
    cid: &str,
) -> Result<Vec<Value>, ApiError> {
    const MAX_PAGES: usize = 100;
    let mut out: Vec<Value> = Vec::new();
    for page in 0..MAX_PAGES {
        let offset = page * 100;
        let url = format!(
            "https://webapi.115.com/files?aid=1&cid={}&o=user_ptime&asc=0&show_dir=1&limit=100&offset={offset}&snap=0&natsort=0&record_open_time=1&format=json&fc_mix=0",
            url_encode(cid)
        );
        let body = get_115_json(client, &url, cookie).await?;
        if !is_state_ok(&body) {
            return Err(ApiError::BadGateway(format!(
                "115 读取网盘目录失败：{}",
                api_message(&body, "未知错误")
            )));
        }
        let items = body
            .get("data")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        let page_len = items.len();
        out.extend(items);
        if page_len < 100 {
            return Ok(out);
        }
    }
    Err(ApiError::BadGateway(
        "115 目录条目超过分页上限（10000 条），已中止以避免误判文件被删除".to_string(),
    ))
}

/// 115 根目录下确保存在名为 `name` 的目录，返回其 cid（115 根目录不能直接放文件）。
pub(crate) async fn ensure_115_folder(
    client: &reqwest::Client,
    cookie: &str,
    name: &str,
) -> Result<String, ApiError> {
    if let Ok(items) = list_115_dir(client, cookie, "0").await {
        for item in &items {
            let fid = item
                .get("fid")
                .and_then(value_to_string)
                .unwrap_or_default();
            let is_dir = fid.is_empty() || fid == "0";
            if is_dir && item.get("n").and_then(value_to_string).as_deref() == Some(name) {
                if let Some(cid) = item.get("cid").and_then(value_to_string) {
                    if !cid.is_empty() && cid != "0" {
                        return Ok(cid);
                    }
                }
            }
        }
    }
    let resp = client
        .post("https://webapi.115.com/files/add")
        .header("Cookie", cookie)
        .header("User-Agent", UA_115)
        .header("Accept", "application/json;charset=UTF-8")
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(format!("pid=0&cname={}", url_encode(name)))
        .send()
        .await
        .map_err(|e| ApiError::BadGateway(format!("请求 115 创建转存目录失败：{e}")))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(ApiError::BadGateway(format!(
            "115 创建转存目录返回 HTTP {}（Cookie 可能已失效）",
            status.as_u16()
        )));
    }
    let body: Value = resp
        .json()
        .await
        .map_err(|e| ApiError::BadGateway(format!("解析 115 创建目录响应失败：{e}")))?;
    if !is_state_ok(&body) {
        return Err(ApiError::BadGateway(format!(
            "115 创建转存目录失败：{}",
            api_message(&body, "未知错误")
        )));
    }
    body.get("cid")
        .and_then(value_to_string)
        .filter(|s| !s.is_empty() && s != "0")
        .or_else(|| {
            body.pointer("/data/cid")
                .and_then(value_to_string)
                .filter(|s| !s.is_empty() && s != "0")
        })
        .ok_or_else(|| ApiError::BadGateway("115 创建目录未返回目录 ID".to_string()))
}

fn folder_cid_named(items: &[Value], name: &str) -> Option<String> {
    items.iter().find_map(|item| {
        let fid = item.get("fid").and_then(value_to_string).unwrap_or_default();
        let is_file = !fid.is_empty() && fid != "0";
        if is_file || item.get("n").and_then(value_to_string).as_deref() != Some(name) {
            return None;
        }
        item.get("cid")
            .and_then(value_to_string)
            .filter(|s| !s.is_empty() && s != "0")
    })
}

async fn post_115_form(
    client: &reqwest::Client,
    cookie: &str,
    url: &str,
    form: String,
) -> Result<Value, ApiError> {
    let resp = client
        .post(url)
        .header("Cookie", cookie)
        .header("User-Agent", UA_115)
        .header("Accept", "application/json;charset=UTF-8")
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(form)
        .send()
        .await
        .map_err(|e| ApiError::BadGateway(format!("请求 115 接口失败：{e}")))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(ApiError::BadGateway(format!(
            "115 接口返回 HTTP {}（Cookie 可能已失效）",
            status.as_u16()
        )));
    }
    let body: Value = resp
        .json()
        .await
        .map_err(|e| ApiError::BadGateway(format!("解析 115 响应失败：{e}")))?;
    if !is_state_ok(&body) {
        return Err(ApiError::BadGateway(format!(
            "115 操作失败：{}",
            api_message(&body, "未知错误")
        )));
    }
    Ok(body)
}

/// 在任意 115 父目录下确保子目录存在，返回子目录 cid。
pub(crate) async fn ensure_115_folder_in(
    client: &reqwest::Client,
    cookie: &str,
    parent: &str,
    name: &str,
) -> Result<String, ApiError> {
    let parent = if parent.trim().is_empty() { "0" } else { parent.trim() };
    if let Ok(items) = list_115_dir(client, cookie, parent).await {
        if let Some(cid) = folder_cid_named(&items, name) {
            return Ok(cid);
        }
    }
    let form = format!(
        "pid={}&cname={}",
        url_encode(parent),
        url_encode(name)
    );
    let body = post_115_form(client, cookie, "https://webapi.115.com/files/add", form).await?;
    if let Some(cid) = body
        .get("cid")
        .and_then(value_to_string)
        .filter(|s| !s.is_empty() && s != "0")
        .or_else(|| {
            body.pointer("/data/cid")
                .and_then(value_to_string)
                .filter(|s| !s.is_empty() && s != "0")
        })
        .or_else(|| {
            body.pointer("/data/cid/cid")
                .and_then(value_to_string)
                .filter(|s| !s.is_empty() && s != "0")
        })
    {
        return Ok(cid);
    }
    let items = list_115_dir(client, cookie, parent).await?;
    folder_cid_named(&items, name)
        .ok_or_else(|| ApiError::BadGateway("115 创建目录后未能在父目录中确认该目录".to_string()))
}

pub(crate) async fn rename_115_file(
    client: &reqwest::Client,
    cookie: &str,
    file_id: &str,
    new_name: &str,
) -> Result<(), ApiError> {
    let form = format!(
        "fid={}&file_name={}&files_new_name[{}]={}",
        url_encode(file_id),
        url_encode(new_name),
        url_encode(file_id),
        url_encode(new_name)
    );
    post_115_form(client, cookie, "https://webapi.115.com/files/batch_rename", form)
        .await
        .map(|_| ())
}

pub(crate) async fn move_115_file(
    client: &reqwest::Client,
    cookie: &str,
    file_id: &str,
    dest_dir: &str,
) -> Result<(), ApiError> {
    let form = format!(
        "pid={}&fid[0]={}",
        url_encode(dest_dir),
        url_encode(file_id)
    );
    post_115_form(client, cookie, "https://webapi.115.com/files/move", form)
        .await
        .map(|_| ())
}

pub(crate) fn file_ids_115(items: &[Value]) -> HashSet<String> {
    items
        .iter()
        .filter_map(|item| item.get("fid").and_then(value_to_string))
        .filter(|fid| !fid.is_empty() && fid != "0")
        .collect()
}

pub(crate) async fn transfer_115(
    cookie: &str,
    share_code: &str,
    access_code: &str,
) -> Result<TransferResult, ApiError> {
    let client = http_client()?;
    let snap = fetch_115_share_snap(&client, cookie, share_code, access_code).await?;
    let list = snap
        .pointer("/data/list")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let first = list
        .iter()
        .find(|item| {
            let fid = item
                .get("fid")
                .and_then(value_to_string)
                .unwrap_or_default();
            !fid.is_empty() && fid != "0"
        })
        .or_else(|| list.first())
        .ok_or_else(|| ApiError::BadGateway("115 分享内容为空".to_string()))?;
    let fid = first
        .get("fid")
        .and_then(value_to_string)
        .filter(|s| !s.is_empty() && s != "0")
        .or_else(|| first.get("cid").and_then(value_to_string))
        .ok_or_else(|| ApiError::BadGateway("115 分享条目缺少文件 ID".to_string()))?;
    let name = first
        .get("n")
        .and_then(value_to_string)
        .unwrap_or_else(|| format!("115_{share_code}"));
    let sha1 = first
        .get("sha")
        .and_then(value_to_string)
        .unwrap_or_default();

    // 1) 目标目录：本人网盘根目录下的「面板转存」
    let folder_cid = ensure_115_folder(&client, cookie, FOLDER_115).await?;
    let before = list_115_dir(&client, cookie, &folder_cid)
        .await
        .map(|items| file_ids_115(&items))
        .unwrap_or_default();

    // 2) 转存（分享接收）
    let referer = format!("https://115cdn.com/s/{share_code}?password={access_code}&");
    let form = format!(
        "share_code={}&receive_code={}&file_id={}&cid={}",
        url_encode(share_code),
        url_encode(access_code),
        url_encode(&fid),
        url_encode(&folder_cid)
    );
    let resp = client
        .post("https://webapi.115.com/share/receive")
        .header("Cookie", cookie)
        .header("User-Agent", UA_115)
        .header("Referer", &referer)
        .header("Accept", "application/json;charset=UTF-8")
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(form)
        .send()
        .await
        .map_err(|e| ApiError::BadGateway(format!("请求 115 转存失败：{e}")))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(ApiError::BadGateway(format!(
            "115 转存返回 HTTP {}（Cookie 可能已失效）",
            status.as_u16()
        )));
    }
    let result: Value = resp
        .json()
        .await
        .map_err(|e| ApiError::BadGateway(format!("解析 115 转存响应失败：{e}")))?;
    if !is_state_ok(&result) {
        return Err(ApiError::BadGateway(format!(
            "115 转存失败：{}（Cookie 可能已失效）",
            api_message(&result, "未知错误")
        )));
    }

    // 3) 转存响应不返回新文件 ID：轮询目标目录，按 sha1 / 文件名找到新文件的 fid 与 pickcode
    for _ in 0..6 {
        tokio::time::sleep(Duration::from_millis(1500)).await;
        let items = match list_115_dir(&client, cookie, &folder_cid).await {
            Ok(v) => v,
            Err(_) => continue,
        };
        for item in &items {
            let item_fid = item
                .get("fid")
                .and_then(value_to_string)
                .unwrap_or_default();
            if item_fid.is_empty() || item_fid == "0" || before.contains(&item_fid) {
                continue;
            }
            let item_name = item
                .get("n")
                .and_then(value_to_string)
                .unwrap_or_default();
            let item_sha = item
                .get("sha")
                .and_then(value_to_string)
                .unwrap_or_default();
            let same = (!sha1.is_empty() && item_sha.eq_ignore_ascii_case(&sha1))
                || (!item_name.is_empty() && item_name == name);
            if same {
                let pc = item
                    .get("pc")
                    .and_then(value_to_string)
                    .unwrap_or_default();
                if !pc.is_empty() {
                    return Ok(TransferResult {
                        remote_file_id: item_fid,
                        remote_name: item_name,
                        remote_pickcode: pc,
                    });
                }
            }
        }
    }
    Err(ApiError::BadGateway(
        "115 转存已提交，但在目标目录「面板转存」中未能定位到新文件（转存可能仍在处理中，请稍后重试）".to_string(),
    ))
}

pub(crate) async fn play_115(cookie: &str, pickcode: &str) -> Result<PlayInfo, ApiError> {
    let client = http_client()?;
    let key = crypto_m115::generate_key();
    let payload = json!({ "pickcode": pickcode }).to_string();
    let data = crypto_m115::encode(payload.as_bytes(), &key);
    let t = Utc::now().timestamp();
    let resp = client
        .post(format!("https://proapi.115.com/app/chrome/downurl?t={t}"))
        .header("Cookie", cookie)
        .header("User-Agent", UA_115)
        .header("Accept", "application/json")
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(format!("data={}", url_encode(&data)))
        .send()
        .await
        .map_err(|e| ApiError::BadGateway(format!("请求 115 下载直链失败：{e}")))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(ApiError::BadGateway(format!(
            "115 下载直链接口返回 HTTP {}（Cookie 可能已失效）",
            status.as_u16()
        )));
    }
    let body: Value = resp
        .json()
        .await
        .map_err(|e| ApiError::BadGateway(format!("解析 115 下载直链响应失败：{e}")))?;
    if !is_state_ok(&body) {
        return Err(ApiError::BadGateway(format!(
            "115 获取下载直链失败：{}",
            api_message(&body, "未知错误")
        )));
    }
    let encoded = body
        .get("data")
        .and_then(|v| v.as_str())
        .ok_or_else(|| ApiError::BadGateway("115 下载直链响应缺少加密数据".to_string()))?;
    let plain = crypto_m115::decode(encoded, &key)
        .map_err(|e| ApiError::BadGateway(format!("115 下载直链解密失败：{e}")))?;
    let info: Value = serde_json::from_slice(&plain)
        .map_err(|e| ApiError::BadGateway(format!("解析 115 下载直链明文失败：{e}")))?;
    let url = info
        .as_object()
        .and_then(|map| map.values().next())
        .and_then(|entry| {
            entry
                .pointer("/url/url")
                .and_then(|v| v.as_str())
                .or_else(|| entry.get("url").and_then(|v| v.as_str()))
        })
        .map(|s| s.to_string())
        .filter(|s| s.starts_with("http"))
        .ok_or_else(|| {
            ApiError::BadGateway(
                "115 未返回可用的下载直链（文件可能不支持直链，或接口字段已调整）".to_string(),
            )
        })?;
    Ok(PlayInfo {
        url,
        expires_hint: "115 直链有时效且可能校验来源，过期请重新获取；无法播放时请改用网盘客户端"
            .to_string(),
        mock: false,
    })
}

pub(crate) async fn delete_115(cookie: &str, fid: &str) -> Result<(), ApiError> {
    let client = http_client()?;
    let resp = client
        .post("https://webapi.115.com/rb/delete")
        .header("Cookie", cookie)
        .header("User-Agent", UA_115)
        .header("Accept", "application/json;charset=UTF-8")
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(format!("fid%5B0%5D={}", url_encode(fid)))
        .send()
        .await
        .map_err(|e| ApiError::BadGateway(format!("请求 115 删除副本失败：{e}")))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(ApiError::BadGateway(format!(
            "115 删除副本返回 HTTP {}（Cookie 可能已失效）",
            status.as_u16()
        )));
    }
    let body: Value = resp
        .json()
        .await
        .map_err(|e| ApiError::BadGateway(format!("解析 115 删除响应失败：{e}")))?;
    if !is_state_ok(&body) {
        return Err(ApiError::BadGateway(format!(
            "115 删除用户副本失败：{}",
            api_message(&body, "未知错误")
        )));
    }
    Ok(())
}

/// 115 创建分享：`POST webapi.115.com/share/send`（form：user_id / ignore_warn / file_ids）。
pub(crate) async fn create_share_115(
    cookie: &str,
    fid: &str,
    _remote_pickcode: &str,
) -> Result<ShareResult, ApiError> {
    let client = http_client()?;
    let uid = cookie_get(cookie, "UID")
        .ok_or_else(|| ApiError::bad_request("115 网盘 CK 中缺少 UID，无法自动创建分享链接"))?;
    let form = format!(
        "user_id={}&ignore_warn=1&file_ids={}",
        url_encode(&uid),
        url_encode(fid)
    );
    let resp = client
        .post("https://webapi.115.com/share/send")
        .header("Cookie", cookie)
        .header("User-Agent", UA_115)
        .header("Accept", "application/json;charset=UTF-8")
        .header("Referer", "https://115cdn.com/")
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(form)
        .send()
        .await
        .map_err(|e| ApiError::BadGateway(format!("请求 115 创建分享失败：{e}")))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(ApiError::BadGateway(format!(
            "115 创建分享返回 HTTP {}（Cookie 可能已失效）",
            status.as_u16()
        )));
    }
    let body: Value = resp
        .json()
        .await
        .map_err(|e| ApiError::BadGateway(format!("解析 115 创建分享响应失败：{e}")))?;
    if !is_state_ok(&body) {
        return Err(ApiError::BadGateway(format!(
            "115 创建分享失败：{}",
            api_message(&body, "未知错误")
        )));
    }
    let data = body.get("data").cloned().unwrap_or(Value::Null);
    let share_code = data
        .get("share_code")
        .and_then(value_to_string)
        .or_else(|| body.get("share_code").and_then(value_to_string))
        .unwrap_or_default();
    if share_code.trim().is_empty() {
        return Err(ApiError::BadGateway(
            "115 未返回分享码（接口可能已调整），请稍后重试或改用手工分享".to_string(),
        ));
    }
    let access_code = data
        .get("receive_code")
        .and_then(value_to_string)
        .or_else(|| body.get("receive_code").and_then(value_to_string))
        .unwrap_or_default();
    Ok(ShareResult {
        share_url: format!("https://115cdn.com/s/{}", share_code.trim()),
        access_code: access_code.trim().to_string(),
    })
}
