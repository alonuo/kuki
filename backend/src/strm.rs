//! 本地 STRM 媒体库同步。
//!
//! - 数据来源：管理员「网盘挂载」（cloud_mounts）指向的网盘目录，使用任务创建者绑定的网盘 CK 只读扫描；
//! - 定时：每天 / 每周 / 每月固定时间（按服务器本地时区，容器默认 UTC）；
//! - 实时监测：按 `realtime_interval_secs` 间隔轮询网盘目录，发现目录变化即重扫；
//! - 刮削：可选调用 TMDB（需配置 `TMDB_API_KEY`）把视频按「标题 (年份)」归档并写入 .nfo / poster.jpg；
//! - 生成与核对：“以新为准”重建清单——生成/覆盖最新 .strm（内容为播放直链），删除不再存在的旧 .strm 与空目录。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use chrono::{
    DateTime, Datelike, Duration as ChronoDuration, Local, NaiveDate, NaiveDateTime, NaiveTime,
    TimeZone, Utc,
};
use serde::Serialize;
use sqlx::FromRow;

use crate::{
    cloud, cloud_driver, cloud_transfer, config::Config, error::ApiError, strm_rules, tmdb, AppState,
};

pub const MAX_SCAN_DIRS: usize = 300;
pub const MAX_SCAN_FILES: usize = 3000;
pub const MAX_SCAN_DEPTH: usize = 6;

const JOB_COLS: &str = "id, name, mount_id, local_dir, scrape_tmdb, schedule_mode, schedule_hour, schedule_minute, schedule_weekday, schedule_day, realtime, realtime_interval_secs, enabled, last_run_at, last_status, last_message, created_by, fail_count";

/// 同步任务（strm_jobs 表）。
#[derive(Debug, Clone, FromRow)]
pub struct StrmJob {
    pub id: i64,
    pub name: String,
    pub mount_id: i64,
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
    pub created_by: Option<i64>,
    pub fail_count: i32,
}

/// 已生成的 strm 记录（strm_files 表）。
#[derive(Debug, Clone, FromRow)]
pub struct StrmRecord {
    pub remote_file_id: String,
    pub remote_pickcode: String,
    pub remote_name: String,
    pub local_rel_path: String,
    pub target_url: String,
    pub media_type: String,
    pub tmdb_id: Option<i64>,
    pub title: String,
    pub year: String,
    pub file_size: i64,
    /// 对应资源库 media_resources.id（可为空：未匹配到分享资源）
    pub media_id: Option<i64>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct RunSummary {
    pub ok: bool,
    pub scanned: i64,
    pub generated: i64,
    pub removed: i64,
    pub failed: i64,
    pub scraped: i64,
    pub skipped: i64,
    pub unchanged: i64,
    pub message: String,
}

pub async fn list_jobs(pool: &sqlx::PgPool) -> Result<Vec<StrmJob>, ApiError> {
    let sql = format!("SELECT {JOB_COLS} FROM strm_jobs ORDER BY id ASC");
    let rows: Vec<StrmJob> = sqlx::query_as(&sql).fetch_all(pool).await?;
    Ok(rows)
}

pub async fn load_job(pool: &sqlx::PgPool, id: i64) -> Result<StrmJob, ApiError> {
    let sql = format!("SELECT {JOB_COLS} FROM strm_jobs WHERE id = $1");
    let row: Option<StrmJob> = sqlx::query_as(&sql).bind(id).fetch_optional(pool).await?;
    row.ok_or_else(|| ApiError::not_found("同步任务不存在"))
}

// ============================ 校验 / 命名工具 ============================

/// 校验本地目录：必须是相对 STRM_ROOT_DIR 的安全子路径（禁止 .. / 绝对路径 / 非法字符）。
pub fn validate_local_dir(input: &str) -> Result<String, ApiError> {
    let raw = input.trim().replace('\\', "/");
    if raw.is_empty() {
        return Err(ApiError::bad_request(
            "本地目录不能为空（相对 STRM_ROOT_DIR 的子目录，如：电影）",
        ));
    }
    if raw.starts_with('/') {
        return Err(ApiError::bad_request(
            "本地目录必须为相对 STRM_ROOT_DIR 的子目录，不能是绝对路径",
        ));
    }
    let mut parts: Vec<String> = Vec::new();
    for part in raw.split('/') {
        let p = part.trim();
        if p.is_empty() || p == "." {
            continue;
        }
        if p == ".." {
            return Err(ApiError::bad_request("本地目录不能包含 .."));
        }
        if p.chars().count() > 64
            || p.chars().any(|c| {
                c.is_control() || matches!(c, ':' | '*' | '?' | '"' | '<' | '>' | '|')
            })
        {
            return Err(ApiError::bad_request(
                "本地目录包含非法字符（: * ? \" < > |）或片段过长（超过 64 字符）",
            ));
        }
        parts.push(p.to_string());
    }
    if parts.is_empty() {
        return Err(ApiError::bad_request("本地目录不能为空"));
    }
    let joined = parts.join("/");
    if joined.chars().count() > 128 {
        return Err(ApiError::bad_request("本地目录过长（最多 128 个字符）"));
    }
    Ok(joined)
}

pub fn validate_schedule(
    mode: &str,
    hour: i32,
    minute: i32,
    weekday: i32,
    day: i32,
) -> Result<(), ApiError> {
    match mode {
        "manual" | "daily" | "weekly" | "monthly" => {}
        _ => {
            return Err(ApiError::bad_request(
                "调度模式只能为 manual / daily / weekly / monthly",
            ))
        }
    }
    if !(0..=23).contains(&hour) || !(0..=59).contains(&minute) {
        return Err(ApiError::bad_request("时间需为 0-23 时、0-59 分"));
    }
    if !(1..=7).contains(&weekday) {
        return Err(ApiError::bad_request("每周调度需设置 weekday 为 1-7（1=周一，7=周日）"));
    }
    if !(1..=28).contains(&day) {
        return Err(ApiError::bad_request("每月调度需设置 day 为 1-28"));
    }
    Ok(())
}

pub fn validate_interval(secs: i32) -> Result<(), ApiError> {
    if !(60..=86400).contains(&secs) {
        return Err(ApiError::bad_request(
            "实时监测间隔需为 60-86400 秒（1 分钟 ~ 24 小时；建议 300 秒以上，避免触发网盘频控）",
        ));
    }
    Ok(())
}

pub fn is_video_file(name: &str) -> bool {
    const EXTS: [&str; 16] = [
        "mkv", "mp4", "avi", "ts", "m2ts", "mov", "wmv", "flv", "webm", "rmvb", "rm", "mpg",
        "mpeg", "m4v", "vob", "3gp",
    ];
    let lower = name.to_ascii_lowercase();
    match lower.rsplit_once('.') {
        Some((_, ext)) => EXTS.contains(&ext),
        None => false,
    }
}

/// 把字符串清理为可用的本地路径片段（去掉 Windows/Unix 非法字符与控制字符）。
pub fn sanitize_segment(input: &str) -> String {
    let cleaned: String = input
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                ' '
            } else {
                c
            }
        })
        .collect();
    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = collapsed.trim().trim_matches('.').trim();
    let out: String = trimmed.chars().take(80).collect();
    if out.is_empty() {
        "未命名".to_string()
    } else {
        out
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedName {
    pub raw: String,
    pub title: String,
    pub year: Option<String>,
    pub season: Option<i32>,
    pub episode: Option<i32>,
}

fn find_episode(stem: &str) -> Option<(i32, i32)> {
    let bytes = stem.as_bytes();
    let mut i = 0usize;
    while i + 3 < bytes.len() {
        let c = bytes[i] as char;
        if (c == 'S' || c == 's') && (i == 0 || !((bytes[i - 1] as char).is_ascii_alphanumeric())) {
            let mut j = i + 1;
            let mut s_digits = String::new();
            while j < bytes.len() && (bytes[j] as char).is_ascii_digit() && s_digits.len() < 2 {
                s_digits.push(bytes[j] as char);
                j += 1;
            }
            if !s_digits.is_empty() {
                if let Some(b) = bytes.get(j) {
                    if (*b as char) == 'E' || (*b as char) == 'e' {
                        let mut k = j + 1;
                        let mut e_digits = String::new();
                        while k < bytes.len()
                            && (bytes[k] as char).is_ascii_digit()
                            && e_digits.len() < 3
                        {
                            e_digits.push(bytes[k] as char);
                            k += 1;
                        }
                        if !e_digits.is_empty() {
                            let s: i32 = s_digits.parse().unwrap_or(1);
                            let e: i32 = e_digits.parse().unwrap_or(1);
                            return Some((s, e));
                        }
                    }
                }
            }
        }
        i += 1;
    }
    None
}

fn find_year(stem: &str) -> Option<(usize, String)> {
    let bytes = stem.as_bytes();
    let mut i = 0usize;
    while i + 4 <= bytes.len() {
        let seg_bytes = &bytes[i..i + 4];
        if seg_bytes.iter().all(|b| b.is_ascii_digit()) {
            let seg = std::str::from_utf8(seg_bytes).unwrap_or("0000");
            let left_ok = i == 0 || !((bytes[i - 1] as char).is_ascii_alphanumeric());
            let right_ok =
                i + 4 == bytes.len() || !((bytes[i + 4] as char).is_ascii_alphanumeric());
            if left_ok && right_ok {
                let y: i32 = seg.parse().unwrap_or(0);
                if (1900..=2100).contains(&y) {
                    return Some((i, seg.to_string()));
                }
            }
        }
        // 只在 UTF-8 字符边界前进
        let mut step = 1usize;
        while i + step < bytes.len() && !stem.is_char_boundary(i + step) {
            step += 1;
        }
        i += step;
    }
    None
}

const QUALITY_TOKENS: [&str; 44] = [
    "1080p", "2160p", "4k", "720p", "480p", "bluray", "blu-ray", "web-dl", "webdl", "webrip",
    "hdtv", "x264", "x265", "h264", "h265", "hevc", "avc", "aac", "ac3", "dts", "remux", "hdr",
    "hdr10", "dv", "dolby", "atmos", "10bit", "8bit", "uhd", "proper", "repack", "internal",
    "extended", "unrated", "chinese", "中字", "国语", "粤语", "双语", "字幕", "高清", "蓝光",
    "全集", "高码",
];

/// 从视频文件名解析标题 / 年份 / 季集（用于 TMDB 搜索与兜底命名）。
pub fn parse_media_name(file_name: &str) -> ParsedName {
    let raw = file_name.to_string();
    let stem = match file_name.rsplit_once('.') {
        Some((left, _)) => left,
        None => file_name,
    };
    let episode = find_episode(stem);
    let year_hit = find_year(stem);
    let ep_pos = find_episode_pos(stem);
    let yr_pos = year_hit.as_ref().map(|(i, _)| *i);
    let cut = match (ep_pos, yr_pos) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    };
    let title_part = match cut {
        Some(pos) => &stem[..pos],
        None => stem,
    };
    let normalized = title_part.replace(['.', '_'], " ");
    let mut kept: Vec<String> = Vec::new();
    for token in normalized.split_whitespace() {
        let t = token.trim();
        if t.is_empty() {
            continue;
        }
        if t.starts_with('[') || t.starts_with('【') || t.starts_with('(') || t.starts_with('（') {
            continue;
        }
        if t.chars().all(|c| c == '-' || c == ' ') {
            continue;
        }
        if QUALITY_TOKENS
            .iter()
            .any(|q| t.eq_ignore_ascii_case(q))
        {
            continue;
        }
        kept.push(t.to_string());
    }
    let mut title = kept.join(" ");
    if title.trim().is_empty() {
        title = normalized.trim().to_string();
    }
    if title.trim().is_empty() {
        title = stem.to_string();
    }
    let (season, ep) = match episode {
        Some((s, e)) => (Some(s), Some(e)),
        None => (None, None),
    };
    ParsedName {
        raw: raw.clone(),
        title: title.trim().to_string(),
        year: year_hit.map(|(_, y)| y),
        season,
        episode: ep,
    }
}

fn find_episode_pos(stem: &str) -> Option<usize> {
    let bytes = stem.as_bytes();
    let mut i = 0usize;
    while i + 3 < bytes.len() {
        let c = bytes[i] as char;
        if (c == 'S' || c == 's') && (i == 0 || !((bytes[i - 1] as char).is_ascii_alphanumeric())) {
            let mut j = i + 1;
            let mut s_digits = String::new();
            while j < bytes.len() && (bytes[j] as char).is_ascii_digit() && s_digits.len() < 2 {
                s_digits.push(bytes[j] as char);
                j += 1;
            }
            if !s_digits.is_empty() {
                if let Some(b) = bytes.get(j) {
                    if (*b as char) == 'E' || (*b as char) == 'e' {
                        return Some(i);
                    }
                }
            }
        }
        let mut step = 1usize;
        while i + step < bytes.len() && !stem.is_char_boundary(i + step) {
            step += 1;
        }
        i += step;
    }
    None
}

// ============================ 刮削与路径规划 ============================

#[derive(Debug, Clone)]
pub struct ScrapeResult {
    pub media_type: String,
    pub tmdb_id: i64,
    pub title: String,
    pub year: String,
    pub overview: String,
    pub poster_url: String,
}

/// 同一目标路径冲突时追加序号（以最新扫描到的文件为准保留，其它追加 [2]、[3]…）。
pub fn dedupe_rel_path(rel: String, used: &mut HashSet<String>) -> String {
    if used.insert(rel.clone()) {
        return rel;
    }
    let (base, ext) = match rel.rsplit_once('.') {
        Some((b, e)) => (b.to_string(), format!(".{e}")),
        None => (rel.clone(), String::new()),
    };
    let mut n = 2usize;
    loop {
        let candidate = format!("{base} [{n}]{ext}");
        if used.insert(candidate.clone()) {
            return candidate;
        }
        n += 1;
    }
}

fn xml_escape(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

pub fn movie_nfo(s: &ScrapeResult) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<movie>\n  <title>{}</title>\n  <year>{}</year>\n  <tmdbid>{}</tmdbid>\n  <plot>{}</plot>\n</movie>\n",
        xml_escape(&s.title),
        xml_escape(&s.year),
        s.tmdb_id,
        xml_escape(&s.overview)
    )
}

pub fn tvshow_nfo(s: &ScrapeResult) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<tvshow>\n  <title>{}</title>\n  <year>{}</year>\n  <tmdbid>{}</tmdbid>\n  <plot>{}</plot>\n</tvshow>\n",
        xml_escape(&s.title),
        xml_escape(&s.year),
        s.tmdb_id,
        xml_escape(&s.overview)
    )
}

// ============================ 调度时间计算 ============================

/// 返回 `now` 之前（含）最近一次计划执行时间；manual 返回 None。
pub fn prev_scheduled_at(
    mode: &str,
    hour: u32,
    minute: u32,
    weekday: u32,
    day: u32,
    now: NaiveDateTime,
) -> Option<NaiveDateTime> {
    let t = NaiveTime::from_hms_opt(hour, minute, 0)?;
    let today = now.date();
    match mode {
        "daily" => {
            let cand = today.and_time(t);
            if cand <= now {
                Some(cand)
            } else {
                Some((today - ChronoDuration::days(1)).and_time(t))
            }
        }
        "weekly" => {
            if !(1..=7).contains(&weekday) {
                return None;
            }
            let cur = today.weekday().number_from_monday();
            let mut back = (cur + 7 - weekday) % 7;
            let mut cand = (today - ChronoDuration::days(back as i64)).and_time(t);
            if cand > now {
                back += 7;
                cand = (today - ChronoDuration::days(back as i64)).and_time(t);
            }
            Some(cand)
        }
        "monthly" => {
            if !(1..=28).contains(&day) {
                return None;
            }
            let mut year = today.year();
            let mut month = today.month();
            let mut cand = NaiveDate::from_ymd_opt(year, month, day)?.and_time(t);
            if cand > now {
                if month == 1 {
                    year -= 1;
                    month = 12;
                } else {
                    month -= 1;
                }
                cand = NaiveDate::from_ymd_opt(year, month, day)?.and_time(t);
            }
            Some(cand)
        }
        _ => None,
    }
}

/// 网盘接口全局节流：任意两次网盘网络请求之间至少间隔 500ms（跨任务串行），
/// 避免实时监测或多任务并发时突发大量请求触发 115 / 123 的频控与风控。
async fn throttle_cloud() {
    static LAST: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    let wait = {
        let mut guard = LAST.lock().unwrap_or_else(|e| e.into_inner());
        let now = std::time::Instant::now();
        let gap = Duration::from_millis(500);
        let wait = match *guard {
            Some(prev) => {
                let elapsed = now.duration_since(prev);
                if elapsed < gap {
                    gap - elapsed
                } else {
                    Duration::ZERO
                }
            }
            None => Duration::ZERO,
        };
        *guard = Some(now + wait);
        wait
    };
    if !wait.is_zero() {
        tokio::time::sleep(wait).await;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Due {
    No,
    Realtime,
    Scheduled,
}

/// 连续失败后的额外退避秒数：60s、120s、240s… 最长 3600s（被频控/风控时越试越糟，需要冷静期）。
fn realtime_backoff_secs(fail_count: i32) -> i64 {
    if fail_count <= 0 {
        return 0;
    }
    let exp = (fail_count - 1).clamp(0, 6) as u32;
    (60i64 << exp).min(3600)
}

/// 判断任务当前是否应执行：
/// - 定时到点 → Scheduled（全量刷新直链）
/// - 实时监测到期 → Realtime（增量比对，未变化文件不请求网盘）
/// 实时监测受最小间隔与连续失败退避保护。
fn due_kind(job: &StrmJob, now_utc: DateTime<Utc>) -> Due {
    if !job.enabled {
        return Due::No;
    }
    let now_local = Local::now().naive_local();
    if let Some(prev) = prev_scheduled_at(
        &job.schedule_mode,
        job.schedule_hour.max(0) as u32,
        job.schedule_minute.max(0) as u32,
        job.schedule_weekday.max(1) as u32,
        job.schedule_day.max(1) as u32,
        now_local,
    ) {
        if let Some(prev_utc) = Local
            .from_local_datetime(&prev)
            .earliest()
            .map(|d| d.with_timezone(&Utc))
        {
            let scheduled_due = match job.last_run_at {
                Some(last) => last < prev_utc,
                None => true,
            };
            if scheduled_due {
                return Due::Scheduled;
            }
        }
    }
    if job.realtime {
        let base = job.realtime_interval_secs.max(60) as i64;
        let need = base + realtime_backoff_secs(job.fail_count);
        let elapsed = job
            .last_run_at
            .map(|t| (now_utc - t).num_seconds())
            .unwrap_or(i64::MAX);
        if elapsed >= need {
            return Due::Realtime;
        }
    }
    Due::No
}

/// 后台调度循环：每 20 秒只在本地数据库里检查一次任务（不请求网盘）；
/// 到点（全量刷新直链）或到达实时监测间隔（增量比对）才真正执行任务。
pub async fn scheduler_loop(state: AppState) {
    let mut tick = tokio::time::interval(Duration::from_secs(20));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tick.tick().await;
        let sql = format!("SELECT {JOB_COLS} FROM strm_jobs WHERE enabled = true");
        let jobs: Vec<StrmJob> = match sqlx::query_as(&sql).fetch_all(&state.pool).await {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!("strm 调度查询任务失败：{e}");
                continue;
            }
        };
        let now = Utc::now();
        for job in jobs {
            let trigger = match due_kind(&job, now) {
                Due::Scheduled => "scheduler",
                Due::Realtime => "realtime",
                Due::No => continue,
            };
            // 任务仍在运行（例如上一轮同步耗时较长）时跳过本轮调度，避免堆积无意义的冲突日志/任务
            if lock_running_set().contains(&job.id) {
                continue;
            }
            let st = state.clone();
            let jid = job.id;
            tokio::spawn(async move {
                if let Err(e) = run_job(&st, jid, trigger).await {
                    tracing::warn!("strm 任务 {jid}（{trigger}）运行失败：{e:?}");
                }
            });
        }
    }
}

// ============================ 扫描 / 同步 ============================

struct RemoteFile {
    id: String,
    pickcode: String,
    name: String,
    size: i64,
    etag: String,
    s3key_flag: String,
}

async fn scan_remote(
    mock: bool,
    provider: &str,
    cookie: &str,
    root_dir: &str,
) -> Result<Vec<RemoteFile>, ApiError> {
    let mut files: Vec<RemoteFile> = Vec::new();
    let mut queue: Vec<(String, usize)> = vec![(root_dir.to_string(), 0usize)];
    let mut visited: HashSet<String> = HashSet::new();
    let mut dir_count = 0usize;
    while let Some((dir, depth)) = queue.pop() {
        if dir_count >= MAX_SCAN_DIRS || files.len() >= MAX_SCAN_FILES {
            break;
        }
        if !visited.insert(dir.clone()) {
            continue;
        }
        dir_count += 1;
        if !mock {
            throttle_cloud().await;
        }
        let entries = cloud_driver::list_dir(mock, provider, cookie, &dir).await?;
        for entry in entries {
            if entry.is_dir {
                if depth + 1 <= MAX_SCAN_DEPTH {
                    queue.push((entry.id.clone(), depth + 1));
                }
            } else if is_video_file(&entry.name) {
                files.push(RemoteFile {
                    id: entry.id.clone(),
                    pickcode: entry.pickcode.clone(),
                    name: entry.name.clone(),
                    size: entry.size,
                    etag: entry.etag.clone(),
                    s3key_flag: entry.s3key_flag.clone(),
                });
            }
        }
    }
    Ok(files)
}

fn stable_hash(s: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// 刮削单个文件：支持规则覆盖（强制类型 / 指定 TMDB ID / 改名标题与年份）与语言设置。
/// 演示模式（cloud_driver_mock=true 且非生产）下不访问 TMDB，生成确定性的演示刮削结果。
#[allow(clippy::too_many_arguments)]
async fn scrape_one(
    api_key: &str,
    parsed: &ParsedName,
    forced_type: Option<&str>,
    forced_tmdb_id: Option<i64>,
    title_override: Option<&str>,
    year_override: Option<&str>,
    language: &str,
    mock: bool,
) -> Option<ScrapeResult> {
    let inferred = if parsed.season.is_some() || parsed.episode.is_some() {
        "tv"
    } else {
        "movie"
    };
    let media_type = match forced_type {
        Some("tv") => "tv",
        Some("movie") => "movie",
        _ => inferred,
    };
    let title_override = title_override.map(|s| s.trim()).filter(|s| !s.is_empty());
    let year_override = year_override.map(|s| s.trim()).filter(|s| !s.is_empty());
    let query = title_override
        .map(|s| s.to_string())
        .unwrap_or_else(|| parsed.title.trim().to_string());

    if mock {
        if query.is_empty() && forced_tmdb_id.is_none() {
            return None;
        }
        let seed = format!(
            "{query}|{media_type}|{}",
            forced_tmdb_id.map(|v| v.to_string()).unwrap_or_default()
        );
        let tmdb_id =
            forced_tmdb_id.unwrap_or_else(|| (stable_hash(&seed) % 900_000 + 100_000) as i64);
        let year = year_override
            .map(|s| s.to_string())
            .or_else(|| parsed.year.clone())
            .unwrap_or_else(|| "2024".to_string());
        return Some(ScrapeResult {
            media_type: media_type.to_string(),
            tmdb_id,
            title: if query.is_empty() {
                format!("TMDB #{tmdb_id}")
            } else {
                query
            },
            year,
            overview: "（演示模式刮削结果，未请求 TMDB）".to_string(),
            poster_url: String::new(),
        });
    }

    let key = api_key.trim();
    if key.is_empty() {
        return None;
    }
    let mut item: Option<tmdb::TmdbItem> = None;
    if let Some(id) = forced_tmdb_id {
        if let Ok(d) = tmdb::detail(key, media_type, id, language).await {
            item = Some(d);
        }
    }
    if item.is_none() {
        if query.is_empty() {
            return None;
        }
        let results = tmdb::search_with_lang(key, media_type, &query, language)
            .await
            .ok()?;
        let chosen = if let Some(year) = year_override.or(parsed.year.as_deref()) {
            results
                .iter()
                .find(|r| r.release_date.starts_with(year))
                .or_else(|| results.first())?
        } else {
            results.first()?
        };
        item = Some(chosen.clone());
    }
    let chosen = item?;
    let year = year_override
        .map(|s| s.to_string())
        .unwrap_or_else(|| chosen.release_date.chars().take(4).collect());
    let title = title_override
        .map(|s| s.to_string())
        .unwrap_or_else(|| chosen.title.clone());
    Some(ScrapeResult {
        media_type: media_type.to_string(),
        tmdb_id: chosen.tmdb_id,
        title,
        year,
        overview: chosen.overview,
        poster_url: chosen.poster_url,
    })
}

async fn download_poster(url: &str, dest: &Path) -> bool {
    if dest.exists() {
        return true;
    }
    let Ok(client) = crate::http::client(20) else {
        return false;
    };
    match client.get(url).send().await {
        Ok(resp) if resp.status().is_success() => match resp.bytes().await {
            Ok(bytes) if !bytes.is_empty() && bytes.len() < 5_000_000 => {
                tokio::fs::write(dest, &bytes).await.is_ok()
            }
            _ => false,
        },
        _ => false,
    }
}

fn job_root(config: &Config, job: &StrmJob) -> PathBuf {
    PathBuf::from(config.strm_root_dir.trim()).join(&job.local_dir)
}

fn truncate(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

fn running_set() -> &'static Mutex<HashSet<i64>> {
    static SET: OnceLock<Mutex<HashSet<i64>>> = OnceLock::new();
    SET.get_or_init(|| Mutex::new(HashSet::new()))
}

fn lock_running_set() -> std::sync::MutexGuard<'static, HashSet<i64>> {
    running_set().lock().unwrap_or_else(|e| e.into_inner())
}

/// 任务运行标记的 RAII 守卫：即使任务 panic 也会在栈展开时移除标记，避免任务永久卡在“运行中”。
struct RunningGuard(i64);

impl Drop for RunningGuard {
    fn drop(&mut self) {
        lock_running_set().remove(&self.0);
    }
}

/// 手动 / 调度 / 实时监测统一入口（同一任务串行执行）。
pub async fn run_job(state: &AppState, job_id: i64, trigger: &str) -> Result<RunSummary, ApiError> {
    {
        let mut set = lock_running_set();
        if !set.insert(job_id) {
            return Err(ApiError::conflict("该同步任务正在运行中，请稍后再试"));
        }
    }
    let _guard = RunningGuard(job_id);
    run_job_inner(state, job_id, trigger).await
}

async fn run_job_inner(
    state: &AppState,
    job_id: i64,
    trigger: &str,
) -> Result<RunSummary, ApiError> {
    let job = load_job(&state.pool, job_id).await?;
    // 手动运行与定时任务：全量刷新直链；实时监测：只重新处理有变化的文件（节省请求、避免触发网盘频控）
    let refresh_urls = trigger != "realtime";
    let outcome = run_sync(state, &job, refresh_urls).await;
    let (status, message, next_fail) = match &outcome {
        Ok(s) => ("ok".to_string(), s.message.clone(), 0i32),
        Err(e) => (
            "error".to_string(),
            truncate(e.user_message(), 500),
            job.fail_count.saturating_add(1),
        ),
    };
    sqlx::query(
        "UPDATE strm_jobs SET last_run_at = now(), last_status = $1, last_message = $2, fail_count = $3, updated_at = now() WHERE id = $4",
    )
    .bind(&status)
    .bind(&message)
    .bind(next_fail)
    .bind(job_id)
    .execute(&state.pool)
    .await?;
    outcome
}

async fn run_sync(
    state: &AppState,
    job: &StrmJob,
    refresh_urls: bool,
) -> Result<RunSummary, ApiError> {
    let mount: Option<(String, String, String, Option<i64>)> = sqlx::query_as(
        "SELECT provider, remote_root, status, created_by FROM cloud_mounts WHERE id = $1",
    )
    .bind(job.mount_id)
    .fetch_optional(&state.pool)
    .await?;
    let (provider, remote_root, status, mount_owner) =
        mount.ok_or_else(|| ApiError::bad_request("同步任务关联的网盘挂载不存在"))?;
    if status != "mounted" {
        return Err(ApiError::bad_request("挂载已停用，请先启用后再同步"));
    }
    let owner = job
        .created_by
        .or(mount_owner)
        .ok_or_else(|| ApiError::bad_request("无法确定使用哪个账号的网盘 CK，请重新创建同步任务"))?;
    let cookie_row: Option<(String,)> = sqlx::query_as(
        "SELECT cookie_ciphertext FROM cloud_accounts WHERE user_id = $1 AND provider = $2",
    )
    .bind(owner)
    .bind(&provider)
    .fetch_optional(&state.pool)
    .await?;
    let Some((ciphertext,)) = cookie_row else {
        return Err(ApiError::bad_request(format!(
            "同步任务创建者尚未绑定 {provider} 网盘 CK，请先到「网盘账号」绑定"
        )));
    };
    let cookie = cloud::decrypt_cookie(&state.config.ck_secret, &ciphertext)?;

    let files = scan_remote(
        state.config.cloud_driver_mock,
        &provider,
        &cookie,
        &remote_root,
    )
    .await?;
    let scanned = files.len() as i64;

    let old_rows: Vec<StrmRecord> = sqlx::query_as(
        "SELECT remote_file_id, remote_pickcode, remote_name, local_rel_path, target_url, media_type, tmdb_id, title, year, file_size, media_id FROM strm_files WHERE job_id = $1",
    )
    .bind(job.id)
    .fetch_all(&state.pool)
    .await?;
    let old_map: HashMap<String, StrmRecord> = old_rows
        .iter()
        .cloned()
        .map(|r| (r.remote_file_id.clone(), r))
        .collect();

    let root = job_root(&state.config, job);
    tokio::fs::create_dir_all(&root)
        .await
        .map_err(|e| ApiError::internal(format!("创建本地 STRM 目录失败：{e}")))?;

    let mut new_rows: Vec<StrmRecord> = Vec::new();
    let mut used_paths: HashSet<String> = HashSet::new();
    let mut generated = 0i64;
    let mut failed = 0i64;
    let mut scraped = 0i64;
    let mut skipped = 0i64;
    let mut unchanged = 0i64;
    let tmdb_key = state.config.tmdb_api_key.clone();
    let mocked = state.config.cloud_driver_mock;
    let settings = strm_rules::load_settings(&state.pool).await?;
    let rules = strm_rules::load_rules_for_job(&state.pool, job.id).await?;

    for f in &files {
        let effect = strm_rules::apply_rules(&rules, job.id, &f.name);
        if effect.ignore {
            skipped += 1;
            continue;
        }
        // 实时增量：文件 id / 名称 / 大小 / 直链标识均未变化时直接复用旧记录，
        // 不再请求直链接口、不重复 TMDB 刮削，大幅减少轮询请求量。
        if !refresh_urls {
            if let Some(old) = old_map.get(&f.id) {
                let unchanged_file = old.remote_name == f.name
                    && old.file_size == f.size
                    && old.remote_pickcode == f.pickcode
                    && !old.target_url.is_empty();
                if unchanged_file {
                    unchanged += 1;
                    let rel = dedupe_rel_path(old.local_rel_path.clone(), &mut used_paths);
                    let abs = root.join(&rel);
                    if !abs.exists() {
                        if let Some(parent) = abs.parent() {
                            let _ = tokio::fs::create_dir_all(parent).await;
                        }
                        if let Err(e) =
                            tokio::fs::write(&abs, format!("{}\n", old.target_url)).await
                        {
                            // 写盘瞬时失败：仍保留旧记录（避免旧记录被删而级联清掉分享缓存与用户副本收据）
                            tracing::warn!("strm 重写失败，保留旧记录 {}：{e}", abs.display());
                            failed += 1;
                        }
                    }
                    new_rows.push(StrmRecord {
                        remote_file_id: f.id.clone(),
                        remote_pickcode: f.pickcode.clone(),
                        remote_name: f.name.clone(),
                        local_rel_path: rel,
                        target_url: old.target_url.clone(),
                        media_type: old.media_type.clone(),
                        tmdb_id: old.tmdb_id,
                        title: old.title.clone(),
                        year: old.year.clone(),
                        file_size: f.size,
                        media_id: old.media_id,
                    });
                    continue;
                }
            }
        }
        let mut parsed = parse_media_name(&f.name);
        if let Some(t) = &effect.title_override {
            parsed.title = t.clone();
        }
        if let Some(y) = &effect.year_override {
            parsed.year = Some(y.clone());
        }
        if let Some(s) = effect.season_override {
            parsed.season = Some(s);
        }
        if let Some(e) = effect.episode_override {
            parsed.episode = Some(e);
        }
        let forced_type: Option<&str> = effect.forced_media_type.as_deref();
        let scrape: Option<ScrapeResult> = if job.scrape_tmdb {
            match tmdb_key
                .as_deref()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
            {
                Some(key) => {
                    let s = scrape_one(
                        key,
                        &parsed,
                        forced_type,
                        effect.tmdb_id,
                        effect.title_override.as_deref(),
                        effect.year_override.as_deref(),
                        &settings.language,
                        false,
                    )
                    .await;
                    if s.is_some() {
                        scraped += 1;
                    }
                    s
                }
                None if mocked => {
                    let s = scrape_one(
                        "",
                        &parsed,
                        forced_type,
                        effect.tmdb_id,
                        effect.title_override.as_deref(),
                        effect.year_override.as_deref(),
                        &settings.language,
                        true,
                    )
                    .await;
                    if s.is_some() {
                        scraped += 1;
                    }
                    s
                }
                None => None,
            }
        } else {
            None
        };
        let meta = cloud_transfer::FileMeta {
            file_name: f.name.clone(),
            size: f.size,
            etag: f.etag.clone(),
            s3key_flag: f.s3key_flag.clone(),
        };
        if !mocked {
            throttle_cloud().await;
        }
        let url_result = cloud_transfer::play_url_for(
            mocked,
            &provider,
            &cookie,
            &f.id,
            &f.pickcode,
            Some(&meta),
        )
        .await;

        let (rel, target_url, media_type, tmdb_id, title, year, plan_nfo, plan_poster) =
            match url_result {
                Ok(info) => {
                    let (rel_base, nfo_rel, poster_rel) =
                        strm_rules::plan_rel_paths_with(&parsed, scrape.as_ref(), &f.name, &settings);
                    let rel = dedupe_rel_path(rel_base, &mut used_paths);
                    let (mtype, tid, ttl, yr) = match &scrape {
                        Some(s) => (
                            s.media_type.clone(),
                            Some(s.tmdb_id),
                            s.title.clone(),
                            s.year.clone(),
                        ),
                        None => (
                            String::new(),
                            None,
                            parsed.title.clone(),
                            parsed.year.clone().unwrap_or_default(),
                        ),
                    };
                    (rel, info.url, mtype, tid, ttl, yr, nfo_rel, poster_rel)
                }
                Err(_) => {
                    if let Some(old) = old_map.get(&f.id) {
                        if !old.target_url.is_empty() {
                            let rel = dedupe_rel_path(old.local_rel_path.clone(), &mut used_paths);
                            (
                                rel,
                                old.target_url.clone(),
                                old.media_type.clone(),
                                old.tmdb_id,
                                old.title.clone(),
                                old.year.clone(),
                                None,
                                None,
                            )
                        } else {
                            failed += 1;
                            continue;
                        }
                    } else {
                        failed += 1;
                        continue;
                    }
                }
            };

        let abs = root.join(&rel);
        let Some(parent) = abs.parent() else {
            failed += 1;
            continue;
        };
        let mut write_ok = true;
        if let Err(e) = tokio::fs::create_dir_all(parent).await {
            tracing::warn!("strm 创建目录失败 {}：{e}", parent.display());
            write_ok = false;
        } else if let Err(e) = tokio::fs::write(&abs, format!("{target_url}\n")).await {
            tracing::warn!("strm 写入失败 {}：{e}", abs.display());
            write_ok = false;
        }
        if !write_ok {
            failed += 1;
            // 写盘瞬时失败：保留已有旧记录（若丢弃该文件，随后会删除旧记录并级联清掉分享缓存与用户副本收据）
            if let Some(old) = old_map.get(&f.id) {
                if !old.target_url.is_empty() {
                    new_rows.push(StrmRecord {
                        remote_file_id: f.id.clone(),
                        remote_pickcode: f.pickcode.clone(),
                        remote_name: f.name.clone(),
                        local_rel_path: rel,
                        target_url: old.target_url.clone(),
                        media_type: old.media_type.clone(),
                        tmdb_id: old.tmdb_id,
                        title: old.title.clone(),
                        year: old.year.clone(),
                        file_size: old.file_size,
                        media_id: old.media_id,
                    });
                }
            }
            continue;
        }
        generated += 1;

        if let Some(s) = &scrape {
            let is_tv = s.media_type == "tv" && (parsed.season.is_some() || parsed.episode.is_some());
            if let Some(nfo_rel) = &plan_nfo {
                let nfo = if is_tv { tvshow_nfo(s) } else { movie_nfo(s) };
                let nfo_abs = root.join(nfo_rel);
                if let Some(nfo_parent) = nfo_abs.parent() {
                    let _ = tokio::fs::create_dir_all(nfo_parent).await;
                }
                let _ = tokio::fs::write(&nfo_abs, nfo).await;
            }
            if let Some(poster_rel) = &plan_poster {
                let poster_abs = root.join(poster_rel);
                if let Some(poster_parent) = poster_abs.parent() {
                    let _ = tokio::fs::create_dir_all(poster_parent).await;
                }
                let _ = download_poster(&s.poster_url, &poster_abs).await;
            }
        }

        // 自动匹配资源库中对应的分享链接（只记录数据库关联，不触碰磁盘上的 .strm 文件）
        let matched_media =
            crate::playback::match_media_id(&state.pool, &provider, &title, &f.name).await;
        new_rows.push(StrmRecord {
            remote_file_id: f.id.clone(),
            remote_pickcode: f.pickcode.clone(),
            remote_name: f.name.clone(),
            local_rel_path: rel,
            target_url,
            media_type,
            tmdb_id,
            title,
            year,
            file_size: f.size,
            media_id: matched_media,
        });
    }

    // “以新为准”：删除不再存在的旧 .strm（先按旧记录，再扫本地目录兜底清理遗留 .strm）
    let new_paths: HashSet<String> = new_rows.iter().map(|r| r.local_rel_path.clone()).collect();
    let mut removed = 0i64;
    for old in &old_rows {
        if new_paths.contains(&old.local_rel_path) {
            continue;
        }
        let abs = root.join(&old.local_rel_path);
        if tokio::fs::remove_file(&abs).await.is_ok() {
            removed += 1;
        }
    }
    let mut on_disk: Vec<String> = Vec::new();
    collect_strm_files(&root, &root, &mut on_disk);
    for rel in on_disk {
        if new_paths.contains(&rel) {
            continue;
        }
        let abs = root.join(&rel);
        if tokio::fs::remove_file(&abs).await.is_ok() {
            removed += 1;
        }
    }
    remove_empty_dirs(&root);

    let mut tx = state.pool.begin().await?;
    // 原地 upsert（按 job_id + remote_file_id）：保留既有记录 id，避免重新同步后用户的 STRM 播放地址、
    // 网盘副本收据与自动分享缓存（share_url / access_code）失效
    let mut keep_remote_ids: Vec<String> = Vec::with_capacity(new_rows.len());
    for r in &new_rows {
        sqlx::query(
            "INSERT INTO strm_files (job_id, remote_file_id, remote_pickcode, remote_name, local_rel_path, target_url, media_type, tmdb_id, title, year, file_size, media_id) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12) \
             ON CONFLICT (job_id, remote_file_id) DO UPDATE SET \
                 remote_pickcode = EXCLUDED.remote_pickcode, \
                 remote_name = EXCLUDED.remote_name, \
                 local_rel_path = EXCLUDED.local_rel_path, \
                 target_url = EXCLUDED.target_url, \
                 media_type = EXCLUDED.media_type, \
                 tmdb_id = EXCLUDED.tmdb_id, \
                 title = EXCLUDED.title, \
                 year = EXCLUDED.year, \
                 file_size = EXCLUDED.file_size, \
                 media_id = COALESCE(EXCLUDED.media_id, strm_files.media_id), \
                 updated_at = now()",
        )
        .bind(job.id)
        .bind(&r.remote_file_id)
        .bind(&r.remote_pickcode)
        .bind(&r.remote_name)
        .bind(&r.local_rel_path)
        .bind(&r.target_url)
        .bind(&r.media_type)
        .bind(r.tmdb_id)
        .bind(&r.title)
        .bind(&r.year)
        .bind(r.file_size)
        .bind(r.media_id)
        .execute(&mut *tx)
        .await?;
        keep_remote_ids.push(r.remote_file_id.clone());
    }
    // 仅删除本次扫描中已不存在的旧记录（其用户副本收据随之级联清理；用户网盘里的旧副本不会被自动删除）
    for old in &old_rows {
        if !keep_remote_ids.iter().any(|id| id == &old.remote_file_id) {
            let receipt_count: (i64,) = sqlx::query_as(
                "SELECT count(*) FROM strm_receipts r JOIN strm_files f ON f.id = r.strm_file_id \
                 WHERE f.job_id = $1 AND f.remote_file_id = $2",
            )
            .bind(job.id)
            .bind(&old.remote_file_id)
            .fetch_one(&mut *tx)
            .await
            .unwrap_or((0,));
            if receipt_count.0 > 0 {
                tracing::warn!(
                    job = %job.name,
                    file = %old.remote_name,
                    receipts = receipt_count.0,
                    "旧 STRM 记录被删除：对应用户网盘副本将无法再通过面板清理（未触碰用户/管理员网盘数据）"
                );
            }
            sqlx::query("DELETE FROM strm_files WHERE job_id = $1 AND remote_file_id = $2")
                .bind(job.id)
                .bind(&old.remote_file_id)
                .execute(&mut *tx)
                .await?;
        }
    }
    tx.commit().await?;

    // 刮削 / 同步完成后预热分享：为新出现或尚未就绪的 STRM 记录自动创建分享链接；
    // 已就绪（已有可用的分享缓存）的记录不会重复创建；新旧资源替换时旧记录已在上方删除、新记录按新资源分享。
    // mock 模式无网络请求与限速，直接同步完成（保证测试确定性）；真实驱动在后台执行，避免阻塞同步 / 实时监测链路。
    if state.config.cloud_driver_mock {
        let (prewarmed, prewarm_failed) = crate::playback::prewarm_job_shares(
            &state.pool,
            &state.config.ck_secret,
            true,
            job.id,
            20,
            false,
        )
        .await;
        if prewarmed > 0 || prewarm_failed > 0 {
            tracing::info!(job = %job.name, prewarmed, prewarm_failed, "STRM 分享预热完成");
        }
    } else {
        let pool = state.pool.clone();
        let ck_secret = state.config.ck_secret.clone();
        let job_id = job.id;
        let job_name = job.name.clone();
        tokio::spawn(async move {
            let (prewarmed, prewarm_failed) = crate::playback::prewarm_job_shares(
                &pool, &ck_secret, false, job_id, 20, false,
            )
            .await;
            if prewarmed > 0 || prewarm_failed > 0 {
                tracing::info!(job = %job_name, prewarmed, prewarm_failed, "STRM 分享预热完成");
            }
        });
    }

    let message = format!(
        "扫描 {scanned} 个视频文件（规则忽略 {skipped} 个，未变化复用 {unchanged} 个）：生成/更新 {generated} 个 strm，TMDB 刮削 {scraped} 个，失败 {failed} 个，清理旧 strm {removed} 个"
    );
    tracing::info!(job = %job.name, "{message}");
    Ok(RunSummary {
        ok: true,
        scanned,
        generated,
        removed,
        failed,
        scraped,
        skipped,
        unchanged,
        message,
    })
}

fn collect_strm_files(dir: &Path, base: &Path, out: &mut Vec<String>) {
    if let Ok(entries) = std::fs::read_dir(dir) {
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                collect_strm_files(&p, base, out);
            } else if p
                .extension()
                .and_then(|s| s.to_str())
                .map(|s| s.eq_ignore_ascii_case("strm"))
                .unwrap_or(false)
            {
                if let Ok(rel) = p.strip_prefix(base) {
                    out.push(rel.to_string_lossy().replace('\\', "/"));
                }
            }
        }
    }
}

fn remove_empty_dirs(dir: &Path) {
    if let Ok(entries) = std::fs::read_dir(dir) {
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                remove_empty_dirs(&p);
                let _ = std::fs::remove_dir(&p);
            }
        }
    }
}

/// 删除任务时清理其生成的本地 .strm 文件（仅清理自己记录过的文件与空目录）。
pub async fn cleanup_job_files(state: &AppState, job: &StrmJob) -> i64 {
    let root = job_root(&state.config, job);
    let rows: Vec<(String,)> =
        sqlx::query_as("SELECT local_rel_path FROM strm_files WHERE job_id = $1")
            .bind(job.id)
            .fetch_all(&state.pool)
            .await
            .unwrap_or_default();
    let mut removed = 0i64;
    for (rel,) in rows {
        let abs = root.join(&rel);
        if tokio::fs::remove_file(&abs).await.is_ok() {
            removed += 1;
        }
    }
    let mut on_disk: Vec<String> = Vec::new();
    collect_strm_files(&root, &root, &mut on_disk);
    for rel in on_disk {
        if tokio::fs::remove_file(root.join(&rel)).await.is_ok() {
            removed += 1;
        }
    }
    remove_empty_dirs(&root);
    removed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_dir_validation() {
        assert_eq!(validate_local_dir(" 电影 ").unwrap(), "电影");
        assert_eq!(validate_local_dir("电影/115 库").unwrap(), "电影/115 库");
        assert_eq!(validate_local_dir("a//b").unwrap(), "a/b");
        assert!(validate_local_dir("").is_err());
        assert!(validate_local_dir("/abs").is_err());
        assert!(validate_local_dir("../escape").is_err());
        assert!(validate_local_dir("a/../b").is_err());
        assert!(validate_local_dir("bad:name").is_err());
    }

    #[test]
    fn schedule_validation() {
        assert!(validate_schedule("manual", 3, 0, 1, 1).is_ok());
        assert!(validate_schedule("daily", 23, 59, 1, 1).is_ok());
        assert!(validate_schedule("weekly", 3, 0, 7, 1).is_ok());
        assert!(validate_schedule("monthly", 3, 0, 1, 28).is_ok());
        assert!(validate_schedule("hourly", 3, 0, 1, 1).is_err());
        assert!(validate_schedule("daily", 24, 0, 1, 1).is_err());
        assert!(validate_schedule("weekly", 3, 0, 8, 1).is_err());
        assert!(validate_schedule("monthly", 3, 0, 1, 29).is_err());
        assert!(validate_interval(29).is_err());
        assert!(validate_interval(30).is_err());
        assert!(validate_interval(59).is_err());
        assert!(validate_interval(60).is_ok());
        assert!(validate_interval(300).is_ok());
        assert!(validate_interval(86401).is_err());
    }

    #[test]
    fn video_extensions() {
        assert!(is_video_file("流浪地球.mkv"));
        assert!(is_video_file("三体.S01E01.MP4"));
        assert!(!is_video_file("readme.txt"));
        assert!(!is_video_file("noext"));
    }

    #[test]
    fn sanitize_segments() {
        assert_eq!(sanitize_segment("a/b:c*d?"), "a b c d");
        assert_eq!(sanitize_segment("  ...  "), "未命名");
        assert_eq!(sanitize_segment("正常 名字"), "正常 名字");
    }

    #[test]
    fn parse_movie_names() {
        let p = parse_media_name("流浪地球.2019.1080p.BluRay.x264.mkv");
        assert_eq!(p.title, "流浪地球");
        assert_eq!(p.year.as_deref(), Some("2019"));
        assert!(p.season.is_none());

        let p2 = parse_media_name("星际穿越.mkv");
        assert_eq!(p2.title, "星际穿越");
        assert!(p2.year.is_none());

        let p3 = parse_media_name("[字幕组] 三体.S01E02.2160p.WEB-DL.mkv");
        assert_eq!(p3.title, "三体");
        assert_eq!(p3.season, Some(1));
        assert_eq!(p3.episode, Some(2));
    }

    #[test]
    fn plan_paths_and_dedupe() {
        let parsed = parse_media_name("流浪地球.2019.1080p.mkv");
        let scrape = ScrapeResult {
            media_type: "movie".into(),
            tmdb_id: 1,
            title: "流浪地球".into(),
            year: "2019".into(),
            overview: "好看".into(),
            poster_url: "https://img/x.jpg".into(),
        };
        let (rel, nfo, poster) = strm_rules::plan_rel_paths(&parsed, Some(&scrape), "流浪地球.2019.1080p.mkv");
        assert_eq!(rel, "流浪地球 (2019)/流浪地球 (2019).strm");
        assert_eq!(nfo.as_deref(), Some("流浪地球 (2019)/movie.nfo"));
        assert_eq!(poster.as_deref(), Some("流浪地球 (2019)/poster.jpg"));

        let tv_parsed = parse_media_name("三体.S01E02.mkv");
        let tv_scrape = ScrapeResult {
            media_type: "tv".into(),
            tmdb_id: 2,
            title: "三体".into(),
            year: "2023".into(),
            overview: String::new(),
            poster_url: String::new(),
        };
        let (rel2, nfo2, _) = strm_rules::plan_rel_paths(&tv_parsed, Some(&tv_scrape), "三体.S01E02.mkv");
        assert_eq!(rel2, "三体 (2023)/Season 01/三体 - S01E02.strm");
        assert_eq!(nfo2.as_deref(), Some("三体 (2023)/tvshow.nfo"));

        let (rel3, nfo3, poster3) = strm_rules::plan_rel_paths(&parsed, None, "流浪地球.2019.1080p.mkv");
        assert_eq!(rel3, "_未识别/流浪地球.2019.1080p.strm");
        assert!(nfo3.is_none());
        assert!(poster3.is_none());

        let mut used = HashSet::new();
        assert_eq!(dedupe_rel_path("a/b.strm".into(), &mut used), "a/b.strm");
        assert_eq!(dedupe_rel_path("a/b.strm".into(), &mut used), "a/b [2].strm");
        assert_eq!(dedupe_rel_path("a/b.strm".into(), &mut used), "a/b [3].strm");
    }

    #[test]
    fn nfo_escapes_xml() {
        let s = ScrapeResult {
            media_type: "movie".into(),
            tmdb_id: 9,
            title: "A & B <C>".into(),
            year: "2020".into(),
            overview: "\"hi\"".into(),
            poster_url: String::new(),
        };
        let nfo = movie_nfo(&s);
        assert!(nfo.contains("A &amp; B &lt;C&gt;"));
        assert!(nfo.contains("&quot;hi&quot;"));
        assert!(nfo.contains("<tmdbid>9</tmdbid>"));
        let tv = tvshow_nfo(&s);
        assert!(tv.contains("<tvshow>"));
    }

    #[test]
    fn prev_schedule_daily_weekly_monthly() {
        let now = NaiveDate::from_ymd_opt(2026, 3, 10).unwrap().and_hms_opt(12, 30, 0).unwrap();
        // daily 03:00 -> same day 03:00
        assert_eq!(
            prev_scheduled_at("daily", 3, 0, 1, 1, now).unwrap(),
            NaiveDate::from_ymd_opt(2026, 3, 10).unwrap().and_hms_opt(3, 0, 0).unwrap()
        );
        // daily 18:00 -> yesterday 18:00
        assert_eq!(
            prev_scheduled_at("daily", 18, 0, 1, 1, now).unwrap(),
            NaiveDate::from_ymd_opt(2026, 3, 9).unwrap().and_hms_opt(18, 0, 0).unwrap()
        );
        // 2026-03-10 is Tuesday(2); weekly weekday=1(Mon) 03:00 -> 2026-03-09 03:00
        assert_eq!(
            prev_scheduled_at("weekly", 3, 0, 1, 1, now).unwrap(),
            NaiveDate::from_ymd_opt(2026, 3, 9).unwrap().and_hms_opt(3, 0, 0).unwrap()
        );
        // weekly weekday=2 (today) 18:00 -> last week
        assert_eq!(
            prev_scheduled_at("weekly", 18, 0, 2, 1, now).unwrap(),
            NaiveDate::from_ymd_opt(2026, 3, 3).unwrap().and_hms_opt(18, 0, 0).unwrap()
        );
        // monthly day=10 03:00 -> today 03:00
        assert_eq!(
            prev_scheduled_at("monthly", 3, 0, 1, 10, now).unwrap(),
            NaiveDate::from_ymd_opt(2026, 3, 10).unwrap().and_hms_opt(3, 0, 0).unwrap()
        );
        // monthly day=11 03:00 -> previous month 2026-02-11
        assert_eq!(
            prev_scheduled_at("monthly", 3, 0, 1, 11, now).unwrap(),
            NaiveDate::from_ymd_opt(2026, 2, 11).unwrap().and_hms_opt(3, 0, 0).unwrap()
        );
        // monthly day=10 18:00 (today already past) -> previous month 2026-02-10
        assert_eq!(
            prev_scheduled_at("monthly", 18, 0, 1, 10, now).unwrap(),
            NaiveDate::from_ymd_opt(2026, 2, 10).unwrap().and_hms_opt(18, 0, 0).unwrap()
        );
        assert!(prev_scheduled_at("manual", 3, 0, 1, 1, now).is_none());
    }

    #[tokio::test]
    async fn scan_mock_tree_finds_videos() {
        let files = scan_remote(true, "115", "", "0").await.unwrap();
        assert_eq!(files.len(), 4);
        assert!(files.iter().any(|f| f.id == "f_movie_1" && f.pickcode == "pc_f_movie_1"));
        assert!(files.iter().any(|f| f.name == "三体.S01E01.mp4"));
        assert!(!files.iter().any(|f| f.name == "示例说明.txt"));
    }
    fn test_job(realtime: bool, interval: i32, fail_count: i32) -> StrmJob {
        StrmJob {
            id: 1,
            name: "测试".into(),
            mount_id: 1,
            local_dir: "测试".into(),
            scrape_tmdb: false,
            schedule_mode: "manual".into(),
            schedule_hour: 3,
            schedule_minute: 0,
            schedule_weekday: 1,
            schedule_day: 1,
            realtime,
            realtime_interval_secs: interval,
            enabled: true,
            last_run_at: None,
            last_status: String::new(),
            last_message: String::new(),
            created_by: None,
            fail_count,
        }
    }

    #[test]
    fn realtime_backoff_grows_and_caps() {
        assert_eq!(realtime_backoff_secs(0), 0);
        assert_eq!(realtime_backoff_secs(1), 60);
        assert_eq!(realtime_backoff_secs(2), 120);
        assert_eq!(realtime_backoff_secs(3), 240);
        assert_eq!(realtime_backoff_secs(20), 3600);
    }

    #[test]
    fn due_kind_throttles_realtime_and_backs_off() {
        let now = Utc::now();
        let mut job = test_job(false, 300, 0);
        assert_eq!(due_kind(&job, now), Due::No);
        job.realtime = true;
        // 首次（从未运行）立即增量运行
        assert_eq!(due_kind(&job, now), Due::Realtime);
        // 未到间隔不触发
        job.last_run_at = Some(now - ChronoDuration::seconds(59));
        assert_eq!(due_kind(&job, now), Due::No);
        job.last_run_at = Some(now - ChronoDuration::seconds(299));
        assert_eq!(due_kind(&job, now), Due::No);
        job.last_run_at = Some(now - ChronoDuration::seconds(300));
        assert_eq!(due_kind(&job, now), Due::Realtime);
        // 连续失败后退避：300 + 60 = 360 秒
        job.fail_count = 1;
        job.last_run_at = Some(now - ChronoDuration::seconds(359));
        assert_eq!(due_kind(&job, now), Due::No);
        job.last_run_at = Some(now - ChronoDuration::seconds(360));
        assert_eq!(due_kind(&job, now), Due::Realtime);
        // 停用后不触发
        job.enabled = false;
        assert_eq!(due_kind(&job, now), Due::No);

        // 定时优先于实时：到点返回 Scheduled（全量刷新直链）
        let mut daily = test_job(true, 300, 0);
        daily.schedule_mode = "daily".into();
        daily.schedule_hour = 3;
        daily.schedule_minute = 0;
        daily.last_run_at = Some(now - ChronoDuration::days(3));
        assert_eq!(due_kind(&daily, now), Due::Scheduled);
        daily.last_run_at = Some(now);
        assert_eq!(due_kind(&daily, now), Due::No);
    }
}
