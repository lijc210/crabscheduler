# 架构设计

本文记录骨架阶段的关键设计决策、数据流与后续扩展点。

## 1. 组件划分

| 组件 | 职责 | 关键依赖 |
| --- | --- | --- |
| `cs-core` | 领域模型、API DTO、cron/间隔计算、错误类型 | `serde`、`chrono`、`cron` |
| `cs-server` | 调度循环、HTTP API、SQLite 存储、Agent 鉴权、静态资源托管 | `axum`、`sqlx`、`tokio` |
| `cs-agent` | 注册/心跳、轮询任务、执行子进程、回传结果 | `reqwest`、`tokio` |
| `web` | 总览、任务管理、执行记录、节点状态 | Vue 3、Vuetify 3、Vite |

`cs-core` 不依赖任何 I/O 或 Web 框架，因此 Agent 与 Server 共享同一份协议定义，避免
两端模型漂移。

## 2. 调度模型

任务有三种调度方式：

- `cron`：标准 5 段表达式（分 时 日 月 周）或 6 段（含秒），由 `cron` crate 解析；
- `interval`：人类可读间隔（`30s`、`5m`、`2h`、`1d`）；
- `manual`：仅通过 API/Web 触发。

调度循环（`cs-server/src/scheduler.rs`）每秒执行一次：

1. 读取所有启用中的 Cron/间隔任务；
2. 内存中维护 `job_id -> { signature, next_due }`，任务定义变化时重新计算；
3. `next_due <= now` 时尝试入队（受 `max_concurrency` 限制）；
4. 入队后以「当前时间」而非「上次计划时间」重算下一次触发，避免故障恢复后的补跑风暴。

独立的心跳检查循环标记失联节点并清理过期租约。

> 当前实现为单实例内存调度。若扩展为多实例，需要引入数据库行锁或 leader election，
> 否则会重复入队。

## 3. 任务分发与租约

Agent 不维持长连接，而是周期调用：

```http
POST /api/v1/agent/poll
Authorization: Bearer <token>

{ "agentId": "...", "capacity": 8 }
```

服务端处理：

1. 刷新 Agent 心跳；
2. 查询最早的 `queued` 运行，最多取 `capacity * 8` 条候选；
3. 按任务标签过滤（任务要求的标签必须被节点标签完全覆盖）；
4. 对每条候选执行带条件的 `UPDATE ... WHERE status = 'queued'`，只有影响行数为 1 才分配；
5. 写入任务执行超时加回传宽限作为服务端总截止时间，返回命令、工作目录和任务超时等信息。

原子 `UPDATE` 保证了多个 Agent 并发轮询时不会领到同一个运行。

Agent 执行完成后回传：

```http
POST /api/v1/agent/runs/result
{ "runId": "...", "agentId": "...", "status": "succeeded", ... }
```

服务端只接受 `succeeded | failed | timeout | canceled`，且要求运行仍为 `running` 且归属该
Agent，重复/越权回传会得到 409。

新版 Agent 通过批量联系上报 `activeRunIds`。服务端记录归属该节点的各运行最近上报时间，旧 Agent 则按节点心跳判断。运行超过离线超时未上报，或到达 `lease_expires_at` 总截止时间，心跳检查循环将其标为失败。

## 4. 数据模型

```mermaid
erDiagram
    JOB_GROUPS ||--o{ JOBS : "id = group_id"
    JOBS ||--o{ JOB_RUNS : "id = job_id"
    JOB_GROUPS {
        text id PK
        text name
        int sort_order
        text created_at
        text updated_at
    }
    JOBS {
        text id PK
        text name
        text command
        text group_id FK
        text schedule_kind
        text schedule_expr
        int enabled
        int max_concurrency
        int timeout_secs
        text labels
    }
    JOB_RUNS {
        text id PK
        text job_id FK
        text agent_id
        text status
        text trigger
        int exit_code
        text output
        int duration_ms
        text queued_at
        text started_at
        text finished_at
        text lease_expires_at
    }
    AGENTS {
        text id PK
        text name
        text hostname
        text status
        text labels
        text last_heartbeat_at
    }
```

设计取舍：

- 时间统一存 RFC3339 UTC 字符串，可直接按字典序比较，便于租约/心跳查询；
- `labels` 存 JSON 文本，骨架阶段避免引入额外表；需要按标签查询时可扩展为关联表；
- `job_groups` 与 `jobs.group_id` 组成单级分组：名称在空间内不区分 ASCII 大小写唯一，
  `NULL` 表示未分组；分组可改名而不触动任务，删除时按 `?ungroup` 把任务移回未分组；
- 删除任务会级联删除运行记录（启用 SQLite `foreign_keys`）；
- 迁移使用 `sqlx::migrate!` 内嵌，新增变更请追加新的迁移文件，不要修改已发布文件。

## 5. HTTP 层

- 路由位于 `/api/v1`，未知 API 路径返回 JSON 404，不会落到前端 SPA；
- Agent 路由通过 `Authorization: Bearer <配置的 agent_token>` 中间件保护；
- 管理接口当前无认证，生产部署应置于反向代理/内网之后，或补充登录与 RBAC；
- 统一错误结构：

```json
{ "error": { "code": "conflict", "message": "job ... already has 1 active run(s)" } }
```

- 前端由 `cs-server` 直接托管：`ServeDir` + `fallback(ServeFile(index.html))`，
  保证 Vue Router history 模式可用。

## 6. Agent 执行器

- 通过 `sh -c`（Windows 为 `cmd /C`）执行命令，`stdin` 关闭；
- 使用 `tokio::time::timeout` 控制执行时长，超时后 `kill` 子进程；
- stdout/stderr 分别异步读取，避免管道写满导致子进程阻塞；每流保留的头尾行数与大小上限可运行时配置（默认头 100 行、尾 1000 行、256 KiB，大小上限最多可设为 10 MiB）；
- 结果包含退出码、合并输出、错误摘要、耗时；
- 主循环用 `Semaphore` 限制本地并发，容量与注册时上报的 `capacity` 一致。

## 7. 扩展点

| 方向 | 建议 |
| --- | --- |
| 实时推送 | 将轮询替换为 gRPC 双向流（tonic），保留租约语义；或增加 WebSocket 事件流给前端 |
| 持久化 | 抽象 `Store` trait 并提供 PostgreSQL 实现；`sqlx` 已支持多数据库 |
| 调度高可用 | 引入 leader election（如基于 PostgreSQL advisory lock 或 etcd） |
| 任务编排 | 新增 `job_dependencies` 表与 DAG 解析，调度器按依赖就绪入队 |
| 可观测性 | 接入 OpenTelemetry，导出 metrics（队列长度、执行时长、失败率） |
| 安全 | 增加用户/角色、审计日志、Agent mTLS、命令白名单 |
| 日志 | 将运行输出写入对象存储，数据库只保留摘要与链接 |
