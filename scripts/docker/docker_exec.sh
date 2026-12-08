#!/usr/bin/env sh
# Crabscheduler 示例脚本。
# 可以直接在「脚本管理」页面编辑并保存，保存后会立即写回这个文件。
set -eu

echo "docker exec from crabscheduler"
date -u +"%Y-%m-%dT%H:%M:%SZ"
docker exec crabscheduler-agent-docker echo "hello world"
