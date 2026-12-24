# 曲奇（kuki）

曲奇（kuki）是一套基于 Rust 的全栈用户与网盘影音管理面板：

- **后端**：`axum 0.8` + `sqlx 0.8`（PostgreSQL）+ `Argon2` 密码哈希 + 自建数据库会话
- **前端**：`Leptos 0.6`（CSR / WASM）+ `Trunk`，由后端同源托管静态文件
- **功能**：登录 / 注册 / 登出、修改密码、忘记密码（重置令牌）、用户增删改查、角色与权限（RBAC）、审计日志
- **部署（仅 Docker）**：GitHub Actions 自动编译 / 单元测试 / 冒烟测试 / 推送 GHCR 预构建镜像（`ghcr.io/<owner>/kuki:latest`）；部署只需 Docker（Compose 一键起「面板 + PostgreSQL」两个容器，或对接已有 PostgreSQL 只起面板容器），无需本地装 Rust，也无需提前准备 `.env` 与任何 key

> 仓库公开时 GitHub Actions 分钟数不限量；私有仓库每月也有 2000 分钟免费额度，通常够用。

## 功能清单

| 模块 | 说明 |
| --- | --- |
| 认证 | 注册（默认分配 `user` 角色）、登录（用户名或邮箱）、登出、会话 Cookie（HttpOnly + SameSite=Strict，7 天有效，数据库只存哈希） |
| 密码 | Argon2id 哈希；修改密码（保留当前会话、注销其他会话）；忘记密码生成一次性重置令牌（30 分钟有效，开发模式随响应返回，生产模式只写日志 / 可接入邮件） |
| 用户管理 | 列表 / 搜索 / 创建 / 编辑 / 启用禁用 / 删除 / 分配角色；禁止删除或禁用自己、禁止修改自己的角色 |
| RBAC | 权限码：`user:read`、`user:write`、`role:manage`、`audit:read`、`media:read`、`media:manage`、`cloud:mount`、`strm:manage`、`pay:manage`、`db:manage`；内置 `admin`（全部权限且锁定）、`user`（默认仅 `media:read`）；可新建 / 编辑 / 删除自定义角色 |
| 审计日志 | 登录成功/失败、注册、登出、密码修改/重置、用户与角色写操作、资源 / 网盘 / 挂载 / STRM / 支付 / 数据库管理等操作，分页查看 |
| 数据库管理 | 仅 `db:manage` 管理员可见「数据库管理」页：PostgreSQL 概览（版本 / 容量 / 连接 / 表数量）、会话列表与终止、表结构与索引、表数据分页 / 排序 / 模糊搜索、导出 JSON、ANALYZE / VACUUM 维护、SQL 终端（默认只读，勾选后可写，单条语句 + 超时保护），全部操作写入审计日志 |
| 播放器对接 | 管理员「播放器对接」页配置 Emby 服务器（地址 + 加密存储的 API Key；测试连接 / 媒体库 / 触发扫描 / 正在播放会话）与 Infuse / SenPlayer / Hills / 通用播放器的 URL Scheme 跳转模板；用户「播放器」页为已转存到本人网盘的资源生成**签名播放链接**（HMAC-SHA256 + 有效期），外部播放器免登录访问即实时换取最新网盘直链并 302 跳转；权限码 `player:manage`，相关操作写入审计日志 |
| 安全 | 所有写请求要求自定义头 `x-requested-with: kuki`（CSRF 防护）；会话 Cookie 仅存 SHA-256 哈希；生产环境可用 `COOKIE_SECURE=true` |

## 目录结构

```
kuki/
├─ backend/                 # axum 后端
│  ├─ migrations/           # sqlx 数据库迁移（启动时自动执行）
│  └─ src/
│     ├─ main.rs            # 启动、迁移、管理员初始化、静态托管
│     ├─ auth.rs            # 密码哈希、校验、会话与权限查询
│     ├─ audit.rs           # 审计日志写入
│     ├─ error.rs           # 统一 JSON 错误
│     ├─ models.rs          # 响应 DTO
│     └─ routes/            # auth / users / roles / audit 接口
├─ frontend/                # Leptos (CSR) 前端
│  ├─ index.html            # Trunk 入口
│  ├─ styles.css            # 样式
│  └─ src/{api,types,ui}.rs
├─ scripts/smoke.sh         # 端到端 API 冒烟测试（CI 中运行）
├─ .github/workflows/ci.yml # 后端 + 前端 + Docker 三任务
├─ .devcontainer/           # Codespaces / devcontainer（含 PostgreSQL 服务）
├─ Dockerfile               # 多阶段构建，最终镜像仅含二进制与前端产物
└─ .env.example
```

## 更名说明（user-panel → 云幕/yunmu → 幕岛/muvisle → 曲奇/kuki）与兼容性

项目最初为 `user-panel`，随后更名 **云幕（yunmu）**、**幕岛（Muvisle / muvisle）**，现整体更名为 **曲奇（Kuki / kuki）**：仓库、二进制、镜像、默认数据库名、协议头等全部统一。历史名称的兼容策略如下：

- **仓库 / 镜像**：`alonuo/kuki`；镜像 `ghcr.io/alonuo/kuki:latest`（旧 `user-panel` / `yunmu` / `muvisle` 镜像不再更新；首次发布后请到 GitHub Packages 把 `kuki` 包设为 Public）。
- **二进制 / 包名**：后端可执行文件 `kuki`（原 `user-panel-backend` / `yunmu` / `muvisle`），前端包 `kuki-frontend`；CI 产物 `kuki-frontend-dist`、`kuki-backend-lock`、`kuki-frontend-lock`。
- **环境变量 / 协议**：`KUKI_IMAGE`、`KUKI_SKIP_PULL`；CSRF 自定义头值 `x-requested-with: kuki`；会话 Cookie `kuki_session`（旧 `ms_session` / `ym_session` 升级后需重新登录）；内部客户端 IP 头 `x-kuki-client-ip`。
- **默认数据库**：`kuki`（Compose 默认账号/密码示例 `kuki` / `kuki_change_me`）；Docker Compose 项目名固定为 `kuki`（默认卷名 `kuki_pgdata` / `kuki_appdata` / `kuki_strm_library`）。
- **备份格式**：新导出为 `kuki-backup`；**旧 `muvisle-backup`、`yunmu-backup` 与 `user-panel-backup` 的 JSON 备份仍可直接恢复**。
- **密文兼容**：新密文使用 `kuki-ck-key-v1:` 前缀；解密仍兼容旧 `muvisle-ck-key-v1:`、`yunmu-ck-key-v1:` 与 `user-panel-ck-key-v1:` 前缀（只要 `CK_ENCRYPTION_KEY` 未更换，已保存的网盘 CK / Emby API Key 无需重新绑定）。
- **播放签名链接**：签名前缀换为 `kuki-play-link-v1|`（旧 `muvisle-` / `yunmu-` / `user-panel-` 前缀链接会失效，重新生成即可）。
- **已有旧部署升级**：
  - 已有数据库：在 `.env` 显式设置 `DATABASE_URL=.../你的旧库名`（或 `PGDATABASE=muvisle` / `yunmu` / `user_panel`），或执行 `ALTER DATABASE muvisle RENAME TO kuki;`（或对应旧库名；连接用户需有权限）；也可用面板「数据库管理 → 备份与恢复」导出后在新库恢复（旧格式备份可直接恢复）。
  - 已有 Compose 数据卷：项目名变更后默认卷名由 `muvisle_*` / `yunmu_*` / `user-panel_*` 变为 `kuki_*`；可把旧卷数据复制到新卷，或用面板 JSON 备份迁移。

## 快速开始

本项目的部署方式**只有 Docker 容器**：用 `docker-compose.yml` 启动「面板容器 `app` + PostgreSQL 容器 `db`」两个容器即可完整运行，不需要 Rust、Node、Redis 或任何其它附加服务；只有在你选择复用本机已有 PostgreSQL 时才跳过 `db` 容器、只跑面板容器（见下方）。全流程不需要提前准备 `.env` 或任何第三方 key。

### 最简部署：3 步（推荐；Docker Compose + 预构建镜像）

前提：装好 **Docker**（含 `docker compose` 插件；Windows / macOS 用 Docker Desktop）。

1. 克隆仓库：`git clone https://github.com/alonuo/kuki.git && cd kuki`
2. 一键启动：`bash scripts/docker-up.sh`（Windows PowerShell：`.\scripts\docker-up.ps1`）
3. 查看初始管理员密码并打开 <http://localhost:3000> 登录（用户名 `admin`）：`docker compose logs app | grep 随机密码`

脚本做的事：没有 `.env` 就自动从 `.env.example` 生成 → **优先拉取 CI 预构建镜像 `ghcr.io/alonuo/kuki:latest`**（每次 main 分支 CI 自动构建发布，无需本地编译 Rust）→ 拉取失败（网络受限 / 包尚未设为 Public / 架构不匹配）自动回退 `docker compose up -d --build` 本地构建 → 启动 `db` 与 `app` 两个容器并打印初始密码。

### 手动 Docker Compose（与一键脚本等价）

仓库根目录自带 `docker-compose.yml`（Compose 项目名 `kuki`，只有 `app` 面板 + `db` PostgreSQL 16 两个服务；数据库与 STRM 媒体库用命名卷持久化）：

```bash
docker compose up -d               # 默认拉取预构建镜像（ghcr.io/alonuo/kuki:latest），无需编译
# docker compose up -d --build     # 想从本地源码构建镜像（首次需要几分钟）
docker compose logs app | grep 随机密码   # 取初始管理员（admin）随机密码；设置过 ADMIN_PASSWORD 则用该密码
```

打开 <http://localhost:3000>，用 `admin` 与上面的初始密码登录（登录后请立即到「个人中心」修改）。

### 只安装面板和数据库：两种最小形态

- **默认形态（2 个容器）**：`app`（面板）+ `db`（PostgreSQL 16），即上面的 `docker compose up -d`；除此之外不需要安装或启动任何其它软件/容器。
- **复用已有 PostgreSQL（只跑面板 1 个容器）**：无需再启动 `db` 容器。一键脚本检测到本机 `127.0.0.1:5432` 可连（含宿主机上以 Docker 容器运行的 postgres / psql 容器）或配置了 `HOST_PG_*` / `USE_HOST_PG=1` 时，会自动加载 `docker-compose.hostdb.yml`（`db` 服务不启动，也**不会停止、重建或改动已有容器/数据库**）；手动等价命令：
  ```bash
  docker compose -f docker-compose.yml -f docker-compose.hostdb.yml up -d
  ```
  面板只使用目标库（默认 `kuki`，缺失时仅新建该库本身并维护自己的表），**不会修改或删除服务器上任何其它已有数据库**。凭据/地址不同时在 `.env` 配置 `HOST_PG_URL` 或 `HOST_PG_HOST` / `HOST_PG_PORT` / `HOST_PG_USER` / `HOST_PG_PASSWORD` / `HOST_PG_DATABASE`；想强制用内置库设 `USE_HOST_PG=0`。部署后可在面板「数据库管理 → 连接设置」查看当前连接并预留自定义对接（重启生效）。

要点：
- **`.env` 同时被 Compose 用于变量替换**：`POSTGRES_USER` / `POSTGRES_PASSWORD` / `POSTGRES_DB`、`APP_PORT`、以及面板的全部环境变量（`ADMIN_*`、`CK_ENCRYPTION_KEY`、`TMDB_API_KEY`、`ALIPAY_*`、`EPAY_*` 等）；`DATABASE_URL` 由 Compose 固定拼成 `postgres://…@db:5432/…`，无需手改。
- **镜像**：首次发布后请到 GitHub 仓库的 Packages 页面把 `kuki` 包设为 Public（否则需 `docker login ghcr.io` 才能拉取；workflow 无法自动修改包可见性）；覆盖镜像地址用 `KUKI_IMAGE=...`；不拉镜像直接本地构建用 `KUKI_SKIP_PULL=1 bash scripts/docker-up.sh`；预构建镜像目前只发布 `linux/amd64`，ARM 服务器请用 `KUKI_SKIP_PULL=1` 本地构建。
- **`APP_ENV=production`**（未设置时的默认值；`.env.example` 也已改为 `production`，安全默认）时禁止 `CLOUD_DRIVER_MOCK` / `PAY_MOCK`（会启动失败），并默认开启 `COOKIE_SECURE`；正式 HTTPS 部署请把 `APP_BASE_URL` 与 `PAY_NOTIFY_BASE_URL` 改成公网地址。`CK_ENCRYPTION_KEY` 留空也可用（自动生成密钥文件，见下方「先部署、后填 key」）。
- **STRM 媒体库与 TMDB 刮削落盘**：容器内固定 `/app/strm_library`（`STRM_ROOT_DIR`）；默认使用命名卷 `kuki_strm_library`。在 `.env` 或 `docker-compose.yml` 设置 `STRM_HOST_DIR=/宿主机路径`（或 `./strm_library`）即可改为绑定挂载；Emby / Jellyfin 只需挂载同一个宿主机目录（只读即可）扫描。`.strm`、`movie.nfo` / `tvshow.nfo`、`poster.jpg` 以及按标题/年份生成的目录名都保存在该目录下；**TMDB 刮削到的标题 / 年份 / tmdbid / 简介不会写入数据库**，`strm_files` 仅保留同步索引、直链与分享/收据关联，观看记录与 IP 保存在数据库 `play_records`。宿主机目录需对容器 uid 10001 可写：`sudo chown -R 10001:10001 /你的/strm目录`。
- **数据持久化与升级**：数据库在命名卷 `kuki_pgdata`；应用数据默认在命名卷 `kuki_appdata`（可用 `DATA_HOST_DIR=/宿主机/data` 改为绑定挂载，务必妥善备份其中的 `ck_encryption_key`），`docker compose down` 不会删除；升级镜像执行 `docker compose pull && docker compose up -d`（或 `docker compose up -d --build` 本地重建），启动时会自动执行新数据库迁移。只有加 `-v` 的 `docker compose down -v` 才会清空数据。
- **迁移 / 恢复数据**：面板「数据库管理 → 备份与恢复」可一键下载整库 JSON 备份并上传恢复；命令行在容器内执行：`docker compose exec app kuki backup /app/data/backup.json` 与 `docker compose exec app kuki restore /app/data/backup.json`（也接受 `.sql`）。
- **反向代理**：面板只映射 `${APP_PORT:-3000}`，可在前面挂 Nginx / Caddy 做 HTTPS。审计与登录限流默认按 TCP 对端地址识别客户端；若面板前有可信反向代理，请在 `.env` 设置 `TRUST_PROXY_HEADERS=true`（并确保代理覆盖客户端传来的 `X-Forwarded-For`）。
- **先部署、后填 key（零 key 也能启动）**：`.env` 里 `CK_ENCRYPTION_KEY`、`ADMIN_PASSWORD`、`TMDB_API_KEY`、`SMTP_*`、`ALIPAY_*`、`EPAY_*` 全部可以先留空，直接 `docker compose up -d`：
  - `CK_ENCRYPTION_KEY` 留空时自动生成并持久化在 `kuki_appdata` 卷（`/app/data/ck_encryption_key`，重启不变，**请备份该卷**；更换密钥会导致已保存的网盘 CK 无法解密）；
  - 管理员默认用户名 `admin`；`ADMIN_PASSWORD` 留空时首次启动生成随机密码并只在启动日志打印一次：`docker compose logs app | grep 随机密码`（登录后到「个人中心」修改）；
  - 其余第三方 key 部署后再按需填进 `.env`，执行 `docker compose up -d` 重建容器即可生效（无需重新 build；`PAY_MOCK` / `CLOUD_DRIVER_MOCK` 仅 `APP_ENV=development` 可用）。

> 说明：源码构建（Rust / Trunk / PostgreSQL）仅用于开发与 CI，不是部署方式；本地开发可用 GitHub Codespaces / `.devcontainer`（见「测试与 CI」）。部署请统一使用 Docker。

## 环境变量

| 变量 | 默认值 | 说明 |
| --- | --- | --- |
| `DATABASE_URL` | 自动对接本机 PostgreSQL | PostgreSQL 连接串（如 `postgres://postgres:postgres@localhost:5432/kuki`）；**留空**时按 `PGHOST` / `PGPORT` / `PGUSER` / `PGPASSWORD` / `PGDATABASE`（默认 `127.0.0.1:5432`、`postgres`、库 `kuki`）自动拼装；目标库不存在会自动创建 |
| `HOST_PG_URL` | `postgres://postgres:postgres@host.docker.internal:5432/kuki` | 仅 Compose 宿主机库模式：宿主机 PostgreSQL 连接串（容器内视角）；一键脚本探测到本机 5432 时自动启用 `docker-compose.hostdb.yml` |
| `USE_HOST_PG` | `auto` | 仅一键脚本：`auto` 自动探测本机 5432；`0` 强制使用内置 postgres 容器；`1` 强制使用宿主机库 |
| `PORT` | `3000` | 监听端口 |
| `APP_ENV` | `development` | `production` 时默认关闭令牌回显并开启 Secure Cookie |
| `ADMIN_USERNAME` / `ADMIN_PASSWORD` | `admin` / 空 | 首次启动创建管理员；对同名已有用户只有在系统中没有任何 `admin` 角色账号时才补授权（防止他人注册同名账号后重启提权），且不覆盖已有密码；`ADMIN_PASSWORD` 留空时自动生成 16 位随机密码并打印在启动日志（登录后请立即修改） |
| `ADMIN_EMAIL` | `admin@example.com` | 初始管理员邮箱 |
| `FRONTEND_DIST` | `frontend/dist` | 前端构建产物目录（相对运行目录） |
| `EXPOSE_RESET_TOKEN` | 开发模式 `true` | 忘记密码接口是否在响应中返回 `reset_token`（仅限开发调试；生产务必关闭） |
| `COOKIE_SECURE` | 生产模式 `true` | 会话 Cookie 是否带 `Secure`（HTTPS 部署时开启） |
| `CK_ENCRYPTION_KEY` | 空（自动生成密钥文件） | 加密网盘 CK 的密钥材料（经 SHA-256 派生 AES-256 密钥）。留空时首次启动自动生成 32 字节随机密钥并写入 `DATA_DIR/ck_encryption_key`（权限 0600，重启复用）；也可直接填写任意高强度随机字符串自行管理。一旦加密过 CK 不要更换密钥 |
| `DATA_DIR` | `./data` | 本地运行数据目录（自动生成的 CK 加密密钥等；Docker Compose 下固定 `/app/data`，默认挂载 `appdata` 卷，可用 `DATA_HOST_DIR` 改为宿主机绑定挂载） |
| `DATA_HOST_DIR` | 命名卷 `appdata` | 仅 Docker Compose：宿主机数据目录（如 `/volume1/docker/kuki/data`）；留空使用命名卷，请确保 uid 10001 可写 |
| `STRM_HOST_DIR` | 命名卷 `strm_library` | 仅 Docker Compose：宿主机 STRM 媒体库目录（如 `/volume1/media/strm` 或 `./strm_library`）；`.strm` / `.nfo` / `poster.jpg` 都写入这里，留空使用命名卷 |
| `CK_ENCRYPTION_KEY_FILE` | 空 | 可选：自定义 CK 加密密钥文件路径（默认 `DATA_DIR/ck_encryption_key`） |
| `TMDB_API_KEY` | 空 | TMDB API Key（v3 key 或 v4 Read Access Token）；配置后管理员才能使用 TMDB 刮削 |
| `CLOUD_DRIVER_MOCK` | `false` | 仅开发/测试：网盘挂载浏览返回内置演示目录树；`APP_ENV=production` 时启用会启动失败 |
| `STRM_ROOT_DIR` | `./strm_library` | 本地 STRM 媒体库根目录（Docker Compose 固定 `/app/strm_library`）；每个同步任务在自己的子目录下生成 `.strm` / `.nfo` / `poster.jpg`，TMDB 刮削元数据只落盘不入库；用户播放记录与 IP 写入数据库 `play_records` |
| `LOGIN_RATE_LIMIT_MAX` | `5` | 同一 IP 在窗口内允许的失败登录次数上限（1-100），超过返回 429 |
| `LOGIN_RATE_LIMIT_WINDOW_SECS` | `600` | 登录限流统计窗口（秒，10-86400） |
| `TRUST_PROXY_HEADERS` | 开发/测试 `true`，生产 `false` | 是否采信 `X-Forwarded-For` 第一段作为客户端 IP（审计/限流）；默认使用 TCP 对端地址。仅当面板位于可信反向代理之后才在生产开启 |
| `SMTP_HOST` / `SMTP_USERNAME` / `SMTP_PASSWORD` | 空 | 三项齐全才启用真实邮件找回密码；未配置走开发回退 |
| `SMTP_PORT` | `465` | SMTP 端口（465 默认隐式 TLS，其他端口默认 STARTTLS） |
| `SMTP_TLS` | 按端口自动 | `tls`（隐式 TLS）/ `starttls` / `none`（明文，仅本地测试） |
| `SMTP_FROM` | 同 `SMTP_USERNAME` | 发件人（支持 `名称 <邮箱>` 格式） |
| `APP_BASE_URL` | `http://localhost:3000` | 重置密码邮件正文里显示的面板地址 |

## API 一览

所有写请求（POST / PUT / PATCH / DELETE）必须携带 `x-requested-with: kuki`。认证通过会话 Cookie `kuki_session`。

| 方法 | 路径 | 权限 | 说明 |
| --- | --- | --- | --- |
| GET | `/api/health` | 公开 | 健康检查 |
| POST | `/api/auth/register` | 公开 | 注册并自动登录（分配 `user` 角色） |
| POST | `/api/auth/login` | 公开 | 登录（`identifier` 可为用户名或邮箱） |
| POST | `/api/auth/logout` | 公开 | 登出 |
| GET | `/api/auth/me` | 登录 | 当前用户与权限码 |
| POST | `/api/auth/change-password` | 登录 | 修改自己的密码 |
| POST | `/api/auth/forgot-password` | 公开 | 生成重置令牌（防枚举：邮箱不存在也返回成功） |
| POST | `/api/auth/reset-password` | 公开 | 使用令牌重置密码（一次性，30 分钟过期） |
| GET | `/api/users?q=` | `user:read` | 用户列表 / 搜索（最多 500 条） |
| POST | `/api/users` | `user:write` | 创建用户（可同时指定 `role_ids`） |
| GET | `/api/users/{id}` | `user:read` | 用户详情 |
| PATCH | `/api/users/{id}` | `user:write` | 修改用户名 / 邮箱 / 密码 / 状态 |
| DELETE | `/api/users/{id}` | `user:write` | 删除用户（不能删除自己） |
| PUT | `/api/users/{id}/roles` | `user:write` | 设置用户角色（不能修改自己的角色） |
| GET | `/api/roles` | `user:read` 或 `role:manage` | 角色列表（含权限码） |
| POST | `/api/roles` | `role:manage` | 创建角色 |
| PUT | `/api/roles/{id}` | `role:manage` | 更新角色描述与权限（内置角色不可重命名，`admin` 权限锁定） |
| DELETE | `/api/roles/{id}` | `role:manage` | 删除自定义角色 |
| GET | `/api/permissions` | `role:manage` | 全部权限码 |
| GET | `/api/audit?page=&limit=` | `audit:read` | 审计日志（分页） |
| GET | `/api/me/cloud` | 登录 | 我绑定的网盘 CK 列表（仅脱敏预览） |
| PUT | `/api/me/cloud/{provider}` | 登录 | 绑定/覆盖 115 或 123 的 CK（`{"cookie":"..."}`），加密存储 |
| DELETE | `/api/me/cloud/{provider}` | 登录 | 解绑该网盘 CK |
| GET | `/api/media?include_secret=` | `media:read` | 影视资源列表；`include_secret=true` 仅对 `media:manage` 返回链接/提取码 |
| POST | `/api/media` | `media:manage` | 发布资源 |
| PUT | `/api/media/{id}` | `media:manage` | 编辑资源 |
| DELETE | `/api/media/{id}` | `media:manage` | 删除资源 |
| POST | `/api/media/{id}/fetch` | `media:read` + 已绑定对应 CK | 获取分享链接与提取码（写入审计日志） |
| POST | `/api/media/{id}/receive` | `media:read` + 已绑定对应 CK | 接收资源到自己账号（receipt=received），返回链接与提取码 |
| POST | `/api/media/{id}/watched` | `media:read` | 标记已看完（receipt=watched） |
| POST | `/api/media/{id}/cleanup` | `media:read` | 看完后清理：仅清理当前用户自己的副本（receipt=cleaned），不影响管理员资源或其他用户 |
| GET | `/api/tmdb/search?query=&media_type=movie\|tv` | `media:manage` | TMDB 刮削搜索（未配置 TMDB_API_KEY 返回 503） |
| GET | `/api/mounts` | `cloud:mount` | 挂载列表 |
| POST | `/api/mounts` | `cloud:mount` | 新建挂载（`name` / `provider` / `remote_root` / `mount_path`） |
| PUT | `/api/mounts/{id}` | `cloud:mount` | 编辑 / 停用 / 启用挂载 |
| DELETE | `/api/mounts/{id}` | `cloud:mount` | 删除挂载记录（不删除网盘文件） |
| GET | `/api/mounts/{id}/ls?dir=` | `cloud:mount` + 已绑定对应 CK | 只读浏览挂载目录（未配置演示模式时访问真实网盘） |
| POST | `/api/media/{id}/transfer` | `media:read` + 已绑定对应 CK | 转存资源到本人网盘（真实驱动或 mock）并记录远端文件 |
| POST | `/api/media/{id}/play` | `media:read` + 已转存未清理 | 获取本人网盘副本的临时播放/下载直链 |
| GET | `/api/strm/jobs` | `strm:manage` | STRM 同步任务列表（含上次运行状态与已生成文件数） |
| POST | `/api/strm/jobs` | `strm:manage` | 新建 STRM 同步任务（挂载 + 本地目录 + 定时 / 实时监测 / TMDB 刮削） |
| PUT | `/api/strm/jobs/{id}` | `strm:manage` | 编辑 STRM 同步任务 |
| DELETE | `/api/strm/jobs/{id}` | `strm:manage` | 删除任务并清理其生成的本地 `.strm`（不删除网盘文件） |
| POST | `/api/strm/jobs/{id}/run` | `strm:manage` | 立即运行一次同步（扫描 → 刮削 → 生成/核对 → 删旧），返回运行摘要 |
| GET | `/api/strm/settings` | `strm:manage` | 读取全局刮削模板 / 语言 / nfo 与海报开关 |
| PUT | `/api/strm/settings` | `strm:manage` | 更新刮削模板设置（只传需修改字段，逐项校验） |
| GET | `/api/strm/rules` | `strm:manage` | 刮削规则列表（按优先级排序，含绑定任务名） |
| POST | `/api/strm/rules` | `strm:manage` | 新建刮削规则（ignore / rename / map_tmdb / set_type） |
| PUT | `/api/strm/rules/{id}` | `strm:manage` | 更新刮削规则（全量字段） |
| DELETE | `/api/strm/rules/{id}` | `strm:manage` | 删除刮削规则 |
| GET | `/api/db/overview` | `db:manage` | PostgreSQL 概览（版本 / 库名 / 容量 / 连接数 / 表数量 / 当前会话 PID） |
| GET | `/api/db/tables` | `db:manage` | 当前数据库全部表（schema / 表名 / 行数估算 / 占用空间） |
| GET | `/api/db/tables/{schema}/{table}/structure` | `db:manage` | 表结构（字段、类型、可空、默认值、主键、索引） |
| GET | `/api/db/tables/{schema}/{table}/rows?page=&limit=&sort=&order=&q=` | `db:manage` | 分页浏览表数据（limit ≤ 100，排序列白名单，`q` 任意列模糊搜索） |
| GET | `/api/db/tables/{schema}/{table}/export?max_rows=` | `db:manage` | 导出表数据为 JSON 附件（最多 20000 行） |
| GET | `/api/db/sessions` | `db:manage` | 数据库会话列表（`pg_stat_activity`，标记面板自身连接池会话） |
| POST | `/api/db/sessions/{pid}/terminate` | `db:manage` | 终止指定会话（拒绝终止面板自身连接池中的会话，返回 400） |
| POST | `/api/db/maintenance` | `db:manage` | 维护：`analyze_all` / `analyze_table` / `vacuum_analyze_table` |
| POST | `/api/db/query` | `db:manage` | 执行单条 SQL（默认只读，最多 500 行、超时 8 秒；`allow_write=true` 时在事务内执行写操作 / DDL，超时 15 秒） |
| GET | `/api/db/backup` | `db:manage` | 导出整库 JSON 备份（附件下载，所有用户表按外键依赖排序） |
| POST | `/api/db/restore` | `db:manage` | 从 JSON 备份或 SQL 文件恢复数据（`{content, format}`，上限 64 MB；审计 `db.restore` / `db.restore_failed`） |
| GET | `/api/play/strm` | `media:read` | 当前用户的 STRM 播放地址列表（含个人播放密钥与资源匹配状态） |
| POST | `/api/play/key/rotate` | 已登录 | 重置个人 STRM 播放密钥（旧地址立即失效；不改动 `.strm` 文件） |
| GET | `/api/play/records?limit=` | 已登录 | 播放记录（普通用户仅本人；`player:manage` 管理员可见全部） |
| GET | `/api/play/u/{play_key}/strm/{strm_file_id}` | 公开（凭播放密钥） | STRM 免登录播放：自动匹配资源、用用户网盘 CK 复用/自动转存后 302 跳转直链并写入播放记录 |
| POST | `/api/play/strm/{strm_file_id}/watched` | `media:read` | 标记已看完（只更新当前用户自己的网盘副本收据） |
| POST | `/api/play/strm/{strm_file_id}/cleanup` | `media:read` | 看完清理：只删除当前用户自己网盘里的副本（管理员源文件保持不动），审计 `play.strm_cleanup` |
| POST | `/api/strm/jobs/{id}/prewarm` | `strm:manage` | 手动预热该任务下 STRM 记录的分享链接（已就绪的不重复创建），审计 `strm.prewarm_share` |

错误响应统一为 `{ "error": "说明" }`，状态码含义：400 参数/业务错误、401 未登录、403 无权限/CSRF 头缺失/账号禁用、404 不存在、409 唯一约束冲突、500 内部错误。

## 测试、开发与 CI

> 部署请统一使用 Docker（见「快速开始」）；本节仅为开发 / CI 说明。本地开发（可选）可用 GitHub Codespaces / devcontainer：在仓库页 **Code → Codespaces → Create codespace on main**，容器会自动安装 Rust、Trunk、PostgreSQL 并生成 `.env`，然后在终端执行 `cd frontend && trunk build`、`cd ../backend && cargo run`（默认管理员 `admin` / `Admin@12345`，端口 3000 自动转发）。

- **单元测试**：`cd backend && cargo test`（密码哈希、密码/用户名/邮箱策略、Cookie 解析、旧加密前缀解密兼容等）
- **冒烟测试**：`cd backend && cargo build && bash ../scripts/smoke.sh`，需要可用的 PostgreSQL 与下列环境变量（CI 已配置）：
  `DATABASE_URL`、`ADMIN_USERNAME=admin`、`ADMIN_PASSWORD=Admin@12345`、`EXPOSE_RESET_TOKEN=true`
- **CI 三个任务**（`.github/workflows/ci.yml`）：
  1. `backend`：带 PostgreSQL 服务容器 → `cargo build` → `cargo test` → 冒烟脚本（覆盖认证、RBAC、用户/角色 CRUD、密码重置、审计日志、CSRF、自锁保护等 40+ 断言）
  2. `frontend`：安装 trunk → `trunk build --release` 并上传 `frontend/dist`
  3. `docker`：校验 `docker-compose.yml` 并构建镜像；`main` 分支推送时自动发布 `ghcr.io/<owner>/kuki:latest` 与 `:<sha>` 到 GHCR（供 `scripts/docker-up.sh` 直接拉取；PR 只构建校验不推送）

每次成功构建后可在 Actions 的 Artifacts 中下载 `kuki-frontend-dist`（含 `index.html`、`*.wasm`、`*.js`、`styles-*.css`）以及后端 / 前端 `Cargo.lock` 供排查或自定义镜像构建；常规部署请直接使用预构建 Docker 镜像。

## 安全说明与后续可改进项

- 当前会话 Cookie 设置了 `HttpOnly`、`SameSite=Strict`，写请求校验 `x-requested-with` 头；生产环境请置于 HTTPS 后并设置 `COOKIE_SECURE=true` 与 `APP_ENV=production`
- 登录接口已按 IP 限流（`LOGIN_RATE_LIMIT_MAX` / `LOGIN_RATE_LIMIT_WINDOW_SECS`，超限返回 429）；公网部署仍建议叠加反向代理限流
- 忘记密码目前把令牌写入日志；接入真实邮件服务后即可去掉 `EXPOSE_RESET_TOKEN`
- 审计日志与登录限流默认使用 TCP 对端地址；仅当 `TRUST_PROXY_HEADERS=true`（开发/测试默认启用，生产默认关闭）时才采信 `x-forwarded-for`，且由服务端中间件写入内部头，客户端伪造的同名头会被覆盖
- 性能与稳定性：外部 HTTP 请求复用共享连接池（`backend/src/http.rs`，避免每次请求重建 TLS/连接池）；后台每小时清理过期会话与过期/已用重置令牌；STRM 调度跳过仍在运行的任务并使用 RAII 锁守卫（任务 panic 也不会永久卡死）；登录/忘记密码限流、管理员角色查询与过期清理均有索引（迁移 0019）
- 前端尚未做路由持久化（刷新后回到默认页），可按需接入 `leptos_router`

## 网盘 CK 绑定与影视资源

- 普通用户（`user` 角色）默认可访问「影视资源」页并绑定自己的网盘 CK；管理员通过「资源管理」发布资源（标题、分类、网盘类型、分享链接、提取码、海报、简介）。
- **CK 绑定**：用户在「网盘账号」页粘贴 115 或 123 网盘的浏览器 Cookie：115 需包含 `UID` 与 `CID`/`SEID`；123 需包含登录令牌字段（`sso-token`，或旧版 `authorToken` / `accessToken`）。后端仅做格式校验，不访问第三方接口。
- **加密存储**：CK 使用 AES-256-GCM（随机 nonce）加密后入库，密钥由 `CK_ENCRYPTION_KEY` 经 SHA-256 派生；接口与页面只返回脱敏预览（前 6 位 + `****` + 后 4 位），绝不回显完整 CK。
- **获取资源**：`POST /api/media/{id}/fetch` 要求当前用户已绑定与资源相同网盘的 CK，否则返回 400「请先绑定…」；成功后返回分享链接与提取码并写入审计日志（`media.fetch`）。资源列表对普通用户隐藏链接与提取码（`?include_secret=true` 仅对 `media:manage` 生效）。
- **权限**：新增 `media:read`（浏览/获取资源，默认授予 `user` 与 `admin`）与 `media:manage`（发布/编辑/删除资源，仅 `admin`）。
- **边界与合规**：本功能只负责「资源目录 + CK 安全托管 + 取用鉴权」，不内置任何绕过网盘官方接口的抓取/转存逻辑；请确保发布的资源拥有合法授权，并遵守 115 / 123 网盘的服务条款。如需接入官方开放平台（如 115 开放平台、123 开放平台）实现自动转存/直链，可在 `backend/src/cloud.rs` 中基于已加密保存的 CK 扩展适配器。

## TMDB 刮削与「接收 → 看完 → 清理」

- **TMDB 刮削（仅管理员）**：配置 `TMDB_API_KEY` 后，拥有 `media:manage` 权限的管理员可在「资源管理 → 发布/编辑资源」中搜索 TMDB（电影 / 剧集），点击「填入」自动填充标题、分类、简介与海报链接。后端接口 `GET /api/tmdb/search?query=&media_type=movie|tv` 仅管理员可调用（普通用户返回 403）；未配置 `TMDB_API_KEY` 时返回 503。支持 v3 API Key 或 v4 Read Access Token（以 `eyJ` 开头的 JWT 自动走 `Authorization: Bearer`）。
- **接收 → 看完 → 清理**：用户接收资源后记录在 `user_media_receipts`（`received` → `watched` → `cleaned`）：
  - `POST /api/media/{id}/receive`：需已绑定对应网盘 CK；记录「已接收」并返回分享链接与提取码。
  - `POST /api/media/{id}/watched`：标记自己已看完（仅更新自己的接收记录）。
  - `POST /api/media/{id}/cleanup`：仅允许在「已看完」后执行；**只清理当前用户自己的接收副本**（SQL 限定 `WHERE user_id = 当前用户`），不会删除管理员的资源、分享链接或网盘内容，也不影响其他用户；接口返回 `scope: "user_receipt_only"` 并写入审计日志 `media.cleanup`。
  - 清理后如想再看，可重新「接收资源」（状态回到 `received`）。

## 管理员网盘挂载

- **挂载模型**：管理员通过 `POST /api/mounts` 把自己 115 / 123 网盘中的某个目录（`remote_root`，根目录为 `0`）映射成面板里的只读挂载（`mount_path`，如 `/115-电影`），可编辑、停用/启用、删除。**删除挂载只移除本地挂载记录，不会删除网盘里的任何文件**（响应 `remote_untouched: true`）。
- **浏览目录**：`GET /api/mounts/{id}/ls?dir=<远端目录ID>` 使用当前管理员本人绑定的对应网盘 CK（AES-256-GCM 解密后仅在内存中使用）调用网盘驱动列出目录内容，返回 `entries[]`（id / name / is_dir / size / modified）与 `read_only: true`；未绑定 CK、挂载停用或不存在分别返回 400 / 400 / 404。
- **权限**：新增 `cloud:mount`（仅 `admin` 角色默认拥有）；前端侧边栏出现「网盘挂载」页，可新建/编辑/停用/删除挂载并逐级进入目录、查看文件名/大小/修改时间。
- **驱动实现**（`backend/src/cloud_driver.rs`）：
  - 115：`webapi.115.com/files` 文件列表接口；123：`www.123pan.com/api/file/list/new` 接口。两者均为网页端接口而非官方开放平台，字段可能随官方改版变化，代码集中在 `list_115` / `list_123` 两个函数内便于单点调整。
  - 开发 / 测试：设置 `CLOUD_DRIVER_MOCK=true` 后返回内置演示目录树（电影 / 剧集示例文件），不访问真实网盘；**生产环境（`APP_ENV=production`）禁止启用该开关**，否则启动失败。
- 如需把远端挂载目录真正"映射为本地文件系统"或做 WebDAV / 直链播放，可在该驱动层之上接入 FUSE 或官方开放平台；当前实现定位为后端只读目录浏览器 + 挂载管理。

## 本地 STRM 媒体库（定时 / 实时监测 + TMDB 刮削）

- **核心模型**：一个「STRM 同步任务」= 一个网盘挂载（`mount_id`）+ 一个本地相对目录（`local_dir`，相对 `STRM_ROOT_DIR`）。后端递归扫描挂载目录（最多 6 层 / 300 个目录 / 3000 个视频文件），为每个视频生成指向本人网盘直链的 `.strm` 文件，Emby / Jellyfin / Kodi 等媒体服务器扫描本地目录即可播放。
- **全局定时**：每个任务可选 `manual`（仅手动）/ `daily`（每天）/ `weekly`（每周，`schedule_weekday` 1-7，1=周一）/ `monthly`（每月，`schedule_day` 1-28），并设置固定时间 `schedule_hour`（0-23）/ `schedule_minute`（0-59）。调度按服务器本地时区计算（容器默认 UTC，可设 `TZ=Asia/Shanghai`）。
- **实时监测网盘文件夹**：勾选「实时监测」并设置 `realtime_interval_secs`（60-86400 秒，默认 300，建议 300 以上）。后台每 20 秒 tick 一次（仅查本地库），到期即**增量扫描**网盘目录：新文件 → 规则 → TMDB 刮削 → 写入本地并生成 `.strm`；未变化的文件复用旧直链不重复请求网盘；网盘中删除 / 移走的文件 → 对应旧 `.strm` 与空目录随之删除，本地目录始终跟随网盘目录变化。
- **TMDB 刮削**：开启 `scrape_tmdb` 且配置了 `TMDB_API_KEY` 时，按文件名解析标题（支持 `S01E02` 季集、年份与 40+ 常见清晰度 / 编码标记，自动剥离）调用 TMDB 搜索并生成：
  - 电影：`标题 (年份)/标题 (年份).strm` + `movie.nfo` + `poster.jpg`
  - 剧集：`标题 (年份)/Season NN/标题 - SNNENN.strm` + `tvshow.nfo` + `poster.jpg`
  - 未识别或关闭刮削：`_未识别/<原文件名>.strm`；同名冲突追加 ` [2]`、` [3]`…
- **以新为准、删除旧 strm**：每次同步先写入最新的 `.strm`（内容为该视频的直链 URL），再按 `strm_files` 清单并扫描本地目录兜底，删除所有不在本次扫描结果中的旧 `.strm` 与空目录。同一任务并发触发会被拒绝（409）。若某文件本次直链换取临时失败但此前成功过，则沿用旧 `.strm`，避免抖动误删。
- **只碰本地**：任务的所有操作只影响 `STRM_ROOT_DIR` 下的本地文件，**绝不会删除网盘中的任何文件**（删除任务返回 `remote_untouched: true` 并清理该任务生成的本地 `.strm`）。
- **权限与页面**：权限码 `strm:manage`（仅 `admin` 默认拥有）；前端侧边栏「STRM 同步」页可新建 / 编辑 / 删除 / 立即运行任务，并显示上次运行状态与已生成文件数。
- **目录与容器**：`STRM_ROOT_DIR` 默认 `./strm_library`；Docker 部署建议 `-v /宿主机媒体库路径:/app/strm_library`。
- **刮削规则（`strm_scrape_rules`）**：管理员在「STRM 同步 → 刮削规则」按文件名（不区分大小写）配置规则：匹配方式 `contains`（包含）/ `prefix`（前缀）/ `suffix`（后缀）/ `equals`（完全相等）；优先级 0-10000（数字越小越先匹配，同一文件可叠加多条）；作用范围可选「全部任务（全局）」或绑定某个同步任务。动作：
  - `ignore`：跳过该文件不生成 `.strm`（运行摘要 `skipped` 计数）；
  - `rename`：用规则的标题 / 年份 / 季 / 集覆盖文件名解析结果（同时作为 TMDB 搜索词；规则提供了标题/年份时优先于 TMDB 返回结果）；
  - `map_tmdb`：强制使用指定的 `tmdb_id` + `media_type`（movie / tv），真实环境调用 `/3/{type}/{id}` 取详情，失败回退搜索；
  - `set_type`：强制按电影或剧集刮削（影响 TMDB 搜索类型与命名模板）。
- **命名与模板设置（`strm_scrape_settings`，单行全局表）**：电影 / 剧集目录模板、季目录模板、电影 / 剧集文件名模板、未识别目录，以及刮削语言（zh-CN / zh-TW / en-US / ja-JP）、是否写 `movie.nfo` / `tvshow.nfo`、是否下载 `poster.jpg`。变量：`{title}` `{year}` `{season}`（两位）`{episode}`（两位）`{tmdb_id}` `{original}`；年份为空时空括号自动折叠；目录模板可用 `/` 分多级，文件名模板禁止 `/`；全部经路径安全清理（禁止 `..`、绝对路径与 `: * ? " < > |`）。
- **演示模式刮削**：`CLOUD_DRIVER_MOCK=true`（仅非生产）且任务开启刮削时，不请求 TMDB 而生成确定性演示刮削结果（标题取规则/解析结果、年份缺省 `2024`、`tmdb_id` 由标题哈希或规则指定），供 CI 冒烟覆盖「规则 + 模板 + nfo」全流程。
- **节流与增量（避免 115 / 123 频控）**：
  - 实时监测每次到期只做增量比对：用文件 id / 名称 / 大小 / 直链标识（pickcode）与上次 `strm_files` 记录对比，**未变化的文件直接复用旧直链、不重复 TMDB 刮削**（运行摘要 `unchanged` 计数；本地 `.strm` 若被误删会用旧直链静默补回，不再请求网盘）。
  - 定时到点与手动「立即运行」才做全量刷新直链（定时按天/周/月，频率天然很低）。
  - 所有网盘网络请求（列目录 + 取直链）经进程级节流，任意两次请求间隔至少 **500ms**（跨任务串行），突发不超过约 2 次/秒。
  - 实时监测最小间隔 60 秒（建议 ≥ 300 秒，默认 300 秒）；连续失败（`strm_jobs.fail_count`）自动退避：额外等待 60s、120s、240s… 上限 3600s，成功一次即清零，被风控时不会越试越糟。
  - 调度 tick（每 20 秒）只查本地数据库，不发任何网盘请求；单个任务互斥执行，避免叠加轮询。
  - 仍需注意：扫描范围上限为 6 层目录 / 300 个目录 / 3000 个视频，目录和文件越多单次轮询请求越多，此时应把间隔调大（如 900~3600 秒），或只挂载需要的子目录。

## 登录限流 / 邮件找回密码 / 转存与直链播放

- **登录限流**：`backend/src/routes/auth.rs` 的 `check_login_rate_limit` 统计同一来源 IP 在窗口内的 `auth.login_failed` 审计记录，达到 `LOGIN_RATE_LIMIT_MAX`（默认 5）后返回 **429**「登录失败次数过多，请 N 分钟后再试」，窗口由 `LOGIN_RATE_LIMIT_WINDOW_SECS`（默认 600 秒）控制。来源 IP 默认取 TCP 对端地址（`ConnectInfo`）；仅在 `TRUST_PROXY_HEADERS=true`（开发/测试默认启用，生产默认关闭）时采信 `x-forwarded-for` 第一段。复用审计表、无需额外存储；位于反向代理后请在 `.env` 开启 `TRUST_PROXY_HEADERS=true` 并确保代理覆盖 `x-forwarded-for`。
- **真实邮件找回密码**：配置 `SMTP_HOST` / `SMTP_USERNAME` / `SMTP_PASSWORD`（可选 `SMTP_PORT` 默认 465、`SMTP_TLS=tls|starttls|none`、`SMTP_FROM`、`APP_BASE_URL`）后，`POST /api/auth/forgot-password` 通过 `lettre`（Tokio + Rustls）发送包含 30 分钟一次性重置令牌的邮件，响应不再回显令牌；发送失败只记录服务端日志并作废该令牌，响应与邮箱不存在时完全一致（防枚举），申请本身按 IP 复用登录限流配置限流。未配置 SMTP 时保持开发回退：令牌写入日志，开发模式默认随响应返回（`EXPOSE_RESET_TOKEN=true`）。`POST /api/auth/reset-password` 在事务内原子消费令牌并校验账号仍为启用状态（并发提交同一令牌只有一个成功，被禁用账号无法重置）。
- **转存到本人网盘**：`POST /api/media/{id}/transfer` 使用当前用户自己的 CK（解密后仅在内存中使用）调用 `cloud_transfer.rs::transfer_share`，把分享链接转存到用户本人网盘，并在 `user_media_receipts` 记录 `remote_file_id`（115 为新文件 fid；123 为新 FileId）、`remote_name`、`remote_pickcode`（115 取直链用的 pickcode）、`transferred_at`，状态置为 `received`；响应包含 `remote_file_id / remote_name / remote_pickcode`。
- **直链播放**：`POST /api/media/{id}/play` 要求已转存（receipt 有 `remote_file_id` 且未清理），调用 `play_url` 换取临时播放/下载直链并返回 `{ url, provider, expires_hint, mock }`；过期或接口字段变化时返回 502 明确错误。前端「影视资源」卡片在转存后显示「播放」按钮。
- **看完清理会删用户自己的网盘副本**：`POST /api/media/{id}/cleanup` 在标记已看完后，若该用户曾转存（`remote_file_id` 非空），先调用 `delete_file` 删除**用户本人网盘**中的副本（只用当前用户 CK；未绑 CK 会提示先绑定），再更新本人 receipt 为 `cleaned`；绝不会删除管理员资源、管理员网盘或其他用户数据，响应包含 `remote_deleted`。
- **驱动与演示模式**：`CLOUD_DRIVER_MOCK=true`（仅非生产）下，转存/直链/删除使用确定性 mock 实现（`mock-<provider>-<hash>`、`mock-pc-<provider>-<hash>`、`https://mock.cdn.local/.../play.m3u8`），供 CI 冒烟测试覆盖完整流程。

## 真实驱动对照的开源实现与「官方开放平台」说明

`backend/src/cloud_transfer.rs` 的真实 115 / 123 接口已按目前公开、在维护的开源实现校准（2026 年当前生效版本；均为网页端非官方接口，官方改版时需要同步调整）：

| 能力 | 115（`cloud_transfer.rs`） | 123（`cloud_transfer.rs`） |
| --- | --- | --- |
| 分享快照 / 列表 | `GET https://115cdn.com/webapi/share/snap`（失败回退 `webapi.115.com/share/snap`），带 `Referer: https://115cdn.com/s/{code}?password={pwd}&` | `GET https://yun.123pan.com/b/api/share/get`（`shareKey` / `SharePwd`） |
| 转存 | `POST https://webapi.115.com/share/receive`（form：`share_code / receive_code / file_id / cid`，`cid` 为本人根目录下「面板转存」目录） | `POST https://yun.123pan.com/api/restful/goapi/v1/file/copy/save`（`fileList[]` 批量 + `shareKey` + `sharePwd`），轮询 `copy/save/get?taskID=` 至 `status=2 && errorCode=0` |
| 新文件解析 | 115 不回传新 ID：转存后轮询目标目录，按 sha1 / 文件名差集找到新文件，取 `fid` 与 `pc`（pickcode） | 123 不回传新 ID：对根目录 `b/api/file/list/new` 做前后差集找到新 FileId |
| 直链 | `POST https://proapi.115.com/app/chrome/downurl?t=<秒>`，form `data=m115_encrypt({"pickcode":...})`（新增 `backend/src/crypto_m115.rs` 实现 m115 的 XOR + RSA 分段变换），响应 `data` 同 key 解密取 `url.url` | `POST https://yun.123pan.com/b/api/file/download_info`，`DownloadUrl` 的 `params` 为 base64 编码的真实直链 |
| 删除本人副本 | `POST https://webapi.115.com/rb/delete`，form `fid[0]=<fid>` | `POST https://yun.123pan.com/b/api/file/trash`，body `fileTrashInfoList:[文件对象]`（从根目录列表取） |
| 鉴权 | 用户 CK（`UID`/`CID`/`SEID`） | 从 CK 中取 `sso-token`（实测有效；兼容 `authorToken` / `accessToken`）作为 `Authorization: Bearer`，并在每个请求附加 `signPath(path,"web","3")` 签名 query（CRC32，已用单元测试与真实接口双重验证） |

参考来源：AList（`AlistGo/alist`：`drivers/115`、`drivers/115_share`、`drivers/123`、`drivers/123_share`）、OpenList（`OpenListTeam/OpenList` 同名驱动）、115driver（`SheltonZhu/115driver`，含 m115 加密与 `downurl` 协议）、elevengo（`deadblue/elevengo`，含 share/receive 表单字段与 m115 实现）、PowerList（`power721/PowerList`：115/123 分享转存 `share/receive`、`goapi/v1/file/copy/save` 真实抓包实现）。

关于**官方开放平台**：

- 115 开放平台（open.115.com）与 123 云盘开放平台（open.123pan.com）是正式授权渠道，但都需要申请应用（client_id / client_secret）并走 OAuth 授权换取 access_token，且 **115 开放平台没有「接收他人分享」的接口**（AList/PowerList 均如此说明），所以「管理员发资源 → 用户凭 CK 转存」这一流程只能走上面的网页端接口；
- 开源项目里 `115_open` / `123_open` 走的是开放平台接口，可稳定下载本人网盘文件、按 MD5 秒传，适合后续在用户提供开放平台凭据后作为可选的第二种驱动接入；
- **真实账号实测记录（本机 Chrome 159 登录态 + 真实分享链接，逐项打过真实接口）**：
  - **115**：登录 Cookie（`UID`/`CID`/`SEID`/`KID`）经 `passportapi.115.com/.../check/sso` 校验通过；`webapi.115.com/files` 列目录、`files/add` 创建「面板转存」目录、`115cdn.com/webapi/share/snap` 分享快照（带 `Referer`）、`share/receive` 转存（`state:true`，随后轮询目标目录按 sha1 找到新文件并取到 `fid` 与 `pc`）、`proapi.115.com/app/chrome/downurl`（m115 加密请求 + 密文解密出 `file_name/file_size/pick_code/sha1/url`，`url.url` 为 `cdnfhnfile.115cdn.net` 直链，多块 RSA 也正常）、`webapi.115.com/rb/delete`（`fid[0]=`）删除本人副本并确认消失——全部成功；`115Browser/27.0.5.7` 与 Chrome UA 均可。
  - **123**：`signPath(path,"web","3")` 签名 + `Authorization: Bearer <sso-token>`（`user.123pan.cn` Cookie 的 JWT）通过真实接口校验（无签名/令牌返回 `code=20101 未登录`）；`b/api/share/get` 解析自己带密码的分享（`0gmEvd-mvrEd`/`VOBO`）与他人自定义域名分享（`cHCOTd-UXDX`）均 `code=0 ok`；`goapi/v1/file/copy/save` 转存返回 taskID，轮询 `copy/save/get?taskID=` 至 `status=2 errorCode=0`，根目录前后差集找到新 FileId；`b/api/file/download_info` 返回 `DownloadUrl`（`params` base64 解包为真实 CDN 直链）；`b/api/file/trash`（`fileTrashInfoList:[文件对象]`）清理成功并确认消失。
  - 说明：115/123 的按钮「播放」针对的是文件；若分享本身是文件夹，转存后拿到的是文件夹（115 同理会拿到可按名称转存的目录），对文件夹取直链会被平台拒绝（如 123 返回 `400 请输入Etag`），属预期行为。接口字段变化时，按上表定位到 `cloud_transfer.rs` 对应单点函数修改即可。

## 支付与会员（余额充值 / VIP / 支付宝当面付 / 易支付）

- **数据模型**（迁移 `0010_payments.sql`）：`vip_packages`（VIP 套餐：名称 / 天数 / 价格分 / 描述 / 启用 / 排序，默认月卡 15 元 30 天、季卡 40 元 90 天、年卡 128 元 365 天）、`topup_packages`（充值档位：名称 / 金额分 / 赠送分，默认 10/30/50/100 元含赠送）、`pay_orders`（订单：`order_no` 唯一、用户、类型 `vip`/`topup`、套餐快照、金额分、渠道、状态 `pending/paid/closed`、渠道交易号、15 分钟有效期、支付时间）、`balance_ledger`（余额流水：变动分、变动后余额、原因、订单号）；`users` 新增 `balance_cents`（余额分，带非负约束）与 `vip_expires_at`（VIP 到期时间）。
- **流程**：用户端「会员与充值」页（`PayPage`）选择套餐与支付渠道下单；VIP 用余额支付时即时扣款 + 延期（事务内完成，`balance_cents >= 金额` 条件更新防超扣）；充值/其他渠道生成 `pending` 订单，支付成功后按 **幂等结算**（`status = 'pending'` 行锁事务内只结算一次）发放权益：VIP 按 `GREATEST(原到期时间, now()) + N 天` 顺延，充值把 `金额 + 赠送` 入账并写流水。用户页每 3 秒轮询订单状态，服务端对支付宝订单主动 `alipay.trade.query` 兜底（异步通知延迟或丢失也能到账）。
- **支付宝当面付**（`alipay_f2f`）：`alipay.trade.precreate` 下单拿 `qr_code`，后端用 `qrcode` 生成 SVG 二维码给前端展示；前端用支付宝 App 扫码；支付结果来自两处：异步通知 `POST /api/pay/notify/alipay`（RSA2 验签，待签名串排除 `sign` 与 `sign_type`，校验 `app_id`、`trade_status`、`total_amount` 与订单金额一致）与主动查单 `alipay.trade.query`（`TRADE_SUCCESS`/`TRADE_FINISHED` 结算，`TRADE_CLOSED` 关单）。配置：`ALIPAY_APP_ID`、`ALIPAY_APP_PRIVATE_KEY`（应用私钥 PKCS#8/PKCS#1 PEM，或单行 base64）、`ALIPAY_PUBLIC_KEY`（支付宝公钥）、`ALIPAY_GATEWAY`（默认正式网关，沙箱填 `https://openapi-sandbox.dl.alipaydev.com/gateway.do`）、`PAY_NOTIFY_BASE_URL`（公网可达的基础地址，用于拼 `notify_url`）。
- **易支付兼容网关**（`epay`）：按彩虹易支付协议生成 `{EPAY_GATEWAY}/submit.php?...` 跳转链接（`pid`、`type=alipay`、`out_trade_no`、`notify_url`、`return_url`、`name`、`money`、`sign`、`sign_type=MD5`），待签名串为按 key 升序（排除 `sign`/`sign_type`/空值）的 `k=v&...` 拼接后直接接 `EPAY_KEY` 取 MD5 小写；异步通知 `GET/POST /api/pay/notify/epay` 同样验签，并校验 `pid`、`trade_status=TRADE_SUCCESS`、`money` 与订单金额一致。配置：`EPAY_GATEWAY`、`EPAY_PID`、`EPAY_KEY`。
- **演示渠道**（`mock`，`PAY_MOCK=true`，仅非生产，`APP_ENV=production` 启用会启动失败）：创建订单后点「模拟支付成功」走与真实渠道完全相同的幂等结算路径，CI 冒烟据此覆盖「充值 → 余额入账 → 余额买 VIP → 续费顺延 → 幂等 → 订单查询/过滤 → 删除套餐」全流程。两种真实渠道在未配置时 `catalog.channels` 返回 `false`，下单直接 400。
- **安全**：金额永远取服务端套餐价格（前端不传金额）；回调端点 `/api/pay/notify/*` 豁免 CSRF 头（服务器回调无法带自定义头），靠 RSA2 / MD5 验签 + 金额 + 状态 + 渠道白名单保护，验签失败返回纯文本 `failure`；订单只能本人（或 `pay:manage`）查看，`mock-pay` 只能本人且仅 `mock` 渠道订单；余额扣减用条件更新，结算用行锁 + 状态机防重复发放；所有下单/支付/建改删套餐写入审计日志（`pay.*`）。
- **权限**：新增 `pay:manage`（仅 `admin` 默认拥有），管理端「支付管理」页（`PayAdminPage`）含 VIP 套餐 / 充值档位 CRUD 与订单列表（分页 + 状态过滤）；普通用户的「会员与充值」页对全部登录用户可见。
- **API**：`GET /api/pay/catalog`（登录：套餐、渠道可用性、本人余额与 VIP 到期）、`POST /api/pay/orders`（登录：`{kind, package_id, channel}`）、`GET /api/pay/orders`（我的订单）、`GET /api/pay/orders/{order_no}`（本人/管理员，触发查单刷新）、`POST /api/pay/orders/{order_no}/mock-pay`（演示渠道结算）、`GET/POST /api/pay/notify/alipay`、`GET/POST /api/pay/notify/epay`（无需 CSRF 头），管理端 `GET/POST /api/pay/vip-packages`、`PUT/DELETE /api/pay/vip-packages/{id}`、`GET/POST /api/pay/topup-packages`、`PUT/DELETE /api/pay/topup-packages/{id}`、`GET /api/pay/admin/orders?page=&limit=&status=`。
- **环境变量**：`ALIPAY_APP_ID`、`ALIPAY_APP_PRIVATE_KEY`、`ALIPAY_PUBLIC_KEY`、`ALIPAY_GATEWAY`、`EPAY_GATEWAY`、`EPAY_PID`、`EPAY_KEY`、`PAY_NOTIFY_BASE_URL`、`PAY_MOCK`（默认 `false`）。
- **注意**：VIP 目前作为用户属性展示（余额 / 到期时间），未改变现有资源权限；如需「仅 VIP 可接收/播放资源」可后续加开关。真实支付宝/易支付需公网 HTTPS 回调地址（本地联调可用沙箱 + 内网穿透，或先只走查单轮询）；生产部署务必核对 `ALIPAY_*`/`EPAY_*` 与 `PAY_NOTIFY_BASE_URL`。

## 数据库管理（PostgreSQL，仅 `db:manage` 管理员）

- **入口**：管理员侧边栏「数据库管理」页（`DbAdminPage`；迁移 `0011_db_admin.sql` 新增权限 `db:manage`，默认仅授予 `admin`；后端实现在 `backend/src/db_admin.rs` 与 `backend/src/routes/db.rs`）。
- **概览与会话**：PostgreSQL 版本、当前库名、数据库占用（`pg_database_size`）、启动时间、活跃 / 最大连接数、用户表数量、当前会话 PID；一键 `ANALYZE` 全库；会话列表来自 `pg_stat_activity`（PID / 用户 / 客户端 / 应用 / 状态 / 开始时间 / 当前 SQL）；面板连接池设置了 `application_name=kuki`，能识别并**保护面板自身连接池中的会话**（当前会话与同应用会话都拒绝终止，返回 400），可终止其他外部客户端的会话（`pg_terminate_backend`，前端二次确认）。
- **数据表**：表列表（schema、表名、行数估算、占用空间）→ 点「浏览数据」或「查看结构」展开：
  - 「结构」页签：字段（列名 / 数据类型 / 是否可空 / 默认值 / 主键）与索引定义；
  - 「数据」页签：分页（每页 30 / 50 / 100 行，后端上限 100）、按任意列升 / 降序排序（排序列必须存在于系统表）、任意列模糊搜索（`列::text ILIKE '%关键词%'`）、显示真实 `count(*)` 与总页数；
  - 「导出 JSON」：按附件下载整表数据（分批 1000 行，最多 20000 行）；
  - 单表维护：`ANALYZE` 与 `VACUUM (ANALYZE)`。
- **SQL 终端**：默认只读（仅允许 `SELECT` / `WITH` / `VALUES` / `TABLE`，自动包成子查询限制最多 500 行并 `SET LOCAL statement_timeout = '8000'`）；勾选「允许写操作 / DDL」后可执行 `INSERT` / `UPDATE` / `DELETE` / DDL（事务内执行，超时 15 秒，成功即提交，返回影响行数）；**一次只允许一条语句**（状态机扫描，正确跳过字符串、双引号标识符、dollar-quote、行注释与块注释中的分号）；单条 SQL 最长 20000 字符；页面附「用户表前 20 行 / 各表行数估算 / 活跃会话 / 当前时间与版本」快捷示例。
- **安全约束**：全部接口要求 `db:manage`；schema / 表 / 列等标识符先经系统表（`pg_class` / `information_schema.columns`）校验存在，再用双引号转义拼接，避免注入；维护动作只接受白名单；导出只读且限量；所有操作写入审计日志（`db.query`、`db.query_failed`、`db.export`、`db.maintenance`、`db.session_terminate`），SQL 摘要截断到 300 字符。
- **注意**：`VACUUM` / `ANALYZE` 不能在事务中运行，后端直接用连接池 autocommit 执行；终止会话会导致该连接未提交事务回滚，请确认后再操作。

### 备份与恢复（面板 + 命令行）

- **面板**：管理员「数据库管理 → 备份与恢复」页签：
  - 「下载完整备份（JSON）」：`GET /api/db/backup`，导出所有用户表（按外键依赖排序，含列名与全部行）为一个 JSON 文件（`format: "kuki-backup"`、`version: 1`、`created_at`、`database`、`tables[]`）；文件包含密码哈希、网盘 CK 密文等敏感数据，请妥善保管。
  - 「上传并恢复」：选择 `.json` 备份或 `.sql` 文件 → 勾选确认 → `POST /api/db/restore`（`{ "content": "...", "format": "auto|json|sql" }`，单次上限 64 MB）。JSON 备份为**覆盖式恢复**：单个事务内按「子表→父表」`DELETE`、再按「父表→子表」用 `jsonb_populate_recordset` 整表回灌（只保留目标库当前存在的列，目标库缺失的表跳过），提交后逐表把自增序列 `setval` 到 `MAX(列)+1`，避免恢复后主键冲突；任一步失败整体回滚。SQL 文件用简单查询协议一次执行多条语句（`pg_dump --clean --if-exists --no-owner --no-privileges --inserts` 导出可用；默认的 `COPY ... FROM stdin` 文本格式不可直接执行，会返回带提示的 400）。
- **命令行**（与面板相同的备份格式，直连 `DATABASE_URL` 或自动探测的本机 PostgreSQL）：
  - `docker compose exec app kuki backup /app/data/backup.json`
  - `docker compose exec app kuki restore /app/data/backup.json`（也接受 `.sql` 文件；恢复前会自动执行数据库迁移，空库也能恢复）
  - `docker compose exec app kuki help` 查看全部子命令。
- **自动对接本机已有 PostgreSQL**：
  - 后端：`DATABASE_URL` 留空时按 libpq 约定读取 `PGHOST` / `PGPORT` / `PGUSER` / `PGPASSWORD` / `PGDATABASE`（默认 `127.0.0.1:5432`、用户 `postgres`、库 `kuki`）；若目标库不存在（SQLSTATE `3D000`），会自动连接维护库 `postgres` / `template1` 执行 `CREATE DATABASE "kuki"` 后重试，**无需手动建库**；启动日志会打印脱敏后的连接目标。
  - Docker Compose：`scripts/docker-up.sh` / `.ps1` 会探测 `127.0.0.1:5432` 是否可连（或读取 `.env` 的 `HOST_PG_URL` / `USE_HOST_PG`）：检测到已有 PostgreSQL 就自动加载 `docker-compose.hostdb.yml`（面板通过 `host.docker.internal` 连宿主机库、不再启动 `db` 容器、缺库自动创建）；未检测到则使用内置 postgres 容器。宿主机 PostgreSQL 需允许 Docker 网桥连接（`listen_addresses` 与 `pg_hba.conf`）；用户名/密码不同时在 `.env` 设置 `HOST_PG_URL=postgres://用户:密码@host.docker.internal:5432/kuki`，`USE_HOST_PG=0` 可强制使用内置容器。
  - 迁移数据到新机器：旧机「下载完整备份」或 `backup` 命令 → 新机启动面板（自动建库 + 迁移）→ 面板「上传并恢复」或 `restore` 命令 → 完成（用户、角色、资源、网盘 CK 密文、STRM 任务、支付订单等全部数据都会恢复）。
- **审计**：`db.backup`（导出整库）、`db.restore`（恢复成功，含格式与表/行数）、`db.restore_failed`（恢复失败原因）都会写入审计日志；注意恢复 JSON 备份会把 `audit_logs` 表也一起带回备份时刻的状态。

### 自定义对接 PostgreSQL（部署文件 + 面板，均不影响已有数据库）

- **安全边界（重点）**：
  - 自动探测与自动对接**只读取连接信息**，不会停止/重建宿主机上的 PostgreSQL 服务或 Docker 容器，也不会修改或删除服务器上任何已有数据库；
  - 只有目标库（默认 `kuki`，可用 `HOST_PG_DATABASE` / 连接串 / 面板自定义）不存在时，才会连接维护库 `postgres` / `template1` 执行一次 `CREATE DATABASE "目标库"`；`postgres` / `template0` / `template1` 等保留库名被显式拒绝（`can_auto_create_database`），不会尝试创建或写入系统库；
  - 面板数据库管理的「测试连接」是纯只读探测（`SELECT current_setting(...)`），目标库缺失时也不会创建它（冒烟测试会验证探测后 `pg_database` 中仍不存在该库）；
  - 面板连接到的数据库里只运行面板自己的迁移与业务表；不会对其它库或其它 schema 的表做任何操作。
- **宿主机是 Docker 版 psql / postgres 容器时**：只要该容器把 5432 映射到宿主机（`docker run -p 5432:5432 postgres` 或 Compose 端口映射），一键脚本会探测到 `127.0.0.1:5432`（并列出检测到的 PostgreSQL 容器供确认），面板容器通过 `host.docker.internal:5432`（Linux 用 `extra_hosts: host-gateway`）对接该数据库；不会操作/重启该容器。若该容器未映射端口，请把 `HOST_PG_HOST` 设为可访问的地址（或让两个 Compose 项目共享网络后填容器名）并使用其真实用户名/密码/库名。
- **部署文件（`.env` / Compose）**：
  - 分项：`HOST_PG_HOST`、`HOST_PG_PORT`、`HOST_PG_USER`、`HOST_PG_PASSWORD`、`HOST_PG_DATABASE`（任一非空即启用宿主机/外部库模式；`docker-compose.hostdb.yml` 会把这些转成后端识别的 `PG*` 与空 `DATABASE_URL`）；
  - 完整连接串：`HOST_PG_URL=postgres://用户:密码@主机:端口/库名`（优先于分项）；
  - 开关：`USE_HOST_PG=0` 强制内置 postgres 容器；`USE_HOST_PG=1` 强制对接宿主机/外部库；`auto`（默认）探测 `127.0.0.1:5432`；`IGNORE_SAVED_DB=1` 忽略面板保存的自定义连接。
- **面板「数据库管理 → 连接设置」**：显示当前连接来源（`saved` 面板保存 > `env` `DATABASE_URL` > `pg_env` `PG*` > `default` 默认本机）、目标主机/库/用户、配置文件路径、是否允许自动建库；提供主机 / 端口 / 数据库 / 用户名 / 密码表单与「测试连接」「保存自定义连接（重启后生效）」「清除自定义连接」。保存只写 `{DATA_DIR}/db_connection.json`（Unix 权限 0600；密码只落盘、不回显，接口仅返回 `has_password`），**不会热切换正在使用的连接**，重启面板后生效；重启后若配置不可用，删除该文件或设置 `IGNORE_SAVED_DB=1` 即可恢复。命令行 `kuki backup/restore` 也遵循相同的连接来源顺序。
- **相关接口**：`GET /api/db/connection`、`POST /api/db/connection/test`、`POST /api/db/connection/save`、`POST /api/db/connection/clear`（均需 `db:manage`；测试与保存/清除都会写审计日志）。

## 播放器对接（Emby / Infuse / SenPlayer / Hills / 通用）

- **数据模型**（迁移 `0012_players.sql`）：`player_configs` 表按 provider 预置 5 条配置（`emby`、`infuse`、`senplayer`、`hills`、`generic`），字段：名称 / 说明 / 启用 / `base_url` / `api_key_enc`（AES-256-GCM 加密，使用与网盘 CK 相同的密钥体系）/ `deep_link_template` / 排序 / 更新时间；新增权限 `player:manage`（默认仅 `admin`）。
- **Emby 服务器对接（管理员「播放器对接」页）**：保存 Emby 服务器地址与 API Key（Emby 后台 → 控制台 → API 密钥 创建；接口不回显 Key，留空保持原值、勾选「清除」才删除），然后可执行「测试连接」（`GET /System/Info`）、「查看媒体库」（`GET /Library/VirtualFolders`）、「触发媒体库扫描」（`POST /Library/Refresh`）、「正在播放会话」（`GET /Sessions`）。面板本地 STRM 媒体库（`STRM_ROOT_DIR`）加入 Emby 后即可在 Emby 客户端观看；配合 `EMBY_MOCK=true`（仅开发/测试，生产禁止）返回演示响应，CI 冒烟据此覆盖全部 Emby 接口。
- **Infuse / SenPlayer / Hills / 通用播放器**：采用可配置的 URL Scheme 跳转模板，支持占位符 `{url}`（原始签名播放链接）、`{encoded_url}`（URL 编码后的链接）、`{token_url}`（同 `{url}`）、`{title}`（URL 编码标题）。默认模板：Infuse 为公开的 `infuse://x-callback-url/play?url={encoded_url}`；通用播放器为 `{url}`；SenPlayer 与 Hills 因各家 App 的 URL Scheme 可能随版本变化，默认留空，由管理员按其支持的方式填写（例如 `senplayer://…{encoded_url}` / `hills://…{encoded_url}`），模板为空时用户端仍可复制签名播放链接到播放器里手动打开。
- **签名播放链接（核心）**：用户端「播放器」页选择已转存到本人网盘且未清理的资源 → 生成签名链接 `GET {APP_BASE_URL}/api/play/{token}`；`token = base64url("v1.{media_id}.{user_id}.{exp}").hex(HMAC-SHA256(key, payload))`，key 由 `CK_ENCRYPTION_KEY` 经 SHA-256（带域分隔前缀）派生，**无需存储令牌**。外部播放器（Infuse / SenPlayer / Hills / Emby / 浏览器）GET 该链接时：验签 + 校验有效期（默认 6 小时，可调 5 分钟 - 7 天）→ 查询该用户对该资源的转存记录（必须存在未清理的网盘副本）→ 使用该用户自己的 CK 实时换取最新网盘直链 → **302 跳转到直链**（`Cache-Control: no-store`）。因此：链接不暴露网盘直链、不泄漏 CK、过期即失效、清理网盘副本后旧链接立即 404；网盘直链过期后重新访问同一签名链接即可拿到新直链。
- **安全与审计**：生成链接要求登录且拥有 `media:read` 并已完成转存（未转存返回 400）；`GET /api/play/{token}` 公开但只认 HMAC 签名与有效期，伪造/篡改 401；`/api/players*` 管理接口要求 `player:manage`（普通用户 403），普通用户看不到 `has_api_key` 与其它播放器的服务器地址；审计动作：`player.update`、`player.emby_test`、`player.emby_libraries`、`player.emby_refresh`、`play.link`。
- **启用条件与注意**：外部播放器必须能访问 `APP_BASE_URL`（生产请改为公网 HTTPS 域名）；Emby 真实对接需面板网络能访问 Emby 地址（如 `http://emby:8096` 或局域网地址）；`EMBY_MOCK=true` 仅用于开发/测试。

### STRM 资源分享与用户 302 播放（迁移 `0013_strm_playback.sql`、`0014_strm_share.sql`）

- **分享源 = 本地挂载 / STRM 记录**：不再依赖管理员手工发布带分享链接的「影视资源」。分享源就是管理员在「网盘挂载」里挂好的网盘目录及其生成的本地 STRM 记录（`strm_files`：网盘类型、远端文件 id / pickcode、标题、文件名、本地相对路径）；需要用户播放的影片按本地 STRM 记录直接分享。
- **数据模型**：`users.play_key`（每用户唯一播放密钥，用于拼接免登录播放地址；可一键重置）、`strm_files.share_url / access_code / share_at`（自动创建的分享链接缓存，只写数据库）、`strm_receipts`（用户网盘副本收据：`user_id + strm_file_id`、所属网盘、用户网盘里的副本 id / pickcode、状态 `received / watched / cleaned`）、`play_records`（播放记录：冗余用户名、STRM 外键、标题、网盘、播放器类型、成功/失败、说明、IP、UA、时间）。
- **播放流程（全自动，免登录链接）**：播放器访问 `GET {APP_BASE_URL}/api/play/u/{play_key}/strm/{strm_file_id}`（用户端「播放器」页「我的 STRM 播放地址」可直接复制 / 打开）→
  1. 校验播放密钥（用户存在且未禁用）；
  2. 读取本地 STRM 记录与挂载所属管理员、网盘类型（**只读数据库，绝不读写磁盘上的 `.strm` 文件**）；
  3. **首次播放时自动创建分享**：面板用「挂载所属管理员」的 CK 为管理员网盘里的该源文件调用 `cloud_transfer::create_share`（115：`webapi.115.com/share/send`；123：`api/share/create`）生成分享链接与提取码，并缓存到 `strm_files.share_url / access_code`，同一文件之后直接复用（管理员网盘里只多一条分享记录，不产生任何新文件）；
  4. 取**该用户自己的网盘 CK**：已有未清理副本（`strm_receipts`）则复用，否则用用户自己的 CK 把分享转存（接收）到用户自己的网盘，并把副本 id / pickcode 写入 `strm_receipts`；
  5. 用用户自己的 CK 换取网盘最新直链 → **302 跳转**（`Cache-Control: no-store`）；成功 / 失败都写入 `play_records`（含按 UA 识别的播放器类型与说明）。
- **看完清理（只删用户自己的副本，管理员永不动）**：用户端「播放器」页 STRM 列表每行有「看完」「清理我的网盘副本」按钮 → `POST /api/play/strm/{strm_file_id}/watched`、`POST /api/play/strm/{strm_file_id}/cleanup`。清理时**只用用户自己的 CK + 用户自己副本标识** 调 `delete_file` 删除用户网盘里的那份副本，并把收据置为 `cleaned`；额外做安全校验：若待删除标识与管理员源文件标识相同直接拒绝（400）。管理员网盘里的源文件、以及其他用户的副本一律不动；清理后再次播放会重新用用户 CK 自动转存。`strm_files.share_url` 缓存保留，不重复创建分享。
- **重新同步不破坏分享**：STRM 同步改为按 `(job_id, remote_file_id)` 原地 upsert（仅删除本次扫描中已不存在的记录），所以重新运行同步不会改变既有 `strm_files.id`，用户的播放地址、用户副本收据与已缓存的分享链接都保持有效。
- **用户信息变更联动**：管理员修改用户名 → 事务内同步更新该用户所有播放记录中的用户名；删除用户 → 播放记录与用户副本收据随外键 `ON DELETE CASCADE` 一并删除，会话失效，播放地址立即不可用（403）。**播放、重置密钥、改名、删用户都不会修改或删除磁盘上的 `.strm` 文件**。
- **审计动作**：`play.key_rotate`（重置播放密钥）、`play.strm_cleanup`（看完清理用户网盘副本）；其余同「播放器对接」小节。
- **相关接口**：`GET /api/play/strm`（当前用户的 STRM 播放地址、分享是否已缓存、用户副本状态）、`POST /api/play/key/rotate`、`POST /api/play/strm/{strm_file_id}/watched`、`POST /api/play/strm/{strm_file_id}/cleanup`、`GET /api/play/records?limit=`、`GET /api/play/u/{play_key}/strm/{strm_file_id}`（公开免登录 302 播放）。
- **注意**：`create_share` 走的是 115 / 123 网页端接口（非官方开放平台），官方改版时可能失效并返回明确错误（此时可手工在网盘里创建分享后由管理员处理）；CI 使用 `CLOUD_DRIVER_MOCK=true` 验证完整流程。

### 分享预热 / 分享状态机（迁移 `0015_share_state.sql`、`0016_drop_direct_mode.sql`、`0017_share_checked_at.sql`）

- **刮削/同步时预热分享（不重复）**：每次 STRM 同步 / 刮削完成后自动调用 `playback::prewarm_job_shares`，为新出现或尚未就绪的记录（没有可用分享缓存、不在冷却期）用挂载所属管理员的 CK 自动创建分享并写入 `share_state='ready'`；已就绪（已有可用分享缓存）的记录不会重复创建分享。管理员也可手动触发 `POST /api/strm/jobs/{id}/prewarm`（忽略冷却时间重试失败项，但仍跳过已就绪项，逐条限速 1.5 秒）。
- **新旧资源替换**：同步以新扫描为准删除已不存在的旧 `strm_files` 记录（其分享缓存/用户副本收据随之级联清理），新资源作为新记录重新预热分享；重新同步已有记录时按 `(job_id, remote_file_id)` 原地 upsert，记录 id、分享缓存与用户收据保持不变。
- **分享状态机**：`strm_files.share_state`（`none / pending / ready / failed`）、`share_error`、`share_attempts`、`share_next_retry_at`、`share_checked_at`。播放时 ready 直接复用；pending（分享已建但尚未生效）与 failed（创建失败）在冷却期内直接返回 **503 + `Retry-After`**（不再请求网盘，播放器会自动稍后重试），冷却结束后才重试；失败冷却按 30s → 120s → 600s → 3600s → 21600s 长退避；转存时遇到「分享尚未生效」类错误会在服务端最多等待约 6 秒（4 次 × 1.5s）重试，仍不可用则标记 pending 并返回 503；连续 5 次仍不可用会清空本地分享缓存并冷却 600s 后重建分享。
- **分享失败不影响管理员账户**：分享创建失败只记录到面板本地数据库（`share_error` / 冷却时间），**不改动管理员的 CK、不删除或取消管理员网盘里已有的文件与分享**；**不降级走管理员流量**（不存在「管理员源盘直出」模式）；失败期间所有自动重试都受冷却时间约束（冷却内播放直接返回 503，不会触发任何网盘接口请求），同步预热每次最多 20 条且逐条限速 1.5 秒，避免反复失败触发风控。
- **审计动作**：`strm.prewarm_share`（手动预热）；`play.strm_cleanup`（看完清理）。
- **相关接口**：`POST /api/strm/jobs/{id}/prewarm`（手动预热，返回 `{ok, prewarmed, failed}`）；`GET /api/play/strm` 的条目新增 `share_state / share_error` 字段供前端展示。
- **并发与稳定性加固**：分享创建与用户转存都用条件更新 / 占位收据做**原子抢占**（并发播放或预热同时到达时只有一个请求调用网盘接口或执行转存，避免重复创建管理员分享和转存出多份无法清理的用户副本）；**已有可用副本的用户**播放时直接复用副本返回 302，不再受分享冷却影响；同步写盘瞬时失败时保留既有旧记录（不会误删记录并级联清掉分享缓存与用户收据）；创建 / 修改同步任务时校验本地目录不得与其他任务相同或互为父子目录（避免互相清理 `.strm` 文件）；分享创建统一以 `COALESCE(strm_jobs.created_by, cloud_mounts.created_by)` 为所属管理员；失败状态写入排查日志（不再静默吞错）；`Retry-After` 上限放宽到 21600 秒与最长退避一致；清理时额外校验收据的网盘类型与 STRM 记录一致。
- **升级补列**：迁移 `0017_share_checked_at.sql` 补齐 `strm_files.share_checked_at`（早期 0015 遗漏）。
