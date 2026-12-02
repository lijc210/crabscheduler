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

两个镜像都以 `/app/agent-data` 作为 Agent 数据目录（通过 `CS_AGENT_DATA_DIR` 设定），并声明
了对应的卷；运行时用户为 `crabscheduler`（uid/gid 10001），入口统一为 `crabscheduler-agent`。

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
Server，以及与 Server 相同的 `CS_AGENT_TOKEN`。

```bash
docker run -d --name crabscheduler-agent-python \
  -v "$PWD/cs-agent.toml:/app/cs-agent.toml:ro" \
  -e CS_SERVER_URL=http://<server-host>:8080 \
  -v crabscheduler-agent-data:/app/agent-data \
  crabscheduler-agent-python:latest
```

`cs-agent.toml` 提供令牌、节点名、并发容量与标签；`server_url` 在文件里通常写
`http://127.0.0.1:8080`，容器内它指向容器自己，所以用 `-e CS_SERVER_URL=...` 覆盖——环境变量
优先于文件。

### 环境变量

环境变量优先于 `cs-agent.toml`，适合在 `docker run -e` 里覆盖单项；完整配置项见根目录
`cs-agent.toml.example`。

| 变量                | 说明                               | 默认值                              |
| ------------------- | ---------------------------------- | ----------------------------------- |
| `CS_SERVER_URL`     | 控制端地址                         | `http://127.0.0.1:8080`             |
| `CS_AGENT_TOKEN`    | 与 Server 一致的随机令牌           | `dev-agent-token-change-me`（占位） |
| `CS_AGENT_DATA_DIR` | Agent 数据根目录，发布缓存位于其下 | 镜像内为 `/app/agent-data`          |
| `CS_AGENT_NAME`     | 节点名称，控制台按名称+主机名识别  | 容器主机名                          |
| `CS_AGENT_CAPACITY` | 并发容量，取值 1–256               | `8`                                 |
| `CS_AGENT_LABELS`   | 调度标签，JSON 字符串数组          | `["env=dev","zone=local"]`          |
| `CS_LOG`            | 日志级别或过滤规则                 | `info`                              |

运行后可在控制台「执行节点」看到新节点。需要注意，脚本版本同步只允许 HTTPS 或回环地址的明文
HTTP；如果 Agent 通过容器网络以明文 HTTP 连接 Server，已发布版本不会同步，需要在 Server 前
配置 TLS 反向代理。

## 相关文件

- `../Dockerfile`：Server / Agent 正式镜像（`agent`、`server` 两个 target），由 CI 发布到 GHCR。
- `../docker-compose.yml`：分体部署编排，直接使用上面的正式镜像。
