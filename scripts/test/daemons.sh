#!/usr/bin/env sh
# Crabscheduler 常驻任务示例。
# 每 2 秒输出一次，可用于验证常驻任务的输出回传与停止。
set -eu

i=0
while :; do
  i=$((i + 1))
  printf '%s tick %d\n' "$(date -u +"%Y-%m-%dT%H:%M:%SZ")" "$i"
  sleep 2
done
