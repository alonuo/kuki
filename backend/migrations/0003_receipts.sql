-- 用户资源接收记录：接收 -> 已看完 -> 已清理（仅清理用户自己的副本，不影响管理员资源）
CREATE TABLE user_media_receipts (
    user_id BIGINT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    media_id BIGINT NOT NULL REFERENCES media_resources (id) ON DELETE CASCADE,
    status TEXT NOT NULL DEFAULT 'received' CHECK (status IN ('received', 'watched', 'cleaned')),
    received_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    watched_at TIMESTAMPTZ,
    cleaned_at TIMESTAMPTZ,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, media_id)
);

CREATE INDEX idx_receipts_media ON user_media_receipts (media_id);
