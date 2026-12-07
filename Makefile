SHELL := /bin/sh

.PHONY: help build check test clippy fmt run agent web-install web-dev web-build helm-lint clean

help:
	@echo "Crabscheduler"
	@echo ""
	@echo "  make build       构建 Rust workspace 与前端"
	@echo "  make check       cargo check + 前端类型检查"
	@echo "  make test        Rust 测试"
	@echo "  make clippy      clippy（warnings as errors）"
	@echo "  make fmt         格式化 Rust 代码"
	@echo "  make run         启动控制平面 (cs-server)"
	@echo "  make agent       启动执行节点 (cs-agent)"
	@echo "  make web-install 安装前端依赖"
	@echo "  make web-dev     前端开发服务器 (http://localhost:5173)"
	@echo "  make web-build   构建前端到 web/dist"
	@echo "  make helm-lint   校验 Helm chart（lint + 渲染）"
	@echo "  make clean       清理构建产物"

build:
	cargo build
	$(MAKE) web-build

check:
	cargo check --all-targets
	cd web && npm run type-check

test:
	cargo test

clippy:
	cargo clippy --all-targets -- -D warnings

fmt:
	cargo fmt --all

# 本机开发不需要任何配置文件：本地值全部由这里给出（dev 免登录、固定开发令牌、
# 数据目录见下面的 CS_DATA_DIR）。进程环境变量优先于 .env，所以下面每个会影响本机行为
# 的键都显式赋值，让根目录那份 compose 用的 .env（0.0.0.0 监听、容器主机名、同名节点、
# 8 并发、容器标签）不会漏到本机进程里。想改本机值用 `make run CS_BIND=...`，
# 或 `CS_BIND=... make run`。
#
# 例外是日志级别 CS_SERVER_LOG / CS_AGENT_LOG：它们只影响输出，读 .env 不会影响连通性
# 或节点身份，所以不在这里钉默认值——写进 .env 就等于对 make run / make agent 生效。
#
# 空库（新的 CS_DATA_DIR）不会自动创建空间：登录后按页面引导创建第一个，
# 脚本目录填仓库根的 ./scripts（已存在）。
DEV_TOKEN = dev-local-token-0123456789abcdef

run:
	CS_ENV=$${CS_ENV:-dev} CS_COOKIE_SECURE=$${CS_COOKIE_SECURE:-false} \
	CS_BIND=$${CS_BIND:-127.0.0.1:8080} \
	CS_AGENT_TOKEN=$${CS_AGENT_TOKEN:-$(DEV_TOKEN)} \
	CS_DATA_DIR=$${CS_DATA_DIR:-data/crabscheduler-server} \
	cargo run -p cs-server

# CS_AGENT_CAPACITY / CS_AGENT_LABELS 赋空值：空值被视为未设置，于是走内置默认，
# 同时挡住 .env 里的容器取值（.env 的 JSON 数组写法还会让 dotenvy 吃掉双引号）。
agent:
	CS_AGENT_TOKEN=$${CS_AGENT_TOKEN:-$(DEV_TOKEN)} \
	CS_SERVER_URL=$${CS_SERVER_URL:-http://127.0.0.1:8080} \
	CS_AGENT_NAME=$${CS_AGENT_NAME:-local-dev} \
	CS_AGENT_CAPACITY= CS_AGENT_LABELS= \
	CS_DATA_DIR=$${CS_DATA_DIR:-data/crabscheduler-agent} \
	cargo run -p cs-agent

web-install:
	cd web && npm install

web-dev:
	cd web && npm run dev

web-build:
	cd web && npm run build

helm-lint:
	helm lint deploy/helm/crabscheduler
	helm template crabscheduler deploy/helm/crabscheduler > /dev/null

clean:
	cargo clean
	rm -rf web/dist
