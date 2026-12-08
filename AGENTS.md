# Crabscheduler 开发约定

## 项目概览

分布式任务调度系统：Rust workspace（`cs-core` / `cs-server` / `cs-agent`）+ 独立 Vue 3
前端（`web/`）。核心链路为「调度入队 → Agent 长轮询领取 → 执行 → 回传」。

本文件只保留开发时必须遵守的约定；细节按需查阅参考文档：

- [`docs/architecture.md`](docs/architecture.md) — 架构设计、调度与租约模型、扩展点
- [`docs/runtime.md`](docs/runtime.md) — 运行时行为（配置文件、心跳租约、容量与节点选择、
  多工作空间、日志与保留、任务运行时、重试、分组、Webhook、工作流、备份、权限、
  脚本版本发布、Docker Compose）
- [`docs/api.md`](docs/api.md) — API 接口清单（交互式文档在服务端 `/doc`）
- [`README.md`](README.md) / [`README.en.md`](README.en.md) — 面向用户的说明

## 目录结构

```
crabscheduler/
├── crates/
│   ├── cs-core/                # 领域模型、API 契约、cron/间隔计算（无 I/O）
│   ├── cs-server/              # 控制平面：axum API + 调度器 + SQLite 存储
│   │   ├── migrations/         # 内嵌 SQL 迁移
│   │   └── src/{http,scheduler,store}.rs
│   └── cs-agent/               # 执行节点：注册、轮询、命令执行、结果回传
├── web/                        # Vue 3 + Vuetify 3 + Vite 前端
├── deploy/helm/crabscheduler/  # Kubernetes 部署 chart（server Deployment + agent StatefulSet）
├── docker/                     # Agent 增强镜像（Java / Python）
├── docs/                       # architecture / runtime / api 参考文档
├── .env.example                # 全部配置项（CS_* 环境变量）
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
make helm-lint   # 校验 Helm chart（lint + 渲染）
make run         # 启动 cs-server
make agent       # 启动 cs-agent
make web-dev     # 前端开发服务器（代理 /api 到 8080）
docker compose up -d --build   # 容器部署（先 cp .env.example .env 并建好 data 目录）
```

不要用 `cargo run` 同时启动多个进程；联调时分终端运行 `make run` / `make agent` /
`make web-dev`。

本机联调的取值由 Makefile 显式钉住（`dev` 免登录、`127.0.0.1:8080`、`data/local-*`），
根目录 `.env` 只服务 docker compose（`0.0.0.0`、容器主机名、同名节点）。要改本机值用
`make run CS_BIND=...` 或 `CS_BIND=... make run`，不要改 `.env`；反过来，`.env` 里的
JSON 数组（`CS_AGENT_LABELS` 等）必须用单引号包住，否则 dotenvy 会吃掉双引号导致启动报错。

## 代码约定

- Rust edition 2021；`rustfmt` 最大行宽 100；clippy 警告视为错误。
- JSON 字段 camelCase（`#[serde(rename_all = "camelCase")]`），枚举值 snake_case；
  时间一律 UTC，序列化为 RFC3339，数据库中存字符串并按字典序比较。
- 数据库变更必须追加迁移文件（`crates/cs-server/migrations/NNNN_*.sql`），禁止修改已有
  迁移。迁移同时应用到主库和各工作空间库，而工作空间库在一次性身份迁移后没有 `agents`
  表，因此**涉及 `agents` 的列变更不能写进迁移**，要在 `Store::connect_options` 的
  `ensure_agent_columns` 中幂等补齐，否则工作空间库启动即失败。
- 前端类型定义在 `web/src/types/index.ts`，必须与 `cs-core/src/api.rs` 保持一致；
  路径别名 `@` 指向 `web/src`，页面组件放 `views/`，通用组件放 `components/`。
- 控制台 UI 支持中文/英文切换（`web/src/i18n.ts` + `web/src/locales/`）：用户可见文案
  一律走 `$t()`（模板）或 `t()`（脚本），非组件模块用 `i18n.global.t()`；中文原文即 i18n
  key，`web/src/locales/en.ts` 提供对应英文。新增文案时两个文件都要补。但 **server 与 agent
  的运行时日志（tracing 事件及其写入运行输出的文本）一律只用英文**，与界面语言无关，
  不要在 `tracing::*` 事件或回传日志里引入中文。
- **页面级通知**：用户操作的即时结果（保存、删除、触发、启停、测试发送等，无论成败）
  一律用页面底部 snackbar（成功 `success`、失败 `error`），组件通过
  `emit('notify', message, color?)` 上抛，由页面统一展示。例外仅三类：加载失败等
  **持续状态**用页面顶部 inline alert（可带重试入口）；对话框内的**本地表单校验**留在
  对话框内；`hiddenCount` 之类属于页面内容的**状态说明**不算通知。
- 配置通道是 `Args`（命令行）与 `EnvVars`（`CS_*` 环境变量，含当前目录 `.env` 兜底），优先级「命令行 >
  已导出环境变量 > 当前目录 `.env` > 内置默认」；**不要引入 TOML 配置文件**。新增配置键时同步
  `EnvVars::from_dotenv`、`Args` 里的同名参数、`.env.example`、README 的配置表和
  `docs/runtime.md` 的「配置」小节。
- 同步要求：新增或修改 API 后，同步更新 OpenAPI 定义、`web/src/api/` 和
  [`docs/api.md`](docs/api.md)；运行时行为变化时更新 [`docs/runtime.md`](docs/runtime.md)
  和 `.env.example`；用户可见行为变化时更新 `README.md` 与 `README.en.md`。
  新增配置键时同步 `deploy/helm/crabscheduler`（values → 两个配置 Secret）与
  [`docs/kubernetes.md`](docs/kubernetes.md)。
- `.dockerignore` 采用白名单（首行 `**`），新增进入构建上下文的文件/目录时必须补
  `!path` 规则，否则 `docker build` 报 `not found`。
- 容器运行身份：Compose 用 `user: "${CS_UID:-1000}:${CS_GID:-1000}"` 跟随宿主机用户（`.env`
  提供 `CS_UID` / `CS_GID`，默认 1000），`./data` 与 `./scripts` 都由部署者同一 uid 创建持有，
  不做 chown / chgrp；镜像里的 `USER crabscheduler`（10001）只服务直接 `docker run` 与 Helm。
  这些目录必须在 `up` 之前 `mkdir`，Docker 代建的属主是 root、与容器 uid 不一致。

## 关键不变量

- 领取任务必须使用带 `status = 'queued'` 条件的原子更新，不能先查后改。
- 回传结果必须校验 `run_id + agent_id + status = 'running'`。
- 任务并发上限在 SQL 层校验，不在应用层先查再插。
- 调度器重算下一次触发时以 `now` 为基准，避免补跑风暴。
- 任何未匹配的 `/api/*` 路径必须返回 JSON 404，不能被 SPA fallback 吞掉。
- `/assets/*` 不参与 SPA 回退：构建产物缺失时返回 404，不能回落 `index.html`。否则
  浏览器拿到 `text/html` 的模块脚本，只报 "Failed to fetch dynamically imported module"，
  真正原因（部署产物与 `index.html` 不同版本）被掩盖。`index.html` 发 `no-cache`，
  `/assets/*` 发长缓存，避免发版后旧 HTML 指向已删除的 chunk。
- 节点身份只由 `name` 决定，`hostname` 仅作展示；按 `hostname` 查重会让重建后的容器变成新节点。
- 工作空间不自动创建：库里没有空间时服务端照常启动（控制台引导创建第一个），创建的第一个空间
  置 `is_default = 1` 并占用主库；没有默认空间时不注册未带前缀的兼容路由与 Agent 批量协议，
  这些路径返回 JSON 404。`--scripts-dir` 只是可选的显式引导，不能给它内置默认值。
- 所有空间的业务数据共用主库，按 `workspace_id` 区分；`Store` 通过 `with_workspace` 绑定作用域，
  空间表查询必须带 `workspace_id`，`self.ws()` 在没有作用域时返回错误而不是"全部空间"。
  旧版本每空间一个的 `.workspaces/<ID>.sqlite` 由 `adopt_legacy_databases` 在启动时合并并改名
  `.merged`，不要再引入按空间分库的代码路径。
- 唯一索引必须包含 `workspace_id`（任务名、分组名），否则不同空间不能重名。
- 修改空间后必须重建 `AppState` 并重启该空间的调度器、离线检查与 Webhook 投递（三者各自
  持有一份 `AppState` 克隆，abort 是唯一能让它们换到新目录的方式），否则旧循环会继续用旧脚本目录。
- 默认空间仍由 `is_default` 标记，但未带前缀的兼容路由在启动时按当时的默认空间注册，
  因此控制台不开放切换；单库后切换本身只是改标志位，需要重启才能让 legacy 路由跟上。
- 回调投递历史在 `webhook_deliveries`：每次**实际发送**写一行（暂停/held 不写），保存渲染后的
  请求头与请求体、接收端状态码与响应摘要，每空间固定保留最近 1000 条。它与 `webhook_outbox`
  职责不同（outbox 是待投递队列，成功或放弃即删，不要复用它做历史）；记录含接收端密钥，
  查询接口只对管理员开放。

## 验证

提交前至少运行：

```bash
make fmt
make clippy
make test
make web-build
```

改动 `deploy/helm` 时另需 `make helm-lint`（本机需安装 Helm 3）。
