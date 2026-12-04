FROM node:24-bookworm-slim AS web-build
WORKDIR /src/web
COPY web/package.json web/package-lock.json ./
RUN npm ci --no-audit --no-fund
COPY web/ ./
RUN npm run build

FROM rust:1.91.1-bookworm AS rust-build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates/ ./crates/
RUN cargo build --locked --release -p cs-server -p cs-agent

FROM debian:bookworm-slim AS runtime
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd --gid 10001 crabscheduler \
    && useradd --uid 10001 --gid 10001 --create-home crabscheduler
WORKDIR /app

FROM runtime AS agent
# tini 作为 PID 1 回收脚本派生的孤儿进程：任务脚本常把辅助进程放到后台，父进程退出后
# 它们会被挂到 PID 1，没人 wait 就会一直是僵尸。Docker 有 `init: true`，Kubernetes 没有，
# 所以内置到镜像里，两种部署方式行为一致。
RUN apt-get update \
    && apt-get install -y --no-install-recommends tini \
    && rm -rf /var/lib/apt/lists/* \
    && install -d -o crabscheduler -g crabscheduler /data/crabscheduler-agent
COPY --from=rust-build /src/target/release/crabscheduler-agent /usr/local/bin/crabscheduler-agent
USER crabscheduler
# 配置全部来自 CS_* 环境变量（见 .env.example），镜像不含也不读任何配置文件。
ENTRYPOINT ["tini", "--", "crabscheduler-agent"]

FROM runtime AS server
RUN apt-get update \
    && apt-get install -y --no-install-recommends curl \
    && rm -rf /var/lib/apt/lists/* \
    && install -d -o crabscheduler -g crabscheduler /data/crabscheduler-server /app/scripts
COPY --from=rust-build /src/target/release/crabscheduler-server /usr/local/bin/crabscheduler-server
COPY --from=web-build /src/web/dist/ /app/web/dist/
USER crabscheduler
# 同上：配置全部来自 CS_* 环境变量。
EXPOSE 8080
ENTRYPOINT ["crabscheduler-server"]
