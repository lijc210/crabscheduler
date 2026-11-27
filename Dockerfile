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
COPY --from=rust-build /src/target/release/cs-agent /usr/local/bin/cs-agent
ENV CS_AGENT_RELEASE_DIR=/app/agent-data/script-releases
USER crabscheduler
ENTRYPOINT ["cs-agent"]

FROM runtime AS server
RUN apt-get update \
    && apt-get install -y --no-install-recommends curl \
    && rm -rf /var/lib/apt/lists/* \
    && install -d -o crabscheduler -g crabscheduler /app/data /app/scripts
COPY --from=rust-build /src/target/release/cs-server /usr/local/bin/cs-server
COPY --from=web-build /src/web/dist/ /app/web/dist/
ENV CS_BIND=0.0.0.0:8080 \
    CS_DATABASE_URL=sqlite:///app/data/crabscheduler.db \
    CS_SCRIPTS_DIR='{"default":"/app/scripts"}' \
    CS_SCRIPT_RELEASE_DIR=/app/data/script-releases \
    CS_WEB_DIR=/app/web/dist
USER crabscheduler
EXPOSE 8080
ENTRYPOINT ["cs-server"]

FROM runtime AS combined
RUN apt-get update \
    && apt-get install -y --no-install-recommends bash curl \
    && rm -rf /var/lib/apt/lists/* \
    && install -d -o crabscheduler -g crabscheduler /app/data /app/scripts /app/agent-data
COPY --from=rust-build /src/target/release/cs-server /usr/local/bin/cs-server
COPY --from=rust-build /src/target/release/cs-agent /usr/local/bin/cs-agent
COPY --from=web-build /src/web/dist/ /app/web/dist/
COPY docker/combined-entrypoint.sh /usr/local/bin/combined-entrypoint
RUN chmod 0755 /usr/local/bin/combined-entrypoint
ENV CS_BIND=0.0.0.0:8080 \
    CS_DATABASE_URL=sqlite:///app/data/crabscheduler.db \
    CS_SCRIPTS_DIR='{"default":"/app/scripts"}' \
    CS_SCRIPT_RELEASE_DIR=/app/data/script-releases \
    CS_WEB_DIR=/app/web/dist \
    CS_SERVER_URL=http://127.0.0.1:8080 \
    CS_AGENT_RELEASE_DIR=/app/agent-data/script-releases
USER crabscheduler
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/combined-entrypoint"]
