# 🦀 Crabscheduler

基于 Rust 的分布式任务调度系统骨架：**统一调度 + 远程任务执行 + Web 可视化管理**。

- 控制平面 `cs-server`：调度引擎、任务/节点管理、Agent 通信、静态前端托管
- 执行节点 `cs-agent`：自动注册、心跳、拉取任务、执行 Shell 命令、回传结果
- 管理界面 `web`：Vue 3 + Vuetify 3 + Vite + TypeScript

> 这是一个可运行的工程骨架，核心链路（调度 → 分发 → 执行 → 回传 → 展示）已打通，
> 业务功能可按 `docs/architecture.md` 中的扩展点继续演进。

## 特性

- **调度**：控制台新建任务可选 Cron（5/6 段）或固定间隔（`30s` / `5m` / `2h` / `1d`）；仍可手动触发任务
- **分发**：Agent 主动轮询，服务端以租约（lease）方式原子分配任务
- **节点选择**：任务可选择多个候选执行节点，每次运行只由其中一个节点领取；不选择则自动分配。已有标签要求仍生效
- **故障恢复**：租约过期自动标记失败；心跳超时的节点显示为离线
- **并发控制**：单任务并发上限在 SQL 层原子校验，避免超发
- **可观测**：结构化日志（tracing）、执行输出捕获（单流上限 256 KB）、仪表盘统计
- **零外部依赖**：SQLite + 内嵌迁移，`cargo run` 即可启动

## 架构

```mermaid
flowchart LR
    subgraph Web["Web 控制台 (Vue 3 + Vuetify)"]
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
    SCHED -->|每秒检查到期任务| STORE
    API --> STORE
    A1 -->|注册 / 心跳 / 拉取| API
    A2 -->|注册 / 心跳 / 拉取| API
    A1 -->|执行结果| API
    A2 -->|执行结果| API
```

执行流程：

1. 调度循环每秒扫描启用中的 Cron/间隔任务，到期则按 `maxConcurrency` 入队；
2. Agent 轮询 `POST /api/v1/agent/poll`，服务端以租约原子领取任务（`queued → running`）；
3. Agent 在本地通过 `sh -c` 执行命令，超时会杀掉子进程；
4. Agent 回传 `POST /api/v1/agent/runs/result`，记录状态、退出码、输出与耗时；
5. 若 Agent 失联超过租约时间，服务端将运行标记为失败，避免任务永久卡死。

## 目录结构

```
crabscheduler/
├── Cargo.toml                  # Rust workspace
├── crates/
│   ├── cs-core/                # 领域模型、API 契约、cron/间隔计算（无 I/O）
│   ├── cs-server/              # 控制平面：axum API + 调度器 + SQLite 存储
│   │   ├── migrations/         # 内嵌 SQL 迁移
│   │   └── src/{http,scheduler,store}.rs
│   └── cs-agent/               # 执行节点：注册、轮询、命令执行、结果回传
├── web/                        # Vue 3 + Vuetify 3 + Vite 前端
├── docs/architecture.md        # 更详细的设计说明与扩展点
├── .env.example
├── Makefile
└── AGENTS.md
```

## 快速开始

环境要求：Rust stable、Node.js ≥ 20。

```bash
# 1. 准备配置（可选，默认值已可直接运行）
cp .env.example .env

# 2. 启动控制平面（终端 1）
cargo run -p cs-server

# 3. 启动一个执行节点（终端 2）
cargo run -p cs-agent

# 4. 启动前端开发服务器（终端 3）
cd web && npm install && npm run dev
```

打开 <http://localhost:5173>，用「新建任务」创建一个间隔任务即可看到自动调度。

生产模式（单进程同时提供 API 与前端）：

```bash
make web-build      # 或 cd web && npm run build
cargo run -p cs-server --release
# 访问 http://127.0.0.1:8080
```

`cs-server` 启动时会检测 `CS_WEB_DIR`（默认 `web/dist`），存在则托管静态资源并对
未匹配路径回退到 `index.html`，因此 Vue Router 的 history 模式可直接工作。

## 配置

服务端通过命令行参数或环境变量配置（`.env` 会被自动加载）：

| 变量                    | 默认值                           | 说明                                        |
| ----------------------- | -------------------------------- | ------------------------------------------- |
| `CS_BIND`               | `127.0.0.1:8080`                 | HTTP 监听地址                               |
| `CS_DATABASE_URL`       | `sqlite://data/crabscheduler.db` | 数据库连接串                                |
| `CS_AGENT_TOKEN`        | `dev-agent-token-change-me`      | Agent 鉴权 Bearer Token，**上线前必须修改** |
| `CS_WEB_DIR`            | `web/dist`                       | 前端构建产物目录                            |
| `CS_SCRIPTS_DIR`        | `scripts`                        | Web 控制台可浏览/编辑的脚本目录             |
| `CS_AGENT_LEASE_SECS`   | `120`                            | 任务租约时长，超时视为失败                  |
| `CS_AGENT_OFFLINE_SECS` | `90`                             | 心跳超时后节点标记为离线                    |
| `CS_LOG`                | `info`                           | tracing 过滤规则                            |

Agent 配置：

| 变量                        | 默认值                      | 说明                                     |
| --------------------------- | --------------------------- | ---------------------------------------- |
| `CS_SERVER_URL`             | `http://127.0.0.1:8080`     | 控制平面地址                             |
| `CS_AGENT_TOKEN`            | `dev-agent-token-change-me` | 与服务端一致                             |
| `CS_AGENT_NAME`             | 主机名                      | 节点名称（与 hostname 一起作为唯一标识） |
| `CS_AGENT_LABELS`           | 空                          | `env=dev,zone=a` 形式的节点标签          |
| `CS_AGENT_CAPACITY`         | `4`                         | 节点最大并发任务数                       |
| `CS_AGENT_POLL_INTERVAL_MS` | `2000`                      | 轮询间隔                                 |
| `CS_LOG`                    | `info`                      | tracing 过滤规则                         |

## API 概览

所有接口位于 `/api/v1`，JSON 字段为 camelCase，时间均为 UTC RFC3339。

| 方法             | 路径                 | 说明                                        |
| ---------------- | -------------------- | ------------------------------------------- |
| GET              | `/health`            | 健康检查                                    |
| GET              | `/dashboard/summary` | 仪表盘统计                                  |
| GET/POST         | `/jobs`              | 任务列表 / 创建任务                         |
| GET/PATCH/DELETE | `/jobs/{id}`         | 任务详情 / 更新 / 删除                      |
| POST             | `/jobs/{id}/trigger` | 立即手动运行                                |
| GET              | `/jobs/{id}/schedule-preview` | 预览未来最多 10 次计划触发时间（暂停或仅手动任务不返回时间） |
| GET              | `/jobs/{id}/runs`    | 任务的运行历史（分页）                      |
| GET              | `/runs`              | 全局运行记录（支持 `jobId`、`status` 过滤） |
| GET              | `/runs/{id}`         | 运行详情                                    |
| GET              | `/agents`            | 执行节点列表                                |
| DELETE           | `/agents/{id}`       | 移除节点记录                                |
| GET              | `/scripts`           | 列出脚本和目录（含空目录及根目录绝对路径）  |
| POST             | `/scripts`           | 新建空脚本，不覆盖同名文件                  |
| POST             | `/script-directories` | 新建目录（上级目录需存在）                 |
| GET              | `/scripts/{path}`    | 读取脚本，支持子目录                        |
| PUT              | `/scripts/{path}`    | 保存脚本（上限 1 MiB，Unix 下自动加执行权限） |
| POST             | `/agent/register`    | Agent 注册（需 Bearer Token）               |
| POST             | `/agent/heartbeat`   | Agent 心跳（需 Token）                      |
| POST             | `/agent/poll`        | 拉取任务，同时刷新心跳（需 Token）          |
| POST             | `/agent/runs/result` | 回传执行结果（需 Token）                    |

任务接口使用 `agentIds`（节点 UUID 数组）表示候选节点。创建时省略或传 `[]` 为自动分配；更新时省略表示保留，传 `[]` 取消节点限制。使用 API 设置的 `labels` 仍要求领取节点匹配所有标签。

脚本和目录使用相对 `CS_SCRIPTS_DIR` 的路径，例如 `deploy/release.sh`。新建时发送 `{"name":"deploy/release.sh"}`；读取或保存时使用 `/scripts/deploy/release.sh`。隐藏路径和符号链接不对外开放。

示例：

```bash
curl -s -X POST http://127.0.0.1:8080/api/v1/jobs \
  -H 'content-type: application/json' \
  -d '{
    "name": "hello",
    "command": "echo hello from crabscheduler",
    "scheduleKind": "interval",
    "scheduleExpr": "30s",
    "labels": { "env": "dev" }
  }'
```

## 开发命令

```bash
make help         # 查看所有命令
make check        # cargo check + 前端类型检查
make test         # Rust 单元/集成测试
make clippy       # clippy（-D warnings）
make fmt          # rustfmt
make web-build    # 构建前端
make run          # 启动控制平面
make agent        # 启动执行节点
```

## 设计要点

- **调度状态在内存中**：调度器为每个任务维护下一次触发时间；任务定义变更（`updatedAt`）后
  自动重新计算。长时间停机不会产生补跑风暴。
- **领取任务不依赖长连接**：Agent 主动轮询 + 租约，天然适配 NAT/防火墙，后续可平滑替换为
  gRPC 双向流。
- **任务执行隔离**：Agent 通过子进程执行命令，超时杀进程；输出超限截断，避免撑爆内存与数据库。
- **脚本即任务**：新建任务时从 `CS_SCRIPTS_DIR` 选择脚本，任务保存脚本绝对路径并由 Agent 直接执行；
  在「脚本管理」中保存脚本时会自动补上执行权限。
- **API 优先**：Web 控制台只消费公开 REST API，便于后续接入 CLI 或第三方系统。

## Roadmap

- [ ] Agent ↔ Server 的 gRPC 双向流（更低延迟的推送与日志流）
- [ ] PostgreSQL 支持与迁移适配
- [ ] 用户认证 / RBAC / 审计日志
- [ ] 任务重试策略、依赖编排、任务分组
- [ ] 多调度中心选主（leader election）
- [ ] 运行日志实时流式查看与归档
- [ ] 容器镜像与 Kubernetes 部署清单

更详细的设计说明见 [`docs/architecture.md`](docs/architecture.md)。

## License

MIT
