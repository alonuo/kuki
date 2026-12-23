-- 本地 STRM 媒体库同步：扫描网盘挂载目录，按 TMDB 刮削命名后生成/核对本地 .strm 文件
CREATE TABLE strm_jobs (
    id BIGSERIAL PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    mount_id BIGINT NOT NULL REFERENCES cloud_mounts (id) ON DELETE CASCADE,
    local_dir TEXT NOT NULL,
    scrape_tmdb BOOLEAN NOT NULL DEFAULT true,
    schedule_mode TEXT NOT NULL DEFAULT 'daily' CHECK (schedule_mode IN ('manual', 'daily', 'weekly', 'monthly')),
    schedule_hour INT NOT NULL DEFAULT 3 CHECK (schedule_hour BETWEEN 0 AND 23),
    schedule_minute INT NOT NULL DEFAULT 0 CHECK (schedule_minute BETWEEN 0 AND 59),
    schedule_weekday INT NOT NULL DEFAULT 1 CHECK (schedule_weekday BETWEEN 1 AND 7),
    schedule_day INT NOT NULL DEFAULT 1 CHECK (schedule_day BETWEEN 1 AND 28),
    realtime BOOLEAN NOT NULL DEFAULT false,
    realtime_interval_secs INT NOT NULL DEFAULT 300 CHECK (realtime_interval_secs BETWEEN 30 AND 86400),
    enabled BOOLEAN NOT NULL DEFAULT true,
    last_run_at TIMESTAMPTZ,
    last_status TEXT NOT NULL DEFAULT '',
    last_message TEXT NOT NULL DEFAULT '',
    created_by BIGINT REFERENCES users (id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- 每次同步“以新为准”保留的 strm 记录（用于核对与删除旧文件）
CREATE TABLE strm_files (
    id BIGSERIAL PRIMARY KEY,
    job_id BIGINT NOT NULL REFERENCES strm_jobs (id) ON DELETE CASCADE,
    remote_file_id TEXT NOT NULL,
    remote_pickcode TEXT NOT NULL DEFAULT '',
    remote_name TEXT NOT NULL,
    local_rel_path TEXT NOT NULL,
    target_url TEXT NOT NULL,
    media_type TEXT NOT NULL DEFAULT '',
    tmdb_id BIGINT,
    title TEXT NOT NULL DEFAULT '',
    year TEXT NOT NULL DEFAULT '',
    file_size BIGINT NOT NULL DEFAULT 0,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (job_id, remote_file_id)
);

INSERT INTO permissions (code, description) VALUES
    ('strm:manage', '管理本地 STRM 同步（定时/实时监测网盘目录、TMDB 刮削、生成与核对本地 strm 文件）');

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id FROM roles r CROSS JOIN permissions p
WHERE r.name = 'admin' AND p.code = 'strm:manage';
