#!/usr/bin/env bash
# 一键启动（Docker Compose）：自动从 .env.example 生成 .env（若不存在），优先拉取 GHCR 预构建镜像并启动；
# 若检测到本机已有 PostgreSQL（127.0.0.1:5432 可连）会自动对接宿主机数据库（不再启动 db 容器，缺库自动创建）；
# 否则使用 Compose 内置 postgres 容器。拉取镜像失败时自动回退本地构建。最后提示初始管理员密码。
# 用法：bash scripts/docker-up.sh [docker compose up 的额外参数]
# 环境变量 / .env：
#   USER_PANEL_SKIP_PULL=1   跳过拉取，直接本地构建（首次需几分钟）
#   USER_PANEL_IMAGE=...     覆盖镜像地址（默认 ghcr.io/alonuo/user-panel:latest）
#   USE_HOST_PG=0            禁用自动探测本机 PostgreSQL（始终使用内置 db 容器）；=1 强制使用宿主机数据库
#   HOST_PG_URL=...          宿主机数据库连接串（容器内视角，如 postgres://postgres:密码@host.docker.internal:5432/user_panel）
set -euo pipefail
cd "$(dirname "$0")/.."

if [ ! -f .env ]; then
  cp .env.example .env
  echo "已根据 .env.example 创建 .env（可稍后按需修改其中的数据库密码、域名与第三方 key，再执行 docker compose up -d 生效）"
fi

# 读取 .env 中的 HOST_PG_URL / USE_HOST_PG（未在 shell 环境中显式指定时）
env_file_value() {
  local key="$1"
  if [ -f .env ]; then
    (grep -E "^[[:space:]]*${key}=" .env | tail -n 1 | cut -d= -f2- | tr -d '\r' | sed -e 's/^"//' -e 's/"$//') || true
  fi
}
if [ -z "${HOST_PG_URL:-}" ]; then
  v="$(env_file_value HOST_PG_URL)"
  if [ -n "$v" ]; then export HOST_PG_URL="$v"; fi
fi
if [ -z "${USE_HOST_PG:-}" ]; then
  v="$(env_file_value USE_HOST_PG)"
  if [ -n "$v" ]; then export USE_HOST_PG="$v"; fi
fi

host_pg_port() {
  local port="${PGPORT:-5432}"
  if command -v timeout >/dev/null 2>&1; then
    timeout 1 bash -c "exec 3<>/dev/tcp/127.0.0.1/$port" >/dev/null 2>&1
  else
    (exec 3<>"/dev/tcp/127.0.0.1/$port") >/dev/null 2>&1
  fi
}

COMPOSE_ARGS=()
if [ -n "${HOST_PG_URL:-}" ] || [ "${USE_HOST_PG:-auto}" = "1" ]; then
  echo "使用宿主机已有 PostgreSQL（HOST_PG_URL / USE_HOST_PG=1），不启动数据库容器"
  COMPOSE_ARGS=(-f docker-compose.yml -f docker-compose.hostdb.yml)
elif [ "${USE_HOST_PG:-auto}" = "0" ]; then
  echo "USE_HOST_PG=0：使用 Compose 内置 PostgreSQL 容器"
elif host_pg_port; then
  echo "检测到本机 PostgreSQL（127.0.0.1:${PGPORT:-5432} 可连接），自动对接宿主机数据库，不启动数据库容器"
  echo "（如认证失败：在 .env 设置 HOST_PG_URL=postgres://用户:密码@host.docker.internal:5432/user_panel；强制用内置库：USE_HOST_PG=0）"
  COMPOSE_ARGS=(-f docker-compose.yml -f docker-compose.hostdb.yml)
  if [ -z "${HOST_PG_URL:-}" ]; then
    export HOST_PG_URL="postgres://${PGUSER:-postgres}:${PGPASSWORD:-postgres}@host.docker.internal:${PGPORT:-5432}/${PGDATABASE:-user_panel}"
  fi
else
  echo "未检测到本机 PostgreSQL，使用 Compose 内置 PostgreSQL 容器"
fi

compose() {
  if [ "${#COMPOSE_ARGS[@]}" -gt 0 ]; then
    docker compose "${COMPOSE_ARGS[@]}" "$@"
  else
    docker compose "$@"
  fi
}

if [ "${USER_PANEL_SKIP_PULL:-0}" = "1" ]; then
  echo "USER_PANEL_SKIP_PULL=1：跳过拉取预构建镜像，直接本地构建（首次需要几分钟）…"
  export USER_PANEL_IMAGE="${USER_PANEL_IMAGE:-user-panel:local}"
  compose up -d --build "$@"
elif compose pull app; then
  echo "已拉取预构建镜像，直接启动（无需本地编译 Rust）…"
  compose up -d --no-build "$@"
else
  echo "拉取预构建镜像失败（可能网络受限、GHCR 包尚未设为 Public 或架构不匹配），改为本地构建（首次需要几分钟）…"
  export USER_PANEL_IMAGE="${USER_PANEL_IMAGE:-user-panel:local}"
  compose up -d --build "$@"
fi

echo
echo "正在读取初始管理员密码（如未在 .env 设置 ADMIN_PASSWORD，仅首次创建时打印一次）："
compose logs app 2>&1 | grep -F "随机密码" || echo "（未找到随机密码日志：可能已设置 ADMIN_PASSWORD 或管理员已存在，可执行 docker compose logs app 查看）"
echo
echo "启动完成：http://localhost:${APP_PORT:-3000}"
echo "查看日志：docker compose logs -f app    停止：docker compose down"
