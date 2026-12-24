use std::collections::HashMap;

use axum::{
    extract::{Path, State},
    http::HeaderMap,
    Json,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::{audit, auth, error::ApiError, strm, strm_rules, AppState};

#[derive(Debug, Serialize)]
pub struct StrmJobDto {
    pub id: i64,
    pub name: String,
    pub mount_id: i64,
    pub mount_name: String,
    pub provider: String,
    pub local_dir: String,
    pub scrape_tmdb: bool,
    pub schedule_mode: String,
    pub schedule_hour: i32,
    pub schedule_minute: i32,
    pub schedule_weekday: i32,
    pub schedule_day: i32,
    pub realtime: bool,
    pub realtime_interval_secs: i32,
    pub enabled: bool,
    pub last_run_at: Option<DateTime<Utc>>,
    pub last_status: String,
    pub last_message: String,
    pub strm_count: i64,
}

#[derive(Deserialize)]
pub struct CreateStrmJobReq {
    name: String,
    mount_id: i64,
    local_dir: String,
    #[serde(default = "default_true")]
    scrape_tmdb: bool,
    #[serde(default = "default_daily")]
    schedule_mode: String,
    #[serde(default = "default_hour")]
    schedule_hour: i32,
    #[serde(default)]
    schedule_minute: i32,
    #[serde(default = "default_one")]
    schedule_weekday: i32,
    #[serde(default = "default_one")]
    schedule_day: i32,
    #[serde(default)]
    realtime: bool,
    #[serde(default = "default_interval")]
    realtime_interval_secs: i32,
    #[serde(default = "default_true")]
    enabled: bool,
}

#[derive(Deserialize)]
pub struct UpdateStrmJobReq {
    name: Option<String>,
    mount_id: Option<i64>,
    local_dir: Option<String>,
    scrape_tmdb: Option<bool>,
    schedule_mode: Option<String>,
    schedule_hour: Option<i32>,
    schedule_minute: Option<i32>,
    schedule_weekday: Option<i32>,
    schedule_day: Option<i32>,
    realtime: Option<bool>,
    realtime_interval_secs: Option<i32>,
    enabled: Option<bool>,
}

fn default_true() -> bool {
    true
}
fn default_daily() -> String {
    "daily".to_string()
}
fn default_hour() -> i32 {
    3
}
fn default_one() -> i32 {
    1
}
fn default_interval() -> i32 {
    300
}

fn clean_name(name: &str) -> Result<String, ApiError> {
    let name = name.trim().to_string();
    let len = name.chars().count();
    if len == 0 || len > 64 {
        return Err(ApiError::bad_request("同步任务名称长度需为 1-64 个字符"));
    }
    Ok(name)
}

async fn mount_info(pool: &sqlx::PgPool, mount_id: i64) -> Result<(String, String), ApiError> {
    let row: Option<(String, String)> =
        sqlx::query_as("SELECT name, provider FROM cloud_mounts WHERE id = $1")
            .bind(mount_id)
            .fetch_optional(pool)
            .await?;
    row.ok_or_else(|| ApiError::bad_request("关联的网盘挂载不存在，请先在「网盘挂载」创建"))
}

async fn to_dto(state: &AppState, job: strm::StrmJob, count: i64) -> Result<StrmJobDto, ApiError> {
    let (mount_name, provider) = match mount_info(&state.pool, job.mount_id).await {
        Ok(v) => v,
        Err(_) => ("（挂载已删除）".to_string(), String::new()),
    };
    Ok(StrmJobDto {
        id: job.id,
        name: job.name,
        mount_id: job.mount_id,
        mount_name,
        provider,
        local_dir: job.local_dir,
        scrape_tmdb: job.scrape_tmdb,
        schedule_mode: job.schedule_mode,
        schedule_hour: job.schedule_hour,
        schedule_minute: job.schedule_minute,
        schedule_weekday: job.schedule_weekday,
        schedule_day: job.schedule_day,
        realtime: job.realtime,
        realtime_interval_secs: job.realtime_interval_secs,
        enabled: job.enabled,
        last_run_at: job.last_run_at,
        last_status: job.last_status,
        last_message: job.last_message,
        strm_count: count,
    })
}

async fn load_dto(state: &AppState, id: i64) -> Result<StrmJobDto, ApiError> {
    let job = strm::load_job(&state.pool, id).await?;
    let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM strm_files WHERE job_id = $1")
        .bind(id)
        .fetch_one(&state.pool)
        .await?;
    to_dto(state, job, count).await
}

pub async fn list_jobs(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<StrmJobDto>>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("strm:manage")?;

    let jobs = strm::list_jobs(&state.pool).await?;
    let counts: Vec<(i64, i64)> =
        sqlx::query_as("SELECT job_id, COUNT(*) FROM strm_files GROUP BY job_id")
            .fetch_all(&state.pool)
            .await?;
    let count_map: HashMap<i64, i64> = counts.into_iter().collect();
    let mut out = Vec::with_capacity(jobs.len());
    for job in jobs {
        let count = count_map.get(&job.id).copied().unwrap_or(0);
        out.push(to_dto(&state, job, count).await?);
    }
    Ok(Json(out))
}

/// 校验本地目录不与其它 STRM 任务重叠（相同目录或互为父子目录时，同步/删除任务会误删对方生成的 .strm 文件）。
async fn ensure_local_dir_unique(
    pool: &sqlx::PgPool,
    local_dir: &str,
    exclude_job_id: Option<i64>,
) -> Result<(), ApiError> {
    let rows: Vec<(i64, String, String)> = sqlx::query_as(
        "SELECT id, name, local_dir FROM strm_jobs WHERE ($1::bigint IS NULL OR id <> $1)",
    )
    .bind(exclude_job_id)
    .fetch_all(pool)
    .await?;
    let d = local_dir.trim_matches('/');
    for (other_id, other_name, other_dir) in rows {
        let o = other_dir.trim_matches('/');
        if o == d || d.starts_with(&format!("{o}/")) || o.starts_with(&format!("{d}/")) {
            return Err(ApiError::conflict(format!(
                "本地目录 {local_dir} 与已有任务「{other_name}」(#{}）的目录 {other_dir} 重叠（相同或父子目录），会导致互相清理 .strm 文件，请改用互不重叠的目录",
                other_id
            )));
        }
    }
    Ok(())
}

pub async fn create_job(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<CreateStrmJobReq>,
) -> Result<Json<StrmJobDto>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("strm:manage")?;

    let name = clean_name(&body.name)?;
    let local_dir = strm::validate_local_dir(&body.local_dir)?;
    ensure_local_dir_unique(&state.pool, &local_dir, None).await?;
    strm::validate_schedule(
        &body.schedule_mode,
        body.schedule_hour,
        body.schedule_minute,
        body.schedule_weekday,
        body.schedule_day,
    )?;
    strm::validate_interval(body.realtime_interval_secs)?;
    let _ = mount_info(&state.pool, body.mount_id).await?;

    let (id,): (i64,) = sqlx::query_as(
        "INSERT INTO strm_jobs (name, mount_id, local_dir, scrape_tmdb, schedule_mode, schedule_hour, schedule_minute, schedule_weekday, schedule_day, realtime, realtime_interval_secs, enabled, created_by) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13) RETURNING id",
    )
    .bind(&name)
    .bind(body.mount_id)
    .bind(&local_dir)
    .bind(body.scrape_tmdb)
    .bind(&body.schedule_mode)
    .bind(body.schedule_hour)
    .bind(body.schedule_minute)
    .bind(body.schedule_weekday)
    .bind(body.schedule_day)
    .bind(body.realtime)
    .bind(body.realtime_interval_secs)
    .bind(body.enabled)
    .bind(actor.id)
    .fetch_one(&state.pool)
    .await?;

    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "strm.job_create",
        "strm",
        &id.to_string(),
        &format!(
            "创建 STRM 同步任务「{name}」：挂载 #{mount} → 本地目录 {local_dir}（调度 {mode}，实时监测 {rt}）",
            mount = body.mount_id,
            mode = body.schedule_mode,
            rt = if body.realtime { "开" } else { "关" }
        ),
        &audit::client_ip(&headers),
    )
    .await;
    Ok(Json(load_dto(&state, id).await?))
}

pub async fn update_job(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(body): Json<UpdateStrmJobReq>,
) -> Result<Json<StrmJobDto>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("strm:manage")?;

    let job = strm::load_job(&state.pool, id).await?;
    let old_mount_id = job.mount_id;
    let old_local_dir = job.local_dir.clone();
    let name = match body.name {
        Some(v) => clean_name(&v)?,
        None => job.name,
    };
    let mount_id = match body.mount_id {
        Some(v) => {
            let _ = mount_info(&state.pool, v).await?;
            v
        }
        None => old_mount_id,
    };
    let local_dir = match body.local_dir {
        Some(v) => strm::validate_local_dir(&v)?,
        None => old_local_dir.clone(),
    };
    if mount_id != old_mount_id || local_dir != old_local_dir {
        if strm::is_job_running(id) {
            return Err(ApiError::conflict(
                "同步任务正在运行，暂不能修改挂载或本地目录",
            ));
        }
        let (file_count,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM strm_files WHERE job_id = $1")
                .bind(id)
                .fetch_one(&state.pool)
                .await?;
        if file_count > 0 {
            return Err(ApiError::bad_request(
                "该同步任务已有 STRM 记录，不能修改挂载或本地目录（会导致本地文件与播放记录/用户副本失配）；请新建任务，或删除任务后再重建",
            ));
        }
    }
    ensure_local_dir_unique(&state.pool, &local_dir, Some(id)).await?;
    let scrape_tmdb = body.scrape_tmdb.unwrap_or(job.scrape_tmdb);
    let schedule_mode = body.schedule_mode.unwrap_or(job.schedule_mode);
    let schedule_hour = body.schedule_hour.unwrap_or(job.schedule_hour);
    let schedule_minute = body.schedule_minute.unwrap_or(job.schedule_minute);
    let schedule_weekday = body.schedule_weekday.unwrap_or(job.schedule_weekday);
    let schedule_day = body.schedule_day.unwrap_or(job.schedule_day);
    strm::validate_schedule(
        &schedule_mode,
        schedule_hour,
        schedule_minute,
        schedule_weekday,
        schedule_day,
    )?;
    let realtime = body.realtime.unwrap_or(job.realtime);
    let realtime_interval_secs = body
        .realtime_interval_secs
        .unwrap_or(job.realtime_interval_secs);
    strm::validate_interval(realtime_interval_secs)?;
    let enabled = body.enabled.unwrap_or(job.enabled);

    sqlx::query(
        "UPDATE strm_jobs SET name = $1, mount_id = $2, local_dir = $3, scrape_tmdb = $4, \
         schedule_mode = $5, schedule_hour = $6, schedule_minute = $7, schedule_weekday = $8, \
         schedule_day = $9, realtime = $10, realtime_interval_secs = $11, enabled = $12, \
         updated_at = now() WHERE id = $13",
    )
    .bind(&name)
    .bind(mount_id)
    .bind(&local_dir)
    .bind(scrape_tmdb)
    .bind(&schedule_mode)
    .bind(schedule_hour)
    .bind(schedule_minute)
    .bind(schedule_weekday)
    .bind(schedule_day)
    .bind(realtime)
    .bind(realtime_interval_secs)
    .bind(enabled)
    .bind(id)
    .execute(&state.pool)
    .await?;

    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "strm.job_update",
        "strm",
        &id.to_string(),
        &format!(
            "更新 STRM 同步任务「{name}」：本地目录 {local_dir}，调度 {schedule_mode}，实时监测 {}，{}",
            if realtime { "开" } else { "关" },
            if enabled { "启用" } else { "停用" }
        ),
        &audit::client_ip(&headers),
    )
    .await;
    Ok(Json(load_dto(&state, id).await?))
}

pub async fn delete_job(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("strm:manage")?;
    if strm::is_job_running(id) {
        return Err(ApiError::conflict("同步任务正在运行，请稍后再删除"));
    }

    let job = strm::load_job(&state.pool, id).await?;
    let removed = strm::cleanup_job_files(&state, &job).await;
    sqlx::query("DELETE FROM strm_jobs WHERE id = $1")
        .bind(id)
        .execute(&state.pool)
        .await?;

    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "strm.job_delete",
        "strm",
        &id.to_string(),
        &format!(
            "删除 STRM 同步任务「{}」（同时清理本地 strm 文件 {removed} 个，不会删除网盘中的任何文件）",
            job.name
        ),
        &audit::client_ip(&headers),
    )
    .await;
    Ok(Json(json!({
        "ok": true,
        "removed_local_files": removed,
        "remote_untouched": true
    })))
}

pub async fn run_job(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<strm::RunSummary>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("strm:manage")?;

    let job = strm::load_job(&state.pool, id).await?;
    let summary = strm::run_job(&state, id, "manual").await?;
    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "strm.run",
        "strm",
        &id.to_string(),
        &format!("手动运行 STRM 同步「{}」：{}", job.name, summary.message),
        &audit::client_ip(&headers),
    )
    .await;
    Ok(Json(summary))
}

// ============================ 刮削规则与全局设置 ============================

#[derive(Deserialize)]
pub struct UpdateSettingsReq {
    movie_dir_tpl: Option<String>,
    movie_file_tpl: Option<String>,
    tv_dir_tpl: Option<String>,
    season_dir_tpl: Option<String>,
    tv_file_tpl: Option<String>,
    unmatched_dir: Option<String>,
    write_nfo: Option<bool>,
    download_poster: Option<bool>,
    language: Option<String>,
}

pub async fn get_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<strm_rules::ScrapeSettings>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("strm:manage")?;
    Ok(Json(strm_rules::load_settings(&state.pool).await?))
}

pub async fn update_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<UpdateSettingsReq>,
) -> Result<Json<strm_rules::ScrapeSettings>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("strm:manage")?;
    let cur = strm_rules::load_settings(&state.pool).await?;
    let patch = strm_rules::SettingsPatch {
        movie_dir_tpl: body.movie_dir_tpl,
        movie_file_tpl: body.movie_file_tpl,
        tv_dir_tpl: body.tv_dir_tpl,
        season_dir_tpl: body.season_dir_tpl,
        tv_file_tpl: body.tv_file_tpl,
        unmatched_dir: body.unmatched_dir,
        write_nfo: body.write_nfo,
        download_poster: body.download_poster,
        language: body.language,
    };
    let next = strm_rules::apply_settings_patch(cur, patch)?;
    sqlx::query(
        "UPDATE strm_scrape_settings SET movie_dir_tpl = $1, movie_file_tpl = $2, tv_dir_tpl = $3, \
         season_dir_tpl = $4, tv_file_tpl = $5, unmatched_dir = $6, write_nfo = $7, \
         download_poster = $8, language = $9, updated_by = $10, updated_at = now() WHERE id = 1",
    )
    .bind(&next.movie_dir_tpl)
    .bind(&next.movie_file_tpl)
    .bind(&next.tv_dir_tpl)
    .bind(&next.season_dir_tpl)
    .bind(&next.tv_file_tpl)
    .bind(&next.unmatched_dir)
    .bind(next.write_nfo)
    .bind(next.download_poster)
    .bind(&next.language)
    .bind(actor.id)
    .execute(&state.pool)
    .await?;

    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "strm.settings_update",
        "strm",
        "settings",
        &format!(
            "更新刮削规则设置：电影目录={}；电影文件={}；剧集目录={}；季目录={}；剧集文件={}；未识别目录={}；写 nfo={}；下载海报={}；语言={}",
            next.movie_dir_tpl,
            next.movie_file_tpl,
            next.tv_dir_tpl,
            next.season_dir_tpl,
            next.tv_file_tpl,
            next.unmatched_dir,
            next.write_nfo,
            next.download_poster,
            next.language
        ),
        &audit::client_ip(&headers),
    )
    .await;
    Ok(Json(next))
}

#[derive(Debug, Serialize)]
pub struct ScrapeRuleDto {
    pub id: i64,
    pub name: String,
    pub enabled: bool,
    pub priority: i32,
    pub job_id: Option<i64>,
    pub job_name: Option<String>,
    pub match_mode: String,
    pub pattern: String,
    pub action: String,
    pub tmdb_id: Option<i64>,
    pub tmdb_media_type: String,
    pub rename_title: String,
    pub rename_year: String,
    pub rename_season: Option<i32>,
    pub rename_episode: Option<i32>,
    pub note: String,
}

#[derive(Deserialize)]
pub struct RuleReq {
    name: String,
    #[serde(default = "default_true")]
    enabled: bool,
    #[serde(default = "default_rule_priority")]
    priority: i32,
    #[serde(default)]
    job_id: Option<i64>,
    #[serde(default = "default_contains")]
    match_mode: String,
    pattern: String,
    action: String,
    #[serde(default)]
    tmdb_id: Option<i64>,
    #[serde(default = "default_movie")]
    tmdb_media_type: String,
    #[serde(default)]
    rename_title: String,
    #[serde(default)]
    rename_year: String,
    #[serde(default)]
    rename_season: Option<i32>,
    #[serde(default)]
    rename_episode: Option<i32>,
    #[serde(default)]
    note: String,
}

fn default_rule_priority() -> i32 {
    100
}

fn default_contains() -> String {
    "contains".to_string()
}

fn default_movie() -> String {
    "movie".to_string()
}

impl RuleReq {
    fn into_input(self) -> strm_rules::RuleInput {
        strm_rules::RuleInput {
            name: self.name,
            enabled: self.enabled,
            priority: self.priority,
            job_id: self.job_id,
            match_mode: self.match_mode,
            pattern: self.pattern,
            action: self.action,
            tmdb_id: self.tmdb_id,
            tmdb_media_type: self.tmdb_media_type,
            rename_title: self.rename_title,
            rename_year: self.rename_year,
            rename_season: self.rename_season,
            rename_episode: self.rename_episode,
            note: self.note,
        }
        .trimmed()
    }
}

async fn validate_rule_job(pool: &sqlx::PgPool, job_id: Option<i64>) -> Result<(), ApiError> {
    if let Some(jid) = job_id {
        let row: Option<(i64,)> = sqlx::query_as("SELECT id FROM strm_jobs WHERE id = $1")
            .bind(jid)
            .fetch_optional(pool)
            .await?;
        if row.is_none() {
            return Err(ApiError::bad_request("规则绑定的同步任务不存在"));
        }
    }
    Ok(())
}

async fn rule_dto(state: &AppState, rule: strm_rules::ScrapeRule) -> Result<ScrapeRuleDto, ApiError> {
    let job_name: Option<String> = match rule.job_id {
        Some(jid) => sqlx::query_as::<_, (String,)>("SELECT name FROM strm_jobs WHERE id = $1")
            .bind(jid)
            .fetch_optional(&state.pool)
            .await?
            .map(|(n,)| n),
        None => None,
    };
    Ok(ScrapeRuleDto {
        id: rule.id,
        name: rule.name,
        enabled: rule.enabled,
        priority: rule.priority,
        job_id: rule.job_id,
        job_name,
        match_mode: rule.match_mode,
        pattern: rule.pattern,
        action: rule.action,
        tmdb_id: rule.tmdb_id,
        tmdb_media_type: rule.tmdb_media_type,
        rename_title: rule.rename_title,
        rename_year: rule.rename_year,
        rename_season: rule.rename_season,
        rename_episode: rule.rename_episode,
        note: rule.note,
    })
}

fn action_label(action: &str) -> &'static str {
    match action {
        "ignore" => "忽略",
        "rename" => "改名",
        "map_tmdb" => "指定 TMDB",
        "set_type" => "强制类型",
        _ => "未知",
    }
}

pub async fn list_rules(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<ScrapeRuleDto>>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("strm:manage")?;
    let rules = strm_rules::list_rules(&state.pool).await?;
    let mut out = Vec::with_capacity(rules.len());
    for rule in rules {
        out.push(rule_dto(&state, rule).await?);
    }
    Ok(Json(out))
}

pub async fn create_rule(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<RuleReq>,
) -> Result<Json<ScrapeRuleDto>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("strm:manage")?;
    let input = body.into_input();
    input.validate()?;
    validate_rule_job(&state.pool, input.job_id).await?;

    let (id,): (i64,) = sqlx::query_as(
        "INSERT INTO strm_scrape_rules (name, enabled, priority, job_id, match_mode, pattern, action, tmdb_id, tmdb_media_type, rename_title, rename_year, rename_season, rename_episode, note, created_by) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15) RETURNING id",
    )
    .bind(&input.name)
    .bind(input.enabled)
    .bind(input.priority)
    .bind(input.job_id)
    .bind(&input.match_mode)
    .bind(&input.pattern)
    .bind(&input.action)
    .bind(input.tmdb_id)
    .bind(&input.tmdb_media_type)
    .bind(&input.rename_title)
    .bind(&input.rename_year)
    .bind(input.rename_season)
    .bind(input.rename_episode)
    .bind(&input.note)
    .bind(actor.id)
    .fetch_one(&state.pool)
    .await?;

    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "strm.rule_create",
        "strm",
        &id.to_string(),
        &format!(
            "创建刮削规则「{}」：{} {} → {}（优先级 {}）",
            input.name,
            input.match_mode,
            input.pattern,
            action_label(&input.action),
            input.priority
        ),
        &audit::client_ip(&headers),
    )
    .await;
    let rule = strm_rules::load_rule(&state.pool, id).await?;
    Ok(Json(rule_dto(&state, rule).await?))
}

pub async fn update_rule(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(body): Json<RuleReq>,
) -> Result<Json<ScrapeRuleDto>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("strm:manage")?;
    let _ = strm_rules::load_rule(&state.pool, id).await?;
    let input = body.into_input();
    input.validate()?;
    validate_rule_job(&state.pool, input.job_id).await?;

    sqlx::query(
        "UPDATE strm_scrape_rules SET name = $1, enabled = $2, priority = $3, job_id = $4, \
         match_mode = $5, pattern = $6, action = $7, tmdb_id = $8, tmdb_media_type = $9, \
         rename_title = $10, rename_year = $11, rename_season = $12, rename_episode = $13, \
         note = $14, updated_at = now() WHERE id = $15",
    )
    .bind(&input.name)
    .bind(input.enabled)
    .bind(input.priority)
    .bind(input.job_id)
    .bind(&input.match_mode)
    .bind(&input.pattern)
    .bind(&input.action)
    .bind(input.tmdb_id)
    .bind(&input.tmdb_media_type)
    .bind(&input.rename_title)
    .bind(&input.rename_year)
    .bind(input.rename_season)
    .bind(input.rename_episode)
    .bind(&input.note)
    .bind(id)
    .execute(&state.pool)
    .await?;

    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "strm.rule_update",
        "strm",
        &id.to_string(),
        &format!(
            "更新刮削规则「{}」：{} {} → {}（优先级 {}，{}）",
            input.name,
            input.match_mode,
            input.pattern,
            action_label(&input.action),
            input.priority,
            if input.enabled { "启用" } else { "停用" }
        ),
        &audit::client_ip(&headers),
    )
    .await;
    let rule = strm_rules::load_rule(&state.pool, id).await?;
    Ok(Json(rule_dto(&state, rule).await?))
}

pub async fn delete_rule(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    let actor = auth::require_user(&state, &headers).await?;
    actor.require("strm:manage")?;
    let rule = strm_rules::load_rule(&state.pool, id).await?;
    sqlx::query("DELETE FROM strm_scrape_rules WHERE id = $1")
        .bind(id)
        .execute(&state.pool)
        .await?;

    audit::log(
        &state.pool,
        Some(actor.id),
        &actor.username,
        "strm.rule_delete",
        "strm",
        &id.to_string(),
        &format!("删除刮削规则「{}」（{} {}）", rule.name, rule.match_mode, rule.pattern),
        &audit::client_ip(&headers),
    )
    .await;
    Ok(Json(json!({ "ok": true })))
}
