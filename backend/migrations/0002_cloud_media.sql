-- 网盘 CK（Cookie）绑定与影视资源
-- cloud_accounts：每个用户每个网盘仅保留一条绑定，Cookie 使用 AES-256-GCM 加密后存库
CREATE TABLE cloud_accounts (
    user_id BIGINT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    provider TEXT NOT NULL CHECK (provider IN ('115', '123')),
    cookie_ciphertext TEXT NOT NULL,
    cookie_masked TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, provider)
);

-- media_resources：管理员发布的影视资源（分享链接 + 提取码）
CREATE TABLE media_resources (
    id BIGSERIAL PRIMARY KEY,
    title TEXT NOT NULL,
    category TEXT NOT NULL DEFAULT '',
    provider TEXT NOT NULL CHECK (provider IN ('115', '123')),
    share_url TEXT NOT NULL,
    access_code TEXT NOT NULL DEFAULT '',
    description TEXT NOT NULL DEFAULT '',
    poster_url TEXT NOT NULL DEFAULT '',
    created_by BIGINT REFERENCES users (id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX idx_media_resources_provider ON media_resources (provider);

-- 新增权限：普通用户可浏览/获取影视资源，管理员额外可管理资源
INSERT INTO permissions (code, description) VALUES
    ('media:read', '浏览并获取影视资源'),
    ('media:manage', '发布、编辑、删除影视资源');

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id FROM roles r CROSS JOIN permissions p
WHERE r.name = 'admin' AND p.code IN ('media:read', 'media:manage');

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id FROM roles r CROSS JOIN permissions p
WHERE r.name = 'user' AND p.code = 'media:read';
