-- STRM 媒体库：TMDB 刮削信息只落盘（目录命名 / .nfo / poster.jpg），不再进入数据库。
-- 保留 strm_files 作为同步索引与播放/分享/收据关联（外键依赖它），但移除刮削元数据列。
ALTER TABLE strm_files DROP COLUMN IF EXISTS media_type;
ALTER TABLE strm_files DROP COLUMN IF EXISTS tmdb_id;
ALTER TABLE strm_files DROP COLUMN IF EXISTS title;
ALTER TABLE strm_files DROP COLUMN IF EXISTS year;
