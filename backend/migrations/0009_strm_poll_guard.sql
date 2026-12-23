-- STRM 实时监测节流：最小轮询间隔提升到 60 秒；记录连续失败次数用于退避
UPDATE strm_jobs SET realtime_interval_secs = 60 WHERE realtime_interval_secs < 60;

ALTER TABLE strm_jobs DROP CONSTRAINT IF EXISTS strm_jobs_realtime_interval_secs_check;
ALTER TABLE strm_jobs
    ADD CONSTRAINT strm_jobs_realtime_interval_secs_check
    CHECK (realtime_interval_secs BETWEEN 60 AND 86400);

ALTER TABLE strm_jobs ADD COLUMN IF NOT EXISTS fail_count INT NOT NULL DEFAULT 0;
