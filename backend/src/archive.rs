//! 云端整理/归档：把网盘“未整理”目录中的视频按 TMDB 模板重命名并移动到“已整理”目录树。
//! 安全边界：只重命名/移动，不硬删除；失败保留源文件；预览不创建目录、不修改网盘。

use std::collections::{HashSet, VecDeque};
use std::sync::{Mutex, OnceLock};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgPool};

use crate::{
    cloud, cloud_driver,
    error::ApiError,
    strm, strm_rules, tmdb, AppState,
};

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct ArchiveJob {
    pub id: i64,
    pub name: String,
    pub mount_id: i64,
    pub source_dir: String,
    pub dest_dir: String,
    pub strm_job_id: Option<i64>,
    pub enabled: bool,
    pub last_run_at: Option<DateTime<Utc>>,
    pub last_status: String,
    pub last_message: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

const JOB_COLS: &str = "id, name, mount_id, source_dir, dest_dir, strm_job_id, enabled, last_run_at, last_status, last_message, created_at, updated_at";

#[derive(Debug, Deserialize)]
pub struct ArchiveJobInput {
    pub name: String,
    pub mount_id: i64,
    #[serde(default)]
    pub source_dir: Option<String>,
    #[serde(default)]
    pub dest_dir: Option<String>,
    #[serde(default)]
    pub strm_job_id: Option<i64>,
    #[serde(default)]
    pub enabled: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ArchivePlanItem {
    pub source_id: String,
    pub source_name: String,
    pub target_name: String,
    pub target_dir: String,
    pub title: String,
    pub year: String,
    pub tmdb_id: Option<i64>,
    pub status: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ArchiveRunOutcome {
    pub ok: bool,
    pub dry_run: bool,
    pub total: usize,
    pub moved: usize,
    pub failed: usize,
    pub skipped: usize,
    pub items: Vec<ArchivePlanItem>,
    pub strm_message: String,
    pub message: String,
}

static RUNNING: OnceLock<Mutex<HashSet<i64>>> = OnceLock::new();

struct RunningGuard(i64);

impl Drop for RunningGuard {
    fn drop(&mut self) {
        if let Some(lock) = RUNNING.get() {
            if let Ok(mut set) = lock.lock() {
                set.remove(&self.0);
            }
        }
    }
}

fn acquire_running(job_id: i64) -> Result<RunningGuard, ApiError> {
    let lock = RUNNING.get_or_init(|| Mutex::new(HashSet::new()));
    let mut set = lock
        .lock()
        .map_err(|_| ApiError::internal("整理任务运行状态锁不可用"))?;
    if !set.insert(job_id) {
        return Err(ApiError::conflict("该云端整理任务正在运行，请稍后再试"));
    }
    Ok(RunningGuard(job_id))
}

async fn ensure_mount(pool: &PgPool, id: i64) -> Result<(), ApiError> {
    let exists: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM cloud_mounts WHERE id = $1")
        .bind(id)
        .fetch_one(pool)
        .await?;
    if exists.0 == 0 {
        return Err(ApiError::bad_request("关联的网盘挂载不存在"));
    }
    Ok(())
}

async fn ensure_strm_job(pool: &PgPool, id: i64) -> Result<(), ApiError> {
    let exists: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM strm_jobs WHERE id = $1")
        .bind(id)
        .fetch_one(pool)
        .await?;
    if exists.0 == 0 {
        return Err(ApiError::bad_request("关联的 STRM 同步任务不存在"));
    }
    Ok(())
}

fn clean_dir(raw: &str) -> String {
    let v = raw.trim();
    if v.is_empty() { "0".into() } else { v.to_string() }
}

pub async fn list_jobs(pool: &PgPool) -> Result<Vec<ArchiveJob>, ApiError> {
    let sql = format!("SELECT {JOB_COLS} FROM archive_jobs ORDER BY id ASC");
    Ok(sqlx::query_as(&sql).fetch_all(pool).await?)
}

pub async fn load_job(pool: &PgPool, id: i64) -> Result<ArchiveJob, ApiError> {
    let sql = format!("SELECT {JOB_COLS} FROM archive_jobs WHERE id = $1");
    sqlx::query_as(&sql)
        .bind(id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| ApiError::not_found("整理任务不存在"))
}

pub async fn create_job(
    pool: &PgPool,
    input: ArchiveJobInput,
    actor_id: i64,
) -> Result<ArchiveJob, ApiError> {
    let name = input.name.trim().to_string();
    if name.is_empty() || name.chars().count() > 64 {
        return Err(ApiError::bad_request("整理任务名称需为 1-64 个字符"));
    }
    let source_dir = clean_dir(input.source_dir.as_deref().unwrap_or("0"));
    let dest_dir = clean_dir(input.dest_dir.as_deref().unwrap_or("0"));
    if source_dir == dest_dir {
        return Err(ApiError::bad_request("源目录与归档目录不能相同"));
    }
    if let Some(v) = input.strm_job_id {
        ensure_strm_job(pool, v).await?;
    }
    ensure_mount(pool, input.mount_id).await?;
    let (id,): (i64,) = sqlx::query_as(
        "INSERT INTO archive_jobs (name, mount_id, source_dir, dest_dir, strm_job_id, enabled, created_by) \
         VALUES ($1, $2, $3, $4, $5, $6, $7) RETURNING id",
    )
    .bind(&name)
    .bind(input.mount_id)
    .bind(&source_dir)
    .bind(&dest_dir)
    .bind(input.strm_job_id)
    .bind(input.enabled.unwrap_or(true))
    .bind(actor_id)
    .fetch_one(pool)
    .await
    .map_err(|e| ApiError::bad_request(format!("创建整理任务失败：{e}")))?;
    load_job(pool, id).await
}

pub async fn update_job(
    pool: &PgPool,
    id: i64,
    input: ArchiveJobInput,
) -> Result<ArchiveJob, ApiError> {
    let _ = load_job(pool, id).await?;
    let name = input.name.trim().to_string();
    if name.is_empty() || name.chars().count() > 64 {
        return Err(ApiError::bad_request("整理任务名称需为 1-64 个字符"));
    }
    ensure_mount(pool, input.mount_id).await?;
    if let Some(v) = input.strm_job_id {
        ensure_strm_job(pool, v).await?;
    }
    sqlx::query(
        "UPDATE archive_jobs SET name = $1, mount_id = $2, source_dir = $3, dest_dir = $4, \
         strm_job_id = $5, enabled = $6, updated_at = now() WHERE id = $7",
    )
    .bind(&name)
    .bind(input.mount_id)
    .bind(clean_dir(input.source_dir.as_deref().unwrap_or("0")))
    .bind(clean_dir(input.dest_dir.as_deref().unwrap_or("0")))
    .bind(input.strm_job_id)
    .bind(input.enabled.unwrap_or(true))
    .bind(id)
    .execute(pool)
    .await?;
    load_job(pool, id).await
}

pub async fn delete_job(pool: &PgPool, id: i64) -> Result<(), ApiError> {
    let _ = load_job(pool, id).await?;
    sqlx::query("DELETE FROM archive_jobs WHERE id = $1")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

struct MountInfo {
    provider: String,
    owner: i64,
    cookie: String,
    mock: bool,
}

async fn resolve_mount(state: &AppState, mount_id: i64) -> Result<MountInfo, ApiError> {
    let row: Option<(String, Option<i64>, String)> = sqlx::query_as(
        "SELECT provider, created_by, status FROM cloud_mounts WHERE id = $1",
    )
    .bind(mount_id)
    .fetch_optional(&state.pool)
    .await?;
    let Some((provider, owner, status)) = row else {
        return Err(ApiError::bad_request("关联的网盘挂载不存在"));
    };
    if status != "mounted" {
        return Err(ApiError::bad_request("关联的网盘挂载已停用"));
    }
    let owner = owner.ok_or_else(|| ApiError::bad_request("无法确定挂载所属管理员"))?;
    let cookie_row: Option<(String,)> = sqlx::query_as(
        "SELECT cookie_ciphertext FROM cloud_accounts WHERE user_id = $1 AND provider = $2",
    )
    .bind(owner)
    .bind(&provider)
    .fetch_optional(&state.pool)
    .await?;
    let Some((ct,)) = cookie_row else {
        return Err(ApiError::bad_request(format!(
            "挂载所属管理员尚未绑定 {provider} 网盘 CK"
        )));
    };
    let cookie = cloud::decrypt_cookie(&state.cfg().ck_secret, &ct)?;
    Ok(MountInfo {
        provider,
        owner,
        cookie,
        mock: state.cfg().cloud_driver_mock,
    })
}

async fn collect_source_files(
    mock: bool,
    provider: &str,
    cookie: &str,
    root: &str,
) -> Result<Vec<(String, String)>, ApiError> {
    let mut out = Vec::new();
    let mut q: VecDeque<(String, usize)> = VecDeque::new();
    q.push_back((root.to_string(), 0));
    while let Some((dir, depth)) = q.pop_front() {
        if out.len() >= 500 || depth > 8 {
            break;
        }
        let (entries, complete) =
            cloud_driver::list_dir_checked(mock, provider, cookie, &dir).await?;
        if !complete {
            tracing::warn!("云端整理扫描目录 {dir} 达到分页上限，仅处理已读取部分");
        }
        for e in entries {
            if e.is_dir {
                if depth < 8 {
                    q.push_back((e.id, depth + 1));
                }
            } else if strm::is_video_file(&e.name) {
                out.push((e.id, e.name));
            }
        }
    }
    Ok(out)
}

async fn build_plan(
    state: &AppState,
    job: &ArchiveJob,
    mount: &MountInfo,
) -> Result<Vec<ArchivePlanItem>, ApiError> {
    let files = collect_source_files(
        mount.mock,
        &mount.provider,
        &mount.cookie,
        &job.source_dir,
    )
    .await?;
    let settings = strm_rules::load_settings(&state.pool).await?;
    let tmdb_key = state
        .cfg()
        .tmdb_api_key
        .clone()
        .filter(|s| !s.trim().is_empty());
    let mut items = Vec::new();
    for (fid, name) in files {
        let parsed = strm::parse_media_name(&name);
        let media_type = if parsed.season.is_some() || parsed.episode.is_some() {
            "tv"
        } else {
            "movie"
        };
        let mut scrape: Option<strm::ScrapeResult> = None;
        if mount.mock {
            let year = parsed.year.clone().unwrap_or_else(|| "2024".into());
            let tmdb_id = 100_000
                + (name.bytes().map(|b| b as i64).sum::<i64>().abs() % 800_000);
            scrape = Some(strm::ScrapeResult {
                media_type: media_type.into(),
                tmdb_id,
                title: parsed.title.clone(),
                year,
                overview: String::new(),
                poster_url: String::new(),
            });
        } else if let Some(key) = tmdb_key.as_deref() {
            if let Ok(results) = tmdb::search(key, media_type, &parsed.title).await {
                if let Some(first) = results.first() {
                    scrape = Some(strm::ScrapeResult {
                        media_type: media_type.into(),
                        tmdb_id: first.tmdb_id,
                        title: first.title.clone(),
                        year: first.release_date.chars().take(4).collect(),
                        overview: first.overview.clone(),
                        poster_url: first.poster_url.clone(),
                    });
                }
            }
        }
        let (rel_strm, _, _) =
            strm_rules::plan_rel_paths_with(&parsed, scrape.as_ref(), &name, &settings);
        let rel_no_ext = rel_strm.strip_suffix(".strm").unwrap_or(&rel_strm);
        let rel_path = std::path::Path::new(rel_no_ext);
        let target_dir = rel_path
            .parent()
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        let stem = rel_path
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| parsed.title.clone());
        let ext = std::path::Path::new(&name)
            .extension()
            .and_then(|s| s.to_str())
            .map(|s| format!(".{s}"))
            .unwrap_or_default();
        let target_name = format!("{stem}{ext}");
        items.push(ArchivePlanItem {
            source_id: fid,
            source_name: name,
            target_name,
            target_dir,
            title: scrape
                .as_ref()
                .map(|s| s.title.clone())
                .unwrap_or_else(|| parsed.title.clone()),
            year: scrape
                .as_ref()
                .map(|s| s.year.clone())
                .unwrap_or_else(|| parsed.year.clone().unwrap_or_default()),
            tmdb_id: scrape.as_ref().map(|s| s.tmdb_id),
            status: "planned".into(),
            detail: String::new(),
        });
    }
    Ok(items)
}

pub async fn run_job(
    state: &AppState,
    job_id: i64,
    dry_run: bool,
) -> Result<ArchiveRunOutcome, ApiError> {
    let job = load_job(&state.pool, job_id).await?;
    let _running = acquire_running(job_id)?;
    if !job.enabled && !dry_run {
        return Err(ApiError::bad_request("整理任务已停用"));
    }
    let mount = resolve_mount(state, job.mount_id).await?;
    let mut items = build_plan(state, &job, &mount).await?;
    let total = items.len();
    let mut moved = 0usize;
    let mut failed = 0usize;
    let mut skipped = 0usize;
    if dry_run {
        for it in items.iter_mut() {
            it.detail = "预览：不会修改网盘".into();
        }
        return Ok(ArchiveRunOutcome {
            ok: true,
            dry_run: true,
            total,
            moved,
            failed,
            skipped,
            items,
            strm_message: String::new(),
            message: format!("预览完成：共 {total} 个视频待整理"),
        });
    }
    if mount.owner <= 0 {
        return Err(ApiError::bad_request("挂载所属管理员无效"));
    }
    for it in items.iter_mut() {
        if mount.mock {
            it.status = "moved".into();
            it.detail = "演示模式：模拟已移动并重命名".into();
            moved += 1;
            continue;
        }
        let mut dest_parent = job.dest_dir.clone();
        let segments: Vec<String> = it
            .target_dir
            .split('/')
            .filter(|s| !s.trim().is_empty())
            .map(|s| s.to_string())
            .collect();
        let mut prep_err: Option<String> = None;
        for seg in &segments {
            match crate::cloud_transfer::ensure_cloud_folder(
                false,
                &mount.provider,
                &mount.cookie,
                &dest_parent,
                seg,
            )
            .await
            {
                Ok(id) => dest_parent = id,
                Err(e) => {
                    prep_err = Some(format!("创建目录「{seg}」失败：{}", e.user_message()));
                    break;
                }
            }
        }
        if let Some(err) = prep_err {
            it.status = "failed".into();
            it.detail = err;
            failed += 1;
            continue;
        }
        match cloud_driver::list_dir_checked(false, &mount.provider, &mount.cookie, &dest_parent)
            .await
        {
            Ok((entries, true)) => {
                if entries
                    .iter()
                    .any(|e| !e.is_dir && e.name == it.target_name)
                {
                    it.status = "skipped".into();
                    it.detail =
                        format!("目标目录已存在同名文件 {}，已跳过（源文件保留）", it.target_name);
                    skipped += 1;
                    continue;
                }
            }
            Ok((_, false)) => {
                it.status = "failed".into();
                it.detail = "目标目录列表不完整，无法确认同名冲突（源文件保留）".into();
                failed += 1;
                continue;
            }
            Err(e) => {
                it.status = "failed".into();
                it.detail = format!("读取目标目录失败（源文件保留）：{}", e.user_message());
                failed += 1;
                continue;
            }
        }
        if let Err(e) =
            crate::cloud_transfer::rename_cloud_file(false, &mount.provider, &mount.cookie, &it.source_id, &it.target_name).await
        {
            it.status = "failed".into();
            it.detail = format!("重命名失败（源文件仍在）：{}", e.user_message());
            failed += 1;
            continue;
        }
        if let Err(e) =
            crate::cloud_transfer::move_cloud_file(false, &mount.provider, &mount.cookie, &it.source_id, &dest_parent).await
        {
            it.status = "failed".into();
            it.detail = format!("移动失败（源文件保留在新名称下）：{}", e.user_message());
            failed += 1;
            continue;
        }
        let verified = match cloud_driver::list_dir_checked(
            false,
            &mount.provider,
            &mount.cookie,
            &dest_parent,
        )
        .await
        {
            Ok((entries, _)) => entries
                .iter()
                .any(|e| !e.is_dir && e.name == it.target_name),
            Err(_) => false,
        };
        if !verified {
            it.status = "verify_failed".into();
            it.detail = format!(
                "已提交移动到目录 {}，但未能在目标目录确认 {}（源目录可能已无该文件，请人工核对）",
                dest_parent, it.target_name
            );
            failed += 1;
            continue;
        }
        it.status = "moved".into();
        it.detail = format!("已移动并重命名为 {}", it.target_name);
        moved += 1;
    }
    let mut strm_message = String::new();
    if moved > 0 {
        if let Some(strm_job_id) = job.strm_job_id {
            match crate::strm::run_job(state, strm_job_id, "archive").await {
                Ok(summary) => strm_message = summary.message,
                Err(e) => strm_message = format!("STRM 生成失败：{}", e.user_message()),
            }
        }
    }
    let skipped_msg = if skipped > 0 { format!("，跳过 {skipped}") } else { String::new() };
    let message = format!(
        "云端整理完成：共 {total} 个，移动 {moved} 个，失败 {failed} 个{skipped_msg}{}",
        if strm_message.is_empty() {
            String::new()
        } else {
            format!("；{}", strm_message)
        }
    );
    let status = if failed > 0 { "error" } else { "ok" };
    sqlx::query(
        "UPDATE archive_jobs SET last_run_at = now(), last_status = $1, last_message = $2, updated_at = now() WHERE id = $3",
    )
    .bind(status)
    .bind(&message)
    .bind(job_id)
    .execute(&state.pool)
    .await?;
    Ok(ArchiveRunOutcome {
        ok: failed == 0,
        dry_run: false,
        total,
        moved,
        failed,
        skipped,
        items,
        strm_message,
        message,
    })
}
