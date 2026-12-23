#!/usr/bin/env bash
# 一键启动（Docker Compose）：自动从 .env.example 生成 .env（若不存在），构建并启动，然后提示初始管理员密码。
# 用法：bash scripts/docker-up.sh [docker compose up 的额外参数，如 --build / -d]
set -euo pipefail
cd "$(dirname "$0")/.."

if [ ! -f .env ]; then
  cp .env.example .env
  echo "已根据 .env.example 创建 .env（可稍后按需修改其中的数据库密码、域名与第三方 key，再执行 docker compose up -d 生效）"
fi

docker compose up -d --build "$@"
echo
echo "正在读取初始管理员密码（如未在 .env 设置 ADMIN_PASSWORD，仅首次创建时打印一次）："
docker compose logs app 2>&1 | grep -F "随机密码" || echo "（未找到随机密码日志：可能已设置 ADMIN_PASSWORD 或管理员已存在，可执行 docker compose logs app 查看）"
echo
echo "启动完成：http://localhost:${APP_PORT:-3000}"
echo "查看日志：docker compose logs -f app    停止：docker compose down"
