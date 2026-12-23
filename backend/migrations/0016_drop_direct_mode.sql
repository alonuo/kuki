-- 移除「管理员源盘直出 302」降级规则：分享创建失败只做退避重试，不降级、不走管理员账号流量，
-- 也不改动管理员网盘里已有的文件与分享。
ALTER TABLE strm_files DROP COLUMN IF EXISTS share_mode;
