//! Jellyfin 兼容网关（Rust 原生实现的最小 Jellyfin 服务端 API）。
//!
//! 设计边界：
//! - 账号仍由 Kuki 管理：Jellyfin 客户端用 Kuki 用户名/密码登录，换取独立的 Jellyfin token；
//! - 媒体元数据（海报、NFO、目录结构）只从 `STRM_ROOT_DIR` 磁盘读取，不写入数据库；
//! - 播放地址使用 Kuki 现有用户播放密钥 `/api/play/u/{play_key}/strm/{id}`，由用户自己的网盘 CK 转存并 302；
//! - 只返回 Direct Play 信息，不做转码；客户端负责硬件解码与能力判断。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::PgPool;

use crate::{auth, error::ApiError, AppState};

pub const JELLYFIN_VERSION: &str = "10.9.0";

fn hash_id(key: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(key.as_bytes());
    hex::encode(&hasher.finalize()[..16])
}

pub fn server_id() -> String {
    hash_id("kuki:jellyfin-server")
}

pub fn movies_library_id() -> String {
    hash_id("kuki:jellyfin-library:movies")
}

pub fn shows_library_id() -> String {
    hash_id("kuki:jellyfin-library:shows")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemKind {
    Library,
    Movie,
    Series,
    Season,
    Episode,
}

impl ItemKind {
    pub fn type_name(self) -> &'static str {
        match self {
            ItemKind::Library => "CollectionFolder",
            ItemKind::Movie => "Movie",
            ItemKind::Series => "Series",
            ItemKind::Season => "Season",
            ItemKind::Episode => "Episode",
        }
    }

    pub fn is_folder(self) -> bool {
        !matches!(self, ItemKind::Movie | ItemKind::Episode)
    }
}

#[derive(Debug, Clone)]
pub struct MediaItem {
    pub id: String,
    pub kind: ItemKind,
    pub name: String,
    pub sort_name: String,
    pub overview: String,
    pub year: Option<i32>,
    pub parent_id: Option<String>,
    pub series_id: Option<String>,
    pub series_name: Option<String>,
    pub season_id: Option<String>,
    pub season_name: Option<String>,
    pub index_number: Option<i32>,
    pub parent_index_number: Option<i32>,
    pub collection_type: Option<String>,
    pub poster: Option<PathBuf>,
    pub poster_tag: Option<String>,
    pub strm_file_id: Option<i64>,
    pub remote_name: String,
    pub container: String,
}

impl MediaItem {
    pub fn is_playable(&self) -> bool {
        matches!(self.kind, ItemKind::Movie | ItemKind::Episode)
    }
}

#[derive(Debug, Default)]
pub struct Library {
    pub items: HashMap<String, MediaItem>,
    pub order: Vec<String>,
}

impl Library {
    fn insert(&mut self, item: MediaItem) {
        if !self.items.contains_key(&item.id) {
            self.order.push(item.id.clone());
        }
        self.items.insert(item.id.clone(), item);
    }

    pub fn get(&self, id: &str) -> Option<&MediaItem> {
        self.items.get(id)
    }

    pub fn children_of(&self, parent_id: &str) -> Vec<&MediaItem> {
        self.order
            .iter()
            .filter_map(|id| self.items.get(id))
            .filter(|it| it.parent_id.as_deref() == Some(parent_id))
            .collect()
    }

    pub fn all(&self) -> Vec<&MediaItem> {
        self.order
            .iter()
            .filter_map(|id| self.items.get(id))
            .collect()
    }
}

struct CacheEntry {
    root: String,
    built_at: Instant,
    library: Arc<Library>,
}

static LIBRARY_CACHE: OnceLock<Mutex<Option<CacheEntry>>> = OnceLock::new();

/// 读取媒体库（带 10 秒内存缓存，避免 Jellyfin 客户端连续请求时反复扫描磁盘）。
pub async fn load_library(state: &AppState) -> Result<Arc<Library>, ApiError> {
    let root = state.cfg().strm_root_dir.trim().to_string();
    if let Some(lock) = LIBRARY_CACHE.get() {
        if let Ok(guard) = lock.lock() {
            if let Some(entry) = guard.as_ref() {
                if entry.root == root && entry.built_at.elapsed() < Duration::from_secs(10) {
                    return Ok(entry.library.clone());
                }
            }
        }
    }
    let library = Arc::new(build_library(state, &root).await?);
    let lock = LIBRARY_CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(mut guard) = lock.lock() {
        *guard = Some(CacheEntry {
            root,
            built_at: Instant::now(),
            library: library.clone(),
        });
    }
    Ok(library)
}

pub fn invalidate_library_cache() {
    if let Some(lock) = LIBRARY_CACHE.get() {
        if let Ok(mut guard) = lock.lock() {
            *guard = None;
        }
    }
}

fn normalize_rel(raw: &str) -> String {
    raw.replace('\\', "/")
        .trim_start_matches("./")
        .trim_matches('/')
        .to_string()
}

fn join_rel(a: &str, b: &str) -> String {
    let a = normalize_rel(a);
    let b = normalize_rel(b);
    if a.is_empty() {
        b
    } else if b.is_empty() {
        a
    } else {
        format!("{a}/{b}")
    }
}

fn rel_path(root: &Path, path: &Path) -> String {
    normalize_rel(&path.strip_prefix(root).unwrap_or(path).to_string_lossy())
}

fn strip_strm_ext(name: &str) -> String {
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".strm") {
        name[..name.len() - 5].to_string()
    } else {
        name.to_string()
    }
}

fn file_container(name: &str) -> Option<String> {
    let lower = name.to_ascii_lowercase();
    let ext = lower.rsplit_once('.')?.1.trim();
    if ext.is_empty() {
        None
    } else {
        Some(ext.to_string())
    }
}

fn parse_year(raw: &str) -> Option<i32> {
    let chars: Vec<char> = raw.chars().collect();
    for win in chars.windows(4) {
        if win.iter().all(|c| c.is_ascii_digit()) {
            let s: String = win.iter().collect();
            if let Ok(y) = s.parse::<i32>() {
                if (1900..=2100).contains(&y) {
                    return Some(y);
                }
            }
        }
    }
    None
}

fn season_from_dir(path: &Path) -> Option<i32> {
    let name = path.file_name()?.to_string_lossy().to_ascii_lowercase();
    let rest = name.trim_start_matches("season").trim();
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    if !digits.is_empty() {
        return digits.parse::<i32>().ok();
    }
    let s_rest = name.trim_start_matches('s');
    let digits: String = s_rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse::<i32>().ok()
}

fn find_poster(dir: &Path) -> Option<PathBuf> {
    for name in ["poster.jpg", "poster.jpeg", "poster.png", "folder.jpg"] {
        let p = dir.join(name);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

fn poster_tag(path: &Path) -> Option<String> {
    let modified = std::fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let key = format!("{}:{modified}", path.to_string_lossy());
    let mut hasher = Sha256::new();
    hasher.update(key.as_bytes());
    Some(hex::encode(&hasher.finalize()[..8]))
}

#[derive(Debug, Default, Clone)]
struct Nfo {
    title: Option<String>,
    year: Option<String>,
    plot: Option<String>,
}

fn xml_unescape(input: &str) -> String {
    input
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

fn tag_value(xml: &str, tag: &str) -> Option<String> {
    let lower = xml.to_ascii_lowercase();
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = lower.find(&open)? + open.len();
    let end_rel = lower[start..].find(&close)?;
    let raw = xml[start..start + end_rel].trim();
    if raw.is_empty() {
        None
    } else {
        Some(xml_unescape(raw))
    }
}

fn read_nfo(path: &Path) -> Nfo {
    let Ok(xml) = std::fs::read_to_string(path) else {
        return Nfo::default();
    };
    Nfo {
        title: tag_value(&xml, "title"),
        year: tag_value(&xml, "year"),
        plot: tag_value(&xml, "plot"),
    }
}

fn find_series_dirs(dir: &Path, out: &mut Vec<PathBuf>) {
    if dir.join("tvshow.nfo").is_file() {
        out.push(dir.to_path_buf());
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if let Some(name) = path.file_name().and_then(|s| s.to_str()) {
                if name.starts_with('.') {
                    continue;
                }
            }
            find_series_dirs(&path, out);
        }
    }
}

fn collect_strm_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if let Some(name) = path.file_name().and_then(|s| s.to_str()) {
                if name.starts_with('.') {
                    continue;
                }
            }
            collect_strm_files(&path, out);
        } else if path
            .extension()
            .and_then(|s| s.to_str())
            .map(|s| s.eq_ignore_ascii_case("strm"))
            .unwrap_or(false)
        {
            out.push(path);
        }
    }
}

async fn build_library(state: &AppState, root_str: &str) -> Result<Library, ApiError> {
    let mut lib = Library::default();
    let movies_lib = movies_library_id();
    let shows_lib = shows_library_id();
    lib.insert(MediaItem {
        id: movies_lib.clone(),
        kind: ItemKind::Library,
        name: "电影".to_string(),
        sort_name: "电影".to_string(),
        overview: String::new(),
        year: None,
        parent_id: None,
        series_id: None,
        series_name: None,
        season_id: None,
        season_name: None,
        index_number: None,
        parent_index_number: None,
        collection_type: Some("movies".to_string()),
        poster: None,
        poster_tag: None,
        strm_file_id: None,
        remote_name: String::new(),
        container: String::new(),
    });
    lib.insert(MediaItem {
        id: shows_lib.clone(),
        kind: ItemKind::Library,
        name: "剧集".to_string(),
        sort_name: "剧集".to_string(),
        overview: String::new(),
        year: None,
        parent_id: None,
        series_id: None,
        series_name: None,
        season_id: None,
        season_name: None,
        index_number: None,
        parent_index_number: None,
        collection_type: Some("tvshows".to_string()),
        poster: None,
        poster_tag: None,
        strm_file_id: None,
        remote_name: String::new(),
        container: String::new(),
    });

    let root = PathBuf::from(root_str);
    if !root.exists() {
        return Ok(lib);
    }

    // 数据库中的 STRM 索引：完整相对路径 -> (strm_file_id, remote_name)
    let rows: Vec<(i64, String, String, String)> = sqlx::query_as(
        "SELECT f.id, j.local_dir, f.local_rel_path, f.remote_name \
         FROM strm_files f JOIN strm_jobs j ON j.id = f.job_id",
    )
    .fetch_all(&state.pool)
    .await?;
    let mut by_rel: HashMap<String, (i64, String)> = HashMap::new();
    for (id, job_dir, rel, remote_name) in rows {
        let full = join_rel(&job_dir, &rel);
        by_rel.entry(full).or_insert((id, remote_name));
    }

    let mut series_dirs: Vec<PathBuf> = Vec::new();
    find_series_dirs(&root, &mut series_dirs);
    series_dirs.sort();
    let mut all_strm: Vec<PathBuf> = Vec::new();
    collect_strm_files(&root, &mut all_strm);
    all_strm.sort();
    let mut consumed: HashSet<String> = HashSet::new();

    for sdir in series_dirs {
        let nfo = read_nfo(&sdir.join("tvshow.nfo"));
        let rel_dir = rel_path(&root, &sdir);
        let dir_name = sdir
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("未命名剧集")
            .to_string();
        let title = nfo.title.clone().unwrap_or_else(|| dir_name.clone());
        let year = nfo
            .year
            .as_deref()
            .and_then(parse_year)
            .or_else(|| parse_year(&dir_name));
        let poster = find_poster(&sdir);
        let tag = poster.as_deref().and_then(poster_tag);
        let series_id = hash_id(&format!("series:{rel_dir}"));
        lib.insert(MediaItem {
            id: series_id.clone(),
            kind: ItemKind::Series,
            name: title.clone(),
            sort_name: title.clone(),
            overview: nfo.plot.clone().unwrap_or_default(),
            year,
            parent_id: Some(shows_lib.clone()),
            series_id: None,
            series_name: None,
            season_id: None,
            season_name: None,
            index_number: None,
            parent_index_number: None,
            collection_type: None,
            poster: poster.clone(),
            poster_tag: tag.clone(),
            strm_file_id: None,
            remote_name: String::new(),
            container: String::new(),
        });

        let mut episodes: Vec<PathBuf> = Vec::new();
        collect_strm_files(&sdir, &mut episodes);
        episodes.sort();
        for (idx, ep) in episodes.into_iter().enumerate() {
            let rel = rel_path(&root, &ep);
            consumed.insert(rel.clone());
            let file_name = ep
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("未命名.strm")
                .to_string();
            let parsed = crate::strm::parse_media_name(&file_name);
            let parent = ep.parent().unwrap_or(&sdir);
            let season_number = parsed
                .season
                .or_else(|| season_from_dir(parent))
                .unwrap_or(1);
            let episode_number = parsed.episode.unwrap_or((idx + 1) as i32);
            let season_id = hash_id(&format!("season:{rel_dir}:{season_number}"));
            if lib.get(&season_id).is_none() {
                lib.insert(MediaItem {
                    id: season_id.clone(),
                    kind: ItemKind::Season,
                    name: format!("Season {season_number:02}"),
                    sort_name: format!("{season_number:06}"),
                    overview: String::new(),
                    year,
                    parent_id: Some(series_id.clone()),
                    series_id: Some(series_id.clone()),
                    series_name: Some(title.clone()),
                    season_id: None,
                    season_name: None,
                    index_number: Some(season_number),
                    parent_index_number: None,
                    collection_type: None,
                    poster: poster.clone(),
                    poster_tag: tag.clone(),
                    strm_file_id: None,
                    remote_name: String::new(),
                    container: String::new(),
                });
            }
            let (strm_file_id, remote_name) = by_rel
                .get(&rel)
                .map(|(id, name)| (Some(*id), name.clone()))
                .unwrap_or((None, file_name.clone()));
            let container = file_container(&remote_name).unwrap_or_else(|| "mkv".to_string());
            let ep_name = strip_strm_ext(&file_name);
            lib.insert(MediaItem {
                id: hash_id(&format!("episode:{rel}")),
                kind: ItemKind::Episode,
                name: ep_name.clone(),
                sort_name: format!("{season_number:06}-{episode_number:06}"),
                overview: String::new(),
                year,
                parent_id: Some(season_id.clone()),
                series_id: Some(series_id.clone()),
                series_name: Some(title.clone()),
                season_id: Some(season_id.clone()),
                season_name: Some(format!("Season {season_number:02}")),
                index_number: Some(episode_number),
                parent_index_number: Some(season_number),
                collection_type: None,
                poster: poster.clone(),
                poster_tag: tag.clone(),
                strm_file_id,
                remote_name,
                container,
            });
        }
    }

    for file in all_strm {
        let rel = rel_path(&root, &file);
        if consumed.contains(&rel) {
            continue;
        }
        let parent = file.parent().unwrap_or(&root);
        let nfo = read_nfo(&parent.join("movie.nfo"));
        let file_name = file
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("未命名.strm")
            .to_string();
        let stem = strip_strm_ext(&file_name);
        let parsed = crate::strm::parse_media_name(&file_name);
        let dir_name = parent
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        let title = nfo
            .title
            .clone()
            .or_else(|| {
                if parsed.title.trim().is_empty() {
                    None
                } else {
                    Some(parsed.title.clone())
                }
            })
            .unwrap_or_else(|| stem.clone());
        let year = nfo
            .year
            .as_deref()
            .and_then(parse_year)
            .or_else(|| parsed.year.as_deref().and_then(parse_year))
            .or_else(|| parse_year(&dir_name));
        let poster = find_poster(parent);
        let tag = poster.as_deref().and_then(poster_tag);
        let (strm_file_id, remote_name) = by_rel
            .get(&rel)
            .map(|(id, name)| (Some(*id), name.clone()))
            .unwrap_or((None, file_name.clone()));
        let container = file_container(&remote_name).unwrap_or_else(|| "mkv".to_string());
        lib.insert(MediaItem {
            id: hash_id(&format!("movie:{rel}")),
            kind: ItemKind::Movie,
            name: title.clone(),
            sort_name: title,
            overview: nfo.plot.clone().unwrap_or_default(),
            year,
            parent_id: Some(movies_lib.clone()),
            series_id: None,
            series_name: None,
            season_id: None,
            season_name: None,
            index_number: None,
            parent_index_number: None,
            collection_type: None,
            poster,
            poster_tag: tag,
            strm_file_id,
            remote_name,
            container,
        });
    }

    Ok(lib)
}

// ============================ Jellyfin 账号与 token ============================

#[derive(Debug, Clone)]
pub struct JellyfinUser {
    pub id: i64,
    pub username: String,
    pub play_key: String,
    pub is_admin: bool,
    pub can_media: bool,
}

pub async fn find_login_user(
    pool: &PgPool,
    identifier: &str,
) -> Result<Option<(i64, String, String, String, bool, bool)>, ApiError> {
    let row: Option<(i64, String, String, String, bool, bool)> = sqlx::query_as(
        "SELECT u.id, u.username, u.password_hash, u.status, \
         EXISTS(SELECT 1 FROM user_roles ur JOIN roles r ON r.id = ur.role_id WHERE ur.user_id = u.id AND r.name = 'admin'), \
         EXISTS(SELECT 1 FROM user_roles ur JOIN role_permissions rp ON rp.role_id = ur.role_id \
                JOIN permissions p ON p.id = rp.permission_id WHERE ur.user_id = u.id AND p.code = 'media:read') \
         FROM users u WHERE u.username = $1 OR u.email = $2 LIMIT 1",
    )
    .bind(identifier)
    .bind(identifier.to_ascii_lowercase())
    .fetch_optional(pool)
    .await?;
    Ok(row)
}

pub async fn create_session(
    pool: &PgPool,
    user_id: i64,
    device_id: &str,
    client: &str,
) -> Result<String, ApiError> {
    let token = auth::random_token(64);
    let hash = auth::sha256_hex(&token);
    sqlx::query(
        "INSERT INTO jellyfin_sessions (token_hash, user_id, device_id, client) VALUES ($1, $2, $3, $4)",
    )
    .bind(&hash)
    .bind(user_id)
    .bind(device_id.chars().take(128).collect::<String>())
    .bind(client.chars().take(128).collect::<String>())
    .execute(pool)
    .await?;
    Ok(token)
}

pub async fn session_user(pool: &PgPool, token: &str) -> Result<Option<JellyfinUser>, ApiError> {
    let hash = auth::sha256_hex(token);
    let row: Option<(i64, String, String, bool, bool)> = sqlx::query_as(
        "SELECT u.id, u.username, u.play_key, \
         EXISTS(SELECT 1 FROM user_roles ur JOIN roles r ON r.id = ur.role_id WHERE ur.user_id = u.id AND r.name = 'admin'), \
         EXISTS(SELECT 1 FROM user_roles ur JOIN role_permissions rp ON rp.role_id = ur.role_id \
                JOIN permissions p ON p.id = rp.permission_id WHERE ur.user_id = u.id AND p.code = 'media:read') \
         FROM jellyfin_sessions s JOIN users u ON u.id = s.user_id \
         WHERE s.token_hash = $1 AND s.expires_at > now() AND u.status = 'active'",
    )
    .bind(&hash)
    .fetch_optional(pool)
    .await?;
    let Some((id, username, play_key, is_admin, can_media)) = row else {
        return Ok(None);
    };
    let _ = sqlx::query(
        "UPDATE jellyfin_sessions SET last_seen_at = now(), expires_at = now() + interval '30 days' \
         WHERE token_hash = $1",
    )
    .bind(&hash)
    .execute(pool)
    .await;
    Ok(Some(JellyfinUser {
        id,
        username,
        play_key,
        is_admin,
        can_media,
    }))
}

pub async fn delete_session(pool: &PgPool, token: &str) -> Result<(), ApiError> {
    let hash = auth::sha256_hex(token);
    sqlx::query("DELETE FROM jellyfin_sessions WHERE token_hash = $1")
        .bind(&hash)
        .execute(pool)
        .await?;
    Ok(())
}

// ============================ 播放进度 ============================

pub async fn progress_map(
    pool: &PgPool,
    user_id: i64,
) -> Result<HashMap<String, (i64, bool)>, ApiError> {
    let rows: Vec<(String, i64, bool)> = sqlx::query_as(
        "SELECT item_id, position_ticks, played FROM jellyfin_progress WHERE user_id = $1",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, pos, played)| (id, (pos, played)))
        .collect())
}

pub async fn upsert_progress(
    pool: &PgPool,
    user_id: i64,
    item_id: &str,
    position_ticks: i64,
    played: Option<bool>,
) -> Result<(), ApiError> {
    sqlx::query(
        "INSERT INTO jellyfin_progress (user_id, item_id, position_ticks, played) \
         VALUES ($1, $2, $3, COALESCE($4, false)) \
         ON CONFLICT (user_id, item_id) DO UPDATE SET \
             position_ticks = EXCLUDED.position_ticks, \
             played = COALESCE($4, jellyfin_progress.played), \
             updated_at = now()",
    )
    .bind(user_id)
    .bind(item_id)
    .bind(position_ticks.max(0))
    .bind(played)
    .execute(pool)
    .await?;
    Ok(())
}

// ============================ 播放信息（Direct Play） ============================

fn guess_video_codec(lower: &str) -> &'static str {
    if lower.contains("x265") || lower.contains("h265") || lower.contains("hevc") {
        "hevc"
    } else if lower.contains("av1") {
        "av1"
    } else if lower.contains("vp9") {
        "vp9"
    } else {
        "h264"
    }
}

fn guess_audio_codec(lower: &str) -> &'static str {
    if lower.contains("truehd") {
        "truehd"
    } else if lower.contains("dts") {
        "dts"
    } else if lower.contains("eac3") || lower.contains("ac3") {
        "ac3"
    } else if lower.contains("flac") {
        "flac"
    } else if lower.contains("opus") {
        "opus"
    } else {
        "aac"
    }
}

fn guess_height(lower: &str) -> i32 {
    if lower.contains("2160p") || lower.contains("4k") {
        2160
    } else if lower.contains("1080p") {
        1080
    } else if lower.contains("720p") {
        720
    } else {
        0
    }
}

/// 按文件名中的常见标记猜测 MediaStreams（不做真实媒体探测，后续可替换为 ffprobe 缓存）。
pub fn guess_media_streams(remote_name: &str) -> Vec<Value> {
    let lower = remote_name.to_ascii_lowercase();
    let vcodec = guess_video_codec(&lower);
    let acodec = guess_audio_codec(&lower);
    let height = guess_height(&lower);
    let is_hdr = lower.contains("hdr")
        || lower.contains("dolby")
        || lower.contains("dovi")
        || lower.contains(".dv.")
        || lower.starts_with("dv.");
    let range_type = if lower.contains("dovi") || lower.contains("dolby vision") || lower.contains(".dv.")
    {
        "DOVI"
    } else if lower.contains("hdr10+") {
        "HDR10Plus"
    } else if is_hdr {
        "HDR10"
    } else {
        "SDR"
    };
    let range = if is_hdr { "HDR" } else { "SDR" };
    let mut video = json!({
        "Index": 0,
        "Type": "Video",
        "Codec": vcodec,
        "IsInterlaced": false,
        "IsDefault": true,
        "IsForced": false,
        "IsExternal": false,
        "VideoRange": range,
        "VideoRangeType": range_type,
        "DisplayTitle": format!("{} {}", if height > 0 { format!("{height}p") } else { String::new() }, vcodec.to_uppercase()).trim().to_string()
    });
    if height > 0 {
        video["Height"] = json!(height);
        video["Width"] = json!((height as f64 * 16.0 / 9.0).round() as i32);
    }
    vec![
        video,
        json!({
            "Index": 1,
            "Type": "Audio",
            "Codec": acodec,
            "IsDefault": true,
            "IsForced": false,
            "IsExternal": false,
            "DisplayTitle": acodec.to_uppercase()
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_and_library_ids_are_stable_and_distinct() {
        assert_eq!(server_id(), server_id());
        assert_eq!(movies_library_id(), movies_library_id());
        assert_eq!(shows_library_id(), shows_library_id());
        assert_ne!(server_id(), movies_library_id());
        assert_ne!(movies_library_id(), shows_library_id());
        assert_eq!(server_id().len(), 32);
        assert_eq!(hash_id("a"), hash_id("a"));
        assert_ne!(hash_id("a"), hash_id("b"));
    }

    #[test]
    fn nfo_tag_parsing_is_case_insensitive_and_unescapes_entities() {
        let xml = "<movie><TITLE>星际 &amp; 穿越 &lt;IMAX&gt;</TITLE><year>2014</year><plot>   </plot></movie>";
        assert_eq!(
            tag_value(xml, "title").as_deref(),
            Some("星际 & 穿越 <IMAX>")
        );
        assert_eq!(tag_value(xml, "year").as_deref(), Some("2014"));
        assert_eq!(tag_value(xml, "plot"), None);
        assert_eq!(tag_value(xml, "missing"), None);
    }

    #[test]
    fn name_helpers_normalize_paths_and_extensions() {
        assert_eq!(normalize_rel("./a\\b/c.strm"), "a/b/c.strm");
        assert_eq!(join_rel("scrape", "/movie/a.strm"), "scrape/movie/a.strm");
        assert_eq!(join_rel("", "a.strm"), "a.strm");
        assert_eq!(strip_strm_ext("测试.MKV.STRM"), "测试.MKV");
        assert_eq!(strip_strm_ext("测试"), "测试");
        assert_eq!(file_container("movie.2160p.mkv").as_deref(), Some("mkv"));
        assert_eq!(file_container("noext"), None);
        assert_eq!(parse_year("星际穿越 IMAX [2014]"), Some(2014));
        assert_eq!(parse_year("无年份"), None);
        assert_eq!(season_from_dir(Path::new("Season 02")), Some(2));
        assert_eq!(season_from_dir(Path::new("S03")), Some(3));
        assert_eq!(season_from_dir(Path::new("特别篇")), None);
    }

    #[test]
    fn media_stream_guess_uses_filename_hints() {
        let streams = guess_media_streams("Movie.2024.2160p.DV.HEVC.TrueHD.mkv");
        assert_eq!(streams.len(), 2);
        assert_eq!(streams[0]["Type"], "Video");
        assert_eq!(streams[0]["Codec"], "hevc");
        assert_eq!(streams[0]["Height"].as_i64(), Some(2160));
        assert_eq!(streams[0]["VideoRange"], "HDR");
        assert_eq!(streams[0]["VideoRangeType"], "DOVI");
        assert_eq!(streams[1]["Type"], "Audio");
        assert_eq!(streams[1]["Codec"], "truehd");

        let sdr = guess_media_streams("Anime.1080p.x265.AAC.mkv");
        assert_eq!(sdr[0]["Codec"], "hevc");
        assert_eq!(sdr[0]["VideoRange"], "SDR");
        assert_eq!(sdr[0]["Height"].as_i64(), Some(1080));
        assert_eq!(sdr[1]["Codec"], "aac");
    }
}
