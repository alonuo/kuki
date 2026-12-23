//! 刮削规则：命名模板设置 + 文件名匹配规则（忽略 / 改名 / 指定 TMDB / 强制类型）。
//!
//! 规则匹配与模板渲染都是纯函数，便于单元测试；数据库读写集中在文件前半部分。

use serde::Serialize;
use sqlx::{FromRow, PgPool};

use crate::{
    error::ApiError,
    strm::{sanitize_segment, ParsedName, ScrapeResult},
};

pub const TPL_VARS_HINT: &str = "{title} {year} {season} {episode} {tmdb_id} {original}";
pub const LANGUAGES: [&str; 4] = ["zh-CN", "zh-TW", "en-US", "ja-JP"];
pub const MATCH_MODES: [&str; 4] = ["contains", "prefix", "suffix", "equals"];
pub const ACTIONS: [&str; 4] = ["ignore", "rename", "map_tmdb", "set_type"];

// ============================ 数据模型 ============================

/// 全局刮削设置（单行表 strm_scrape_settings）。
#[derive(Debug, Clone, Serialize, FromRow)]
pub struct ScrapeSettings {
    pub movie_dir_tpl: String,
    pub movie_file_tpl: String,
    pub tv_dir_tpl: String,
    pub season_dir_tpl: String,
    pub tv_file_tpl: String,
    pub unmatched_dir: String,
    pub write_nfo: bool,
    pub download_poster: bool,
    pub language: String,
}

impl Default for ScrapeSettings {
    fn default() -> Self {
        Self {
            movie_dir_tpl: "{title} ({year})".to_string(),
            movie_file_tpl: "{title} ({year})".to_string(),
            tv_dir_tpl: "{title} ({year})".to_string(),
            season_dir_tpl: "Season {season}".to_string(),
            tv_file_tpl: "{title} - S{season}E{episode}".to_string(),
            unmatched_dir: "_未识别".to_string(),
            write_nfo: true,
            download_poster: true,
            language: "zh-CN".to_string(),
        }
    }
}

pub const RULE_COLS: &str = "id, name, enabled, priority, job_id, match_mode, pattern, action, tmdb_id, tmdb_media_type, rename_title, rename_year, rename_season, rename_episode, note";

/// 刮削规则（表 strm_scrape_rules）。
#[derive(Debug, Clone, Serialize, FromRow)]
pub struct ScrapeRule {
    pub id: i64,
    pub name: String,
    pub enabled: bool,
    pub priority: i32,
    pub job_id: Option<i64>,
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

pub async fn load_settings(pool: &PgPool) -> Result<ScrapeSettings, ApiError> {
    let row: Option<ScrapeSettings> = sqlx::query_as(
        "SELECT movie_dir_tpl, movie_file_tpl, tv_dir_tpl, season_dir_tpl, tv_file_tpl, unmatched_dir, write_nfo, download_poster, language FROM strm_scrape_settings WHERE id = 1",
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.unwrap_or_default())
}

pub async fn list_rules(pool: &PgPool) -> Result<Vec<ScrapeRule>, ApiError> {
    let sql = format!("SELECT {RULE_COLS} FROM strm_scrape_rules ORDER BY priority ASC, id ASC");
    let rows: Vec<ScrapeRule> = sqlx::query_as(&sql).fetch_all(pool).await?;
    Ok(rows)
}

pub async fn load_rule(pool: &PgPool, id: i64) -> Result<ScrapeRule, ApiError> {
    let sql = format!("SELECT {RULE_COLS} FROM strm_scrape_rules WHERE id = $1");
    let row: Option<ScrapeRule> = sqlx::query_as(&sql).bind(id).fetch_optional(pool).await?;
    row.ok_or_else(|| ApiError::not_found("刮削规则不存在"))
}

/// 同步某个任务时生效的规则（启用 且 全局或绑定该任务），按优先级升序。
pub async fn load_rules_for_job(pool: &PgPool, job_id: i64) -> Result<Vec<ScrapeRule>, ApiError> {
    let sql = format!(
        "SELECT {RULE_COLS} FROM strm_scrape_rules WHERE enabled = true AND (job_id IS NULL OR job_id = $1) ORDER BY priority ASC, id ASC"
    );
    let rows: Vec<ScrapeRule> = sqlx::query_as(&sql).bind(job_id).fetch_all(pool).await?;
    Ok(rows)
}

// ============================ 模板校验与渲染 ============================

fn template_error(label: &str, reason: &str) -> ApiError {
    ApiError::bad_request(format!("{label}模板无效：{reason}"))
}

/// 校验单个模板字段：1-120 字符，禁止控制字符与 : * ? " < > |，禁止 .. 与绝对路径。
pub fn validate_template(label: &str, value: &str, allow_slash: bool) -> Result<String, ApiError> {
    let v = value.trim();
    if v.is_empty() {
        return Err(template_error(label, "不能为空"));
    }
    if v.chars().count() > 120 {
        return Err(template_error(label, "长度最多 120 个字符"));
    }
    if v.contains("..") {
        return Err(template_error(label, "不能包含 .."));
    }
    if v.starts_with('/') || v.starts_with('\\') {
        return Err(template_error(label, "不能是绝对路径"));
    }
    if !allow_slash && (v.contains('/') || v.contains('\\')) {
        return Err(template_error(label, "不能包含 / 或 \\（文件名不能跨目录）"));
    }
    if v.chars()
        .any(|c| c.is_control() || matches!(c, ':' | '*' | '?' | '"' | '<' | '>' | '|'))
    {
        return Err(template_error(label, "包含非法字符（: * ? \" < > | 或控制字符）"));
    }
    Ok(v.to_string())
}

pub fn validate_language(language: &str) -> Result<String, ApiError> {
    let lang = language.trim();
    if LANGUAGES.contains(&lang) {
        Ok(lang.to_string())
    } else {
        Err(ApiError::bad_request(format!(
            "刮削语言仅支持：{}",
            LANGUAGES.join(" / ")
        )))
    }
}

#[derive(Debug, Clone)]
pub struct TplVars {
    pub title: String,
    pub year: String,
    pub season: i32,
    pub episode: i32,
    pub tmdb_id: Option<i64>,
    pub original: String,
}

impl TplVars {
    pub fn for_scrape(parsed: &ParsedName, s: &ScrapeResult, original: String) -> Self {
        Self {
            title: sanitize_segment(&s.title),
            year: s.year.trim().to_string(),
            season: parsed.season.unwrap_or(1),
            episode: parsed.episode.unwrap_or(1),
            tmdb_id: Some(s.tmdb_id),
            original,
        }
    }

    pub fn for_parsed(parsed: &ParsedName, original: String) -> Self {
        Self {
            title: sanitize_segment(&parsed.title),
            year: parsed.year.clone().unwrap_or_default(),
            season: parsed.season.unwrap_or(1),
            episode: parsed.episode.unwrap_or(1),
            tmdb_id: None,
            original,
        }
    }
}

fn collapse_empty_groups(input: &str) -> String {
    let mut s = input
        .replace("()", " ")
        .replace("（）", " ")
        .replace("[]", " ")
        .replace("【】", " ");
    loop {
        let next = s.replace("  ", " ");
        if next == s {
            break;
        }
        s = next;
    }
    s.trim().to_string()
}

/// 渲染模板字符串（未知变量原样保留，空括号组会被折叠）。
pub fn render_template(tpl: &str, vars: &TplVars) -> String {
    let s = tpl
        .replace("{title}", &vars.title)
        .replace("{year}", &vars.year)
        .replace("{season}", &format!("{:02}", vars.season))
        .replace("{episode}", &format!("{:02}", vars.episode))
        .replace(
            "{tmdb_id}",
            &vars.tmdb_id.map(|v| v.to_string()).unwrap_or_default(),
        )
        .replace("{original}", &vars.original);
    collapse_empty_groups(&s)
}

/// 渲染模板并拆成安全的相对路径片段（按 / 分段清理、丢弃 . 与 .. 段）。
/// 结果为空时返回 None，由调用方回退到默认路径。
pub fn render_path(tpl: &str, vars: &TplVars) -> Option<String> {
    let rendered = render_template(tpl, vars);
    let mut parts: Vec<String> = Vec::new();
    for seg in rendered.replace('\\', "/").split('/') {
        let p = seg.trim();
        if p.is_empty() || p == "." || p == ".." {
            continue;
        }
        let clean = sanitize_segment(p);
        if clean.trim().is_empty() {
            continue;
        }
        parts.push(clean);
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

fn fallback_title_year(vars: &TplVars) -> String {
    if vars.year.trim().is_empty() {
        vars.title.clone()
    } else {
        format!("{} ({})", vars.title, vars.year.trim())
    }
}

/// 按刮削结果与全局设置生成（strm 相对路径, nfo 相对路径, poster 相对路径）。
/// 无刮削结果时放入未识别目录。nfo / poster 为 None 表示设置中关闭或不下载。
pub fn plan_rel_paths_with(
    parsed: &ParsedName,
    scrape: Option<&ScrapeResult>,
    file_name: &str,
    settings: &ScrapeSettings,
) -> (String, Option<String>, Option<String>) {
    let stem = match file_name.rsplit_once('.') {
        Some((left, _)) => left,
        None => file_name,
    };
    let original = sanitize_segment(stem);
    match scrape {
        Some(s) => {
            let vars = TplVars::for_scrape(parsed, s, original);
            let is_tv = s.media_type == "tv" && (parsed.season.is_some() || parsed.episode.is_some());
            if is_tv {
                let dir = render_path(&settings.tv_dir_tpl, &vars)
                    .unwrap_or_else(|| fallback_title_year(&vars));
                let season_dir = render_path(&settings.season_dir_tpl, &vars)
                    .unwrap_or_else(|| format!("Season {:02}", vars.season));
                let file = render_path(&settings.tv_file_tpl, &vars)
                    .unwrap_or_else(|| format!("{} - S{:02}E{:02}", vars.title, vars.season, vars.episode));
                let nfo = settings
                    .write_nfo
                    .then(|| format!("{dir}/tvshow.nfo"));
                let poster = (settings.download_poster && !s.poster_url.trim().is_empty())
                    .then(|| format!("{dir}/poster.jpg"));
                (format!("{dir}/{season_dir}/{file}.strm"), nfo, poster)
            } else {
                let dir = render_path(&settings.movie_dir_tpl, &vars)
                    .unwrap_or_else(|| fallback_title_year(&vars));
                let file = render_path(&settings.movie_file_tpl, &vars)
                    .unwrap_or_else(|| fallback_title_year(&vars));
                let nfo = settings
                    .write_nfo
                    .then(|| format!("{dir}/movie.nfo"));
                let poster = (settings.download_poster && !s.poster_url.trim().is_empty())
                    .then(|| format!("{dir}/poster.jpg"));
                (format!("{dir}/{file}.strm"), nfo, poster)
            }
        }
        None => {
            let vars = TplVars::for_parsed(parsed, original.clone());
            let dir = render_path(&settings.unmatched_dir, &vars)
                .unwrap_or_else(|| "_未识别".to_string());
            (format!("{dir}/{original}.strm"), None, None)
        }
    }
}

/// 默认设置下的路径规划（向后兼容）。
pub fn plan_rel_paths(
    parsed: &ParsedName,
    scrape: Option<&ScrapeResult>,
    file_name: &str,
) -> (String, Option<String>, Option<String>) {
    plan_rel_paths_with(parsed, scrape, file_name, &ScrapeSettings::default())
}

// ============================ 规则输入与校验 ============================

/// 新建 / 更新规则时提交的字段（已去除首尾空白）。
#[derive(Debug, Clone)]
pub struct RuleInput {
    pub name: String,
    pub enabled: bool,
    pub priority: i32,
    pub job_id: Option<i64>,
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

impl RuleInput {
    pub fn trimmed(mut self) -> Self {
        self.name = self.name.trim().to_string();
        self.match_mode = self.match_mode.trim().to_string();
        self.pattern = self.pattern.trim().to_string();
        self.action = self.action.trim().to_string();
        self.tmdb_media_type = self.tmdb_media_type.trim().to_string();
        self.rename_title = self.rename_title.trim().to_string();
        self.rename_year = self.rename_year.trim().to_string();
        self.note = self.note.trim().to_string();
        self
    }

    pub fn validate(&self) -> Result<(), ApiError> {
        let name_len = self.name.chars().count();
        if name_len == 0 || name_len > 64 {
            return Err(ApiError::bad_request("规则名称长度需为 1-64 个字符"));
        }
        if !(0..=10000).contains(&self.priority) {
            return Err(ApiError::bad_request("优先级需为 0-10000（数字越小越先匹配）"));
        }
        if !MATCH_MODES.contains(&self.match_mode.as_str()) {
            return Err(ApiError::bad_request(
                "匹配方式仅支持 contains（包含）/ prefix（前缀）/ suffix（后缀）/ equals（完全相等）",
            ));
        }
        let pat_len = self.pattern.chars().count();
        if pat_len == 0 || pat_len > 128 {
            return Err(ApiError::bad_request("匹配内容长度需为 1-128 个字符"));
        }
        if self.pattern.chars().any(|c| c.is_control()) {
            return Err(ApiError::bad_request("匹配内容不能包含控制字符"));
        }
        if !ACTIONS.contains(&self.action.as_str()) {
            return Err(ApiError::bad_request(
                "动作仅支持 ignore（忽略）/ rename（改名）/ map_tmdb（指定 TMDB）/ set_type（强制类型）",
            ));
        }
        if !matches!(self.tmdb_media_type.as_str(), "movie" | "tv") {
            return Err(ApiError::bad_request("媒体类型仅支持 movie 或 tv"));
        }
        match self.action.as_str() {
            "map_tmdb" => match self.tmdb_id {
                Some(id) if id > 0 => {}
                _ => {
                    return Err(ApiError::bad_request(
                        "map_tmdb 规则必须填写正整数 tmdb_id（可在 TMDB 网站或面板「资源管理」搜索得到）",
                    ))
                }
            },
            "rename" => {
                if self.rename_title.is_empty()
                    && self.rename_year.is_empty()
                    && self.rename_season.is_none()
                    && self.rename_episode.is_none()
                {
                    return Err(ApiError::bad_request(
                        "rename 规则至少需要填写改名标题 / 年份 / 季 / 集之一",
                    ));
                }
            }
            _ => {}
        }
        if self.rename_title.chars().count() > 80 {
            return Err(ApiError::bad_request("改名标题最多 80 个字符"));
        }
        if self.rename_title.chars().any(|c| c.is_control()) {
            return Err(ApiError::bad_request("改名标题不能包含控制字符"));
        }
        if !self.rename_year.is_empty() {
            let y = &self.rename_year;
            let valid_year = y.len() == 4
                && y.chars().all(|c| c.is_ascii_digit())
                && y.parse::<i32>().map(|v| (1800..=2200).contains(&v)).unwrap_or(false);
            if !valid_year {
                return Err(ApiError::bad_request("改名年份需为 4 位数字（1800-2200）"));
            }
        }
        if let Some(s) = self.rename_season {
            if !(1..=999).contains(&s) {
                return Err(ApiError::bad_request("改名季需为 1-999"));
            }
        }
        if let Some(e) = self.rename_episode {
            if !(1..=999).contains(&e) {
                return Err(ApiError::bad_request("改名集需为 1-999"));
            }
        }
        if self.note.chars().count() > 200 {
            return Err(ApiError::bad_request("备注最多 200 个字符"));
        }
        Ok(())
    }
}

/// 更新全局设置的请求字段（None 表示保持原值）。
#[derive(Debug, Clone, Default)]
pub struct SettingsPatch {
    pub movie_dir_tpl: Option<String>,
    pub movie_file_tpl: Option<String>,
    pub tv_dir_tpl: Option<String>,
    pub season_dir_tpl: Option<String>,
    pub tv_file_tpl: Option<String>,
    pub unmatched_dir: Option<String>,
    pub write_nfo: Option<bool>,
    pub download_poster: Option<bool>,
    pub language: Option<String>,
}

pub fn apply_settings_patch(
    mut cur: ScrapeSettings,
    patch: SettingsPatch,
) -> Result<ScrapeSettings, ApiError> {
    if let Some(v) = patch.movie_dir_tpl {
        cur.movie_dir_tpl = validate_template("电影目录", &v, true)?;
    }
    if let Some(v) = patch.movie_file_tpl {
        cur.movie_file_tpl = validate_template("电影文件名", &v, false)?;
    }
    if let Some(v) = patch.tv_dir_tpl {
        cur.tv_dir_tpl = validate_template("剧集目录", &v, true)?;
    }
    if let Some(v) = patch.season_dir_tpl {
        cur.season_dir_tpl = validate_template("季目录", &v, true)?;
    }
    if let Some(v) = patch.tv_file_tpl {
        cur.tv_file_tpl = validate_template("剧集文件名", &v, false)?;
    }
    if let Some(v) = patch.unmatched_dir {
        cur.unmatched_dir = validate_template("未识别目录", &v, true)?;
    }
    if let Some(v) = patch.write_nfo {
        cur.write_nfo = v;
    }
    if let Some(v) = patch.download_poster {
        cur.download_poster = v;
    }
    if let Some(v) = patch.language {
        cur.language = validate_language(&v)?;
    }
    Ok(cur)
}

// ============================ 规则匹配与应用 ============================

/// 一条规则命中后对文件解析结果的覆盖效果（多条规则可按优先级叠加）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RuleEffect {
    pub ignore: bool,
    pub title_override: Option<String>,
    pub year_override: Option<String>,
    pub season_override: Option<i32>,
    pub episode_override: Option<i32>,
    pub forced_media_type: Option<String>,
    pub tmdb_id: Option<i64>,
}

pub fn rule_matches(rule: &ScrapeRule, file_name: &str) -> bool {
    let needle = rule.pattern.trim().to_lowercase();
    if needle.is_empty() {
        return false;
    }
    let hay = file_name.to_lowercase();
    match rule.match_mode.as_str() {
        "prefix" => hay.starts_with(&needle),
        "suffix" => hay.ends_with(&needle),
        "equals" => hay == needle,
        _ => hay.contains(&needle),
    }
}

/// 计算某文件在规则集下的最终效果：按 (priority, id) 升序匹配；
/// ignore 立即终止；tmdb_id / 强制类型先到先得；改名类字段后匹配的覆盖前者。
pub fn apply_rules(rules: &[ScrapeRule], job_id: i64, file_name: &str) -> RuleEffect {
    let mut active: Vec<&ScrapeRule> = rules
        .iter()
        .filter(|r| r.enabled && (r.job_id.is_none() || r.job_id == Some(job_id)))
        .collect();
    active.sort_by_key(|r| (r.priority, r.id));
    let mut eff = RuleEffect::default();
    for r in active {
        if !rule_matches(r, file_name) {
            continue;
        }
        match r.action.as_str() {
            "ignore" => {
                eff.ignore = true;
                break;
            }
            "rename" => {
                if !r.rename_title.trim().is_empty() {
                    eff.title_override = Some(r.rename_title.trim().to_string());
                }
                if !r.rename_year.trim().is_empty() {
                    eff.year_override = Some(r.rename_year.trim().to_string());
                }
                if r.rename_season.is_some() {
                    eff.season_override = r.rename_season;
                }
                if r.rename_episode.is_some() {
                    eff.episode_override = r.rename_episode;
                }
            }
            "map_tmdb" => {
                if eff.tmdb_id.is_none() {
                    eff.tmdb_id = r.tmdb_id;
                }
                if eff.forced_media_type.is_none() {
                    eff.forced_media_type = Some(r.tmdb_media_type.clone());
                }
                if !r.rename_title.trim().is_empty() {
                    eff.title_override = Some(r.rename_title.trim().to_string());
                }
                if !r.rename_year.trim().is_empty() {
                    eff.year_override = Some(r.rename_year.trim().to_string());
                }
                if r.rename_season.is_some() {
                    eff.season_override = r.rename_season;
                }
                if r.rename_episode.is_some() {
                    eff.episode_override = r.rename_episode;
                }
            }
            "set_type" => {
                if eff.forced_media_type.is_none() {
                    eff.forced_media_type = Some(r.tmdb_media_type.clone());
                }
            }
            _ => {}
        }
    }
    eff
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(
        id: i64,
        name: &str,
        priority: i32,
        mode: &str,
        pattern: &str,
        action: &str,
    ) -> ScrapeRule {
        ScrapeRule {
            id,
            name: name.to_string(),
            enabled: true,
            priority,
            job_id: None,
            match_mode: mode.to_string(),
            pattern: pattern.to_string(),
            action: action.to_string(),
            tmdb_id: None,
            tmdb_media_type: "movie".to_string(),
            rename_title: String::new(),
            rename_year: String::new(),
            rename_season: None,
            rename_episode: None,
            note: String::new(),
        }
    }

    fn input(action: &str) -> RuleInput {
        RuleInput {
            name: "测试规则".into(),
            enabled: true,
            priority: 100,
            job_id: None,
            match_mode: "contains".into(),
            pattern: "测试".into(),
            action: action.into(),
            tmdb_id: None,
            tmdb_media_type: "movie".into(),
            rename_title: String::new(),
            rename_year: String::new(),
            rename_season: None,
            rename_episode: None,
            note: String::new(),
        }
    }

    #[test]
    fn template_validation() {
        assert_eq!(validate_template("电影目录", " {title} ({year}) ", true).unwrap(), "{title} ({year})");
        assert!(validate_template("电影目录", "", true).is_err());
        assert!(validate_template("电影目录", "../escape", true).is_err());
        assert!(validate_template("电影目录", "/abs", true).is_err());
        assert!(validate_template("电影目录", "a:b", true).is_err());
        assert!(validate_template("电影文件名", "a/b", false).is_err());
        assert!(validate_template("电影目录", "电影/{title}", true).is_ok());
        assert!(validate_template("电影目录", &"x".repeat(121), true).is_err());
    }

    #[test]
    fn language_validation() {
        assert_eq!(validate_language("zh-CN").unwrap(), "zh-CN");
        assert_eq!(validate_language("en-US").unwrap(), "en-US");
        assert!(validate_language("fr-FR").is_err());
    }

    #[test]
    fn render_and_clean_templates() {
        let vars = TplVars {
            title: "流浪地球".into(),
            year: "2019".into(),
            season: 1,
            episode: 2,
            tmdb_id: Some(123),
            original: "流浪地球.2019".into(),
        };
        assert_eq!(render_template("{title} ({year})", &vars), "流浪地球 (2019)");
        assert_eq!(render_template("{title} [{year}]", &vars), "流浪地球 [2019]");
        assert_eq!(render_template("{title} - S{season}E{episode}", &vars), "流浪地球 - S01E02");
        assert_eq!(render_template("{title}/{tmdb_id}/{original}", &vars), "流浪地球/123/流浪地球.2019");
        assert_eq!(render_template("{title} {unknown}", &vars), "流浪地球 {unknown}");

        let no_year = TplVars {
            year: String::new(),
            tmdb_id: None,
            ..vars.clone()
        };
        assert_eq!(render_template("{title} ({year})", &no_year), "流浪地球");
        assert_eq!(render_template("{title} [{year}]", &no_year), "流浪地球");
        assert_eq!(render_path("{title}/{tmdb_id}", &no_year).unwrap(), "流浪地球");

        assert_eq!(render_path("电影/{title} ({year})", &no_year).unwrap(), "电影/流浪地球");
        assert_eq!(render_path("../{title}", &vars).unwrap(), "流浪地球");
        assert!(render_path("  ", &vars).is_none());
    }

    #[test]
    fn plan_paths_respects_settings() {
        let parsed = crate::strm::parse_media_name("流浪地球.2019.1080p.mkv");
        let scrape = ScrapeResult {
            media_type: "movie".into(),
            tmdb_id: 1,
            title: "流浪地球".into(),
            year: "2019".into(),
            overview: "好看".into(),
            poster_url: "https://img/x.jpg".into(),
        };
        let settings = ScrapeSettings {
            movie_dir_tpl: "电影/{title} ({year})".into(),
            movie_file_tpl: "{title} [{year}]".into(),
            download_poster: false,
            ..ScrapeSettings::default()
        };
        let (rel, nfo, poster) =
            plan_rel_paths_with(&parsed, Some(&scrape), "流浪地球.2019.1080p.mkv", &settings);
        assert_eq!(rel, "电影/流浪地球 (2019)/流浪地球 [2019].strm");
        assert_eq!(nfo.as_deref(), Some("电影/流浪地球 (2019)/movie.nfo"));
        assert!(poster.is_none());

        let tv_parsed = crate::strm::parse_media_name("三体.S01E02.mkv");
        let tv_scrape = ScrapeResult {
            media_type: "tv".into(),
            tmdb_id: 2,
            title: "三体".into(),
            year: "2023".into(),
            overview: String::new(),
            poster_url: String::new(),
        };
        let tv_settings = ScrapeSettings {
            tv_file_tpl: "{title} S{season}E{episode}".into(),
            season_dir_tpl: "第{season}季".into(),
            ..ScrapeSettings::default()
        };
        let (rel2, nfo2, poster2) =
            plan_rel_paths_with(&tv_parsed, Some(&tv_scrape), "三体.S01E02.mkv", &tv_settings);
        assert_eq!(rel2, "三体 (2023)/第01季/三体 S01E02.strm");
        assert_eq!(nfo2.as_deref(), Some("三体 (2023)/tvshow.nfo"));
        assert!(poster2.is_none());

        let off = ScrapeSettings {
            write_nfo: false,
            ..ScrapeSettings::default()
        };
        let (_, nfo3, _) =
            plan_rel_paths_with(&parsed, Some(&scrape), "流浪地球.2019.1080p.mkv", &off);
        assert!(nfo3.is_none());

        let (rel4, nfo4, _) = plan_rel_paths_with(
            &parsed,
            None,
            "流浪地球.2019.1080p.mkv",
            &ScrapeSettings::default(),
        );
        assert_eq!(rel4, "_未识别/流浪地球.2019.1080p.strm");
        assert!(nfo4.is_none());
    }

    #[test]
    fn rule_input_validation() {
        assert!(input("ignore").validate().is_ok());
        assert!(input("rename").validate().is_err());
        let mut r = input("rename");
        r.rename_title = "新标题".into();
        assert!(r.validate().is_ok());
        let mut r = input("rename");
        r.rename_year = "20x9".into();
        r.rename_title = "x".into();
        assert!(r.validate().is_err());
        let mut r = input("map_tmdb");
        assert!(r.validate().is_err());
        r.tmdb_id = Some(550);
        assert!(r.validate().is_ok());
        let mut r = input("set_type");
        r.tmdb_media_type = "tv".into();
        assert!(r.validate().is_ok());
        r.tmdb_media_type = "person".into();
        assert!(r.validate().is_err());
        let mut r = input("ignore");
        r.match_mode = "regex".into();
        assert!(r.validate().is_err());
        let r = RuleInput {
            pattern: "  ".into(),
            ..input("ignore")
        }
        .trimmed();
        assert!(r.validate().is_err());
        let mut r = input("ignore");
        r.priority = -1;
        assert!(r.validate().is_err());
    }

    #[test]
    fn rules_apply_in_priority_order() {
        let mut ignore = rule(3, "忽略流浪", 1, "contains", "流浪", "ignore");
        ignore.enabled = true;
        let mut rename = rule(2, "改星际", 10, "prefix", "星际", "rename");
        rename.rename_title = "星际穿越 IMAX".into();
        rename.rename_year = "2014".into();
        let mut map = rule(1, "指定三体", 20, "contains", "三体", "map_tmdb");
        map.tmdb_id = Some(999);
        map.tmdb_media_type = "tv".into();
        map.rename_season = Some(2);
        let mut set_type = rule(4, "强制电影", 30, "contains", "三体", "set_type");
        set_type.tmdb_media_type = "movie".into();
        let mut disabled = rule(5, "已停用", 0, "contains", "流浪", "ignore");
        disabled.enabled = false;
        let mut other_job = rule(6, "别的任务", 0, "contains", "流浪", "ignore");
        other_job.job_id = Some(42);

        let rules = vec![ignore, rename, map, set_type, disabled, other_job];

        let e1 = apply_rules(&rules, 7, "流浪地球.2019.mkv");
        assert!(e1.ignore);
        assert!(e1.tmdb_id.is_none());

        let e2 = apply_rules(&rules, 7, "星际穿越.2014.mkv");
        assert!(!e2.ignore);
        assert_eq!(e2.title_override.as_deref(), Some("星际穿越 IMAX"));
        assert_eq!(e2.year_override.as_deref(), Some("2014"));
        assert!(e2.tmdb_id.is_none());

        let e3 = apply_rules(&rules, 7, "三体.S01E02.mkv");
        assert_eq!(e3.tmdb_id, Some(999));
        assert_eq!(e3.forced_media_type.as_deref(), Some("tv"));
        assert_eq!(e3.season_override, Some(2));

        let e4 = apply_rules(&rules, 42, "流浪地球.2019.mkv");
        assert!(e4.ignore);
    }

    #[test]
    fn match_modes() {
        let mut r = rule(1, "m", 10, "prefix", "Star", "ignore");
        assert!(rule_matches(&r, "star.wars.mkv"));
        assert!(!rule_matches(&r, "my star.mkv"));
        r.match_mode = "suffix".into();
        assert!(rule_matches(&r, "my star"));
        r.match_mode = "equals".into();
        assert!(rule_matches(&r, "STAR"));
        assert!(!rule_matches(&r, "star.mkv"));
        r.match_mode = "contains".into();
        assert!(rule_matches(&r, "my star.mkv"));
        r.pattern = String::new();
        assert!(!rule_matches(&r, "anything"));
    }

    #[test]
    fn settings_patch_merges() {
        let cur = ScrapeSettings::default();
        let next = apply_settings_patch(
            cur,
            SettingsPatch {
                movie_file_tpl: Some("{title} [{year}]".into()),
                download_poster: Some(false),
                language: Some("en-US".into()),
                ..SettingsPatch::default()
            },
        )
        .unwrap();
        assert_eq!(next.movie_file_tpl, "{title} [{year}]");
        assert!(!next.download_poster);
        assert_eq!(next.language, "en-US");
        assert_eq!(next.movie_dir_tpl, "{title} ({year})");
        assert!(apply_settings_patch(
            ScrapeSettings::default(),
            SettingsPatch {
                movie_file_tpl: Some("a/b".into()),
                ..SettingsPatch::default()
            },
        )
        .is_err());
        assert!(apply_settings_patch(
            ScrapeSettings::default(),
            SettingsPatch {
                language: Some("xx-XX".into()),
                ..SettingsPatch::default()
            },
        )
        .is_err());
    }
}
