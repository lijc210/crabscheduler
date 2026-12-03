# 🦀 Crabscheduler

[简体中文](README.md) | English

A Rust-based distributed task scheduler: **central scheduling + remote execution + web console**.

- Control plane `cs-server`: scheduling engine, task/agent management, agent communication, static web hosting
- Executor `cs-agent`: self-registration, heartbeat, task polling, command execution, result reporting
- Console `web`: Vue 3 + Vuetify 3 + Vite + TypeScript, responsive and mobile friendly

> The core loop (schedule → dispatch → execute → report → display) is fully wired. See
> [`AGENTS.md`](AGENTS.md) for development conventions, [`docs/runtime.md`](docs/runtime.md) and
> [`docs/api.md`](docs/api.md) for runtime behavior and the full API table, and
> [`docs/architecture.md`](docs/architecture.md) for design notes (both currently in Chinese).

## Features

- **Scheduling**: Cron (5/6 fields) or fixed intervals (`30s` / `5m` / `2h` / `1d`), plus manual triggers
- **Job cloning**: duplicate a job's full configuration in one click (the clone starts disabled) to spin up similar tasks quickly
- **Dispatch**: agents long-poll the server, which leases tasks atomically
- **Resident tasks**: keep one long-running process alive, restarting it on abnormal exit; stops stay stopped
- **Node selection**: run on specific agents, matching labels, or all matching agents; auto-assign otherwise
- **Workflows**: steps run sequentially, and the next step only starts after the previous one succeeds
- **Fault recovery**: expired leases are marked failed; silent agents are shown as offline
- **Concurrency control**: per-job concurrency limits are enforced atomically in SQL
- **Observability**: structured logs, captured output (256 KiB per stream by default, configurable), live logs for agents and for the control-plane node itself, live output of a running execution, dashboard metrics
- **No external database**: SQLite with embedded migrations

## Architecture

```mermaid
flowchart LR
    subgraph Web["Web console"]
        UI[Jobs / Runs / Agents]
    end

    subgraph Server["cs-server control plane"]
        API[HTTP API /api/v1]
        SCHED[Scheduler]
        STORE[(SQLite)]
    end

    subgraph Agents["Executors"]
        A1[cs-agent A]
        A2[cs-agent B]
    end

    UI -->|REST| API
    SCHED --> STORE
    API --> STORE
    A1 -->|register / heartbeat / poll / report| API
    A2 -->|register / heartbeat / poll / report| API
```

The scheduler scans due jobs every second and enqueues them within the concurrency limit. Agents poll
for work, execute it locally and report results. See
[`docs/architecture.md`](docs/architecture.md) for the full flow and state machine.

## Quick start

### Docker Compose

Requires Docker and Docker Compose v2. Prepare the configuration first:

```bash
cp cs-server.toml.example cs-server.toml
cp cs-agent.toml.example cs-agent.toml
```

Set `admin_username` and `admin_password` in `cs-server.toml`, and put the **same random**
`agent_token` in both files (generate the secret with `openssl rand -hex 32`). Then run:

```bash
docker compose up -d --build
docker compose ps
```

Open <http://127.0.0.1:8080>. If port 8080 is taken:

```bash
CS_HOST_PORT=18080 docker compose up -d
```

Images use `latest` by default. Pin the server and agent versions with `CS_SERVER_TAG` and
`CS_AGENT_TAG` (or put them in the project-root `.env`):

```bash
CS_SERVER_TAG=0.1.0 CS_AGENT_TAG=0.1.0 docker compose up -d
```

These are Compose interpolation variables and are not read from `cs-server.toml` /
`cs-agent.toml`. The two TOML files are the only source of application config; the image
entrypoints pass `--config /app/cs-server.toml` and `--config /app/cs-agent.toml` respectively, so
Compose needs no `command` and sets no overriding environment variables. In the
containers keep `bind = "0.0.0.0:8080"` in `cs-server.toml`, and set `server_url =
"http://crabscheduler-server:8080"` plus `data_dir = "/app/agent-data"` in `cs-agent.toml`.
Relative paths resolve under the container workdir `/app` to the mounted volumes.

The console only binds to the host loopback address by default. For remote access, terminate HTTPS in
a reverse proxy, preserve the browser's `Host` header, and set `cookie_secure = true` in
`cs-server.toml`. With `env = "production"` this must be `true` or the server refuses to start and
logs the reason and the fix; for local plain-HTTP use only, switch to `env = "dev"` (no console
login), where the setting is not required.

Container deployments use `env = "production"` in `cs-server.toml` (the default) and do not read
the `ENV` variable. Setting it to `dev` disables console login and no longer requires a loopback
listener, but only `localhost` or literal IP `Host` headers are accepted (domain names are rejected
to block DNS rebinding); bound off loopback, anyone who can reach the port has admin rights. In the
split deployment the agent reaches the server over
plain HTTP by default, while script release sync trusts HTTPS, loopback addresses and the host name
`crabscheduler-server` (the Compose service name) out of the box; any other host must be listed in
`allow_plaintext_release_hosts` in `cs-agent.toml` as a JSON array such as
`["host.docker.internal"]` to accept that plaintext link, or put a TLS reverse proxy in front of
the server. An untrusted agent still registers, heartbeats and reports results for runs it already
has, but it will not sync published releases and the server stops leasing new jobs to it; the Agents
page shows "release sync disabled / dispatch paused" with troubleshooting hints instead of leaving
the node at "not ready". Restoring trust resumes dispatch without another agent restart.

### Standalone binary packages

Each GitHub Release includes packages for macOS (Intel / Apple silicon), Linux (x86_64 / ARM64), and
Windows (x86_64). Packages contain the `crabscheduler-server` and `crabscheduler-agent` executables,
web assets, and example configuration files. After extracting a package:

```bash
cp cs-server.toml.example cs-server.toml
cp cs-agent.toml.example cs-agent.toml
# Configure the admin account and set the same agent_token in both files
./crabscheduler-server   # terminal 1: control plane
./crabscheduler-agent    # terminal 2: execution agent
```

The two programs start the control plane and the execution agent separately. On Windows, use the
corresponding `.exe` files. The server and agent load `cs-server.toml` and `cs-agent.toml` from the
current working directory.

Server and agent must be upgraded together: an agent with an outdated protocol is rejected by the
server (the console flags it next to the agent version) instead of silently going quiet.

### Local development

Requires Rust stable and Node.js ≥ 20.

```bash
# 1. Prepare configuration
cp cs-server.toml.example cs-server.toml
cp cs-agent.toml.example cs-agent.toml

# 2. Start the control plane (terminal 1)
cargo run -p cs-server

# 3. Start an executor (terminal 2)
cargo run -p cs-agent

# 4. Start the frontend dev server (terminal 3)
cd web && npm install && npm run dev
```

Open <http://localhost:5173>, sign in with the configured admin account, and create an interval job
to try it out. In production the server serves the built frontend:

```bash
make web-build
cargo run -p cs-server --release   # http://127.0.0.1:8080
```

The server serves `web_dir` (default `web/dist`) and falls back to `index.html` for unmatched
paths, so Vue Router history mode works as-is.

## Configuration

`cs-server` reads `cs-server.toml` from the working directory and `cs-agent` reads `cs-agent.toml`
(the templates are `*.toml.example`; copy one and drop the suffix). Use `--config <path>` to point at
another file. Precedence is **command-line flags, then the TOML file, then built-in defaults**. No
configuration key reads an environment variable, including `ENV`, `RUST_LOG` and the former `CS_*`
names; the tracing filter comes only from `log` in the file or `--log`. systemd units and containers
should edit the file or pass explicit flags instead.

```toml
# cs-server.toml
bind = "127.0.0.1:8080"
agent_token = "same random token as cs-agent.toml"
admin_username = "admin"
admin_password = "random password, at least 12 bytes"
log = "info"

[workspaces]            # keep last: every key after a table header belongs to it
default = "scripts"
```

```toml
# cs-agent.toml
server_url = "http://127.0.0.1:8080"
token = "same random token as cs-server.toml"
capacity = 8
labels = ["env=dev", "zone=local"]
allow_plaintext_release_hosts = ["crabscheduler-server"]
log = "info"
```

**`cs-server.toml`**

| TOML key         | Default               | Description                                                      |
| ---------------- | --------------------- | ---------------------------------------------------------------- |
| `bind`           | `127.0.0.1:8080`      | HTTP listen address                                              |
| `agent_token`    | —                     | Required; random token matching `token` in `cs-agent.toml`       |
| `admin_username` | —                     | Built-in admin user name                                         |
| `admin_password` | —                     | Built-in admin password; required when `env = "production"`      |
| `cookie_secure`  | `false`               | Must be `true` in production or startup is refused                |
| `env`            | `production`          | Runtime environment: `production` or `dev`; `dev` disables login |
| `log`            | `info`                | tracing filter; `RUST_LOG` has no effect                         |
| `web_dir`        | `web/dist`            | Built frontend assets                                            |
| `[workspaces]`   | `default = "scripts"` | Workspace ID → script directory; `--workspaces` takes JSON       |
| `data_dir`       | `data`                | Data root: database, published files, backups                    |
| `backup_dir`     | `data/backups`        | YAML configuration backup directory                              |

**`cs-agent.toml`**

| TOML key                        | Default                     | Description                                                              |
| ------------------------------- | --------------------------- | ------------------------------------------------------------------------ |
| `server_url`                    | `http://127.0.0.1:8080`     | Control plane URL                                                        |
| `token`                         | `dev-agent-token-change-me` | Replace with the same random token as `agent_token` in `cs-server.toml`  |
| `data_dir`                      | `data/agent`                | Agent data root; script release cache lives here                         |
| `name`                          | hostname                    | Agent name, and its identity: the same name is the same node             |
| `capacity`                      | `8`                         | Startup concurrency capacity (1–256)                                     |
| `log`                           | `info`                      | tracing filter; `RUST_LOG` has no effect                                 |
| `allow_plaintext_release_hosts` | `["crabscheduler-server"]`  | Hosts allowed to serve release sync over plain HTTP; `*` trusts any host |
| `labels`                        | `["env=dev","zone=local"]`  | Task matching labels                                                     |

Generate independent secrets for the admin password and the agent token with
`openssl rand -hex 32`.

## Features in detail

- **Console accounts**: the built-in administrator comes from the configuration file. Admins can
  create users and grant read-only or read-write access plus workspace, agent and label scopes.
  Workspace and agent scoping filters visibility; it is not an execution sandbox.
- **Multiple workspaces**: the `[workspaces]` table maps IDs to directories. Jobs, scripts and runs are isolated
  per workspace; an agent registers one global node identity and discovers every workspace.
- **Script management**: create, edit and delete scripts and directories. Deleting a directory also
  removes its scripts and subdirectories; the confirmation shows the counts first. Only users with
  write access can delete.
- **Script versions and releases**: works with Git worktrees or plain directories. Commit a version,
  publish it, and agents sync incrementally in the background. Queued runs keep their pinned version;
  roll back by re-publishing an older version.
- **Execution runtimes**: configure global runtimes (Python, Java, …) with default arguments. Jobs can
  override arguments and environment variables; agents pass arguments directly to the process, without
  a shell.
- **Failure retries**: jobs and workflow steps can set a maximum attempt count, retry delay and fixed or
  exponential backoff. The server requeues failed or timed-out runs after the delay; canceled runs,
  disabled jobs and resident jobs are not retried.
- **Job groups**: standalone jobs can belong to a single-level group. The job list groups rows by
  group and filters by group; groups can be renamed, reordered and deleted, with an option to move
  their jobs to ungrouped. Groups only organise the console and never affect scheduling.
- **Webhook notifications**: job state changes can be delivered as webhooks (`started` / `succeeded` /
  `failed`) with backoff retries; delivery failures never change job status. Settings offers a
  "test send" button to verify a destination and its headers before saving.
- **Workflows and backups**: workflows run steps sequentially; configuration management exports and
  restores jobs, workflows, settings and users as YAML.
- **Execution logs**: agents truncate and report stdout/stderr, and the server stores them per workspace.
  Retention policies cover runs, server releases and agent-local releases.
- **Live output**: the run detail dialog has an "Output" and a "Live" tab. A running execution streams
  stdout/stderr while it runs, with stderr in red, auto-scroll on by default and a pause button. Lines
  are pulled only while the tab is open, kept in memory only, and discarded as soon as the agent reports
  the result or the process exits; the archived "Output" tab remains the record of what happened. All
  three log panels show local timestamps as `2026/12/02 15:39:07`.
- **Run history**: split into scheduled, resident and workflow tabs; the page heading and app-bar title
  follow the selected tab, as do the settings tabs (users / general / server node). Users with write
  access can delete finished runs and their archived logs from the "Actions" column; queued and running
  runs must finish or be canceled first.
- **Agent management**: admins can pause/resume task acceptance, adjust capacity, and clean up retired
  offline agents.
- **Control-plane node**: "Settings → Server node" lists the control-plane process the way agents are
  listed — hostname, listen address, status, start time and uptime, version, workspace count, online
  agents, and running/queued run counts — refreshed every 30 seconds. The icon in the "Log" column
  opens its own runtime log (memory only, last 2000 lines, cleared on restart).

See [`docs/runtime.md`](docs/runtime.md) for edge cases, storage layout and upgrade migration details.

## API

All endpoints live under `/api/v1`; JSON fields are camelCase and timestamps are UTC RFC3339.

- Interactive docs: `/doc`
- OpenAPI 3.1 spec: `/api-docs/openapi.json` (importable into Apifox, Postman, etc.)

Workspace-scoped endpoints accept a `/workspaces/{id}` prefix; without it the default workspace is
used. The full endpoint table is in [`docs/api.md`](docs/api.md).

## Development commands

```bash
make help         # List all commands
make check        # cargo check + frontend type check
make test         # Rust unit/integration tests
make clippy       # clippy (-D warnings)
make fmt          # rustfmt
make build        # Build Rust and the frontend
make web-build    # Build the frontend only
make run          # Start the control plane
make agent        # Start an executor
make web-dev      # Frontend dev server (proxies /api to 8080)
```

## Roadmap

<!--- [ ] Bidirectional gRPC stream between agents and the server (lower-latency push and log streaming)-->

<!--- [ ] PostgreSQL support and migration adaptation-->

<!--- [ ] Full RBAC and audit logging-->

- [ ] Step dependency orchestration (DAG)

<!--- [ ] Leader election for multiple schedulers-->

- [ ] Kubernetes deployment manifests (Helm / manifests)

## License

MIT
