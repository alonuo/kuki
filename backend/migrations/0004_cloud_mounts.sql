-- 管理员网盘挂载：把管理员自己的 115 / 123 网盘目录以只读方式“挂载”到面板中浏览
-- 注意：挂载记录只是本地目录映射，删除挂载不会删除网盘里的任何文件
CREATE TABLE cloud_mounts (
    id BIGSERIAL PRIMARY KEY,
    name TEXT NOT NULL,
    provider TEXT NOT NULL CHECK (provider IN ('115', '123')),
    remote_root TEXT NOT NULL DEFAULT '0',
    mount_path TEXT NOT NULL DEFAULT '/',
    status TEXT NOT NULL DEFAULT 'mounted' CHECK (status IN ('mounted', 'disabled')),
    created_by BIGINT REFERENCES users (id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

INSERT INTO permissions (code, description) VALUES
    ('cloud:mount', '管理网盘挂载（挂载/浏览管理员自己的 115 / 123 网盘目录）');

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id FROM roles r CROSS JOIN permissions p
WHERE r.name = 'admin' AND p.code = 'cloud:mount';
