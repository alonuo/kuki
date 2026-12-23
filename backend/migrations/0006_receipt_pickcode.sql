-- 转存副本的下载凭据：115 用 pickcode 取直链，fid 用于删除；123 直接用文件 ID。
ALTER TABLE user_media_receipts
    ADD COLUMN remote_pickcode TEXT NOT NULL DEFAULT '';
