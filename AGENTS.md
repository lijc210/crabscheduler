# Crabscheduler 开发约定

## 项目概览

分布式任务调度系统：Rust workspace（`cs-core` / `cs-server` / `cs-agent`）+ 独立 Vue 3
前端（`web/`）。当前为可运行骨架，核心链路为「调度入队 → Agent 轮询领取 → 执行 → 回传」。

## 常用命令

```bash
make check       # cargo check + 前端类型检查
make test        # Rust 测试
make clippy      # clippy -D warnings
make fmt         # rustfmt
make build       # 构建 Rust 与前端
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
- 新增 API 后同步更新 `README.md` 的接口表和 `web/src/api/`。

## 关键不变量

- 领取任务必须使用带 `status = 'queued'` 条件的原子更新，不能先查后改。
- 回传结果必须校验 `run_id + agent_id + status = 'running'`。
- 任务并发上限在 SQL 层校验，不在应用层先查再插。
- 调度器重算下一次触发时以 `now` 为基准，避免补跑风暴。
- 任何未匹配的 `/api/*` 路径必须返回 JSON 404，不能被 SPA fallback 吞掉。

## 验证

提交前至少运行：

```bash
make fmt
make clippy
make test
make web-build
```
