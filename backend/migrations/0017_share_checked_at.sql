-- 补齐分享状态机的检查时间列（迁移 0015 遗漏了 share_checked_at）
ALTER TABLE strm_files ADD COLUMN IF NOT EXISTS share_checked_at TIMESTAMPTZ;
