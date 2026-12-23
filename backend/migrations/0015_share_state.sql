-- 分享预热 / 分享状态机 / 极端降级（管理员源盘直出）
--
-- share_state：none=尚未创建，ready=已就绪（缓存可用），pending=已创建但分享尚未生效（冷却后沿用缓存重试），
--              failed=创建失败（冷却后重试；连续失败达到阈值则自动降级为 direct）
-- share_mode ：share=自动创建分享（默认，用户 CK 转存到用户网盘后 302），direct=管理员源盘直出（极端降级）
ALTER TABLE strm_files ADD COLUMN share_state TEXT NOT NULL DEFAULT 'none'
    CHECK (share_state IN ('none', 'pending', 'ready', 'failed'));
ALTER TABLE strm_files ADD COLUMN share_error TEXT NOT NULL DEFAULT '';
ALTER TABLE strm_files ADD COLUMN share_attempts INT NOT NULL DEFAULT 0;
ALTER TABLE strm_files ADD COLUMN share_next_retry_at TIMESTAMPTZ;
ALTER TABLE strm_files ADD COLUMN share_mode TEXT NOT NULL DEFAULT 'share'
    CHECK (share_mode IN ('share', 'direct'));

-- 历史上已缓存分享链接的记录视为已就绪
UPDATE strm_files SET share_state = 'ready' WHERE share_url <> '';
