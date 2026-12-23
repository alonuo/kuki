#!/usr/bin/env bash
# Codespaces / devcontainer 首次创建后的初始化
set -euo pipefail

if ! command -v trunk >/dev/null 2>&1; then
  echo "Installing trunk v0.22.3 ..."
  curl -sSfL https://github.com/trunk-rs/trunk/releases/download/v0.22.3/trunk-x86_64-unknown-linux-gnu.tar.gz \
    | sudo tar -xzf- -C /usr/local/bin
fi

rustup target add wasm32-unknown-unknown

if [ ! -f .env ]; then
  cat > .env <<'EOF'
DATABASE_URL=postgres://postgres:postgres@db:5432/user_panel
PORT=3000
APP_ENV=development
ADMIN_USERNAME=admin
ADMIN_EMAIL=admin@example.com
ADMIN_PASSWORD=Admin@12345
FRONTEND_DIST=frontend/dist
EXPOSE_RESET_TOKEN=true
COOKIE_SECURE=false
CK_ENCRYPTION_KEY=dev-local-cookie-encryption-key-change-me
EOF
  echo "Created .env for devcontainer (database host: db)"
fi

echo "环境就绪：cd frontend && trunk build，然后 cd ../backend && cargo run"
