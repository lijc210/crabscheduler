#!/usr/bin/env bash
set -u

cs-server &
server_pid=$!
cs-agent &
agent_pid=$!

stop_processes() {
  kill -TERM "$server_pid" "$agent_pid" 2>/dev/null || true
  wait "$server_pid" 2>/dev/null || true
  wait "$agent_pid" 2>/dev/null || true
}

trap stop_processes TERM INT

# Stop the container if either service exits; the remaining process is cleaned up.
wait -n "$server_pid" "$agent_pid"
exit_code=$?
stop_processes
exit "$exit_code"
