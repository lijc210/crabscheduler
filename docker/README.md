# Agent 增强镜像构建说明

`agent-with-*` 是在官方 Agent 镜像基础上叠加运行环境的执行节点镜像，用于运行需要 Java /
Python 或容器运维能力的脚本任务。镜像不在 CI 中发布，需要时在部署机上构建；Agent 代码只有一份，
升级只需改构建参数，不必重新编译 Rust。

| 目录                 | 基础镜像                         | 附加运行时                         | 适用场景                         |
| -------------------- | -------------------------------- | ---------------------------------- | -------------------------------- |
| `agent-with-python/` | `python:${CS_PYTHON_TAG}`        | Python 3.12 + `uv`（默认，可覆盖） | 运行 Python 任务                 |
| `agent-with-java/`   | `eclipse-temurin:${CS_JAVA_TAG}` | JDK 11（默认，可覆盖）             | 运行或编译 Java，含发布 JAR      |
| `agent-with-docker/` | 官方 Agent 镜像直接叠加          | Docker CLI（默认 27）+ docker 组   | 容器运维脚本（重启、查询、日志） |

## 方式一：docker compose（推荐）

变体在独立的 `docker-compose.variants.yml` 中，与主 compose 合并使用（服务才在同一网络里）。
在仓库根目录的 `.env` 里配好版本（不配则用默认值），然后：

```bash
cp .env.example .env               # 填 CS_AGENT_TOKEN 等必填项；按需取消注释版本变量
docker compose -f docker-compose.yml -f docker-compose.variants.yml \
  --profile agent-python up -d --build   # 或 agent-java / agent-docker
```

`.env` 里可用的版本变量（默认值见 `docker-compose.variants.yml`）：

```bash
# CS_PYTHON_TAG=3.12-slim-trixie
# CS_JAVA_TAG=11-jdk-noble
# CS_DOCKER_TAG=27-cli
# CS_DOCKER_GID=999   # Docker 变体：对齐宿主 socket 属组，stat -c '%g' /var/run/docker.sock
```

注意：变体与官方 Agent 同时启用会并存为多个节点（各自独立的命名卷）。多个变体并存时，
注释掉 `.env` 里的 `CS_AGENT_NAME`，让每个变体用自己的默认节点名（`crabscheduler-agent-python`
等），否则会以同一个名字注册。Docker 变体需在合并命令里加 `--profile agent-docker`，
socket 挂载与 `group_add` 已写在服务定义里。

## 方式二：docker build 手动构建

在仓库根目录执行，用 `.` 作为构建上下文：

```bash
docker build -f docker/agent-with-python/Dockerfile -t crabscheduler-agent-python:local .
docker build -f docker/agent-with-java/Dockerfile   -t crabscheduler-agent-java:local   .
docker build -f docker/agent-with-docker/Dockerfile -t crabscheduler-agent-docker:local .

# 语言 / CLI 版本用构建参数覆盖，与 CS_AGENT_TAG 用法一致：
#   --build-arg CS_PYTHON_TAG=3.13-slim-trixie
#   --build-arg CS_JAVA_TAG=25-jdk-noble
#   --build-arg CS_DOCKER_TAG=cli        # 跟随最新；默认 27-cli
#   --build-arg CS_AGENT_TAG=<Agent 镜像版本，默认 latest>
```
