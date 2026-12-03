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

两个镜像都以 `/data/crabscheduler-agent` 作为 Agent 数据目录（内置默认即此值，无需
在 `cs-agent.toml` 中额外设置），并声明了对应的卷；运行时用户为 `crabscheduler`
（uid/gid 10001），入口统一为 `crabscheduler-agent`。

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
Server，以及与 Server 相同的 `token`（写在挂载的 `cs-agent.toml` 中）。

```bash
docker run -d --name crabscheduler-agent-python \
  -v "$PWD/cs-agent.toml:/app/cs-agent.toml:ro" \
  -v crabscheduler-agent-data:/data/crabscheduler-agent \
  crabscheduler-agent-python:latest
```

镜像入口已固定 `--config /app/cs-agent.toml`，挂载的文件必须放在该路径，不要在镜像名后重复
传 `--config`。`cs-agent.toml` 提供令牌、节点名、并发容量、标签、`server_url` 和 `data_dir`；
容器内请把 `server_url` 改成可达的 Server 地址（`data_dir` 默认值即挂载点
`/data/crabscheduler-agent`，无需额外设置）。程序不读取
`CS_*`、`ENV` 或 `RUST_LOG` 等环境变量，所以 `-e` 不会覆盖 TOML；完整配置项见根目录
`cs-agent.toml.example`。

运行后可在控制台「执行节点」看到新节点。需要注意，脚本版本同步只允许 HTTPS 或回环地址的明文
HTTP；如果 Agent 通过容器网络以明文 HTTP 连接 Server，已发布版本不会同步，需要在 Server 前
配置 TLS 反向代理，并把主机加入 `cs-agent.toml` 的 `allow_plaintext_release_hosts`。

## 相关文件

- `../Dockerfile`：Server / Agent 正式镜像（`agent`、`server` 两个 target），由 CI 发布到 GHCR。
- `../docker-compose.yml`：分体部署编排，直接使用上面的正式镜像。
