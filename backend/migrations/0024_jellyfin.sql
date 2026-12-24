-- Jellyfin 兼容网关：客户端登录会话与播放进度（媒体元数据仍只从 ./strm 磁盘读取）
CREATE TABLE IF NOT EXISTS jellyfin_sessions (
    token_hash TEXT PRIMARY KEY,
    user_id BIGINT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    device_id TEXT NOT NULL DEFAULT '',
    client TEXT NOT NULL DEFAULT '',
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_seen_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    expires_at TIMESTAMPTZ NOT NULL DEFAULT now() + interval '30 days'
);
CREATE INDEX IF NOT EXISTS jellyfin_sessions_user_idx ON jellyfin_sessions (user_id);

CREATE TABLE IF NOT EXISTS jellyfin_progress (
    user_id BIGINT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    item_id TEXT NOT NULL,
    position_ticks BIGINT NOT NULL DEFAULT 0,
    played BOOLEAN NOT NULL DEFAULT false,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, item_id)
);
