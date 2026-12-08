# Agent 增强镜像构建说明

`agent-with-*` 是在官方 Agent 镜像基础上叠加运行环境的执行节点镜像，用于运行需要 Java /
Python 或容器运维能力的脚本任务。镜像不在 CI 中发布，需要时在部署机上构建；Agent 代码只有一份，
升级只需改构建参数，不必重新编译 Rust。

| 目录                 | 基础镜像                         | 附加运行时                         | 适用场景                         |
| -------------------- | -------------------------------- | ---------------------------------- | -------------------------------- |
| `agent-with-python/` | `python:${CS_PYTHON_TAG}`        | Python 3.12 + `uv`（默认，可覆盖） | 运行 Python 任务                 |
| `agent-with-java/`   | `eclipse-temurin:${CS_JAVA_TAG}` | JDK 11（默认，可覆盖）             | 运行或编译 Java，含发布 JAR      |
| `agent-with-docker/` | 官方 Agent 镜像直接叠加          | Docker CLI（默认 27）+ docker 组   | 容器运维脚本（重启、查询、日志） |

所有镜像内置同一组网络排障工具：`curl` / `wget` / `ping` / `telnet` / `nc` / `dig` / `nslookup` /
`ip` / `ss` / `ps`。官方 Agent 镜像在 runtime 阶段统一安装，Server 同样继承；`agent-with-java` /
`agent-with-python` 各自安装同款包（基础镜像不继承官方镜像的层），`agent-with-docker` 直接继承。
注意 `ping` 依赖 `CAP_NET_RAW`，Docker 默认授予该能力；收紧 capabilities 的环境里会报
`Operation not permitted`，与镜像无关。

## 方式一：docker compose（推荐）

变体在 `docker-compose.variants.yml` 中，由 `docker-compose.yml` 顶层 `include` 引入
（需要 Docker Compose v2.20+），与主文件的服务在同一网络里。在仓库根目录的 `.env` 里
配好版本（不配则用默认值），然后：

```bash
cp .env.example .env               # 填 CS_AGENT_TOKEN 等必填项；按需取消注释版本变量
docker compose --profile agent-python up -d --build   # 或 agent-java / agent-docker
```

`.env` 里可用的版本变量（默认值见 `docker-compose.variants.yml`）：

```bash
# CS_PYTHON_TAG=3.12-slim-trixie
# CS_JAVA_TAG=11-jdk-noble
# CS_DOCKER_TAG=27-cli
# CS_DOCKER_GID=0     # 仅 agent-docker：宿主 socket 属组，默认 0 只适合桌面运行时（见下节）
```

### Docker 变体的 socket 权限


```bash
# Linux 宿主
CS_DOCKER_GID=$(stat -c '%g' /var/run/docker.sock)
# Docker Desktop / OrbStack / Colima：socket 属于 root:root
CS_DOCKER_GID=0
# 不确定时从容器里看（宿主是 macOS 时 stat 看到的是你自己那份 socket）
docker run --rm -v /var/run/docker.sock:/var/run/docker.sock alpine:3 stat -c '%g' /var/run/docker.sock
```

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
#   --build-arg CS_DOCKER_GID=$(stat -c '%g' /var/run/docker.sock)   # 仅 agent-with-docker
```

`CS_DOCKER_GID` 与 compose 用的是同一个名字，手动构建不传时默认 `0`（只适合 Docker Desktop / OrbStack /
Colima）；运行期记得让容器也拿到这个组（`--group-add "$CS_DOCKER_GID"`）。
