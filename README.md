# 🦀 Crabscheduler

基于 Rust 的分布式任务调度系统骨架：**统一调度 + 远程任务执行 + Web 可视化管理**。

- 控制平面 `cs-server`：调度引擎、任务/节点管理、Agent 通信、静态前端托管
- 执行节点 `cs-agent`：自动注册、心跳、拉取任务、执行 Shell 命令、回传结果
- 管理界面 `web`：Vue 3 + Vuetify 3 + Vite + TypeScript，自适应，移动端友好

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

| 方法             | 路径                          | 说明                                                         |
| ---------------- | ----------------------------- | ------------------------------------------------------------ |
| GET              | `/health`                     | 健康检查                                                     |
| GET              | `/dashboard/summary`          | 仪表盘统计                                                   |
| GET/POST         | `/jobs`                       | 任务列表 / 创建任务                                          |
| GET/PATCH/DELETE | `/jobs/{id}`                  | 任务详情 / 更新 / 删除                                       |
| POST             | `/jobs/{id}/trigger`          | 立即手动运行                                                 |
| GET              | `/jobs/{id}/schedule-preview` | 预览未来最多 10 次计划触发时间（暂停或仅手动任务不返回时间） |
| GET              | `/jobs/{id}/runs`             | 任务的运行历史（分页）                                       |
| GET              | `/runs`                       | 全局运行记录（支持 `jobId`、`status` 过滤）                  |
| GET              | `/runs/{id}`                  | 运行详情                                                     |
| GET              | `/agents`                     | 执行节点列表                                                 |
| DELETE           | `/agents/{id}`                | 移除节点记录                                                 |
| GET              | `/scripts`                    | 列出脚本和目录，返回 `versionSource`（`git` 或 `snapshot`，禁用时为 `null`）及当前目录的 `releasedVersion` 和 `releasedScripts` |
| POST             | `/scripts`                    | 新建空脚本，不覆盖同名文件                                   |
| POST             | `/script-directories`         | 新建目录（上级目录需存在）                                   |
| GET              | `/scripts/{path}`             | 读取脚本，支持子目录                                         |
| PUT              | `/scripts/{path}`             | 保存脚本（上限 1 MiB，Unix 下自动加执行权限）                |
| GET/POST         | `/script-releases`            | 查看版本和发布历史（`path` 按脚本查询；快照用 `before` 分页）／用完整版本 ID（`commit`）发布 |
| GET/POST         | `/script-commits`             | 预览新增、修改和删除／提交已确认的全部改动（`paths`、`revision`、`message`），不推送或发布 |
| GET              | `/agent/script-releases/{commit}` | 获取已发布版本的完整文件清单（Agent 令牌）                  |
| GET              | `/agent/script-releases/{commit}/blobs/{sha256}` | 下载该清单内的单个文件（Agent 令牌）          |
| POST             | `/agent/register`             | Agent 注册（需 Bearer Token）                                |
| POST             | `/agent/heartbeat`            | Agent 心跳（需 Token）                                       |
| POST             | `/agent/poll`                 | 拉取任务，同时刷新心跳（需 Token）                           |
| POST             | `/agent/runs/result`          | 回传执行结果（需 Token）                                     |

任务接口使用 `agentIds`（节点 UUID 数组）表示候选节点。创建时省略或传 `[]` 为自动分配；更新时省略表示保留，传 `[]` 取消节点限制。使用 API 设置的 `labels` 仍要求领取节点匹配所有标签。

脚本和目录使用相对 `CS_SCRIPTS_DIR` 的路径，例如 `deploy/release.sh`。新建时发送 `{"name":"deploy/release.sh"}`；读取或保存时使用 `/scripts/deploy/release.sh`。隐藏路径和符号链接不对外开放。

### 脚本版本与增量发布

发布是可选功能。未启用时，现有任务仍按命令或绝对路径执行，不会自动迁移。

1. **管理端**：将 `CS_SCRIPTS_DIR` 指向已存在的独立 Git 工作区根目录或普通目录。服务启动时只检查该目录本身，不向父目录查找仓库。设置 `CS_SCRIPT_RELEASE_ENABLED=true`，用至少 16 字符的随机值替换默认 `CS_AGENT_TOKEN`。旧的 `CS_SCRIPT_PUBLISH_TOKEN` 不再使用，可以删除。将 `CS_SCRIPT_RELEASE_DIR` 放在脚本目录和 Web 静态目录之外并持久化，与数据库一同备份。不要将数据库或生成文件放进要保存快照的目录。
2. **执行端**：为升级后的 Unix Agent 设置 `CS_SERVER_URL=https://管理端域名` 和匹配的 `CS_AGENT_TOKEN`。在管理端前配置 TLS 反向代理；明文 HTTP 只对 `127.0.0.1` / `::1` 的本地 Agent 开放版本同步，方便开发。给每个 Agent 配置私有且可写、可执行的 `CS_AGENT_RELEASE_DIR`，建议持久化。Agent 不需要挂载 Git 工作区，不需要 Git、SSH 或仓库凭据，也不用开放入站端口。
3. **提交与发布**：编辑脚本后先保存，再点击「刷新」旁的「提交版本」，确认新增、修改和删除清单并填写说明。提交不推送、不自动发布。发布时在「版本与发布」选择已保存版本，无需输入令牌。重新发布旧版本即可回滚，不会还原工作目录中的文件。
   - **Git**：本地提交包含暂存和工作区改动，不含 Git 忽略的未跟踪文件。管理进程需要对工作区及 `.git` 有写权限，并能读取 Git 的 `user.name` 和 `user.email`。合并、变基、冲突、拉取和推送仍由宿主机处理。单脚本历史沿当前 `HEAD` 的第一父链查找，不追踪重命名前的路径。
   - **普通目录**：SQLite 保存版本清单及说明，文件内容按 SHA-256 存储；不包含隐藏条目、空目录，也不支持嵌套 Git 仓库。「脚本版本」按路径显示新增、修改和删除历史；已删除的脚本可在「版本与发布」中输入原路径查询。发布旧快照不读取当前目录。快照历史每页最多 100 条。
4. **使用**：新建任务时选择「执行已发布的脚本版本」，或编辑已有任务显式切换。入队时记录当前版本和脚本路径；仅已校验该版本的 Agent 能领取。执行以版本根目录为工作目录，入口需要执行位和有效 shebang。目录切换或重新发布不会影响已入队的运行。如果当前目录没有发布版本，或发布版本没有该入口，不能为该任务创建新的运行。

发布只取所选 Git 提交或目录快照中的普通文件及依赖，不包含未提交改动。不支持符号链接、Git 子模块和 Git LFS 指针；上限为 4096 个文件、单文件 16 MiB、总计 256 MiB。Agent 按 SHA-256 复用已下载文件，按清单校验并安装完整版本；如果同步失败，任务继续排队，不使用其他版本替代。目前不会自动清理版本、发布文件和 Agent 缓存。

历史和当前发布按脚本目录隔离。升级前的发布记录未记录来源，不会自动成为任何目录的当前发布。升级后在原 Git 目录重新发布所需提交即可；已入队运行仍可下载它们原先锁定的版本。

控制台没有用户级鉴权：开启版本功能后，能访问管理接口的客户端可以直接提交和发布。请仅绑定回环地址，或将控制台放在经认证的网关后，不要直接暴露；反向代理须保留页面访问的 `Host`。Agent 下载接口仍使用 `CS_AGENT_TOKEN`。Agent 只执行可信脚本，其缓存不是沙箱；脚本不要修改发布目录，需要生成的文件应写到独立可写目录。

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
