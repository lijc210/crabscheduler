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
- **Workflows**: steps declare prerequisites (a DAG), so independent branches run in parallel and each step starts only after all of its prerequisites succeed; each step can pin candidate nodes or match labels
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

Requires Docker and Docker Compose v2. Everything is configured through environment variables;
no config file is mounted:

```bash
cp .env.example .env
# fill CS_AGENT_TOKEN (openssl rand -hex 32) and CS_ADMIN_PASSWORD;
# set CS_UID / CS_GID to `id -u` / `id -g`; adjust CS_ENV / CS_COOKIE_SECURE as needed
mkdir -p data/crabscheduler-server scripts
docker compose up -d --build
```

Stop with `docker compose down`, follow logs with `docker compose logs -f`.

`CS_AGENT_TOKEN` must be a **random** secret (`openssl rand -hex 32`) shared by the server and the
agent. `CS_ENV=production` should pair with `CS_COOKIE_SECURE=true` and an HTTPS reverse proxy in
front of the console. Plain-HTTP `production` + `false` is allowed, but the startup log and login page
show a permanent warning that the session travels in the clear; the other way round (`true` over plain
HTTP) returns `426 https_required` and writes the same explanation to the server console, because
browsers drop the cookie and login cannot work.

Open <http://127.0.0.1:8080>. A fresh database has no workspace, so the console asks for one:
pick any name and use `/app/scripts` (the mounted `./scripts`) as the script directory.
If port 8080 is taken:

```bash
CS_HOST_PORT=18080 docker compose up -d
```

Images use `latest` by default. Pin the server and agent versions with `CS_SERVER_TAG` and
`CS_AGENT_TAG` (or put them in the project-root `.env`):

```bash
CS_SERVER_TAG=0.1.0 CS_AGENT_TAG=0.1.0 docker compose up -d
```

### Kubernetes (Helm)

The chart lives in [`deploy/helm/crabscheduler`](deploy/helm/crabscheduler): the control plane
runs as a single-replica Deployment and executors as a StatefulSet (stable pod names, so a
restart never registers a new node). Configuration is `CS_*` environment variables only: the chart
writes them into two Secrets and injects them with `envFrom` (key names only, so values never show
up in `kubectl describe pod`):

```bash
helm upgrade --install crabscheduler deploy/helm/crabscheduler \
  --namespace crabscheduler --create-namespace \
  --set ingress.enabled=true \
  --set 'ingress.hosts[0].host=crabscheduler.example.com' \
  --set 'ingress.tls[0].secretName=crabscheduler-tls' \
  --set 'ingress.tls[0].hosts[0]=crabscheduler.example.com'
```

For a local trial without login, use `--set server.env=dev --set server.cookieSecure=false`
and `kubectl port-forward svc/crabscheduler-server 8080:8080`. The admin password and agent
token are generated by the chart; the NOTES printed after install show how to read them, and
you can also supply your own Secret or explicit values. Storage, scaling, backups and
troubleshooting are covered in [`docs/kubernetes.md`](docs/kubernetes.md).

### Standalone binary packages

Each GitHub Release includes packages for macOS (Intel / Apple silicon), Linux (x86_64 / ARM64), and
Windows (x86_64). Packages contain the `crabscheduler-server` and `crabscheduler-agent` executables,
web assets, and a `.env.example` listing every key. Both programs read the `.env` in the current
directory at startup, share one random `CS_AGENT_TOKEN`, and keep their data in separate directories:

```bash
cp .env.example .env
# .env: set CS_AGENT_TOKEN, CS_ADMIN_USERNAME, CS_ADMIN_PASSWORD,
#       and CS_SERVER_URL=http://127.0.0.1:8080

./crabscheduler-server --data-dir ./data/server   # terminal 1: control plane on 127.0.0.1:8080
./crabscheduler-agent  --data-dir ./data/agent    # terminal 2: execution agent
```

Exported variables still work and take precedence over `.env`:

```bash
export CS_AGENT_TOKEN=$(openssl rand -hex 32)
export CS_ADMIN_USERNAME=admin
export CS_ADMIN_PASSWORD=$(openssl rand -hex 16)

CS_DATA_DIR="$PWD/data/server" ./crabscheduler-server   # terminal 1: control plane on 127.0.0.1:8080
CS_DATA_DIR="$PWD/data/agent" CS_SERVER_URL=http://127.0.0.1:8080 ./crabscheduler-agent  # terminal 2
```

On Windows, use the corresponding `.exe` files. Host-specific values such as `CS_AGENT_TOKEN` and
`CS_DATA_DIR` must be set explicitly instead of falling back to the container-path defaults.

Server and agent must be upgraded together: an agent with an outdated protocol is rejected by the
server (the console flags it next to the agent version) instead of silently going quiet.

### Local development

Requires Rust stable and Node.js ≥ 20.

```bash
make run      # terminal 1: control plane in dev mode (no login) with a fixed dev token
make agent    # terminal 2: executor using the same dev token

# terminal 3: frontend dev server
cd web && npm install && npm run dev
```

`make run` / `make agent` set `CS_ENV=dev`, `CS_COOKIE_SECURE=false`, the same dev token
`dev-local-token-0123456789abcdef`, and keep data in `data/crabscheduler-server` / `data/crabscheduler-agent`, so no
config file is needed. Export a variable to override one, e.g. `CS_SERVER_LOG=debug make run` or
`CS_BIND=0.0.0.0:8080 make run`.

Open <http://localhost:5173> (dev mode needs no login), create the first workspace in the guided
setup, then create an interval job to try it out. In production the server serves the built frontend:

```bash
make web-build
cargo run -p cs-server --release   # http://127.0.0.1:8080
```

The server serves `web_dir` (default `web/dist`) and falls back to `index.html` for unmatched
paths, so Vue Router history mode works as-is.

## Configuration

Precedence is **command-line flags, exported `CS_*` variables, `.env` in the current directory,
then built-in defaults**. There is no TOML config file: Docker Compose, Helm, the standalone
binaries and local development all use the same variables; both programs read the `.env` in the
current directory at startup, and `.env.example` lists every key.

```bash
export CS_AGENT_TOKEN=$(openssl rand -hex 32)
export CS_ADMIN_USERNAME=admin
export CS_ADMIN_PASSWORD=$(openssl rand -hex 16)
export CS_DATA_DIR=/var/lib/crabscheduler-server
```

**Server**

| Env                 | Default                       | Description                                                |
| ------------------- | ----------------------------- | ---------------------------------------------------------- |
| `CS_BIND`           | `127.0.0.1:8080`              | HTTP listen address                                        |
| `CS_AGENT_TOKEN`    | —                             | Required; random token shared with the agent               |
| `CS_ADMIN_USERNAME` | —                             | Built-in admin user name                                   |
| `CS_ADMIN_PASSWORD` | —                             | Built-in admin password; required when `CS_ENV=production` |
| `CS_COOKIE_SECURE`  | `false`                       | `true` requires HTTPS to log in; `false` warns in log and login page |
| `CS_ENV`            | `production`                  | `production` or `dev`; `dev` disables console login        |
| `CS_SERVER_LOG`     | `info`                        | Server only; tracing filter, `RUST_LOG` has no effect       |
| `CS_WEB_DIR`        | `web/dist`                    | Built frontend assets                                      |
| `CS_DATA_DIR`       | `/data/crabscheduler-server`  | Data root: database, published files, backups              |
| `CS_BACKUP_DIR`     | `backups` under `CS_DATA_DIR` | YAML configuration backup directory; follows `CS_DATA_DIR` |

**Agent**

| Env                                      | Default                     | Description                                                              |
| ---------------------------------------- | --------------------------- | ------------------------------------------------------------------------ |
| `CS_SERVER_URL`                          | `http://127.0.0.1:8080`     | Control plane URL                                                        |
| `CS_AGENT_TOKEN`                         | `dev-agent-token-change-me` | Replace with the same random token as the server                         |
| `CS_DATA_DIR`                            | `/data/crabscheduler-agent` | Agent data root; script release cache lives here                         |
| `CS_AGENT_NAME`                          | hostname                    | Agent name, and its identity: the same name is the same node             |
| `CS_AGENT_CAPACITY`                      | `8`                         | Startup concurrency capacity (1–256)                                     |
| `CS_AGENT_LOG`                           | `info`                      | Agent only; tracing filter, `RUST_LOG` has no effect                     |
| `CS_AGENT_ALLOW_PLAINTEXT_RELEASE_HOSTS` | `["crabscheduler-server"]`  | Hosts allowed to serve release sync over plain HTTP; `*` trusts any host |
| `CS_AGENT_LABELS`                        | `["env=dev","zone=local"]`  | Task matching labels, JSON array                                         |

Generate independent secrets for the admin password and the agent token with
`openssl rand -hex 32`. A misspelled key is silently ignored rather than rejected, so use
`.env.example` as the reference; every key also has a matching flag (`--bind`, `--agent-token`,
`--data-dir`, … — see `--help`).

Request lines (method, path, status, latency) come from tower-http at `debug` level, so
`CS_SERVER_LOG=info` hides them. To expose only requests while keeping the server's own `info` logs:

```bash
CS_SERVER_LOG=info,tower_http=debug make run
```

The server and the agent have separate log levels: `CS_SERVER_LOG` and `CS_AGENT_LOG`, both
defaulting to `info`. Filtering reads only these keys (or each binary's `--log` flag; `RUST_LOG`
has no effect). They are exempt from the defaults `make run` / `make agent` inject, so setting them
in `.env` or as a command prefix both work.

## Features in detail

- **Console accounts**: the built-in administrator comes from `CS_ADMIN_USERNAME` / `CS_ADMIN_PASSWORD`. Admins can
  create users and grant read-only or read-write access plus workspace, agent and label scopes.
  Workspace and agent scoping filters visibility; it is not an execution sandbox.
- **Multiple workspaces**: administrators create workspaces in **Management node → Workspaces** with a
  unique name plus a script directory; the server checks that the path exists. Jobs, scripts and runs
  are isolated per workspace; an agent registers one global node identity and discovers every workspace.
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
  `failed`) with backoff retries; delivery failures never change job status. The default body is the
  built-in event JSON, and you can supply a custom body with its content type (JSON / form / plain
  text). Headers and body both accept placeholders such as `{body.message}`, which makes
  receivers such as Apprise workable. Settings offers a "test send" button to verify a destination,
  its headers and its template before saving. Every send is recorded under "Runs → Callback log"
  (administrators only) with the rendered request, receiver status code and response excerpt, so a
  4xx/5xx can be diagnosed without reproducing it.
- **Workflows and backups**: workflow steps declare prerequisites, forming a DAG with parallel
  branches; configuration management exports and restores jobs, workflows, settings and users as YAML.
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
used. A fresh installation creates no workspace: on first sign-in the console asks for a name and an
existing script directory on the server, and the first workspace becomes the default one.
The full endpoint table is in [`docs/api.md`](docs/api.md).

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
make helm-lint    # Validate the Helm chart (helm lint + render)
```

## Roadmap

<!--- [ ] Bidirectional gRPC stream between agents and the server (lower-latency push and log streaming)-->

<!--- [ ] PostgreSQL support and migration adaptation-->

<!--- [ ] Full RBAC and audit logging-->

<!--- [ ] Leader election for multiple schedulers-->

## License

MIT
