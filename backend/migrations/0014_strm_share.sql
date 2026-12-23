-- STRM 资源分享（基于本地挂载 / STRM 记录的自动分享 + 用户网盘副本收据）
--
-- 1) strm_files 上缓存自动生成的分享链接（由面板用“挂载所属管理员”的 CK 为管理员网盘里的
--    该文件自动创建，只需创建一次；只写数据库，不改动磁盘上的任何 .strm 文件）
ALTER TABLE strm_files ADD COLUMN share_url TEXT NOT NULL DEFAULT '';
ALTER TABLE strm_files ADD COLUMN access_code TEXT NOT NULL DEFAULT '';
ALTER TABLE strm_files ADD COLUMN share_at TIMESTAMPTZ;

-- 2) 用户网盘副本收据：播放时用用户自己的 CK 把分享转存到用户网盘后记录（remote_file_id 属于用户网盘）；
--    看完清理时只删除用户网盘里的这份副本，绝不删除管理员源文件。
--    - 用户删除 → 收据级联删除
--    - STRM 记录删除（任务/挂载删除或重新同步后文件已不存在）→ 收据级联删除
CREATE TABLE strm_receipts (
    user_id BIGINT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    strm_file_id BIGINT NOT NULL REFERENCES strm_files (id) ON DELETE CASCADE,
    provider TEXT NOT NULL DEFAULT '',
    remote_file_id TEXT NOT NULL DEFAULT '',
    remote_name TEXT NOT NULL DEFAULT '',
    remote_pickcode TEXT NOT NULL DEFAULT '',
    status TEXT NOT NULL DEFAULT 'received' CHECK (status IN ('received', 'watched', 'cleaned')),
    received_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    watched_at TIMESTAMPTZ,
    cleaned_at TIMESTAMPTZ,
    transferred_at TIMESTAMPTZ,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, strm_file_id)
);

CREATE INDEX strm_receipts_strm_idx ON strm_receipts (strm_file_id);
