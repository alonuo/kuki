# ---- 构建阶段：编译后端 release 二进制 + 前端 WASM ----
FROM rust:1-bookworm AS builder
WORKDIR /src

RUN rustup target add wasm32-unknown-unknown \
    && curl -sSfL https://github.com/trunk-rs/trunk/releases/download/v0.22.3/trunk-x86_64-unknown-linux-gnu.tar.gz \
       | tar -xzf- -C /usr/local/bin

COPY backend ./backend
COPY frontend ./frontend

RUN cd backend && cargo build --release
RUN cd frontend && trunk build --release

# ---- 运行阶段：仅运行编译产物 ----
FROM debian:bookworm-slim AS runtime

RUN useradd -r -u 10001 app && mkdir -p /app/strm_library /app/data && chown -R app:app /app
WORKDIR /app

COPY --from=builder /src/backend/target/release/user-panel-backend /usr/local/bin/user-panel-backend
COPY --from=builder /src/frontend/dist /app/dist

ENV FRONTEND_DIST=/app/dist \
    STRM_ROOT_DIR=/app/strm_library \
    DATA_DIR=/app/data \
    PORT=3000 \
    APP_ENV=production

USER app
EXPOSE 3000

CMD ["user-panel-backend"]
