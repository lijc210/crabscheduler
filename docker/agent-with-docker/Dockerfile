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

FROM ghcr.io/lijc210/crabscheduler-agent:${CS_AGENT_TAG}

COPY --from=docker-cli /usr/local/bin/docker /usr/local/bin/docker

# 全局 ARG 不会自动进入 stage，这里重新声明。
# socket 的属组用一个变量贯穿构建和运行：compose 把 CS_DOCKER_GID 同时传给
# --build-arg（镜像内建 docker 组并加入 crabscheduler）和 group_add（运行期补充组），
# 两处永远同值，只需设一个变量。真正决定权限的是运行期的 group_add（内核只认数字
# gid），镜像内的组负责 `id` 显示组名，以及不带 compose 的 `docker run` 直接可用。
# 默认 0 只对 Docker Desktop / OrbStack / Colima 成立（socket 属于 root:root）；
# Linux 上要用 `stat -c '%g' /var/run/docker.sock`（常见 998 / 999）。
ARG CS_DOCKER_GID=0

USER root
RUN groupadd --gid "$CS_DOCKER_GID" docker 2>/dev/null || true \
    && usermod -aG "$CS_DOCKER_GID" crabscheduler
USER crabscheduler
# 与其他变体保持一致：显式声明入口，不依赖基础镜像的隐式继承。
ENTRYPOINT ["tini", "--", "crabscheduler-agent"]
