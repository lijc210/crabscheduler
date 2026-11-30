# JDK image supports running applications and compiling Java source files.
FROM eclipse-temurin:25-jdk-noble

COPY --from=ghcr.io/lijc210/crabscheduler-agent:latest /usr/local/bin/cs-agent /usr/local/bin/cs-agent

RUN groupadd --gid 10001 crabscheduler \
    && useradd --uid 10001 --gid crabscheduler --create-home --home-dir /home/crabscheduler crabscheduler \
    && install -d --owner=crabscheduler --group=crabscheduler /app /app/agent-data

WORKDIR /app

ENV CS_AGENT_DATA_DIR=/app/agent-data

VOLUME ["/app/agent-data"]
USER crabscheduler
ENTRYPOINT ["cs-agent"]
