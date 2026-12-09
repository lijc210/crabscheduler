# 🦀 Crabscheduler

简体中文 | [English](README.en.md)

基于 Rust 的分布式任务调度系统：**统一调度 + 远程任务执行 + Web 可视化管理**。

- 控制节点 `cs-server`：调度引擎、任务/节点管理、Agent 通信、静态前端托管
- 执行节点 `cs-agent`：自动注册、心跳、拉取任务、执行命令、回传结果
- 管理界面 `web`：Vue 3 + Vuetify 3 + Vite + TypeScript，自适应，移动端友好

## 特性

- **调度**：控制台新建任务可选 Cron（5/6 段）或固定间隔（`30s` / `5m` / `2h` / `1d`），也可手动触发
- **任务克隆**：一键复制任务的完整配置（默认停用），改名即可快速创建相似任务
- **分发**：Agent 主动长轮询，服务端以租约（lease）方式原子分配任务
- **常驻任务**：保持一个常驻进程运行，异常退出自动重启；禁用或正常退出后保持停止
- **节点选择**：按指定节点、标签或全部匹配节点执行；不选择时自动分配
- **工作流**：步骤按依赖（DAG）编排，前置步骤全部成功才接续；互不依赖的分支并行执行；每步可指定候选节点或匹配标签
- **故障恢复**：租约过期自动标记失败；心跳超时的节点显示为离线
- **并发控制**：单任务并发上限在 SQL 层原子校验，避免超发
- **可观测**：结构化日志、执行输出捕获（默认每流 256 KiB，可配置）、执行节点与服务端节点的实时日志、运行中执行的实时输出、仪表盘统计
- **中英文界面**：控制台一键切换中文/英文，偏好保存在浏览器中；服务端与 Agent 的运行时日志始终为英文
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
在本地执行后回传结果。完整流程与状态机见 [`docs/architecture.md`](docs/architecture.md)。

## 快速开始

### Docker Compose

需要 Docker 与 Docker Compose v2。部署参数全部走环境变量，不挂任何配置文件：

```bash
cp .env.example .env
# 填 CS_AGENT_TOKEN（openssl rand -hex 32）与 CS_ADMIN_PASSWORD；
docker compose up -d          # 拉取官方镜像
```

打开 <http://127.0.0.1:8080>。

主 compose 只拉镜像、不带 `build` 段。改过源码要先用仓库根目录的 `Dockerfile` 在本地构建，
再用同名 tag 覆盖后 `docker compose up -d`：

```bash
docker build --target server -t ghcr.io/lijc210/crabscheduler-server:latest .
docker build --target agent  -t ghcr.io/lijc210/crabscheduler-agent:latest .
```

### Kubernetes（Helm）

Chart 在 [`deploy/helm/crabscheduler`](deploy/helm/crabscheduler)：控制平面是固定单副本的
Deployment，执行节点是 StatefulSet（Pod 名稳定，重建后不会变成新节点）。配置同样只有 `CS_*`
环境变量一条路：chart 把它们写进两个 Secret，容器用 `envFrom` 注入（只引用键名，值不会出现在
`kubectl describe pod` 里）：

```bash
helm upgrade --install crabscheduler deploy/helm/crabscheduler \
  --namespace crabscheduler --create-namespace \
  --set ingress.enabled=true \
  --set 'ingress.hosts[0].host=crabscheduler.example.com' \
  --set 'ingress.tls[0].secretName=crabscheduler-tls' \
  --set 'ingress.tls[0].hosts[0]=crabscheduler.example.com'
```

本机免登录体验改用 `--set server.env=dev --set server.cookieSecure=false`，再
`kubectl port-forward svc/crabscheduler-server 8080:8080`。管理员密码与 Agent 令牌由 chart
随机生成，安装结束的 NOTES 给出读取命令；也可以复用已有 Secret 或显式指定。存储、扩容、
备份与排查见 [`docs/kubernetes.md`](docs/kubernetes.md)。

### 独立二进制包

每次 GitHub Release 会附带 macOS（Intel / Apple 芯片）、Linux（x86_64 / ARM64）和 Windows（x86_64）压缩包。包内包含 `crabscheduler-server` 和 `crabscheduler-agent` 两个可执行文件、前端静态文件，以及说明全部键的 `.env.example`。两个程序启动时都会读取当前目录的 `.env`，共用同一个随机 `CS_AGENT_TOKEN`，数据目录分开：

```bash
cp .env.example .env
# .env：填 CS_AGENT_TOKEN、CS_ADMIN_USERNAME、CS_ADMIN_PASSWORD，
#       并设置 CS_SERVER_URL=http://127.0.0.1:8080

./crabscheduler-server --data-dir ./data/server   # 终端 1：控制平面，监听 127.0.0.1:8080
./crabscheduler-agent  --data-dir ./data/agent    # 终端 2：执行节点
```

也可以继续用导出的环境变量启动（已导出的值优先于 `.env`）：

```bash
export CS_AGENT_TOKEN=$(openssl rand -hex 32)
export CS_ADMIN_USERNAME=admin
export CS_ADMIN_PASSWORD=$(openssl rand -hex 16)

CS_DATA_DIR="$PWD/data/server" ./crabscheduler-server   # 终端 1：控制平面，监听 127.0.0.1:8080
CS_DATA_DIR="$PWD/data/agent" CS_SERVER_URL=http://127.0.0.1:8080 ./crabscheduler-agent  # 终端 2
```

Windows 使用对应的 `.exe` 文件。`CS_AGENT_TOKEN`、`CS_DATA_DIR` 这类按主机变化的值务必显式给出，否则会落到镜像内那套容器路径默认值。

### 版本升级

升级只需替换二进制或镜像：迁移 SQL 已编译进服务端，启动时自动执行，无需手动运行脚本。
升级前备份 Server 数据目录（Compose 为 `./data/crabscheduler-server`，其余部署为各自的
`CS_DATA_DIR`），并保留原目录或卷；Server 与 Agent 要一起升级，协议过旧的 Agent 会被拒绝上报
（控制台在「Agent 版本」处标出「版本过旧」）。迁移不支持降级，回退需恢复备份并用旧版本启动。

### 本地开发

环境要求：Rust stable、Node.js ≥ 20。

```bash
make run      # 终端 1：控制平面，dev 模式（免登录）+ 固定开发令牌
make agent    # 终端 2：执行节点，使用同一个开发令牌

# 终端 3：前端开发服务器
cd web && npm install && npm run dev
```

`make run` / `make agent` 会带上 `CS_ENV=dev`、`CS_COOKIE_SECURE=false`、同一个开发令牌
`dev-local-token-0123456789abcdef`，并把数据放在 `data/crabscheduler-server` / `data/crabscheduler-agent`，
不需要任何配置文件；想换值就导出同名变量再执行，比如 `CS_SERVER_LOG=debug make run`、`CS_BIND=0.0.0.0:8080 make run`。

打开 <http://localhost:5173>（dev 模式已免登录），先按页面引导创建工作空间，再创建一个间隔任务试试。
生产模式下前端由服务端托管：

```bash
make web-build
cargo run -p cs-server --release   # http://127.0.0.1:8080
```

服务端会托管 `web_dir`（默认 `web/dist`），未匹配路径回退到 `index.html`，
Vue Router 的 history 模式可直接工作。

## 配置

配置优先级 **命令行参数 > 已导出的 `CS_*` 环境变量 > 当前目录 `.env` > 内置默认值**。没有 TOML
配置文件：Docker Compose、Helm、独立二进制和本机开发都用同一套环境变量，两个程序启动时都会读取
当前目录的 `.env`，`.env.example` 是完整的键清单。

```bash
export CS_AGENT_TOKEN=$(openssl rand -hex 32)
export CS_ADMIN_USERNAME=admin
export CS_ADMIN_PASSWORD=$(openssl rand -hex 16)
export CS_DATA_DIR=/var/lib/crabscheduler-server
```

**Server**

| 环境变量            | 默认值                       | 说明                                                               |
| ------------------- | ---------------------------- | ------------------------------------------------------------------ |
| `CS_BIND`           | `127.0.0.1:8080`             | HTTP 监听地址                                                      |
| `CS_AGENT_TOKEN`    | —                            | 必填；与 Agent 的 `CS_AGENT_TOKEN` 相同的随机令牌                  |
| `CS_ADMIN_USERNAME` | —                            | 内置管理员用户名                                                   |
| `CS_ADMIN_PASSWORD` | —                            | 内置管理员密码，`CS_ENV=production` 时必填                         |
| `CS_COOKIE_SECURE`  | `false`                      | 置 `true` 时登录需 HTTPS；`false` 明文可登录但日志和登录页常驻警告 |
| `CS_ENV`            | `production`                 | 运行环境，取 `production` 或 `dev`；`dev` 免登录                   |
| `CS_SERVER_LOG`     | `info`                       | 仅服务端；tracing 过滤规则，`RUST_LOG` 不生效                      |
| `CS_WEB_DIR`        | `web/dist`                   | 前端构建产物目录                                                   |
| `CS_DATA_DIR`       | `/data/crabscheduler-server` | 数据目录：数据库、发布文件、备份                                   |
| `CS_BACKUP_DIR`     | `CS_DATA_DIR` 下的 `backups` | YAML 配置备份目录；默认跟随 `CS_DATA_DIR`                          |

**Agent**

| 环境变量                                 | 默认值                      | 说明                                                   |
| ---------------------------------------- | --------------------------- | ------------------------------------------------------ |
| `CS_SERVER_URL`                          | `http://127.0.0.1:8080`     | 控制平面地址                                           |
| `CS_AGENT_TOKEN`                         | `dev-agent-token-change-me` | 务必改为与服务端相同的随机令牌                         |
| `CS_DATA_DIR`                            | `/data/crabscheduler-agent` | Agent 数据目录，发布脚本缓存存放于此                   |
| `CS_AGENT_NAME`                          | 主机名                      | 节点名称，也是节点身份（同名即同一节点）               |
| `CS_AGENT_CAPACITY`                      | `8`                         | 启动并发容量（1–256）                                  |
| `CS_AGENT_LOG`                           | `info`                      | 仅 Agent；tracing 过滤规则，`RUST_LOG` 不生效          |
| `CS_AGENT_ALLOW_PLAINTEXT_RELEASE_HOSTS` | `["crabscheduler-server"]`  | 允许用明文 HTTP 同步脚本版本的主机名，`*` 表示任意主机 |
| `CS_AGENT_LABELS`                        | `["env=dev","zone=local"]`  | 任务匹配标签，JSON 数组                                |

请用 `openssl rand -hex 32` 分别生成管理员密码与 Agent 令牌。键名写错会被忽略而不是报错，以
`.env.example` 为准；每个键也可以改用同名命令行参数（`--bind`、`--agent-token`、
`--data-dir` 等，见 `--help`）。

请求日志（method、路径、状态、耗时）由 tower-http 产生，默认是 `debug` 级别，所以
`CS_SERVER_LOG=info` 下看不到。排障时只放开请求日志、保留服务端自身的 info：

```bash
CS_SERVER_LOG=info,tower_http=debug make run
```

服务端与 Agent 的日志级别分开控制：`CS_SERVER_LOG` 和 `CS_AGENT_LOG`，默认都是 `info`。过滤
只认这两个键（或各自的 `--log`），`RUST_LOG` 不生效。这两个键不受 `make run` / `make agent`
的默认值约束，写进 `.env` 或作为命令前缀都能生效。

## 功能说明

- **控制台账号**：内置管理员来自 `CS_ADMIN_USERNAME` / `CS_ADMIN_PASSWORD`；管理员可创建普通用户，授予只读/读写权限及空间、
  节点、标签授权。空间与节点授权用于筛选可见数据，不构成 Agent 执行沙箱。
- **多工作空间**：管理员在「管理节点 → 工作空间」创建空间并填写唯一的空间名称和服务器上的脚本目录，创建时校验目录是否存在；
  任务、脚本、运行记录按空间隔离，Agent 只注册一个全局节点身份并自动发现所有空间。
- **脚本管理**：可新建、编辑和删除脚本、目录；删除目录会连同其中的脚本与子目录一起移除，
  删除前显示数量并二次确认，只有具备写权限的用户可以删除。
- **脚本版本与发布**：支持 Git 工作区或普通目录，提交版本后按版本发布，Agent 后台增量同步；
  已入队运行锁定版本，回滚只需重新发布旧版本。
- **任务运行时**：默认自带 Shell、Python、Node 三个运行时，可改可增，支持默认参数与环境变量，
  任务可覆盖；每个任务都必须选运行时（没有直接执行或隐式 Shell 的路径），参数由 Agent 逐项传给进程。容器化任务和 `java -jar` 这类需要
  固定参数前置的用法写进脚本、用 Shell 运行（`docker run` 不要加 `-d`：容器比任务活得久，
  执行结束后会被 Agent 清掉并把该次运行判失败）。
- **后台进程不放过**：任务结束后仍有后台进程在跑时，Agent 会终止它们并把该次运行标记为失败，
  错误信息里给出残留进程的 PID 与命令行，并说明原因和改法；`docker run -d` 起的容器不在任务进程组里，Agent 会在
  这一跑的 `PATH` 最前面放一个 `docker` wrapper，给容器打上本次运行的 label，结束后按 label
  清理并同样判失败。
- **失败重试**：任务和工作流步骤可配置最多尝试次数、重试间隔与固定/指数退避；失败或超时后
  由服务端延迟重新排队，取消、停用或常驻任务不参与重试。
- **任务分组**：普通任务可归入单级分组，任务列表按分组分段展示并支持筛选；分组可重命名、
  排序和删除，删除非空分组时可将任务移到未分组。分组只影响组织与展示，不影响调度。
- **回调通知**：任务状态变化可推送到 Webhook（`started` / `succeeded` / `failed`），
  失败按退避重试，投递结果不影响任务状态；默认发送内置事件 JSON，也可自定义请求体与
  内容类型（JSON / 表单 / 纯文本），请求头和正文都支持 `{body.message}` 这类占位符，
  便于对接 Apprise 这类只认特定字段名的接收端；参数配置里可用「测试发送」先验证地址、
  请求头和模板。每次发送都留一条记录（「执行记录 → 回调记录」，管理员可见），
  可查看渲染后的请求参数、接收端状态码与响应摘要，便于排查 4xx/5xx。
- **工作流与备份**：工作流步骤可声明前置步骤，形成可并行的有向无环图；「管理节点」支持任务、
  工作流、参数和用户的 YAML 备份与恢复，恢复可按定时任务、常驻任务、工作流任务、参数配置、用户
  分别选择；任务环境变量与回调配置随任务一起备份。
- **执行日志**：Agent 按配置截断并回传 stdout/stderr，服务端按工作空间落盘；可设置执行记录、
  服务端版本和 Agent 本地版本的保留策略。
- **实时输出**：执行详情分「输出」与「实时」两个页签。运行中的执行边跑边推 stdout/stderr，
  stderr 标红，默认自动滚动并可暂停；日志只在打开页签时按需推送、只存内存，节点回传结果或进程
  结束时立即丢弃，事后仍以「输出」页签的归档结果为准。三处日志面板的时间戳统一为本地时间
  `2026/12/02 15:39:07`。
- **执行记录**：分「定时任务记录」「常驻任务记录」「工作流任务记录」三个页签，页面标题与顶部标题
  随页签切换；有写权限的用户可在「操作」列删除已结束的记录及其归档日志，排队中或运行中的记录
  需等执行结束或取消后才能删除。「管理节点」同样按「用户管理 / 参数配置 / 服务端节点」显示对应标题。
- **节点管理**：管理员可全局停止/恢复节点接收任务、调整并发容量、清理已离线退役节点。
- **服务端节点**：「管理节点 → 服务端节点」按执行节点的样式列出控制平面进程自身——主机名、监听地址、
  运行状态、启动时间与已运行时长、版本、工作空间数、在线执行节点数、执行中与排队任务数，每 30 秒
  自动刷新。点击「日志」列的图标查看该进程的运行日志（仅存内存，最近 2000 行，重启后清空）。

各项的边界条件、存储位置与升级迁移细节见 [`docs/runtime.md`](docs/runtime.md)。

## API

所有接口位于 `/api/v1`，JSON 字段为 camelCase，时间均为 UTC RFC3339。服务端提供：

- 交互式 API 文档：`/doc`
- OpenAPI 3.1 规范：`/api-docs/openapi.json`（可导入 Apifox、Postman 等）

多工作空间接口可在路径前加 `/workspaces/{id}`，不加前缀时使用默认空间。
全新安装不会自动创建空间：首次登录后控制台会引导你填写空间名称与服务器上已有的脚本目录，
创建的第一个空间即默认空间。
完整接口表见 [`docs/api.md`](docs/api.md)。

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
make helm-lint    # 校验 Helm chart（helm lint + 渲染）
```

## Roadmap

<!--- [ ] Agent ↔ Server 的 gRPC 双向流（更低延迟的推送与日志流）-->

<!--- [ ] PostgreSQL 支持与迁移适配-->

<!--- [ ] 完整 RBAC 与审计日志-->

<!--- [ ] 多调度中心选主（leader election）。-->

## License

Apache License
