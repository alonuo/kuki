use gloo_net::http::{Request, RequestBuilder, Response};
use serde::de::DeserializeOwned;
use serde::Serialize;

use crate::types::*;

const CSRF_HEADER: &str = "x-requested-with";
const CSRF_VALUE: &str = "kuki";

#[derive(serde::Deserialize)]
struct ErrorBody {
    error: String,
}

fn net_err(err: gloo_net::Error) -> String {
    format!("网络错误：{err}")
}

async fn parse<T: DeserializeOwned>(resp: Response) -> Result<T, String> {
    let status = resp.status();
    if (200..300).contains(&status) {
        resp.json::<T>()
            .await
            .map_err(|e| format!("解析响应失败：{e}"))
    } else {
        match resp.json::<ErrorBody>().await {
            Ok(body) => Err(body.error),
            Err(_) => Err(format!("请求失败（HTTP {status}）")),
        }
    }
}

async fn get_json<T: DeserializeOwned>(url: &str) -> Result<T, String> {
    let resp = Request::get(url)
        .header(CSRF_HEADER, CSRF_VALUE)
        .send()
        .await
        .map_err(net_err)?;
    parse(resp).await
}

async fn send_json<T: DeserializeOwned>(
    builder: RequestBuilder,
    body: &impl Serialize,
) -> Result<T, String> {
    let data = serde_json::to_string(body).map_err(|e| e.to_string())?;
    let request = builder
        .header(CSRF_HEADER, CSRF_VALUE)
        .header("content-type", "application/json")
        .body(data)
        .map_err(|e| format!("构建请求失败：{e}"))?;
    let resp = request.send().await.map_err(net_err)?;
    parse(resp).await
}

async fn send_empty<T: DeserializeOwned>(builder: RequestBuilder) -> Result<T, String> {
    let resp = builder
        .header(CSRF_HEADER, CSRF_VALUE)
        .send()
        .await
        .map_err(net_err)?;
    parse(resp).await
}

fn ok_unit<T>(result: Result<T, String>) -> Result<(), String> {
    result.map(|_| ())
}


// ---------------- 认证 ----------------

pub async fn me() -> Result<Option<Me>, String> {
    let resp = Request::get("/api/auth/me")
        .header(CSRF_HEADER, CSRF_VALUE)
        .send()
        .await
        .map_err(net_err)?;
    let status = resp.status();
    if status == 401 {
        return Ok(None);
    }
    if (200..300).contains(&status) {
        return resp
            .json::<Me>()
            .await
            .map(Some)
            .map_err(|e| format!("解析响应失败：{e}"));
    }
    Err(format!("请求失败（HTTP {status}）"))
}

pub async fn login(identifier: &str, password: &str) -> Result<Me, String> {
    send_json(
        Request::post("/api/auth/login"),
        &serde_json::json!({ "identifier": identifier, "password": password }),
    )
    .await
}

pub async fn register(username: &str, email: &str, password: &str) -> Result<Me, String> {
    send_json(
        Request::post("/api/auth/register"),
        &serde_json::json!({ "username": username, "email": email, "password": password }),
    )
    .await
}

pub async fn logout() -> Result<(), String> {
    ok_unit(send_empty::<serde_json::Value>(Request::post("/api/auth/logout")).await)
}

pub async fn change_password(old_password: &str, new_password: &str) -> Result<(), String> {
    ok_unit(
        send_json::<serde_json::Value>(
            Request::post("/api/auth/change-password"),
            &serde_json::json!({ "old_password": old_password, "new_password": new_password }),
        )
        .await,
    )
}

pub async fn forgot_password(email: &str) -> Result<ForgotResp, String> {
    send_json(
        Request::post("/api/auth/forgot-password"),
        &serde_json::json!({ "email": email }),
    )
    .await
}

pub async fn reset_password(token: &str, new_password: &str) -> Result<(), String> {
    ok_unit(
        send_json::<serde_json::Value>(
            Request::post("/api/auth/reset-password"),
            &serde_json::json!({ "token": token, "new_password": new_password }),
        )
        .await,
    )
}

// ---------------- 用户管理 ----------------

pub async fn list_users(q: &str) -> Result<Vec<UserDto>, String> {
    let query = js_sys::encode_uri_component(q)
        .as_string()
        .unwrap_or_default();
    get_json(&format!("/api/users?q={query}")).await
}

pub async fn create_user(
    username: &str,
    email: &str,
    password: &str,
    status: &str,
    role_ids: &[i64],
) -> Result<UserDto, String> {
    send_json(
        Request::post("/api/users"),
        &serde_json::json!({
            "username": username,
            "email": email,
            "password": password,
            "status": status,
            "role_ids": role_ids
        }),
    )
    .await
}

pub async fn update_user(
    id: i64,
    username: &str,
    email: &str,
    password: Option<&str>,
    status: &str,
) -> Result<UserDto, String> {
    let mut body = serde_json::json!({
        "username": username,
        "email": email,
        "status": status
    });
    if let Some(pw) = password {
        body["password"] = serde_json::Value::String(pw.to_string());
    }
    send_json(Request::patch(&format!("/api/users/{id}")), &body).await
}

pub async fn delete_user(id: i64) -> Result<(), String> {
    ok_unit(send_empty::<serde_json::Value>(Request::delete(&format!("/api/users/{id}"))).await)
}

pub async fn set_user_roles(id: i64, role_ids: &[i64]) -> Result<(), String> {
    ok_unit(
        send_json::<serde_json::Value>(
            Request::put(&format!("/api/users/{id}/roles")),
            &serde_json::json!({ "role_ids": role_ids }),
        )
        .await,
    )
}

// ---------------- 角色与权限 ----------------

pub async fn list_roles() -> Result<Vec<RoleDto>, String> {
    get_json("/api/roles").await
}

pub async fn list_permissions() -> Result<Vec<PermissionDto>, String> {
    get_json("/api/permissions").await
}

pub async fn create_role(
    name: &str,
    description: &str,
    permission_codes: &[String],
) -> Result<RoleDto, String> {
    send_json(
        Request::post("/api/roles"),
        &serde_json::json!({
            "name": name,
            "description": description,
            "permission_codes": permission_codes
        }),
    )
    .await
}

pub async fn update_role(
    id: i64,
    description: &str,
    permission_codes: Option<Vec<String>>,
) -> Result<RoleDto, String> {
    let mut body = serde_json::json!({ "description": description });
    if let Some(codes) = permission_codes {
        body["permission_codes"] = serde_json::json!(codes);
    }
    send_json(Request::put(&format!("/api/roles/{id}")), &body).await
}

pub async fn delete_role(id: i64) -> Result<(), String> {
    ok_unit(send_empty::<serde_json::Value>(Request::delete(&format!("/api/roles/{id}"))).await)
}

// ---------------- 审计日志 ----------------

pub async fn list_audit(page: i64, limit: i64) -> Result<AuditPage, String> {
    get_json(&format!("/api/audit?page={page}&limit={limit}")).await
}

// ---------------- 网盘 CK ----------------

pub async fn list_cloud_accounts() -> Result<Vec<CloudAccountDto>, String> {
    get_json("/api/me/cloud").await
}

pub async fn bind_cloud_cookie(provider: &str, cookie: &str) -> Result<CloudAccountDto, String> {
    send_json(
        Request::put(&format!("/api/me/cloud/{provider}")),
        &serde_json::json!({ "cookie": cookie }),
    )
    .await
}

pub async fn unbind_cloud_cookie(provider: &str) -> Result<(), String> {
    ok_unit(
        send_empty::<serde_json::Value>(Request::delete(&format!("/api/me/cloud/{provider}"))).await,
    )
}

// ---------------- 影视资源 ----------------

pub async fn list_media(include_secret: bool) -> Result<Vec<MediaDto>, String> {
    if include_secret {
        get_json("/api/media?include_secret=true").await
    } else {
        get_json("/api/media").await
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn create_media(
    title: &str,
    category: &str,
    provider: &str,
    share_url: &str,
    access_code: &str,
    description: &str,
    poster_url: &str,
) -> Result<MediaDto, String> {
    send_json(
        Request::post("/api/media"),
        &serde_json::json!({
            "title": title,
            "category": category,
            "provider": provider,
            "share_url": share_url,
            "access_code": access_code,
            "description": description,
            "poster_url": poster_url
        }),
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn update_media(
    id: i64,
    title: &str,
    category: &str,
    provider: &str,
    share_url: &str,
    access_code: &str,
    description: &str,
    poster_url: &str,
) -> Result<MediaDto, String> {
    send_json(
        Request::put(&format!("/api/media/{id}")),
        &serde_json::json!({
            "title": title,
            "category": category,
            "provider": provider,
            "share_url": share_url,
            "access_code": access_code,
            "description": description,
            "poster_url": poster_url
        }),
    )
    .await
}

pub async fn delete_media(id: i64) -> Result<(), String> {
    ok_unit(send_empty::<serde_json::Value>(Request::delete(&format!("/api/media/{id}"))).await)
}

pub async fn fetch_media(id: i64) -> Result<FetchResp, String> {
    send_json(
        Request::post(&format!("/api/media/{id}/fetch")),
        &serde_json::json!({}),
    )
    .await
}

// ---------------- 接收 / 看完 / 清理 ----------------

pub async fn receive_media(id: i64) -> Result<FetchResp, String> {
    send_json(
        Request::post(&format!("/api/media/{id}/receive")),
        &serde_json::json!({}),
    )
    .await
}

pub async fn mark_media_watched(id: i64) -> Result<(), String> {
    ok_unit(
        send_json::<serde_json::Value>(
            Request::post(&format!("/api/media/{id}/watched")),
            &serde_json::json!({}),
        )
        .await,
    )
}

pub async fn cleanup_media(id: i64) -> Result<(), String> {
    ok_unit(
        send_json::<serde_json::Value>(
            Request::post(&format!("/api/media/{id}/cleanup")),
            &serde_json::json!({}),
        )
        .await,
    )
}

// ---------------- TMDB 刮削（管理员） ----------------

pub async fn tmdb_search(query: &str, media_type: &str) -> Result<Vec<TmdbItem>, String> {
    let q = js_sys::encode_uri_component(query)
        .as_string()
        .unwrap_or_default();
    let t = js_sys::encode_uri_component(media_type)
        .as_string()
        .unwrap_or_default();
    get_json(&format!("/api/tmdb/search?query={q}&media_type={t}")).await
}

// ---------------- 网盘挂载（管理员） ----------------

pub async fn list_mounts() -> Result<Vec<CloudMountDto>, String> {
    get_json("/api/mounts").await
}

pub async fn create_mount(
    name: &str,
    provider: &str,
    remote_root: &str,
    mount_path: &str,
) -> Result<CloudMountDto, String> {
    send_json(
        Request::post("/api/mounts"),
        &serde_json::json!({
            "name": name,
            "provider": provider,
            "remote_root": remote_root,
            "mount_path": mount_path
        }),
    )
    .await
}

pub async fn update_mount(
    id: i64,
    name: &str,
    remote_root: &str,
    mount_path: &str,
    status: &str,
) -> Result<CloudMountDto, String> {
    send_json(
        Request::put(&format!("/api/mounts/{id}")),
        &serde_json::json!({
            "name": name,
            "remote_root": remote_root,
            "mount_path": mount_path,
            "status": status
        }),
    )
    .await
}

pub async fn delete_mount(id: i64) -> Result<(), String> {
    ok_unit(send_empty::<serde_json::Value>(Request::delete(&format!("/api/mounts/{id}"))).await)
}

pub async fn ls_mount(id: i64, dir: &str) -> Result<CloudLsResp, String> {
    let d = js_sys::encode_uri_component(dir)
        .as_string()
        .unwrap_or_default();
    get_json(&format!("/api/mounts/{id}/ls?dir={d}")).await
}

// ---------------- 转存 / 播放直链 ----------------

pub async fn transfer_media(id: i64) -> Result<(), String> {
    ok_unit(
        send_json::<serde_json::Value>(
            Request::post(&format!("/api/media/{id}/transfer")),
            &serde_json::json!({}),
        )
        .await,
    )
}

pub async fn play_media(id: i64) -> Result<PlayResp, String> {
    send_json(
        Request::post(&format!("/api/media/{id}/play")),
        &serde_json::json!({}),
    )
    .await
}

// ---------------- STRM 同步（管理员） ----------------

pub async fn list_strm_jobs() -> Result<Vec<StrmJobDto>, String> {
    get_json("/api/strm/jobs").await
}

pub async fn create_strm_job(body: &serde_json::Value) -> Result<StrmJobDto, String> {
    send_json(Request::post("/api/strm/jobs"), body).await
}

pub async fn update_strm_job(id: i64, body: &serde_json::Value) -> Result<StrmJobDto, String> {
    send_json(Request::put(&format!("/api/strm/jobs/{id}")), body).await
}

pub async fn delete_strm_job(id: i64) -> Result<(), String> {
    ok_unit(send_empty::<serde_json::Value>(Request::delete(&format!("/api/strm/jobs/{id}"))).await)
}

pub async fn run_strm_job(id: i64) -> Result<StrmRunResp, String> {
    send_json(
        Request::post(&format!("/api/strm/jobs/{id}/run")),
        &serde_json::json!({}),
    )
    .await
}

// ---------------- STRM 刮削规则与模板设置 ----------------

pub async fn get_strm_settings() -> Result<ScrapeSettingsDto, String> {
    get_json("/api/strm/settings").await
}

pub async fn update_strm_settings(body: &serde_json::Value) -> Result<ScrapeSettingsDto, String> {
    send_json(Request::put("/api/strm/settings"), body).await
}

pub async fn get_system_settings() -> Result<SystemSettingsDto, String> {
    get_json("/api/settings").await
}

pub async fn update_system_settings(body: &serde_json::Value) -> Result<SystemSettingsDto, String> {
    send_json(Request::put("/api/settings"), body).await
}

pub async fn list_strm_rules() -> Result<Vec<ScrapeRuleDto>, String> {
    get_json("/api/strm/rules").await
}

pub async fn create_strm_rule(body: &serde_json::Value) -> Result<ScrapeRuleDto, String> {
    send_json(Request::post("/api/strm/rules"), body).await
}

pub async fn update_strm_rule(id: i64, body: &serde_json::Value) -> Result<ScrapeRuleDto, String> {
    send_json(Request::put(&format!("/api/strm/rules/{id}")), body).await
}

pub async fn delete_strm_rule(id: i64) -> Result<(), String> {
    ok_unit(send_empty::<serde_json::Value>(Request::delete(&format!("/api/strm/rules/{id}"))).await)
}

// ---------------- 支付 / 会员 ----------------

pub async fn get_pay_catalog() -> Result<PayCatalog, String> {
    get_json("/api/pay/catalog").await
}

pub async fn create_pay_order(body: &serde_json::Value) -> Result<CreateOrderResp, String> {
    send_json(Request::post("/api/pay/orders"), body).await
}

pub async fn get_pay_order(order_no: &str) -> Result<PayOrderDto, String> {
    get_json(&format!("/api/pay/orders/{order_no}")).await
}

pub async fn list_my_orders() -> Result<Vec<PayOrderDto>, String> {
    get_json("/api/pay/orders").await
}

pub async fn mock_pay_order(order_no: &str) -> Result<PayOrderDto, String> {
    send_json(
        Request::post(&format!("/api/pay/orders/{order_no}/mock-pay")),
        &serde_json::json!({}),
    )
    .await
}

pub async fn list_vip_packages_admin() -> Result<Vec<VipPackageDto>, String> {
    get_json("/api/pay/vip-packages").await
}

pub async fn create_vip_package(body: &serde_json::Value) -> Result<VipPackageDto, String> {
    send_json(Request::post("/api/pay/vip-packages"), body).await
}

pub async fn update_vip_package(id: i64, body: &serde_json::Value) -> Result<VipPackageDto, String> {
    send_json(Request::put(&format!("/api/pay/vip-packages/{id}")), body).await
}

pub async fn delete_vip_package(id: i64) -> Result<(), String> {
    ok_unit(
        send_empty::<serde_json::Value>(Request::delete(&format!(
            "/api/pay/vip-packages/{id}"
        )))
        .await,
    )
}

pub async fn list_topup_packages_admin() -> Result<Vec<TopupPackageDto>, String> {
    get_json("/api/pay/topup-packages").await
}

pub async fn create_topup_package(body: &serde_json::Value) -> Result<TopupPackageDto, String> {
    send_json(Request::post("/api/pay/topup-packages"), body).await
}

pub async fn update_topup_package(
    id: i64,
    body: &serde_json::Value,
) -> Result<TopupPackageDto, String> {
    send_json(Request::put(&format!("/api/pay/topup-packages/{id}")), body).await
}

pub async fn delete_topup_package(id: i64) -> Result<(), String> {
    ok_unit(
        send_empty::<serde_json::Value>(Request::delete(&format!(
            "/api/pay/topup-packages/{id}"
        )))
        .await,
    )
}

pub async fn list_admin_orders(page: i64, limit: i64, status: &str) -> Result<AdminOrdersResp, String> {
    let st = status.trim();
    let status_q = if st.is_empty() {
        String::new()
    } else {
        format!(
            "&status={}",
            js_sys::encode_uri_component(st).as_string().unwrap_or_default()
        )
    };
    get_json(&format!(
        "/api/pay/admin/orders?page={page}&limit={limit}{status_q}"
    ))
    .await
}

// ---------------- 数据库管理 ----------------

fn db_enc(raw: &str) -> String {
    js_sys::encode_uri_component(raw)
        .as_string()
        .unwrap_or_default()
}

pub async fn db_overview() -> Result<DbOverviewDto, String> {
    get_json("/api/db/overview").await
}

pub async fn db_tables() -> Result<Vec<DbTableDto>, String> {
    get_json("/api/db/tables").await
}

pub async fn db_table_structure(schema: &str, table: &str) -> Result<DbStructureDto, String> {
    get_json(&format!(
        "/api/db/tables/{}/{}/structure",
        db_enc(schema),
        db_enc(table)
    ))
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn db_table_rows(
    schema: &str,
    table: &str,
    page: i64,
    limit: i64,
    sort: &str,
    order: &str,
    q: &str,
) -> Result<DbRowsPageDto, String> {
    let mut url = format!(
        "/api/db/tables/{}/{}/rows?page={page}&limit={limit}",
        db_enc(schema),
        db_enc(table)
    );
    if !sort.trim().is_empty() {
        url.push_str(&format!("&sort={}&order={}", db_enc(sort.trim()), db_enc(order)));
    }
    if !q.trim().is_empty() {
        url.push_str(&format!("&q={}", db_enc(q.trim())));
    }
    get_json(&url).await
}

pub fn db_table_export_url(schema: &str, table: &str) -> String {
    format!(
        "/api/db/tables/{}/{}/export",
        db_enc(schema),
        db_enc(table)
    )
}

pub async fn db_sessions() -> Result<Vec<DbSessionDto>, String> {
    get_json("/api/db/sessions").await
}

pub async fn db_terminate_session(pid: i32) -> Result<DbActionResult, String> {
    send_json(
        Request::post(&format!("/api/db/sessions/{pid}/terminate")),
        &serde_json::json!({}),
    )
    .await
}

pub async fn db_maintenance(
    action: &str,
    schema: Option<&str>,
    table: Option<&str>,
) -> Result<DbActionResult, String> {
    let mut body = serde_json::json!({ "action": action });
    if let Some(s) = schema {
        body["schema"] = serde_json::json!(s);
    }
    if let Some(t) = table {
        body["table"] = serde_json::json!(t);
    }
    send_json(Request::post("/api/db/maintenance"), &body).await
}

pub async fn db_run_query(sql: &str, allow_write: bool) -> Result<DbQueryOutcomeDto, String> {
    send_json(
        Request::post("/api/db/query"),
        &serde_json::json!({ "sql": sql, "allow_write": allow_write }),
    )
    .await
}

pub fn db_backup_url() -> String {
    "/api/db/backup".to_string()
}

pub async fn db_restore(content: &str, format: &str) -> Result<DbRestoreOutcomeDto, String> {
    send_json(
        Request::post("/api/db/restore"),
        &serde_json::json!({ "content": content, "format": format }),
    )
    .await
}

pub async fn db_connection() -> Result<DbConnectionDto, String> {
    get_json("/api/db/connection").await
}

pub async fn db_connection_test(body: &serde_json::Value) -> Result<DbConnTestDto, String> {
    send_json(Request::post("/api/db/connection/test"), body).await
}

pub async fn db_connection_save(body: &serde_json::Value) -> Result<DbSimpleResult, String> {
    send_json(Request::post("/api/db/connection/save"), body).await
}

pub async fn db_connection_clear() -> Result<DbSimpleResult, String> {
    send_json(
        Request::post("/api/db/connection/clear"),
        &serde_json::json!({}),
    )
    .await
}

// ---------------- 播放器对接 ----------------

pub async fn list_players() -> Result<Vec<PlayerDto>, String> {
    get_json("/api/players").await
}

pub async fn update_player(provider: &str, body: &serde_json::Value) -> Result<PlayerDto, String> {
    send_json(
        Request::put(&format!("/api/players/{}", db_enc(provider))),
        body,
    )
    .await
}

pub async fn emby_test(body: &serde_json::Value) -> Result<serde_json::Value, String> {
    send_json(Request::post("/api/players/emby/test"), body).await
}

pub async fn emby_libraries() -> Result<serde_json::Value, String> {
    get_json("/api/players/emby/libraries").await
}

pub async fn emby_refresh() -> Result<serde_json::Value, String> {
    send_json(
        Request::post("/api/players/emby/refresh"),
        &serde_json::json!({}),
    )
    .await
}

pub async fn emby_sessions() -> Result<serde_json::Value, String> {
    get_json("/api/players/emby/sessions").await
}

pub async fn create_play_link(
    media_id: i64,
    ttl_secs: Option<i64>,
) -> Result<PlayLinkDto, String> {
    let mut body = serde_json::json!({ "media_id": media_id });
    if let Some(t) = ttl_secs {
        body["ttl_secs"] = serde_json::json!(t);
    }
    send_json(Request::post("/api/play/links"), &body).await
}

// ---------------- STRM 播放地址与播放记录 ----------------

pub async fn get_strm_play() -> Result<StrmPlayListDto, String> {
    get_json("/api/play/strm").await
}

pub async fn rotate_play_key() -> Result<serde_json::Value, String> {
    send_json(
        Request::post("/api/play/key/rotate"),
        &serde_json::json!({}),
    )
    .await
}

pub async fn get_play_records(limit: i64) -> Result<PlayRecordsDto, String> {
    get_json(&format!("/api/play/records?limit={limit}")).await
}

/// 标记某条 STRM 资源已看完（只更新当前用户自己的网盘副本收据）。
pub async fn strm_watched(strm_file_id: i64) -> Result<serde_json::Value, String> {
    send_json(
        Request::post(&format!("/api/play/strm/{strm_file_id}/watched")),
        &serde_json::json!({}),
    )
    .await
}

/// 看完清理：只删除当前用户自己网盘里的副本（管理员源文件保持不动）。
pub async fn strm_cleanup(strm_file_id: i64) -> Result<serde_json::Value, String> {
    send_json(
        Request::post(&format!("/api/play/strm/{strm_file_id}/cleanup")),
        &serde_json::json!({}),
    )
    .await
}

// ---------------- 云端整理 / 归档 ----------------

pub async fn list_archive_jobs() -> Result<Vec<ArchiveJobDto>, String> {
    get_json("/api/archive/jobs").await
}

pub async fn create_archive_job(body: &serde_json::Value) -> Result<ArchiveJobDto, String> {
    send_json(Request::post("/api/archive/jobs"), body).await
}

pub async fn update_archive_job(
    id: i64,
    body: &serde_json::Value,
) -> Result<ArchiveJobDto, String> {
    send_json(Request::put(&format!("/api/archive/jobs/{id}")), body).await
}

pub async fn delete_archive_job(id: i64) -> Result<(), String> {
    ok_unit(
        send_empty::<serde_json::Value>(Request::delete(&format!("/api/archive/jobs/{id}")))
            .await,
    )
}

pub async fn preview_archive_job(id: i64) -> Result<ArchiveRunDto, String> {
    send_json(
        Request::post(&format!("/api/archive/jobs/{id}/preview")),
        &serde_json::json!({}),
    )
    .await
}

pub async fn run_archive_job(id: i64, dry_run: bool) -> Result<ArchiveRunDto, String> {
    send_json(
        Request::post(&format!("/api/archive/jobs/{id}/run")),
        &serde_json::json!({ "dry_run": dry_run }),
    )
    .await
}
