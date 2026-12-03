SHELL := /bin/sh

.PHONY: help build check test clippy fmt run agent web-install web-dev web-build helm-lint dev clean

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

run:
	cargo run -p cs-server

agent:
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