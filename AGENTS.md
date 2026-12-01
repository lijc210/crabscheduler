# Crabscheduler 开发约定

## 项目概览

分布式任务调度系统：Rust workspace（`cs-core` / `cs-server` / `cs-agent`）+ 独立 Vue 3
前端（`web/`）。当前为可运行骨架，核心链路为「调度入队 → Agent 轮询领取 → 执行 → 回传」。

更详细的设计说明见 [`docs/architecture.md`](docs/architecture.md)。面向用户的简明说明见
[`README.md`](README.md)（中文）与 [`README.en.md`](README.en.md)（英文）。

## 架构与执行流程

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

1. 调度循环每秒扫描启用中的 Cron/间隔任务，到期则按 `maxConcurrency` 入队；常驻任务在没有活动实例时自动入队；
2. Agent 对 `POST /api/v1/agent/contact` 发起长轮询；空闲时连接保持等待，有任务入队后服务端立即以租约原子分配（`queued → running`）；
3. Agent 在本地通过 `sh -c` 执行命令，普通任务超时会杀掉子进程；常驻任务对异常退出按 1–60 秒退避重启，不设置执行超时；
4. Agent 回传 `POST /api/v1/agent/runs/result`，记录状态、退出码、输出与耗时；
5. 服务端将停止上报或超过任务总截止时间的运行标记为失败，避免任务永久卡死。

常驻任务在任务编辑窗口中启用。任务必须只选择一个执行节点（`first_available` 或 `random_one`），每个任务最多同时运行一个实例。关闭“启用任务”会通过 Agent 心跳协商停止进程；重新启用会再次启动。异常启动失败、非零退出或 Agent 离线后，常驻任务由 Agent 按退避重启；普通任务仅在配置失败重试策略时由服务端重新排队。进程正常退出则记为成功并停止自动启动，重新启用或手动触发可再次运行。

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
├── docker/                     # Agent 增强镜像（Java / Python）Dockerfile 与构建说明
├── .github/workflows/          # CI：发布 GHCR 多架构镜像
├── docs/architecture.md        # 更详细的设计说明与扩展点
├── .env.server.example        # 服务端配置模板
├── .env.agent.example         # 执行端配置模板
├── README.md / README.en.md   # 用户文档（中文 / 英文）
├── Makefile
└── AGENTS.md
```

## 常用命令

```bash
make check       # cargo check + 前端类型检查
make test        # Rust 测试
make clippy      # clippy -D warnings
make fmt         # rustfmt
make build       # 构建 Rust 与前端
make web-build   # 只构建前端
make run         # 启动 cs-server
make agent       # 启动 cs-agent
make web-dev     # 前端开发服务器（代理 /api 到 8080）
```

不要使用 `cargo run` 同时启动多个进程；需要联调时分别开终端运行 `make run` /
`make agent` / `make web-dev`。

## 代码约定

- Rust edition 2021；`rustfmt` 最大行宽 100；clippy 警告视为错误。
- JSON 字段使用 camelCase（`#[serde(rename_all = "camelCase")]`），枚举值使用 snake_case。
- 时间一律 UTC，序列化为 RFC3339；数据库中存字符串并按字典序比较。
- 新增数据库变更必须追加迁移文件（`crates/cs-server/migrations/NNNN_*.sql`），
  禁止修改已存在的迁移。
- 前端 API 类型定义在 `web/src/types/index.ts`，必须与 `cs-core/src/api.rs` 保持一致。
- 前端路径别名 `@` 指向 `web/src`；页面组件放 `views/`，通用组件放 `components/`。
- 新增 API 后同步更新本文件的接口表、OpenAPI 定义和 `web/src/api/`；用户可见行为变化时
  同步更新 `README.md` 与 `README.en.md`。
- `.dockerignore` 采用白名单（首行 `**`），新增需要进入构建上下文的文件/目录时必须补上
  `!path` 规则，否则 `docker build` 会报 `not found`。

## 关键不变量

- 领取任务必须使用带 `status = 'queued'` 条件的原子更新，不能先查后改。
- 回传结果必须校验 `run_id + agent_id + status = 'running'`。
- 任务并发上限在 SQL 层校验，不在应用层先查再插。
- 调度器重算下一次触发时以 `now` 为基准，避免补跑风暴。
- 任何未匹配的 `/api/*` 路径必须返回 JSON 404，不能被 SPA fallback 吞掉。

## 运行时行为

### 心跳、租约与离线判定

在控制台「参数配置」统一修改 Agent 上报间隔、离线检查间隔和离线超时。所有工作空间共用一套配置，新部署默认分别为 5、1、15 秒。升级时保留已有节点的部署或已保存的设置；如需加快检测，可在页面调整。旧 `CS_AGENT_LEASE_SECS` 不再读取。

新版 Agent 在批量上报中携带仍在执行或等待结果确认的运行 ID。服务端只为该节点拥有的运行续租；即使节点重启后很快重新上线，重启前不再上报的运行也会在离线超时后失败。旧 Agent 的运行按节点心跳判断。新领取的运行还有独立的总截止时间：任务执行超时加 60 秒回传宽限。失联与超期的运行标记为失败，不会自动重新派发。

保存后服务端立即应用离线策略，Agent 在下一次上报响应中收到新间隔。请将离线超时设置得明显大于上报间隔；如果要大幅缩短超时，建议先缩短上报间隔，等节点按新频率上报后再调整超时。容器重建时需保留主 SQLite 数据库，才能保留页面修改。

在「执行节点 → 更多操作」中，管理员可停止或恢复全局节点接收新任务。这个设置在所有工作空间生效，与在线／离线状态独立；节点重连、重新注册（同一名称和主机名）及服务重启均不会重置。停用后节点仍上报心跳并回传已领取任务的结果。仅绑定该节点的待执行任务继续排队，恢复后可正常领取。

永久退役时，请先在部署端停止 Agent，等节点在控制台显示离线，再从「更多操作」选择「清理退役节点」。节点还有未完成的执行或任务绑定时，服务端会拒绝清理；清理成功后仍保留历史执行与日志。此操作不会停止或阻止 Agent 重新注册。

### 并发容量与节点选择

节点启动时从 `.env.agent` 或环境中读取 `CS_AGENT_CAPACITY`，有效范围为 1–256。升级时将旧启动脚本中的 `--capacity` 迁移到此环境变量。管理员也可以在「执行节点 → 更多操作 → 修改并发容量」调高或调低新版 Agent 的容量。页面配置保存在主数据库，按节点名称和主机名识别，所有工作空间共享；留空保存后恢复启动配置。Agent 通过上报接收变更，无需重启；调低容量时已在执行的任务继续完成。

新建任务可按节点或按任务匹配标签选择候选节点（标签由 `CS_AGENT_LABELS` 上报）。多个标签需全部匹配。定时触发只会为在线且接收任务的匹配节点排队；没有可用节点时跳过本次触发，不在节点恢复后补跑。随机执行从可用节点中选一个；定时的全部执行只为可用节点各建一条记录。手动触发保留排队语义，指定节点离线时可在恢复后领取。最大并发按批次计算，每次触发算一个批次，批次内还有排队或运行中的记录就占用一个名额。

任务接口使用 `agentIds`（节点 UUID 数组）和 `labels`（键值对象）限制候选节点，传空数组或空对象可解除相应限制；两项同时设置时须同时满足。`executionMode` 可设为 `random_one` 或 `all`；`all` 要求至少一个节点或标签。新建时 API 省略 `executionMode` 保留兼容行为 `first_available`（由符合条件的节点领取一次），更新时省略则保留原值。手动触发响应的 `runIds` 包含本批次全部执行记录，`runId` 仍指向其中第一条。分配到指定节点的排队记录通过 `targetAgentId` 标识目标。

### 多工作空间

```dotenv
CS_SCRIPTS_DIR='{"default":"scripts","ops":"/srv/ops-scripts"}'
```

Agent 只注册一个全局节点身份；启动时自动发现服务端配置的工作空间（最多 32 个），无需单独配置空间列表。节点 ID、在线状态、标签和接收任务设置在所有空间相同，任务、脚本、运行记录及其发布状态仍按空间隔离。

目录须预先存在，以规范化路径唯一绑定工作空间 ID；不能重复或嵌套。ID 以小写字母开头，最多 48 个字符，可用小写字母、数字、`-` 和 `_`。升级时把原脚本目录留在 `default`，现有任务、运行和发布仍使用原数据库；旧版各空间的重复节点 ID 会在 Agent 首次联系空间时自动归并为全局节点 ID，无需手动迁移。服务端首次启动会固定默认空间（优先使用 `default`，没有则选 ID 排序后的第一项）；之后不能移除默认空间或将已登记的 ID 改绑到其他目录。仅删除其他空间的配置不会删除数据，可用原 ID 和目录重新加入。

切换控制台顶部的工作空间后，总览、任务管理、脚本管理和执行记录只显示该空间的数据；执行节点显示全局节点身份及当前空间的发布状态。其他空间的数据存放在主数据库同级的 `<数据库文件名>.workspaces/<ID>.sqlite`，备份时应与主数据库及脚本发布存储一起保留。工作空间是数据和调度隔离，不是用户级权限边界；Agent 会轮询所有已配置空间，仍使用服务端统一配置的令牌。

Agent 用单一节点身份进行批量上报，为各空间提交版本状态、待确认任务结果并领取任务。服务端在空间之间分配同一份空闲容量；Agent 会轮换领取顺序。任务完成会触发短时间内合并回传，不必等待下一次周期上报。版本清单、缺少的文件仍单独下载；各空间独立校验安装。旧版 Agent 仍可通过原接口连接默认空间；升级时先更新服务端。

### 执行日志与数据保留

在「参数配置 → 执行日志回传」可设置头部和尾部的保留行数（默认 100 和 1000），以及单流原始日志大小上限（默认 256 KiB，可设置为 1–10240 KiB，最高 10 MiB）。Agent 对 stdout 和 stderr 分别应用这三个参数，头尾重叠时不重复，截断时会标注。行数设为 0 可关闭对应部分，两项都为 0 时不回传这两个流。若特殊字符经过 JSON 编码后超过回传大小限制，Agent 会进一步截取并标注；退出码和执行错误诊断不参与截取。配置保存到主数据库，更新后的 Agent 下次领取任务时生效。升级时，原值等于旧默认 1024 KiB 的配置会切换到 256 KiB，其他值保留。历史日志和旧 Agent 回传的合并输出保持原样。

任务结束后，服务端将 Agent 回传的输出和错误写到对应工作空间数据库旁的 `<数据库文件名>.run-logs/`，例如 `data/crabscheduler.db.run-logs/`。每次有日志的执行生成一个 JSON 文件，按任务 ID 分目录。SQLite 仅保存执行状态、退出码、耗时以及文件校验引用；列表接口不加载日志，打开执行详情时才读取文件。删除任务默认保留执行记录和日志（任务行打上 `deleted_at` 墓碑后不再调度），只有带 `?purge=true` 的彻底删除才会清理该任务的记录和日志目录。

在「参数配置 → 数据保留与清理」可设置执行记录、服务端发布版本和 Agent 本地版本的保留期限或数量。新部署默认保留最近 30 天的已完成执行记录、最近 10 个服务端发布版本和最近 5 个 Agent 本地版本。升级不会覆盖原有设置；管理员可点击「填入默认值」，再保存使其生效。设为 `0` 可关闭对应的自动清理。保留参数保存在主数据库中，保存后无需重启。服务端在启动时、保留配置变更后及每小时检查过期记录和对应日志文件。排队中和执行中的任务不受影响，日志删除失败后会重试。SQLite 文件不会自动缩小，释放的空间可由后续写入重用。

升级时服务端会在启动阶段自动迁移已有日志，文件写成功后才清空对应的旧数据库字段。迁移期间 API 尚不可用，历史记录较多时请预留启动时间。请在升级前备份数据库，并保证数据库所在目录有足够空间且可写。迁移不会自动压缩 SQLite 文件。部署、重建容器或恢复备份时，请将数据库和对应的 `.run-logs/` 目录一起保留，并勿将日志目录暴露为静态文件。内存数据库使用临时日志目录，进程退出后不保留。

### 任务运行时

管理员在「参数配置 → 任务运行时」配置全局运行时，包括固定标识、显示名称、Agent 上的可执行文件、默认参数和环境变量。Agent 不探测、不安装运行时，也不按是否安装它来筛选节点。请事先在 Agent 主机或镜像中安装所需程序；程序找不到或无法启动时，该次执行正常标记失败并回传诊断。

新建或编辑任务时可选择运行时，也可保留默认执行方式。控制台里的默认参数和任务参数都用命令行格式，例如 `-jar "my app.jar"`。空白分隔参数，单引号或双引号可保留参数中的空格；Agent 逐项传参，不经 Shell，不展开变量，也不处理管道或重定向。API 中的 `args` 仍为 JSON 字符串数组。对发布文件，顺序是「默认参数 → 文件路径 → 任务参数」，工作目录是已发布版本根目录，可选择没有可执行位的脚本或 JAR。例如 Python 配置 `python3` 和 `-u` 后选择已发布的 `main.py`；Java 运行发布 JAR 可以配置 `java` 和 `-jar`。对节点本地文件可关闭发布脚本选项，直接填任务参数，如 `-jar app.jar` 或 `index.js`，并指定工作目录。

控制台中，任务和运行时的环境变量都用 `.env` 格式输入，每行一个 `NAME=value`，例如 `APP_ENV=production`。支持 `#` 注释、空值和引号；值包含 `#` 或首尾空格时请加引号。不展开 `$VAR`，也不执行命令。API 中的 `env` 字段仍为 JSON 字符串对象。任务设置覆盖运行时的同名变量，变量只注入该次执行的进程。默认执行方式也支持任务环境变量。这些配置不是密钥库，请勿填写凭据。移除运行时后，仍引用它的任务在执行时会报错。升级时同时更新服务端和 Agent：旧 Agent 仍能运行原有任务，但不会领取需要新执行选项的任务，以免忽略参数或环境变量。

### 失败重试

任务可在编辑窗口开启「失败自动重试」，也可通过 API 设置 `retryPolicy`（`maxAttempts`、`delaySecs`、`backoff`）。`maxAttempts` 是包含首次执行的总次数，范围 1–10；设为 1 或省略表示不重试。`delaySecs` 为 0–86400 秒，`backoff` 可取 `fixed`（固定间隔）或 `exponential`（按 2 的幂递增）。服务端在运行失败、超时或租约过期时，按策略在同一任务下新建一条 `queued` 记录，`attempt` 加一，并保留原触发方式、目标节点和已锁定的脚本版本。

重试记录会先等待 `retryAt`，到期后自动变为可领取；等待期间仍占用该触发批次并发名额。已取消的运行不重试；任务停用、软删除或改为常驻任务后，后续失败不再重试。常驻任务由 Agent 自动重启，不能同时配置失败重试。工作流步骤也可单独设置重试：步骤重试成功前，后续步骤保持等待，整条工作流不会提前标记失败。每次尝试都会产生独立的执行记录；回调通知按执行记录发送，因此启用了 `failed` 事件的 Webhook 会收到每次失败尝试，成功的那次会再收到 `succeeded`。

### 任务分组

普通任务可归入一个单级分组，用于在「定时任务」中组织任务。分组属于工作空间，在控制台顶部的「分组管理」中新建、重命名、调整顺序或删除；任务编辑窗口的「分组」为可输入下拉框，输入不存在的名称即新建分组，清空则移出分组。API 中 `jobGroups` 使用 `groupId`（稳定引用）或 `groupName`（不存在时自动创建，空字符串表示未分组），任务响应同时返回两者。分组名称去除首尾空白后最长 50 个字符，不能包含控制字符；同一空间内不区分大小写唯一，`Ops` 与 `ops` 视为同一分组。

常驻任务在控制台「常驻任务」页独立展示，与「定时任务」「工作流任务」同级；它仍使用同一份任务数据和分组，只按类型拆分列表，在任一页面新建另一种类型的任务后控制台会自动切换过去。

删除分组时若组内仍有任务，接口返回 `409`；传 `?ungroup=true` 才会把任务移到未分组后删除。软删除（`?purge=false` 删除）的任务不计入分组任务数，彻底删除会一并清理。任务列表可按 `?group=名称` 筛选，空值表示只看未分组任务。分组只影响列表展示与筛选，不影响调度、并发、重试或节点选择；任务备份会一并导出分组，恢复时保留分组归属。工作流内部步骤不属于任何分组。

### 回调通知

管理员在「参数配置 → 回调通知」添加 Webhook 名称、地址和可选的自定义请求头 JSON 对象（默认 `{}`），例如 `{"Authorization":"Bearer …","X-API-Key":"…"}`。请求头按配置原样随 JSON POST 发送。出于传输安全考虑，`Host`、`Content-Length`、`Content-Type` 等由 HTTP 客户端管理的头不可配置；请求头值保存在服务端数据库中，管理员 API 可读取，请妥善保护数据库和管理员账号。地址供各工作空间共用，普通用户只能看到名称。有任务编辑权限的用户可在任务中选择一个 Webhook，并勾选事件：

| 事件        | 触发时机                                   | 回调 `status`         |
| ----------- | ------------------------------------------ | --------------------- |
| `started`   | Agent 领取任务，记录进入运行中；排队不通知 | `running`             |
| `succeeded` | 执行成功                                   | `succeeded`           |
| `failed`    | 执行失败或超时                             | `failed` 或 `timeout` |

取消不通知；多节点任务按每条执行记录分别通知。服务端异步向公网 HTTP(S) 地址发送 JSON POST，拒绝内网地址和重定向。请求体包含 `eventId`、`event`、`status`、`workspaceId`、`jobId`、`jobName`、`runId`、`agentId`、`trigger`、`exitCode`、`startedAt`、`finishedAt`，不包含日志或环境变量。接收端返回 2xx 即成功，其他情况最多重试两次（约 5 秒、30 秒后）；重试可能乱序或重复，可用 `eventId` 去重。服务重启不会丢失已入队的通知，移除 Webhook 后，尚未发送的通知将被跳过。投递结果不影响任务状态。

### 工作流

工作流按 `steps` 数组顺序串行执行，只有前一步成功后才会排入下一步；失败会将剩余步骤标记为跳过。每个步骤由工作流独立持有，可分别配置名称、发布脚本、运行时、参数、环境变量、超时和标签；步骤标签用于匹配执行节点。`notification` 针对整条工作流的开始、成功和失败事件发送一次，不占用普通任务记录。运行时会快照工作流配置。升级迁移会将旧工作流引用的任务配置复制为步骤定义，并保留原任务记录，使原任务恢复为独立普通任务；删除工作流不影响这些任务或历史运行记录。

### 配置备份与恢复

「配置管理」提供“备份”和“恢复”两个手动操作：备份将任务、工作流、参数配置和用户全部保存到一个 YAML 文件；恢复时可勾选要恢复的分类，并可选择任务/工作流的工作空间及冲突处理方式。合并会保留目标中同 ID 项，覆盖会更新同 ID 项，目标中未匹配的项不删除。自动备份仍按分类保存，并可设置备份间隔及每类保留数。参数配置是全局设置；用户备份不含密码，恢复的账号会停用，管理员需重置密码后启用。任务环境变量和脚本文件不包含在 YAML 中。配置文件可能含有命令、参数、Webhook 地址或请求头等敏感数据，请妥善保管。

### 控制台账号与权限

内置管理员仅由服务端环境变量配置，不写入数据库。管理员在「用户管理」中可创建、停用、启用或删除普通用户，以及重置密码。
管理员为普通用户选择「只读」或「读写」，并勾选其可访问的工作空间、全局执行节点和 Agent 标签。执行节点列表按授权过滤；节点授权与标签授权为并集，标签匹配 Agent 上报的任务匹配标签。未选择节点和标签时，用户可见授权空间内的全部节点。没有授权的账号仍可登录，但不能查看空间数据。升级前已有的普通账号默认为无空间授权，需要管理员重新分配。

- **只读**：查看授权空间的任务、脚本、执行日志和节点等数据。
- **读写**：还可运行任务、修改任务配置、编辑和发布脚本。
- **仅管理员**：管理用户、停止或恢复节点接收任务、清理退役节点、修改全局 Agent 上报策略和日志截取设置。

空间和节点授权用于筛选控制台可访问空间及可见节点，不构成 Agent 执行沙箱；读写用户仍可配置任务命令。请只向可信人员授予读写权限。
普通用户的权限和 Argon2id 密码哈希保存在主 SQLite 数据库。退出、停用、删除、重置密码或修改权限会注销相应会话；会话最长 8 小时，服务重启后需重新登录。

本机开发时，在 `.env.server` 中设 `ENV=dev` 并重启后端，可直接以管理员身份打开控制台，无需密码或会话 Cookie。后端只允许监听回环地址（例如 `127.0.0.1:8080`），控制台也只接受 `localhost` 或回环地址作为访问主机名。不要把此模式通过代理、隧道或对外监听的前端暴露给其他机器。Agent 的 Bearer Token 不受影响。取消 `ENV=dev` 并重启后恢复正常登录。Docker Compose 部署会在 `environment` 中把 `ENV` 覆盖为 `production`，因为 dev 模式无法配合端口映射。

### 脚本路径与隐藏规则

脚本和目录使用相对当前工作空间脚本根目录的路径，例如 `deploy/release.sh`。新建时发送 `{"name":"deploy/release.sh"}`；读取或保存时使用 `/scripts/deploy/release.sh`。隐藏路径和符号链接不对外开放。

「脚本管理」顶部的「隐藏规则」用于把日志、缓存等无关文件从脚本列表和脚本选择器中过滤掉。规则用一个多行文本框维护，形如 `.gitignore`：一行一条通配符，空行和以 `#` 开头的注释行会被忽略，例如：

```
*.pyc
__pycache__
# 只隐藏某个目录下的日志
macos/*.log
```

首次使用（管理员尚未保存过规则）时默认启用一组保守规则：`__pycache__`、`*.pyc`、`*.pyo`、`node_modules`、`*.tmp`、`*.swp`、`*.bak`、`*~`，只过滤缓存和构建产物。弹窗里的「填入默认规则」可随时把这份清单写回编辑框。一旦管理员保存过规则，就以保存的内容为准——清空并保存后默认规则不会再次出现。

规则保存在主数据库的全局配置中，对所有工作空间和所有浏览器一致生效；只有管理员可以修改，其他用户只能查看。匹配不区分大小写：`*`、`?` 只匹配同一层内的字符，`**` 可跨目录；不含 `/` 的规则匹配任意层级的文件或目录名，含 `/` 的规则匹配相对路径，以 `/` 开头则锚定脚本根目录。规则只影响列表展示，被隐藏的文件仍可被已有任务执行，也可按完整路径直接读写。

### 脚本版本与增量发布

脚本版本与发布始终可用。现有任务仍可按原命令或绝对路径执行，切换到已发布版本须显式修改任务。

1. **管理端**：在 `CS_SCRIPTS_DIR` 中为各工作空间指定独立 Git 工作区根目录或普通目录。服务启动时只检查该目录本身，不向父目录查找仓库。升级时可以删除 `CS_SCRIPT_RELEASE_ENABLED` 和 `CS_SCRIPT_PUBLISH_TOKEN`，并确认服务端和 Agent 配置了相同的随机令牌。将 `CS_SERVER_DATA_DIR` 放在脚本目录和 Web 静态目录之外并持久化，数据库与发布文件都存放在其中；`CS_BACKUP_DIR` 由服务定期创建 YAML 备份。数据库、发布文件和 YAML 备份仍应纳入服务端主机的离线备份。
2. **执行端**：为升级后的 Unix Agent 设置 `CS_SERVER_URL=https://管理端域名` 和匹配的 `CS_AGENT_TOKEN`。在管理端前配置 TLS 反向代理；明文 HTTP 只对 `127.0.0.1` / `::1` 的本地 Agent 开放版本同步，方便开发。给每个 Agent 配置私有且可写、可执行的 `CS_AGENT_DATA_DIR`，建议持久化。Agent 不需要挂载 Git 工作区，不需要 Git、SSH 或仓库凭据，也不用开放入站端口。
3. **提交与发布**：编辑脚本后先保存，再点击「刷新」旁的「提交版本」，确认新增、修改和删除清单并填写说明。提交不推送、不自动发布。发布时在「版本与发布」选择已保存版本，无需输入令牌。当前发布版本不可重复发布；重新发布旧版本即可回滚，不会还原工作目录中的文件。
    - **Git**：本地提交包含暂存和工作区改动，不含 Git 忽略的未跟踪文件。管理进程需要对工作区及 `.git` 有写权限，并能读取 Git 的 `user.name` 和 `user.email`。合并、变基、冲突、拉取和推送仍由宿主机处理。单脚本历史沿当前 `HEAD` 的第一父链查找，不追踪重命名前的路径。
    - **普通目录**：SQLite 保存版本清单及说明，文件内容按 SHA-256 存储；不包含隐藏条目、空目录，也不支持嵌套 Git 仓库。「脚本版本」按路径显示新增、修改和删除历史；已删除的脚本可在「版本与发布」中输入原路径查询。发布旧快照不读取当前目录。快照历史每页最多 100 条。
4. **使用**：新建任务时选择「执行已发布的脚本版本」，或编辑已有任务显式切换。入队时记录当前版本和脚本路径；仅已校验该版本的 Agent 能领取。执行以版本根目录为工作目录，入口需要执行位和有效 shebang。目录切换或重新发布不会影响已入队的运行。如果当前目录没有发布版本，或发布版本没有该入口，不能为该任务创建新的运行。

发布只取所选 Git 提交或目录快照中的普通文件及依赖，不包含未提交改动。不支持符号链接、Git 子模块和 Git LFS 指针；上限为 4096 个文件、单文件 16 MiB、总计 256 MiB。Agent 按 SHA-256 复用已下载文件，按清单校验并安装完整版本；如果同步失败，任务继续排队，不使用其他版本替代。

- 服务端发布版本保留数：在「配置管理 → 数据保留与清理」设置。例如设为 `10`，每个工作空间保留最近发布的 10 个不同版本（重复发布同一版本按一个计算）。仍被执行记录引用的版本继续保留。Git 提交历史和普通目录快照历史不受影响，旧版本仍可从原提交或快照重新发布。服务端会清理没有清单引用的发布文件；如果有暂未配置的历史工作空间，则暂停共享文件清理。`CS_SERVER_DATA_DIR` 需由这一套服务端及其工作空间数据库独占。
- Agent 本地版本保留数：在同一页面设置。新版 Agent 在下次上报时收到该值，各工作空间独立清理旧的本地版本。当前发布、等待领取的版本和执行中的版本受保护，因此缓存可暂时超过配置值。被淘汰的版本有需要时会重新拉取。

发布或回滚后，等待中的 Agent 长轮询会被唤醒并发现当前发布版本，在后台自动增量拉取，无需任务入队；离线节点恢复联系时只发现当时的当前发布版本。排队任务锁定的版本不变，缺少时优先拉取。失败按版本退避重试，并随下一次联系上报。

「执行节点」在「本地脚本版本」处显示节点最近校验的版本、首次发布时间和说明，并标注该节点对当前发布版本的同步状态：`ready`（已就绪）、`not_ready`（待拉取）、`failed`（拉取失败）。新版 Agent 从批量上报响应读取服务端统一的上报间隔，不读取 Agent 侧的 `CS_AGENT_POLL_INTERVAL_MS`。页面刷新间隔可单独选择，默认 30 秒，不影响 Agent 上报。

历史和当前发布按脚本目录隔离。升级前的发布记录未记录来源，不会自动成为任何目录的当前发布。升级后在原 Git 目录重新发布所需提交即可；已入队运行仍可下载它们原先锁定的版本。

管理员和获授权的读写用户可以提交和发布对应空间的脚本。反向代理须保留页面访问的 `Host`。Agent 下载接口仍使用 `CS_AGENT_TOKEN`。Agent 只执行可信脚本，其缓存不是沙箱；脚本不要修改发布目录，需要生成的文件应写到独立可写目录。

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

### Docker Compose 配置

- `env_file:` 只负责向容器注入环境变量；`environment:` 优先级更高，用于固定容器内路径和地址。
- Compose 的 `${VAR:-default}` 是宿主机侧插值，只读取 shell 和项目根 `.env`，不读取 `env_file` 指定的文件。
- 不要把 `.env.server` / `.env.agent` source 到 shell 后再执行 compose：宿主机路径、`127.0.0.1`
  和带引号的 `CS_SCRIPTS_DIR` 会污染容器配置。
- 宿主机端口用 `CS_HOST_PORT` 调整；容器内始终监听 8080。容器部署固定 `ENV=production`，
  因为 dev 模式要求监听回环地址，无法配合端口映射。

## API 概览

所有接口位于 `/api/v1`，JSON 字段为 camelCase，时间均为 UTC RFC3339。
下表中的任务、任务分组、工作流、工作流记录、运行时和 Webhook 选项、脚本、发布、运行、节点、总览及 Agent 版本下载接口支持在路径前加 `/workspaces/{id}`；不加前缀时使用默认空间。`/workspaces`、`/health`、参数配置和批量上报接口是全局入口。

交互式 API 文档可访问服务端 `/doc`；OpenAPI 3.1 JSON 规范由 `/api-docs/openapi.json` 提供，可下载或导入 Apifox、Postman 等工具。规范从 Axum handler 与共享请求/响应类型生成，包含控制台 Cookie 和 Agent Bearer Token 鉴权定义。多工作空间 API 会同时列出默认空间路径及 `/workspaces/{id}` 作用域路径。

| 方法             | 路径                                             | 说明                                                                                                                                                                                                                                                                                                                                                             |
| ---------------- | ------------------------------------------------ | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| GET              | `/health`                                        | 健康检查                                                                                                                                                                                                                                                                                                                                                         |
| POST             | `/auth/login`                                    | 以 `username`、`password` 登录，返回身份并设置会话 Cookie                                                                                                                                                                                                                                                                                                        |
| GET              | `/auth/me`                                       | 查询当前登录身份                                                                                                                                                                                                                                                                                                                                                 |
| POST             | `/auth/logout`                                   | 注销会话并清除 Cookie                                                                                                                                                                                                                                                                                                                                            |
| GET/POST         | `/users`                                         | 管理员列出普通用户 / 创建用户（`username`、`password`，可选 `canWrite`、`workspaceIds`、`agentIds`、`agentLabels`）                                                                                                                                                                                                                                              |
| PATCH/DELETE     | `/users/{username}`                              | 管理员修改 `enabled`、`password`、`canWrite`、`workspaceIds`、`agentIds`、`agentLabels` 中的任意字段 / 删除用户                                                                                                                                                                                                                                                  |
| GET              | `/workspaces`                                    | 获取授权空间的 `ids`、`defaultId`（无授权时为 `null`）和 `gitRepositories`                                                                                                                                                                                                                                                                                       |
| GET              | `/user-agent-options`                            | 管理员读取用户授权可选的节点和 Agent 标签                                                                                                                                                                                                                                                                                                                        |
| GET              | `/dashboard/summary`                             | 仪表盘统计（`rangeHours` 时间范围，默认 24 小时，`0` 表示不限时间）                                                                                                                                                                                                                                                                                              |
| GET/POST         | `/jobs`                                          | 任务列表（可按 `agentId` 匹配候选节点和标签、`group` 按分组名筛选，空值表示未分组）/ 创建任务                                                                                                                                                                                                                                                                    |
| GET/PATCH/DELETE | `/jobs/{id}`                                     | 任务详情 / 更新 / 删除；删除默认只做软删除（停止调度、从列表和统计消失，但保留执行记录与日志），传 `?purge=true` 才连同执行记录和日志文件一并物理删除；创建或更新支持 `execution`（`runtimeId`、`args`、`env`）、`notification`（`webhookId`、`events`）、`retryPolicy`（`maxAttempts`、`delaySecs`、`backoff`）和 `groupName`/`groupId`，传 `null` 清除相应设置 |
| GET/POST         | `/job-groups`                                    | 列出分组及可见任务数 / 新建分组（`name`，可选 `sortOrder`）                                                                                                                                                                                                                                                                                                      |
| PATCH/DELETE     | `/job-groups/{id}`                               | 重命名或调整分组顺序 / 删除分组；分组非空时返回 `409`，传 `?ungroup=true` 将任务移到未分组                                                                                                                                                                                                                                                                       |
| GET              | `/execution-runtimes`                            | 列出可选运行时（仅 `id` 和 `name`）                                                                                                                                                                                                                                                                                                                              |
| GET/PUT          | `/settings/execution-runtimes`                   | 管理员读取或整体保存运行时数组（`id`、`name`、`program`、`args`、`env`）                                                                                                                                                                                                                                                                                         |
| GET              | `/webhooks`                                      | 列出可选 Webhook（仅 `id` 和 `name`）                                                                                                                                                                                                                                                                                                                            |
| GET              | `/webhooks/defaults`                             | 读取新建任务/工作流的默认通知设置（不含 Webhook 密钥信息）                                                                                                                                                                                                                                                                                                       |
| GET/PUT          | `/settings/webhooks`                             | 管理员读取或整体保存 Webhook 数组（`id`、`name`、`url`、可选 `headers` 字符串映射），新建项省略 `id`                                                                                                                                                                                                                                                             |
| PUT              | `/settings/webhook-defaults`                     | 管理员保存新建任务/工作流的默认通知渠道和通知事件；渠道可设为不发送通知                                                                                                                                                                                                                                                                                          |
| POST             | `/jobs/{id}/trigger`                             | 立即手动运行                                                                                                                                                                                                                                                                                                                                                     |
| GET              | `/jobs/{id}/schedule-preview`                    | 预览未来最多 10 次计划触发时间（暂停或仅手动任务不返回时间）                                                                                                                                                                                                                                                                                                     |
| GET              | `/jobs/{id}/runs`                                | 任务的运行历史（分页，不含日志）                                                                                                                                                                                                                                                                                                                                 |
| GET/POST         | `/workflows`                                     | 工作流列表 / 创建（`name`、`scheduleKind`、`scheduleExpr`、统一 `notification`、按顺序排列的 `steps`）                                                                                                                                                                                                                                                           |
| GET/PUT/DELETE   | `/workflows/{id}`                                | 工作流详情 / 更新 / 删除；运行中需先暂停定时调度才能修改，仍运行时不可删除                                                                                                                                                                                                                                                                                       |
| PATCH            | `/workflows/{id}/enabled`                        | 启用或暂停工作流定时调度；不取消已排队或运行中的实例                                                                                                                                                                                                                                                                                                             |
| GET              | `/workflows/{id}/schedule-preview`               | 预览未来最多 10 次工作流计划触发时间                                                                                                                                                                                                                                                                                                                             |
| POST             | `/workflows/{id}/trigger`                        | 手动触发一次工作流，返回 `workflowRunId`                                                                                                                                                                                                                                                                                                                         |
| GET              | `/workflow-runs`                                 | 工作流执行记录（分页，步骤状态摘要）                                                                                                                                                                                                                                                                                                                             |
| GET              | `/workflow-runs/{id}`                            | 工作流运行详情和步骤执行记录                                                                                                                                                                                                                                                                                                                                     |
| GET              | `/runs`                                          | 工作空间运行记录（支持 `jobId`、`agentId`、`status`、`queuedAfter` 过滤，不含日志）                                                                                                                                                                                                                                                                              |
| GET              | `/runs/{id}`                                     | 运行详情（`output` 为 stdout 或历史输出，`stderr` 为标准错误，`error` 为执行错误）                                                                                                                                                                                                                                                                               |
| GET              | `/agents`                                        | 执行节点列表，含在线状态、接收任务设置、启动容量 `capacity`、容量覆盖 `capacityOverride`、脚本版本和当前空间执行中数量 `runningCount`                                                                                                                                                                                                                            |
| PUT              | `/agents/:id/capacity`                           | 管理员设置节点共享并发容量，JSON 请求体为 `1`–`256` 的整数，或 `null` 恢复启动配置                                                                                                                                                                                                                                                                               |
| GET              | `/agents/heartbeat-policy`                       | 节点统一的上报间隔、离线检查间隔和离线超时（秒）                                                                                                                                                                                                                                                                                                                 |
| GET              | `/settings/agent-heartbeat`                      | 读取全局心跳、日志回传和数据保留配置与最后修改时间                                                                                                                                                                                                                                                                                                               |
| PUT              | `/settings/agent-heartbeat`                      | 保存 `pollIntervalSecs`、`checkIntervalSecs`、`offlineAfterSecs`，返回生效配置                                                                                                                                                                                                                                                                                   |
| PUT              | `/settings/log-capture`                          | 保存 `headLines`、`tailLines`、`maxStreamKiB`（每流分别应用），返回生效配置                                                                                                                                                                                                                                                                                      |
| PUT              | `/settings/retention`                            | 管理员保存 `runRetentionDays`、`scriptReleaseRetentionCount`、`agentReleaseRetentionCount`，返回生效配置                                                                                                                                                                                                                                                         |
| GET/PUT          | `/settings/script-filters`                       | 读取／管理员保存脚本隐藏规则 `hidePatterns`（通配符数组，规则全局对所有工作空间生效）                                                                                                                                                                                                                                                                            |
| GET/PUT          | `/backups/policy`                                | 管理员读取或保存自动备份开关、间隔小时数（1–8760）和保留份数（1–100）；保存后立即按保留数清理旧文件                                                                                                                                                                                                                                                              |
| GET/POST         | `/backups/{kind}`                                | 管理员列出或立即创建 `tasks`、`workflows`、`settings`、`users` 类型备份                                                                                                                                                                                                                                                                                          |
| POST             | `/backups/bundle`                                | 管理员生成包含全部分类的单个 YAML 备份文件                                                                                                                                                                                                                                                                                                                       |
| GET              | `/backups/{kind}/{id}`                           | 下载备份 YAML 内容                                                                                                                                                                                                                                                                                                                                               |
| POST             | `/backups/{kind}/restore`                        | 管理员导入 YAML；任务/工作流可选择工作空间及冲突策略                                                                                                                                                                                                                                                                                                             |
| PATCH            | `/agents/{id}`                                   | 管理员设置 `acceptsTasks`（`true` 恢复，`false` 停止接收新任务）                                                                                                                                                                                                                                                                                                 |
| DELETE           | `/agents/{id}`                                   | 管理员清理离线节点的记录；仍在线、有未完成执行或有任务绑定时返回 `409`                                                                                                                                                                                                                                                                                           |
| GET              | `/scripts`                                       | 列出脚本和目录，含 `versionSource`、`releasedVersion`、可直接执行的 `releasedScripts`、全部 `releasedFiles` 和按隐藏规则过滤掉的 `hiddenCount`                                                                                                                                                                                                                   |
| POST             | `/scripts`                                       | 新建空脚本，不覆盖同名文件                                                                                                                                                                                                                                                                                                                                       |
| POST             | `/script-directories`                            | 新建目录（上级目录需存在）                                                                                                                                                                                                                                                                                                                                       |
| GET              | `/scripts/{path}`                                | 读取脚本，支持子目录                                                                                                                                                                                                                                                                                                                                             |
| PUT              | `/scripts/{path}`                                | 保存脚本（上限 1 MiB，Unix 下自动加执行权限）                                                                                                                                                                                                                                                                                                                    |
| GET/POST         | `/script-releases`                               | 查看版本和发布历史（`path` 按脚本查询；快照用 `before` 分页）／用完整版本 ID（`commit`）发布                                                                                                                                                                                                                                                                     |
| GET/POST         | `/script-commits`                                | 预览新增、修改和删除／提交已确认的全部改动（`paths`、`revision`、`message`），不推送或发布                                                                                                                                                                                                                                                                       |
| GET              | `/agent/script-releases/{commit}`                | 获取已发布版本的完整文件清单（Agent 令牌）                                                                                                                                                                                                                                                                                                                       |
| GET              | `/agent/script-releases/{commit}/blobs/{sha256}` | 下载该清单内的单个文件（Agent 令牌）                                                                                                                                                                                                                                                                                                                             |
| POST             | `/agent/contact`                                 | 批量注册、心跳、领任务、版本状态及结果回传；Agent 可请求长轮询（需 Bearer Token）                                                                                                                                                                                                                                                                                |
| GET              | `/agent/workspaces`                              | Agent 查询需注册的全部工作空间（需 Bearer Token）                                                                                                                                                                                                                                                                                                                |
| POST             | `/agent/register`                                | 默认空间旧版 Agent 注册（需 Bearer Token）                                                                                                                                                                                                                                                                                                                       |
| POST             | `/agent/heartbeat`                               | Agent 心跳（需 Token）                                                                                                                                                                                                                                                                                                                                           |
| POST             | `/agent/poll`                                    | 拉取任务，同时刷新心跳（需 Token）                                                                                                                                                                                                                                                                                                                               |
| POST             | `/agent/runs/result`                             | 回传执行结果（需 Token）                                                                                                                                                                                                                                                                                                                                         |

控制台接口使用登录 Cookie。未授权的空间返回 `404`；只读用户尝试写入授权空间时返回 `403`。不带空间前缀的兼容接口仍指向服务端默认空间，并检查该空间的授权。`/health` 不需登录，`/agent/*` 继续使用独立的 Agent Bearer Token。

## 设计要点

- **调度状态在内存中**：调度器为每个任务维护下一次触发时间；任务定义变更（`updatedAt`）后
  自动重新计算。长时间停机不会产生补跑风暴。
- **领取任务不依赖服务端反向连接**：Agent 主动发起长轮询 + 租约，天然适配 NAT/防火墙；
- **任务执行隔离**：Agent 通过子进程执行命令，超时杀进程；输出超限截断，避免撑爆内存与数据库。
- **脚本即任务**：新建任务时从 `CS_SCRIPTS_DIR` 选择脚本，任务保存脚本绝对路径并由 Agent 直接执行；
  在「脚本管理」中保存脚本时会自动补上执行权限。
- **API 优先**：Web 控制台只消费公开 REST API，便于后续接入 CLI 或第三方系统。

## 验证

提交前至少运行：

```bash
make fmt
make clippy
make test
make web-build
```
