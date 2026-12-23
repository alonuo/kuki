-- 播放器对接：Emby 服务器、Infuse / SenPlayer / Hills / 通用播放器模板
CREATE TABLE player_configs (
    provider TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    enabled BOOLEAN NOT NULL DEFAULT TRUE,
    base_url TEXT NOT NULL DEFAULT '',
    api_key_enc TEXT,
    deep_link_template TEXT NOT NULL DEFAULT '',
    sort INTEGER NOT NULL DEFAULT 100,
    updated_by BIGINT REFERENCES users (id) ON DELETE SET NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

INSERT INTO player_configs (provider, name, description, enabled, base_url, deep_link_template, sort) VALUES
    ('emby', 'Emby', 'Emby 服务器对接：测试连接、列出媒体库、触发媒体库扫描、查看正在播放会话；配合本地 STRM 媒体库使用', TRUE, '', '', 10),
    ('infuse', 'Infuse', '通过 x-callback-url 把面板签名播放链接推送到 Infuse（iOS / macOS / tvOS）', TRUE, '', 'infuse://x-callback-url/play?url={encoded_url}', 20),
    ('senplayer', 'SenPlayer', '把签名播放链接交给 SenPlayer 打开：请在管理端按其支持的 URL Scheme 填写模板（{encoded_url} 为已 URL 编码的播放地址，{url} 为原始地址）', TRUE, '', '', 30),
    ('hills', 'Hills', '把签名播放链接交给 Hills 打开：请在管理端按其支持的 URL Scheme 填写模板（{encoded_url} 为已 URL 编码的播放地址，{url} 为原始地址）', TRUE, '', '', 40),
    ('generic', '通用播放器', '任意支持直接打开链接或自定义 Scheme 的播放器（默认直接使用签名播放链接）', TRUE, '', '{url}', 50);

INSERT INTO permissions (code, description) VALUES
    ('player:manage', '管理播放器对接（Emby 服务器、Infuse / SenPlayer / Hills 等播放器模板）');

INSERT INTO role_permissions (role_id, permission_id)
SELECT r.id, p.id FROM roles r CROSS JOIN permissions p
WHERE r.name = 'admin' AND p.code = 'player:manage';
