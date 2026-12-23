//! STRM 命名解析与刮削文本生成（保持原有公开 API，由父模块重新导出）。
use std::collections::HashSet;
use serde::Serialize;
use super::*;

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
