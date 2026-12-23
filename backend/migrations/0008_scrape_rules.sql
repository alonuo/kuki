-- 刮削规则设置：全局命名模板 / 刮削开关 / 语言
CREATE TABLE strm_scrape_settings (
    id SMALLINT PRIMARY KEY DEFAULT 1 CHECK (id = 1),
    movie_dir_tpl TEXT NOT NULL DEFAULT '{title} ({year})',
    movie_file_tpl TEXT NOT NULL DEFAULT '{title} ({year})',
    tv_dir_tpl TEXT NOT NULL DEFAULT '{title} ({year})',
    season_dir_tpl TEXT NOT NULL DEFAULT 'Season {season}',
    tv_file_tpl TEXT NOT NULL DEFAULT '{title} - S{season}E{episode}',
    unmatched_dir TEXT NOT NULL DEFAULT '_未识别',
    write_nfo BOOLEAN NOT NULL DEFAULT true,
    download_poster BOOLEAN NOT NULL DEFAULT true,
    language TEXT NOT NULL DEFAULT 'zh-CN',
    updated_by BIGINT REFERENCES users (id) ON DELETE SET NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

INSERT INTO strm_scrape_settings (id) VALUES (1);

-- 刮削规则：按文件名匹配，支持 忽略 / 改名 / 指定 TMDB / 强制类型；可全局或绑定单个同步任务
CREATE TABLE strm_scrape_rules (
    id BIGSERIAL PRIMARY KEY,
    name TEXT NOT NULL,
    enabled BOOLEAN NOT NULL DEFAULT true,
    priority INT NOT NULL DEFAULT 100 CHECK (priority BETWEEN 0 AND 10000),
    job_id BIGINT REFERENCES strm_jobs (id) ON DELETE CASCADE,
    match_mode TEXT NOT NULL DEFAULT 'contains' CHECK (match_mode IN ('contains', 'prefix', 'suffix', 'equals')),
    pattern TEXT NOT NULL,
    action TEXT NOT NULL CHECK (action IN ('ignore', 'rename', 'map_tmdb', 'set_type')),
    tmdb_id BIGINT,
    tmdb_media_type TEXT NOT NULL DEFAULT 'movie' CHECK (tmdb_media_type IN ('movie', 'tv')),
    rename_title TEXT NOT NULL DEFAULT '',
    rename_year TEXT NOT NULL DEFAULT '',
    rename_season INT,
    rename_episode INT,
    note TEXT NOT NULL DEFAULT '',
    created_by BIGINT REFERENCES users (id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX idx_strm_scrape_rules_order ON strm_scrape_rules (priority, id);
