-- 性能索引：限流统计（action + ip + 时间范围）、管理员角色反查、过期会话/重置令牌清理
CREATE INDEX IF NOT EXISTS idx_audit_logs_action_ip_created ON audit_logs (action, ip, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_sessions_expires ON sessions (expires_at);
CREATE INDEX IF NOT EXISTS idx_password_reset_tokens_expires ON password_reset_tokens (expires_at);
CREATE INDEX IF NOT EXISTS idx_user_roles_role ON user_roles (role_id);
