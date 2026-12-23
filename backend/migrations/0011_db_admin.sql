-- 数据库管理功能权限（仅管理员）
INSERT INTO permissions (code, description) VALUES
    ('db:manage', '管理 PostgreSQL 数据库（概览、表结构/数据浏览、SQL 执行、导出、维护、会话管理）');

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id FROM roles r CROSS JOIN permissions p
WHERE r.name = 'admin' AND p.code = 'db:manage';
