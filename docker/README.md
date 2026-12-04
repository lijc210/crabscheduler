# Agent 增强镜像构建说明

`agent-with-*` 是在官方 Agent 镜像基础上叠加语言运行时的执行节点镜像，用于运行需要
Java / Python 的脚本任务。镜像本身不编译 Rust：`crabscheduler-agent` 二进制直接从
`ghcr.io/lijc210/crabscheduler-agent:<版本>` 的 `/usr/local/bin/crabscheduler-agent` 复制过来。

这些镜像**不在 CI 中发布**，需要时在本机构建。Agent 只有一份代码：升级 Agent 只需改动构建
参数 `CS_AGENT_TAG`，不必重新编译 Rust。

## 镜像一览

| 目录                 | 基础镜像                       | 附加运行时         | 适用场景                    |
| -------------------- | ------------------------------ | ------------------ | --------------------------- |
| `agent-with-java/`   | `eclipse-temurin:11-jdk-noble` | JDK 11             | 运行或编译 Java，含发布 JAR |
| `agent-with-python/` | `python:3.12-slim-trixie`      | Python 3.12 + `uv` | 运行 Python 任务            |

两个镜像都以 `/data/crabscheduler-agent` 作为 Agent 数据目录（内置默认即此值，无需设置
`CS_DATA_DIR`），并声明了对应的卷；运行时用户为 `crabscheduler`（uid/gid 10001），入口统一为
`crabscheduler-agent`。

官方 Agent 镜像的入口是 `tini -- crabscheduler-agent`，`tini` 以 PID 1 的身份
回收任务脚本派生的孤儿进程（脚本常把辅助进程放到后台，父进程退出后它们会挂到 PID 1，
没人 `wait` 就会一直留在僵尸状态）。这两个镜像只复制了二进制、没有带 `tini`，所以运行时
请加 `--init`，让 Docker 在 PID 1 位置放一个 init 进程。

## 构建

在**仓库根目录**执行，用 `.` 作为构建上下文：

```bash
docker build -f docker/agent-with-python/Dockerfile -t crabscheduler-agent-python:latest .
docker build -f docker/agent-with-java/Dockerfile   -t crabscheduler-agent-java:latest   .
```

### 指定 Agent 版本

基础 Agent 镜像的标签由构建参数 `CS_AGENT_TAG` 控制，默认 `latest`：

```bash
docker build -f docker/agent-with-python/Dockerfile \
  --build-arg CS_AGENT_TAG=0.1.0-rc.2 \
  -t crabscheduler-agent-python:0.1.0-rc.2 .
```

版本的对应关系是 git tag 去掉前缀 `v`，例如 `v0.1.0-rc.2` → `0.1.0-rc.2`。

> 注意：发布工作流只在**非预发布**的 Release 上推送 `latest`
> （`enable=${{ !github.event.release.prerelease }}`）。如果 ghcr 上还没有 `latest` 标签，
> 默认构建会直接报 `ghcr.io/lijc210/crabscheduler-agent:latest: not found`，此时请显式指定
> 一个已存在的版本。

### 为什么有一个 `agent-base` stage

BuildKit 不支持在 `COPY --from` 里展开变量，直接写
`COPY --from=ghcr.io/.../crabscheduler-agent:${CS_AGENT_TAG}` 会报：

```
variable expansion is not supported for --from
```

因此这两个 Dockerfile 都采用官方建议的写法 —— 全局 `ARG` 声明在第一个 `FROM` 之前，用中间
stage 承接：

```dockerfile
ARG CS_AGENT_TAG=latest
FROM ghcr.io/lijc210/crabscheduler-agent:${CS_AGENT_TAG} AS agent-base

FROM python:3.12-slim-trixie
COPY --from=agent-base /usr/local/bin/crabscheduler-agent /usr/local/bin/crabscheduler-agent
```

`FROM` 指令是支持变量展开的，容器镜像再按 stage 名复制。修改 Dockerfile 时请保留这个结构。

### 多架构构建

```bash
docker buildx build \
  --platform linux/amd64,linux/arm64 \
  -f docker/agent-with-python/Dockerfile \
  --build-arg CS_AGENT_TAG=0.1.0-rc.2 \
  -t <registry>/crabscheduler-agent-python:0.1.0-rc.2 \
  --push .
```

多架构镜像无法 `--load` 到本机，本地验证请去掉 `--platform` 或用 `--push` 推到仓库。

### Python 依赖预装

`agent-with-python` 在构建时把**仓库根目录**的 `pyproject.toml` 和 `.python-version`
复制到 `/app`，再执行 `uv sync --no-dev` 把运行时依赖安装到 `/app/.venv`。镜像已把
`/app/.venv/bin` 放在 `PATH` 最前，任务中直接使用 `python` / `python3` 就能访问
预装依赖。

需要新增依赖时，编辑根目录的 `pyproject.toml` 后重新构建即可；`[dependency-groups]`
中声明的开发依赖不会装入镜像。依赖层使用 BuildKit cache mount 复用 `uv` 下载缓存，
缓存不会写入镜像层，重建时只需下载缺失的包；只有 `pyproject.toml` 与 `.python-version`
变化才会重新安装依赖。

## 运行

镜像只是换了个语言环境，Agent 的注册、心跳、领取任务逻辑与官方镜像完全一致：需要一个可达的
Server，以及与 Server 相同的令牌（`CS_AGENT_TOKEN`）。配置全部通过环境变量传入，不需要挂配置文件。

```bash
docker run -d --name crabscheduler-agent-python \
  --init \
  --stop-timeout 45 \
  -e CS_SERVER_URL=http://crabscheduler-server:8080 \
  -e CS_AGENT_TOKEN=<与 Server 相同的随机令牌> \
  -e CS_AGENT_NAME=crabscheduler-agent \
  -e CS_AGENT_CAPACITY=8 \
  -v crabscheduler-agent-data:/data/crabscheduler-agent \
  crabscheduler-agent-python:latest
```

`--init` 补上 `tini` 的角色（见上文）；`--stop-timeout 45` 对应 Agent 收到 SIGTERM 后最多
排空 30 秒的执行中任务 —— 默认的 10 秒会提前 `SIGKILL`，正在跑的任务结果就丢了。

配置走 `CS_*` 环境变量（`CS_SERVER_URL`、`CS_AGENT_TOKEN`、`CS_AGENT_NAME`、`CS_AGENT_CAPACITY`、
`CS_AGENT_LABELS`、`CS_LOG`、`CS_DATA_DIR`），完整清单见根目录 `.env.example` 与 README 的配置表。
镜像不读任何配置文件；`RUST_LOG` 不生效，日志级别只看 `CS_LOG`。

直接 `docker run` 这个镜像时以 `crabscheduler`（uid/gid 10001）运行（`docker compose` 里只有 Server
会用 `user:` 覆盖成宿主 uid，Agent 保持 10001）。因为不挂配置文件，Agent 对宿主只有一条要求：
**数据目录可写**。用命名卷时属主由镜像预置为 10001，无需处理；改成 bind mount 宿主目录时：

```bash
sudo mkdir -p agent-data && sudo chown -R 10001:10001 agent-data
```

运行后可在控制台「执行节点」看到新节点。需要注意，脚本版本同步只允许 HTTPS 或回环地址的明文
HTTP；如果 Agent 通过容器网络以明文 HTTP 连接 Server，已发布版本不会同步，需要在 Server 前
配置 TLS 反向代理，并把主机加入 `CS_AGENT_ALLOW_PLAINTEXT_RELEASE_HOSTS`。

## 相关文件

- `../Dockerfile`：Server / Agent 正式镜像（`agent`、`server` 两个 target），由 CI 发布到 GHCR。
- `../docker-compose.yml`：分体部署编排，直接使用上面的正式镜像。
