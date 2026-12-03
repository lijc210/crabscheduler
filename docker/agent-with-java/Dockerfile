# Agent 基础镜像版本由构建参数 CS_AGENT_TAG 指定，默认 latest，可用 --build-arg 固定版本。
# BuildKit 不支持在 COPY --from 中展开变量，故用中间 stage 中转（官方建议写法）。
# The agent base image tag comes from the CS_AGENT_TAG build arg.
ARG CS_AGENT_TAG=latest
FROM ghcr.io/lijc210/crabscheduler-agent:${CS_AGENT_TAG} AS agent-base

# JDK image supports running applications and compiling Java source files.
FROM eclipse-temurin:11-jdk-noble

COPY --from=agent-base /usr/local/bin/crabscheduler-agent /usr/local/bin/crabscheduler-agent

RUN groupadd --gid 10001 crabscheduler \
    && useradd --uid 10001 --gid crabscheduler --create-home --home-dir /home/crabscheduler crabscheduler \
    && install -d --owner=crabscheduler --group=crabscheduler /app /data/crabscheduler-agent

WORKDIR /app

VOLUME ["/data/crabscheduler-agent"]
USER crabscheduler
ENTRYPOINT ["crabscheduler-agent", "--config", "/app/cs-agent.toml"]
