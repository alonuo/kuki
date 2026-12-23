-- STRM 播放对接：用户播放密钥、STRM ↔ 资源匹配、播放记录

-- 1) 用户播放密钥（拼接免登录播放地址 /api/play/u/{play_key}/strm/{strm_file_id}）
ALTER TABLE users ADD COLUMN play_key TEXT;
UPDATE users SET play_key = md5(random()::text || clock_timestamp()::text || id::text) WHERE play_key IS NULL;
ALTER TABLE users ALTER COLUMN play_key SET DEFAULT md5(random()::text || clock_timestamp()::text);
ALTER TABLE users ALTER COLUMN play_key SET NOT NULL;
CREATE UNIQUE INDEX users_play_key_key ON users (play_key);

-- 2) STRM 记录与资源库的匹配（未匹配到分享链接时为空；播放时会再尝试自动匹配并回写）
ALTER TABLE strm_files ADD COLUMN media_id BIGINT REFERENCES media_resources (id) ON DELETE SET NULL;
CREATE INDEX strm_files_media_idx ON strm_files (media_id);

-- 3) 播放记录：
--    - 用户删除 → 记录级联删除（信息随用户删除而删除）
--    - 用户改名 → 应用层同步更新 username
--    - 资源 / STRM 记录删除 → 保留历史播放记录并置空外键
--    - 与磁盘上的 .strm 文件无关，删除/修改用户不会改动任何 .strm 文件
CREATE TABLE play_records (
    id BIGSERIAL PRIMARY KEY,
    user_id BIGINT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    username TEXT NOT NULL DEFAULT '',
    media_id BIGINT REFERENCES media_resources (id) ON DELETE SET NULL,
    strm_file_id BIGINT REFERENCES strm_files (id) ON DELETE SET NULL,
    title TEXT NOT NULL DEFAULT '',
    provider TEXT NOT NULL DEFAULT '',
    client TEXT NOT NULL DEFAULT '',
    status TEXT NOT NULL DEFAULT 'played' CHECK (status IN ('played', 'failed')),
    detail TEXT NOT NULL DEFAULT '',
    ip TEXT NOT NULL DEFAULT '',
    user_agent TEXT NOT NULL DEFAULT '',
    played_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX play_records_user_idx ON play_records (user_id, played_at DESC);
CREATE INDEX play_records_media_idx ON play_records (media_id);
CREATE INDEX play_records_played_idx ON play_records (played_at DESC);
