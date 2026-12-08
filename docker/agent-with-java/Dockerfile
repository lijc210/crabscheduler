# Agent 基础镜像与 JDK 版本都由构建参数控制，可按需覆盖：
#   --build-arg CS_AGENT_TAG=<Agent 镜像 tag>
#   --build-arg CS_JAVA_TAG=<eclipse-temurin tag，如 25-jdk-noble>
# JDK image supports running applications and compiling Java source files.
ARG CS_AGENT_TAG=latest
ARG CS_JAVA_TAG=11-jdk-noble
FROM ghcr.io/lijc210/crabscheduler-agent:${CS_AGENT_TAG} AS agent-base

FROM eclipse-temurin:${CS_JAVA_TAG}

COPY --from=agent-base /usr/local/bin/crabscheduler-agent /usr/local/bin/crabscheduler-agent
# tini 以 PID 1 回收任务脚本派生的孤儿进程；从 Agent 基础镜像一并拷来，
# 运行时不再需要 --init。bookworm 的 glibc 低于这个基础镜像，向后兼容。
COPY --from=agent-base /usr/bin/tini /usr/bin/tini

# 与官方 Agent 镜像对齐的网络排障工具（官方镜像在 runtime 阶段内置同一组包）。
RUN apt-get update \
    && apt-get install -y --no-install-recommends \
       curl wget iputils-ping telnet netcat-openbsd dnsutils iproute2 procps \
    && rm -rf /var/lib/apt/lists/*

RUN groupadd --gid 10001 crabscheduler \
    && useradd --uid 10001 --gid crabscheduler --create-home --home-dir /home/crabscheduler crabscheduler \
    && install -d --owner=crabscheduler --group=crabscheduler /app /data/crabscheduler-agent

WORKDIR /app

VOLUME ["/data/crabscheduler-agent"]
USER crabscheduler
ENTRYPOINT ["tini", "--", "crabscheduler-agent"]
