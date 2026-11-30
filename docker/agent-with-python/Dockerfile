FROM python:3.12-slim-trixie
COPY --from=ghcr.io/astral-sh/uv:latest /uv /uvx /bin/
COPY --from=ghcr.io/lijc210/crabscheduler-agent:latest /usr/local/bin/cs-agent /usr/local/bin/cs-agent

RUN groupadd --gid 10001 crabscheduler \
    && useradd --uid 10001 --gid crabscheduler --create-home --home-dir /home/crabscheduler crabscheduler \
    && install -d --owner=crabscheduler --group=crabscheduler /app /app/agent-data

WORKDIR /app

ENV CS_AGENT_DATA_DIR=/app/agent-data \
    UV_CACHE_DIR=/app/agent-data/uv-cache \
    PYTHONDONTWRITEBYTECODE=1 \
    PYTHONUNBUFFERED=1

VOLUME ["/app/agent-data"]
USER crabscheduler
ENTRYPOINT ["cs-agent"]
