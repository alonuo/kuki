-- 记录用户转存副本所属网盘类型，清理前校验，避免资源更换网盘类型后删错网盘文件
ALTER TABLE user_media_receipts
    ADD COLUMN IF NOT EXISTS provider TEXT NOT NULL DEFAULT '';

UPDATE user_media_receipts r
SET provider = m.provider
FROM media_resources m
WHERE m.id = r.media_id AND r.provider = '' AND r.remote_file_id <> '';
