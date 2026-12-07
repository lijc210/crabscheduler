# 在官方 Agent 镜像上叠加 Docker CLI，用于执行容器运维脚本（重启 / 查询 / 日志等）。
# 版本都由构建参数控制，可按需覆盖：
#   --build-arg CS_AGENT_TAG=<Agent 镜像 tag>
#   --build-arg CS_DOCKER_TAG=<docker 官方镜像 tag，如 cli 跟随最新>
# The agent base image tag comes from the CS_AGENT_TAG build arg.
ARG CS_AGENT_TAG=latest
ARG CS_DOCKER_TAG=27-cli

# docker CLI 取自官方 cli 镜像的静态二进制。COPY --from 不支持展开变量，
# 所以先用一个 stage 承接（FROM 支持展开），再按 stage 名复制。
FROM docker:${CS_DOCKER_TAG} AS docker-cli

FROM ghcr.io/lijic210/crabscheduler-agent:${CS_AGENT_TAG}

COPY --from=docker-cli /usr/local/bin/docker /usr/local/bin/docker

# 全局 ARG 不会自动进入 stage，这里重新声明。
# 容器内 docker 组的 gid 必须与宿主 /var/run/docker.sock 的属组一致，否则访问
# socket 会 permission denied。宿主 gid 不是 999 时，用
#   --build-arg DOCKER_GID=$(stat -c '%g' /var/run/docker.sock)
# 重建，或在 compose 里用 group_add 覆盖。
ARG DOCKER_GID=999

USER root
RUN groupadd --gid "$DOCKER_GID" docker 2>/dev/null || true \
    && usermod -aG "$DOCKER_GID" crabscheduler
USER crabscheduler
# 与其他变体保持一致：显式声明入口，不依赖基础镜像的隐式继承。
ENTRYPOINT ["tini", "--", "crabscheduler-agent"]
