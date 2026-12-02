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
RUN install -d -o crabscheduler -g crabscheduler /app/agent-data
COPY --from=rust-build /src/target/release/crabscheduler-agent /usr/local/bin/crabscheduler-agent
ENV CS_AGENT_DATA_DIR=/app/agent-data
USER crabscheduler
ENTRYPOINT ["crabscheduler-agent"]

FROM runtime AS server
RUN apt-get update \
    && apt-get install -y --no-install-recommends curl \
    && rm -rf /var/lib/apt/lists/* \
    && install -d -o crabscheduler -g crabscheduler /app/data /app/scripts
COPY --from=rust-build /src/target/release/crabscheduler-server /usr/local/bin/crabscheduler-server
COPY --from=web-build /src/web/dist/ /app/web/dist/
ENV ENV=production \
    CS_BIND=0.0.0.0:8080 \
    CS_WORKSPACES='{"default":"/app/scripts"}' \
    CS_SERVER_DATA_DIR=/app/data \
    CS_WEB_DIR=/app/web/dist
USER crabscheduler
EXPOSE 8080
ENTRYPOINT ["crabscheduler-server"]
