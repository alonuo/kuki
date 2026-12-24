-- 管理员专属面板运行设置（替代 .env 中的业务配置；敏感字段在应用层 AES-GCM 加密后保存）
CREATE TABLE IF NOT EXISTS system_settings (
    id SMALLINT PRIMARY KEY DEFAULT 1 CHECK (id = 1),
    settings JSONB NOT NULL DEFAULT '{}'::jsonb,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_by BIGINT REFERENCES users (id) ON DELETE SET NULL
);
INSERT INTO system_settings (id) VALUES (1) ON CONFLICT (id) DO NOTHING;

INSERT INTO permissions (code, description) VALUES
    ('settings:manage', '管理面板系统设置（基础地址、邮件、TMDB、支付渠道与安全选项）')
ON CONFLICT (code) DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id FROM roles r CROSS JOIN permissions p
WHERE r.name = 'admin' AND p.code = 'settings:manage'
ON CONFLICT DO NOTHING;
