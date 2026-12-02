# 🦀 Crabscheduler

简体中文 | [English](README.en.md)

基于 Rust 的分布式任务调度系统：**统一调度 + 远程任务执行 + Web 可视化管理**。

- 控制节点 `cs-server`：调度引擎、任务/节点管理、Agent 通信、静态前端托管
- 执行节点 `cs-agent`：自动注册、心跳、拉取任务、执行命令、回传结果
- 管理界面 `web`：Vue 3 + Vuetify 3 + Vite + TypeScript，自适应，移动端友好

## 特性

- **调度**：控制台新建任务可选 Cron（5/6 段）或固定间隔（`30s` / `5m` / `2h` / `1d`），也可手动触发
- **分发**：Agent 主动长轮询，服务端以租约（lease）方式原子分配任务
- **常驻任务**：保持一个常驻进程运行，异常退出自动重启；禁用或正常退出后保持停止
- **节点选择**：按指定节点、标签或全部匹配节点执行；不选择时自动分配
- **工作流**：多个步骤串行执行，前一步成功才会进入下一步
- **故障恢复**：租约过期自动标记失败；心跳超时的节点显示为离线
- **并发控制**：单任务并发上限在 SQL 层原子校验，避免超发
- **可观测**：结构化日志、执行输出捕获（默认每流 256 KiB，可配置）、执行节点与服务端节点的实时日志、运行中执行的实时输出、仪表盘统计
- **零外部依赖**：SQLite + 内嵌迁移，无需另装数据库

## 架构

```mermaid
flowchart LR
    subgraph Web["Web 控制台"]
        UI[任务 / 执行记录 / 节点]
    end

    subgraph Server["cs-server 控制平面"]
        API[HTTP API /api/v1]
        SCHED[调度循环]
        STORE[(SQLite)]
    end

    subgraph Agents["执行节点"]
        A1[cs-agent A]
        A2[cs-agent B]
    end

    UI -->|REST| API
    SCHED --> STORE
    API --> STORE
    A1 -->|注册 / 心跳 / 拉取 / 回传| API
    A2 -->|注册 / 心跳 / 拉取 / 回传| API
```

调度循环每秒扫描到期任务并按并发上限入队；Agent 通过长轮询领取任务（`queued → running`），
在本地执行后回传结果。完整流程与状态机见 [`AGENTS.md`](AGENTS.md#架构与执行流程)。

## 快速开始

### Docker Compose

需要 Docker 与 Docker Compose v2。先准备配置：

```bash
cp .env.server.example .env.server
cp .env.agent.example .env.agent
```

在 `.env.server` 中填写 `CS_ADMIN_USERNAME` 和 `CS_ADMIN_PASSWORD`，并在两个文件中填写
**相同的随机** `CS_AGENT_TOKEN`（建议分别用 `openssl rand -hex 32` 生成）。然后运行：

```bash
docker compose up -d --build
docker compose ps
```

打开 <http://127.0.0.1:8080>。若本机 8080 已被占用：

```bash
CS_HOST_PORT=18080 docker compose up -d
```

镜像默认使用 `latest`。需要固定 Server / Agent 版本时，通过 `CS_SERVER_TAG` 和
`CS_AGENT_TAG` 指定（也可写入项目根 `.env`）：

```bash
CS_SERVER_TAG=0.1.0 CS_AGENT_TAG=0.1.0 docker compose up -d
```

这两个变量是 Compose 插值，不会从 `.env.server` / `.env.agent` 读取。

控制台默认只绑定宿主机回环地址。远程访问请使用 HTTPS 反向代理，保留浏览器访问的
`Host`，并在 `.env.server` 中设置 `CS_AUTH_COOKIE_SECURE=true`。

容器部署固定以生产模式运行：`ENV=dev` 要求监听回环地址，无法与端口映射共存。
分体部署中 Agent 默认通过明文 HTTP 连接 Server，而脚本版本同步只允许 HTTPS 或回环
HTTP；需要使用发布脚本时，请在 Server 前配置 TLS 反向代理。

### 独立二进制包

每次 GitHub Release 会附带 macOS（Intel / Apple 芯片）、Linux（x86_64 / ARM64）和 Windows（x86_64）压缩包。包内包含 `crabscheduler-server` 和 `crabscheduler-agent` 两个可执行文件，以及前端静态文件和配置示例。解压后：

```bash
cp .env.server.example .env.server
cp .env.agent.example .env.agent
# 配置管理员账号，并在两个文件中设置相同的 CS_AGENT_TOKEN
./crabscheduler-server   # 终端 1：控制平面
./crabscheduler-agent    # 终端 2：执行节点
```

两个程序分别启动控制平面和执行节点，Windows 使用对应的 `.exe` 文件。Server 和 Agent 会从当前工作目录读取各自的 `.env.server` / `.env.agent` 配置。

Server 与 Agent 需要同时升级：协议版本过旧的 Agent 会被服务端拒绝上报（控制台在「Agent 版本」处标出「版本过旧」），而不是静默失联。

### 本地开发

环境要求：Rust stable、Node.js ≥ 20。

```bash
# 1. 准备配置
cp .env.server.example .env.server
cp .env.agent.example .env.agent

# 2. 启动控制平面（终端 1）
cargo run -p cs-server

# 3. 启动一个执行节点（终端 2）
cargo run -p cs-agent

# 4. 启动前端开发服务器（终端 3）
cd web && npm install && npm run dev
```

打开 <http://localhost:5173>，用配置的管理员账号登录，再创建一个间隔任务试试。
生产模式下前端由服务端托管：

```bash
make web-build
cargo run -p cs-server --release   # http://127.0.0.1:8080
```

服务端会托管 `CS_WEB_DIR`（默认 `web/dist`），未匹配路径回退到 `index.html`，
Vue Router 的 history 模式可直接工作。

## 配置

`cs-server` 读取 `.env.server`，`cs-agent` 读取 `.env.agent`；已设置的进程环境变量优先于文件。
旧版共用的 `.env` 不再作为应用配置读取；若曾通过 Compose 的 `.env` 设置 `CS_HOST_PORT`，请改为
在启动时传入。Compose 的 `CS_HOST_PORT`、`CS_SERVER_TAG`、`CS_AGENT_TAG` 属于宿主机侧插值，
也不会从这两个文件读取。不要把管理员凭据放进 `.env.agent`。完整配置与行为说明见
[`AGENTS.md`](AGENTS.md#运行时行为)。

| 变量                                      | 归属   | 默认值                     | 说明                                 |
| ----------------------------------------- | ------ | -------------------------- | ------------------------------------ |
| `CS_BIND`                                 | server | `127.0.0.1:8080`           | HTTP 监听地址                        |
| `CS_ADMIN_USERNAME` / `CS_ADMIN_PASSWORD` | server | —                          | 内置管理员，非 dev 模式必填          |
| `CS_AUTH_COOKIE_SECURE`                   | server | `false`                    | HTTPS 部署时设为 `true`              |
| `CS_AGENT_TOKEN`                          | 共用   | —                          | Server 与 Agent 相同的随机令牌       |
| `CS_SCRIPTS_DIR`                          | server | `{"default":"scripts"}`    | 工作空间 ID → 脚本目录的 JSON 对象   |
| `CS_SERVER_DATA_DIR`                      | server | `data`                     | 数据目录：数据库、发布文件、备份     |
| `CS_BACKUP_DIR`                           | server | `data/backups`             | YAML 配置备份目录                    |
| `CS_WEB_DIR`                              | server | `web/dist`                 | 前端构建产物目录                     |
| `CS_SERVER_URL`                           | agent  | `http://127.0.0.1:8080`    | 控制平面地址                         |
| `CS_AGENT_DATA_DIR`                       | agent  | `data/agent`               | Agent 数据目录，发布脚本缓存存放于此 |
| `CS_AGENT_NAME`                           | agent  | 主机名                     | 节点名称                             |
| `CS_AGENT_CAPACITY`                       | agent  | `4`                        | 启动并发容量（1–256）                |
| `CS_AGENT_LABELS`                         | agent  | `["env=dev","zone=local"]` | 任务匹配标签（JSON 字符串数组）      |
| `CS_LOG`                                  | 共用   | `info`                     | tracing 过滤规则                     |
| `ENV`                                     | server | —                          | 设为 `dev` 时免登录，仅限回环地址    |

请用 `openssl rand -hex 32` 分别生成管理员密码与 Agent 令牌。

## 功能说明

- **控制台账号**：内置管理员来自环境变量；管理员可创建普通用户，授予只读/读写权限及空间、
  节点、标签授权。空间与节点授权用于筛选可见数据，不构成 Agent 执行沙箱。
- **多工作空间**：`CS_SCRIPTS_DIR` 配置多个「ID → 目录」，任务、脚本、运行记录按空间隔离；
  Agent 只注册一个全局节点身份并自动发现所有空间。
- **脚本版本与发布**：支持 Git 工作区或普通目录，提交版本后按版本发布，Agent 后台增量同步；
  已入队运行锁定版本，回滚只需重新发布旧版本。
- **任务运行时**：可配置 Python、Java 等全局运行时及默认参数，任务可覆盖参数与环境变量；
  参数由 Agent 逐项传给进程，不经 Shell。
- **失败重试**：任务和工作流步骤可配置最多尝试次数、重试间隔与固定/指数退避；失败或超时后
  由服务端延迟重新排队，取消、停用或常驻任务不参与重试。
- **任务分组**：普通任务可归入单级分组，任务列表按分组分段展示并支持筛选；分组可重命名、
  排序和删除，删除非空分组时可将任务移到未分组。分组只影响组织与展示，不影响调度。
- **回调通知**：任务状态变化可推送到 Webhook（`started` / `succeeded` / `failed`），
  失败按退避重试，投递结果不影响任务状态。
- **工作流与备份**：工作流按步骤串行执行；「管理节点」支持任务、工作流、参数和用户的
  YAML 备份与恢复。
- **执行日志**：Agent 按配置截断并回传 stdout/stderr，服务端按工作空间落盘；可设置执行记录、
  服务端版本和 Agent 本地版本的保留策略。
- **实时输出**：执行详情分「输出」与「实时」两个页签。运行中的执行边跑边推 stdout/stderr，
  stderr 标红，默认自动滚动并可暂停；日志只在打开页签时按需推送、只存内存，节点回传结果或进程
  结束时立即丢弃，事后仍以「输出」页签的归档结果为准。三处日志面板的时间戳统一为本地时间
  `2026/12/02 15:39:07`。
- **执行记录**：分「定时任务记录」「常驻任务记录」「工作流任务记录」三个页签，页面标题与顶部标题
  随页签切换；「管理节点」同样按「用户管理 / 参数配置 / 服务端节点」显示对应标题。
- **节点管理**：管理员可全局停止/恢复节点接收任务、调整并发容量、清理已离线退役节点。
- **服务端节点**：「管理节点 → 服务端节点」按执行节点的样式列出控制平面进程自身——主机名、监听地址、
  运行状态、启动时间与已运行时长、版本、工作空间数、在线执行节点数、执行中与排队任务数，每 30 秒
  自动刷新。点击节点名旁的图标查看该进程的运行日志（仅存内存，最近 2000 行，重启后清空）。

各项的边界条件、存储位置与升级迁移细节见 [`AGENTS.md`](AGENTS.md#运行时行为)。

## API

所有接口位于 `/api/v1`，JSON 字段为 camelCase，时间均为 UTC RFC3339。服务端提供：

- 交互式 API 文档：`/doc`
- OpenAPI 3.1 规范：`/api-docs/openapi.json`（可导入 Apifox、Postman 等）

多工作空间接口可在路径前加 `/workspaces/{id}`，不加前缀时使用默认空间。
完整接口表见 [`AGENTS.md`](AGENTS.md#api-概览)。

## 开发命令

```bash
make help         # 查看所有命令
make check        # cargo check + 前端类型检查
make test         # Rust 单元/集成测试
make clippy       # clippy（-D warnings）
make fmt          # rustfmt
make build        # 构建 Rust 与前端
make web-build    # 只构建前端
make run          # 启动控制平面
make agent        # 启动执行节点
make web-dev      # 前端开发服务器（代理 /api 到 8080）
```

## Roadmap

<!--- [ ] Agent ↔ Server 的 gRPC 双向流（更低延迟的推送与日志流）-->

<!--- [ ] PostgreSQL 支持与迁移适配-->

<!--- [ ] 完整 RBAC 与审计日志-->

- [ ] 步骤依赖编排（DAG）

<!--- [ ] 多调度中心选主（leader election）。-->

- [ ] Kubernetes 部署清单（Helm / manifests）

## License

Apache License
