#!/usr/bin/env sh
# Crabscheduler 除零错误示例脚本。
# 触发除零错误并以非零状态退出，可用于验证失败重试、Webhook 的 failed 事件
# 以及错误日志展示。
set -eu

echo "error from crabscheduler" >&2
date -u +"%Y-%m-%dT%H:%M:%SZ" >&2
echo $((1 / 0))
