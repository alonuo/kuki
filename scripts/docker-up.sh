#!/usr/bin/env bash
# 一键启动（Docker Compose）：自动从 .env.example 生成 .env（若不存在），优先拉取 GHCR 预构建镜像并启动；
# 若本机已有 PostgreSQL（127.0.0.1:5432 可连，含以 Docker 容器方式运行的 psql/postgres）或配置了 HOST_PG_* / USE_HOST_PG=1，
# 会自动对接该数据库（不再启动 db 容器）。面板只会使用/按需新建目标库（默认 user_panel），不会修改或删除任何已有数据库。
# 否则使用 Compose 内置 postgres 容器。拉取镜像失败时自动回退本地构建。最后提示初始管理员密码。
# 用法：bash scripts/docker-up.sh [docker compose up 的额外参数]
# 环境变量 / .env：
#   USER_PANEL_SKIP_PULL=1   跳过拉取，直接本地构建（首次需几分钟）
#   USER_PANEL_IMAGE=...     覆盖镜像地址（默认 ghcr.io/alonuo/user-panel:latest）
#   USE_HOST_PG=0            禁用宿主机/外部库对接（始终使用内置 db 容器）；=1 强制对接；auto（默认）自动探测 127.0.0.1:5432
#   HOST_PG_URL=...          完整连接串（容器内视角），优先生效
#   HOST_PG_HOST / HOST_PG_PORT / HOST_PG_USER / HOST_PG_PASSWORD / HOST_PG_DATABASE  分项连接参数
#   IGNORE_SAVED_DB=1        忽略面板「连接设置」保存的自定义连接配置
set -euo pipefail
cd "$(dirname "$0")/.."

if [ ! -f .env ]; then
  cp .env.example .env
  echo "已根据 .env.example 创建 .env（可稍后按需修改其中的数据库密码、域名与第三方 key，再执行 docker compose up -d 生效）"
fi

env_file_value() {
  local key="$1"
  if [ -f .env ]; then
    (grep -E "^[[:space:]]*${key}=" .env | tail -n 1 | cut -d= -f2- | tr -d '\r' | sed -e 's/^"//' -e 's/"$//') || true
  fi
}

# 优先 shell 环境变量，其次 .env
HOST_PG_URL_V="${HOST_PG_URL:-$(env_file_value HOST_PG_URL)}"
USE_HOST_PG_V="${USE_HOST_PG:-$(env_file_value USE_HOST_PG)}"
HOST_PG_HOST_V="${HOST_PG_HOST:-$(env_file_value HOST_PG_HOST)}"
HOST_PG_PORT_V="${HOST_PG_PORT:-$(env_file_value HOST_PG_PORT)}"
HOST_PG_USER_V="${HOST_PG_USER:-$(env_file_value HOST_PG_USER)}"
HOST_PG_PASSWORD_V="${HOST_PG_PASSWORD:-$(env_file_value HOST_PG_PASSWORD)}"
HOST_PG_DATABASE_V="${HOST_PG_DATABASE:-$(env_file_value HOST_PG_DATABASE)}"
PG_TARGET_DB="${HOST_PG_DATABASE_V:-user_panel}"

host_pg_port() {
  local port="${PGPORT:-5432}"
  if command -v timeout >/dev/null 2>&1; then
    timeout 1 bash -c "exec 3<>/dev/tcp/127.0.0.1/$port" >/dev/null 2>&1
  else
    (exec 3<>"/dev/tcp/127.0.0.1/$port") >/dev/null 2>&1
  fi
}

report_docker_pg() {
  if command -v docker >/dev/null 2>&1; then
    local list
    list="$(docker ps --format '{{.Names}} ({{.Image}}) {{.Ports}}' 2>/dev/null | grep -i postgres | head -n 3 || true)"
    if [ -n "$list" ]; then
      echo "检测到正在运行的 PostgreSQL 容器（将以宿主机端口方式对接，不会停止/重建该容器，也不会改动其已有数据库）："
      echo "$list" | sed 's/^/  - /'
    fi
  fi
}

COMPOSE_ARGS=()
CUSTOM_PG=0
if [ -n "$HOST_PG_URL_V" ] || [ "$USE_HOST_PG_V" = "1" ] || [ -n "$HOST_PG_HOST_V" ] || [ -n "$HOST_PG_PORT_V" ] || [ -n "$HOST_PG_USER_V" ] || [ -n "$HOST_PG_PASSWORD_V" ] || [ -n "$HOST_PG_DATABASE_V" ]; then
  CUSTOM_PG=1
  echo "使用自定义 / 宿主机 PostgreSQL（HOST_PG_* 或 USE_HOST_PG=1），不启动数据库容器"
elif [ "$USE_HOST_PG_V" = "0" ]; then
  echo "USE_HOST_PG=0：使用 Compose 内置 PostgreSQL 容器"
elif host_pg_port; then
  CUSTOM_PG=1
  echo "检测到本机已有 PostgreSQL（127.0.0.1:${PGPORT:-5432} 可连接），自动对接该数据库，不启动数据库容器"
else
  echo "未检测到本机 PostgreSQL，使用 Compose 内置 PostgreSQL 容器"
fi

if [ "$CUSTOM_PG" = "1" ]; then
  COMPOSE_ARGS=(-f docker-compose.yml -f docker-compose.hostdb.yml)
  echo "数据库安全说明：面板只使用目标库 '${PG_TARGET_DB}'（仅在该库不存在时新建它）并维护自己的表，不会修改或删除服务器上任何已有数据库。"
  echo "（默认按 postgres/postgres@host.docker.internal:5432 连接；凭据或地址不同时在 .env 配置 HOST_PG_URL 或 HOST_PG_HOST/HOST_PG_PORT/HOST_PG_USER/HOST_PG_PASSWORD/HOST_PG_DATABASE；强制用内置库：USE_HOST_PG=0）"
  report_docker_pg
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
echo "说明：部署后可在面板「数据库管理 → 连接设置」查看当前连接并预留自定义 PostgreSQL 对接（重启生效）。"
