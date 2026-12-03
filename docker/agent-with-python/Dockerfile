# Agent 基础镜像版本由构建参数 CS_AGENT_TAG 指定，默认 latest，可用 --build-arg 固定版本。
# BuildKit 不支持在 COPY --from 中展开变量，故用中间 stage 中转（官方建议写法）。
# The agent base image tag comes from the CS_AGENT_TAG build arg.
ARG CS_AGENT_TAG=latest
FROM ghcr.io/lijc210/crabscheduler-agent:${CS_AGENT_TAG} AS agent-base

FROM python:3.12-slim-trixie
COPY --from=ghcr.io/astral-sh/uv:latest /uv /uvx /bin/
COPY --from=agent-base /usr/local/bin/crabscheduler-agent /usr/local/bin/crabscheduler-agent

RUN groupadd --gid 10001 crabscheduler \
    && useradd --uid 10001 --gid crabscheduler --create-home --home-dir /home/crabscheduler crabscheduler \
    && install -d --owner=crabscheduler --group=crabscheduler /app /data/crabscheduler-agent

WORKDIR /app

# 预装 pyproject.toml 声明的运行时依赖到 /app/.venv；只有这两个文件变化时才重新执行该层。
# uv 下载缓存通过 BuildKit cache mount 跨构建复用，且不会写入镜像层。
# Install runtime dependencies declared in pyproject.toml into /app/.venv.
COPY pyproject.toml .python-version ./
RUN --mount=type=cache,target=/root/.cache/uv \
    uv sync --no-dev

ENV PATH="/app/.venv/bin:${PATH}" \
    UV_CACHE_DIR=/data/crabscheduler-agent/uv-cache \
    PYTHONDONTWRITEBYTECODE=1 \
    PYTHONUNBUFFERED=1

VOLUME ["/data/crabscheduler-agent"]
USER crabscheduler
ENTRYPOINT ["crabscheduler-agent", "--config", "/app/cs-agent.toml"]
