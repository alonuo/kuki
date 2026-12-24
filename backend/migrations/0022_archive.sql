-- 管理员云端整理/归档任务：按 TMDB 命名模板把“未整理”网盘目录中的视频移动/重命名到“已整理”目录树
CREATE TABLE IF NOT EXISTS archive_jobs (
    id BIGSERIAL PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    mount_id BIGINT NOT NULL REFERENCES cloud_mounts (id) ON DELETE CASCADE,
    source_dir TEXT NOT NULL DEFAULT '0',
    dest_dir TEXT NOT NULL DEFAULT '0',
    strm_job_id BIGINT REFERENCES strm_jobs (id) ON DELETE SET NULL,
    enabled BOOLEAN NOT NULL DEFAULT true,
    last_run_at TIMESTAMPTZ,
    last_status TEXT NOT NULL DEFAULT '',
    last_message TEXT NOT NULL DEFAULT '',
    created_by BIGINT REFERENCES users (id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
