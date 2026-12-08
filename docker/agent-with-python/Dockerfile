# Agent 基础镜像与 Python 版本都由构建参数控制，可按需覆盖：
#   --build-arg CS_AGENT_TAG=<Agent 镜像 tag>
#   --build-arg CS_PYTHON_TAG=<python 官方镜像 tag，如 3.13-slim-trixie>
# BuildKit 不支持在 COPY --from 中展开变量，故用中间 stage 中转（官方建议写法）。
ARG CS_AGENT_TAG=latest
ARG CS_PYTHON_TAG=3.12-slim-trixie
FROM ghcr.io/lijc210/crabscheduler-agent:${CS_AGENT_TAG} AS agent-base

FROM python:${CS_PYTHON_TAG}
COPY --from=ghcr.io/astral-sh/uv:latest /uv /uvx /bin/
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

# 预装 pyproject.toml 声明的运行时依赖到 /app/.venv；只有 pyproject.toml 变化时才重新执行该层。
# uv 下载缓存通过 BuildKit cache mount 跨构建复用，且不会写入镜像层。
# Install runtime dependencies declared in pyproject.toml into /app/.venv.
# venv 只用基础镜像自带的解释器（UV_PYTHON_PREFERENCE=only-system），不复制
# .python-version：钉死的版本会让 uv 去下载受管 Python，而不是用镜像自带的解释器。
COPY pyproject.toml ./
RUN --mount=type=cache,target=/root/.cache/uv \
    uv sync --no-dev

ENV PATH="/app/.venv/bin:${PATH}" \
    UV_CACHE_DIR=/data/crabscheduler-agent/uv-cache \
    UV_PYTHON_PREFERENCE=only-system \
    PYTHONDONTWRITEBYTECODE=1 \
    PYTHONUNBUFFERED=1

VOLUME ["/data/crabscheduler-agent"]
USER crabscheduler
ENTRYPOINT ["tini", "--", "crabscheduler-agent"]
