-- 转存与直链播放：记录用户转存到本人网盘的远端文件与时间
ALTER TABLE user_media_receipts
    ADD COLUMN remote_file_id TEXT NOT NULL DEFAULT '',
    ADD COLUMN remote_name TEXT NOT NULL DEFAULT '',
    ADD COLUMN transferred_at TIMESTAMPTZ;
