# 用户管理面板（user-panel）

基于 Rust 的全栈用户管理面板：

- **后端**：`axum 0.8` + `sqlx 0.8`（PostgreSQL）+ `Argon2` 密码哈希 + 自建数据库会话
- **前端**：`Leptos 0.6`（CSR / WASM）+ `Trunk`，由后端同源托管静态文件
- **功能**：登录 / 注册 / 登出、修改密码、忘记密码（重置令牌）、用户增删改查、角色与权限（RBAC）、审计日志
- **部署**：GitHub Actions 自动编译 / 单元测试 / 冒烟测试 / Docker 镜像构建，Codespaces 一键开发环境

> 仓库公开时 GitHub Actions 分钟数不限量；私有仓库每月也有 2000 分钟免费额度，通常够用。

## 功能清单

| 模块 | 说明 |
| --- | --- |
| 认证 | 注册（默认分配 `user` 角色）、登录（用户名或邮箱）、登出、会话 Cookie（HttpOnly + SameSite=Strict，7 天有效，数据库只存哈希） |
| 密码 | Argon2id 哈希；修改密码（保留当前会话、注销其他会话）；忘记密码生成一次性重置令牌（30 分钟有效，开发模式随响应返回，生产模式只写日志 / 可接入邮件） |
| 用户管理 | 列表 / 搜索 / 创建 / 编辑 / 启用禁用 / 删除 / 分配角色；禁止删除或禁用自己、禁止修改自己的角色 |
| RBAC | 权限码：`user:read`、`user:write`、`role:manage`、`audit:read`；内置 `admin`（全部权限且锁定）、`user`（默认无权限）；可新建 / 编辑 / 删除自定义角色 |
| 审计日志 | 登录成功/失败、注册、登出、密码修改/重置、用户与角色的所有写操作，分页查看 |
| 安全 | 所有写请求要求自定义头 `x-requested-with: user-panel`（CSRF 防护）；会话 Cookie 仅存 SHA-256 哈希；生产环境可用 `COOKIE_SECURE=true` |

## 目录结构

```
user-panel/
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

## 快速开始

### 方式一：GitHub Codespaces（推荐，无需本地安装）

1. 打开仓库页面 → **Code** → **Codespaces** → **Create codespace on main**
2. 等待容器创建完成（会自动安装 Rust、Trunk、PostgreSQL 并生成 `.env`）
3. 在终端执行：

```bash
cd frontend && trunk build            # 构建前端到 frontend/dist
cd ../backend && cargo run            # 启动后端（自动建表 + 初始化管理员）
```

4. 端口 `3000` 会被转发，打开浏览器即可访问
5. 默认管理员：`admin` / `Admin@12345`（来自 `.env`，首次启动时创建）

### 方式二：本地或任意 Linux 环境

```bash
# 1. 准备 PostgreSQL，并创建数据库 user_panel
# 2. 配置环境变量
cp .env.example .env                  # 按需修改 DATABASE_URL 等

# 3. 安装工具链
rustup target add wasm32-unknown-unknown
cargo install trunk --locked          # 或下载 prebuilt：https://github.com/trunk-rs/trunk/releases

# 4. 构建前端
cd frontend && trunk build

# 5. 启动后端（在仓库根目录运行，FRONTEND_DIST 默认 frontend/dist）
cd ../backend && cargo run
```

打开 <http://localhost:3000>。

### 方式三：Docker

```bash
docker build -t user-panel .
docker run -d --name user-panel -p 3000:3000 \
  -e DATABASE_URL=postgres://postgres:postgres@host.docker.internal:5432/user_panel \
  -e ADMIN_USERNAME=admin -e ADMIN_PASSWORD=Admin@12345 \
  user-panel
```

## 环境变量

| 变量 | 默认值 | 说明 |
| --- | --- | --- |
| `DATABASE_URL` | （必填） | PostgreSQL 连接串，如 `postgres://postgres:postgres@localhost:5432/user_panel` |
| `PORT` | `3000` | 监听端口 |
| `APP_ENV` | `development` | `production` 时默认关闭令牌回显并开启 Secure Cookie |
| `ADMIN_USERNAME` / `ADMIN_PASSWORD` | 空 | 设置后首次启动创建管理员；已存在则只确保其拥有 `admin` 角色 |
| `ADMIN_EMAIL` | `admin@example.com` | 初始管理员邮箱 |
| `FRONTEND_DIST` | `frontend/dist` | 前端构建产物目录（相对运行目录） |
| `EXPOSE_RESET_TOKEN` | 开发模式 `true` | 忘记密码接口是否在响应中返回 `reset_token`（仅限开发调试；生产务必关闭） |
| `COOKIE_SECURE` | 生产模式 `true` | 会话 Cookie 是否带 `Secure`（HTTPS 部署时开启） |

## API 一览

所有写请求（POST / PUT / PATCH / DELETE）必须携带 `x-requested-with: user-panel`。认证通过会话 Cookie `up_session`。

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

错误响应统一为 `{ "error": "说明" }`，状态码含义：400 参数/业务错误、401 未登录、403 无权限/CSRF 头缺失/账号禁用、404 不存在、409 唯一约束冲突、500 内部错误。

## 测试与 CI

- **单元测试**：`cd backend && cargo test`（密码哈希、密码/用户名/邮箱策略、Cookie 解析）
- **冒烟测试**：`cd backend && cargo build && bash ../scripts/smoke.sh`，需要可用的 PostgreSQL 与下列环境变量（CI 已配置）：
  `DATABASE_URL`、`ADMIN_USERNAME=admin`、`ADMIN_PASSWORD=Admin@12345`、`EXPOSE_RESET_TOKEN=true`
- **CI 三个任务**（`.github/workflows/ci.yml`）：
  1. `backend`：带 PostgreSQL 服务容器 → `cargo build` → `cargo test` → 冒烟脚本（覆盖认证、RBAC、用户/角色 CRUD、密码重置、审计日志、CSRF、自锁保护等 40+ 断言）
  2. `frontend`：安装 trunk → `trunk build --release` 并上传 `frontend/dist`
  3. `docker`：构建镜像验证 Dockerfile

每次成功构建后可在 Actions 的 Artifacts 中下载 `frontend-dist`（含 `index.html`、`*.wasm`、`*.js`、`styles-*.css`），配合任意主机上的后端二进制即可部署。

## 安全说明与后续可改进项

- 当前会话 Cookie 设置了 `HttpOnly`、`SameSite=Strict`，写请求校验 `x-requested-with` 头；生产环境请置于 HTTPS 后并设置 `COOKIE_SECURE=true` 与 `APP_ENV=production`
- 登录接口未做速率限制，公网部署前建议加限流（如 `tower-governor`）或放在反向代理限流之后
- 忘记密码目前把令牌写入日志；接入真实邮件服务后即可去掉 `EXPOSE_RESET_TOKEN`
- 审计日志 IP 取自 `x-forwarded-for` / `x-real-ip` 请求头，部署在可信反向代理后使用
- 前端尚未做路由持久化（刷新后回到默认页），可按需接入 `leptos_router`
