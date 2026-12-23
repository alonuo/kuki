#!/usr/bin/env bash
# 一键启动（Docker Compose）：自动从 .env.example 生成 .env（若不存在），优先拉取 GHCR 预构建镜像并启动，
# 拉取失败（网络受限 / 镜像尚未公开 / ARM 架构）时自动回退本地构建，最后提示初始管理员密码。
# 用法：bash scripts/docker-up.sh [docker compose up 的额外参数]
# 环境变量：
#   USER_PANEL_SKIP_PULL=1   跳过拉取，直接本地构建（首次需几分钟）
#   USER_PANEL_IMAGE=...     覆盖镜像地址（默认 ghcr.io/alonuo/user-panel:latest）
set -euo pipefail
cd "$(dirname "$0")/.."

if [ ! -f .env ]; then
  cp .env.example .env
  echo "已根据 .env.example 创建 .env（可稍后按需修改其中的数据库密码、域名与第三方 key，再执行 docker compose up -d 生效）"
fi

if [ "${USER_PANEL_SKIP_PULL:-0}" = "1" ]; then
  echo "USER_PANEL_SKIP_PULL=1：跳过拉取预构建镜像，直接本地构建（首次需要几分钟）…"
  USER_PANEL_IMAGE="${USER_PANEL_IMAGE:-user-panel:local}" docker compose up -d --build "$@"
elif docker compose pull app; then
  echo "已拉取预构建镜像，直接启动（无需本地编译 Rust）…"
  docker compose up -d --no-build "$@"
else
  echo "拉取预构建镜像失败（可能网络受限、GHCR 包尚未设为 Public 或架构不匹配），改为本地构建（首次需要几分钟）…"
  USER_PANEL_IMAGE="${USER_PANEL_IMAGE:-user-panel:local}" docker compose up -d --build "$@"
fi

echo
echo "正在读取初始管理员密码（如未在 .env 设置 ADMIN_PASSWORD，仅首次创建时打印一次）："
docker compose logs app 2>&1 | grep -F "随机密码" || echo "（未找到随机密码日志：可能已设置 ADMIN_PASSWORD 或管理员已存在，可执行 docker compose logs app 查看）"
echo
echo "启动完成：http://localhost:${APP_PORT:-3000}"
echo "查看日志：docker compose logs -f app    停止：docker compose down"
