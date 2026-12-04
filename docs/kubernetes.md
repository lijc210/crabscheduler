# Kubernetes 部署（Helm）

Chart 位于 [`deploy/helm/crabscheduler`](../deploy/helm/crabscheduler)，把控制平面
`cs-server` 与执行节点 `cs-agent` 部署为独立工作负载：

| 资源 | 说明 |
| ---- | ---- |
| `Deployment/<release>-server` | 控制平面，**固定 1 副本**，`Recreate` 更新策略 |
| `Service/<release>-server` | 控制台与 Agent 通信入口（默认 `ClusterIP:8080`） |
| `StatefulSet/<release>-agent` | 执行节点，Pod 名稳定，每副本一块数据卷 |
| `Secret/<release>-server-config` | 控制平面的 `CS_*` 配置（含令牌与管理员密码） |
| `Secret/<release>-agent-config` | 执行节点的 `CS_*` 配置（含同一令牌） |
| `PersistentVolumeClaim` | 服务端数据 / 脚本目录 / Agent 缓存 |

应用配置用 `CS_*` 环境变量：chart 把它们写进上面两个 Secret，容器用 `envFrom` 注入。`envFrom`
只引用键名、不展开值，所以 `kubectl describe pod` 看不到令牌与密码。

## 前置条件

- Kubernetes ≥ 1.24，Helm 3。
- 一个可用的默认 StorageClass（或为各卷指定 `storageClass`）。
- 镜像：`ghcr.io/lijc210/crabscheduler-server` 与 `...-agent`，默认 tag 取 chart 的
  `appVersion`。私有仓库请配置 `imagePullSecrets`。需要 Python / Java 运行时，请自行构建
  [`docker/agent-with-python`](../docker/agent-with-python)、
  [`docker/agent-with-java`](../docker/agent-with-java) 并覆盖 `agent.image`。

## 安装

生产环境推荐启用 Ingress + TLS（`cookieSecure = true` 时控制台只能在 HTTPS 下登录）：

```bash
helm upgrade --install crabscheduler deploy/helm/crabscheduler \
  --namespace crabscheduler --create-namespace \
  --set ingress.enabled=true \
  --set ingress.className=nginx \
  --set 'ingress.hosts[0].host=crabscheduler.example.com' \
  --set 'ingress.tls[0].secretName=crabscheduler-tls' \
  --set 'ingress.tls[0].hosts[0]=crabscheduler.example.com'
```

用 cert-manager 签发证书时，给 `ingress.annotations` 加上
`cert-manager.io/cluster-issuer: letsencrypt-prod`。

本机试跑（免登录、明文 HTTP）可以直接端口转发：

```bash
helm upgrade --install crabscheduler deploy/helm/crabscheduler \
  --namespace crabscheduler --create-namespace \
  --set server.env=dev --set server.cookieSecure=false

kubectl -n crabscheduler port-forward svc/crabscheduler-server 8080:8080
# 打开 http://127.0.0.1:8080
```

`helm install` 结束时的 NOTES 会给出管理员密码与 Agent 令牌的读取命令：

```bash
kubectl -n crabscheduler get secret crabscheduler-server-config \
  -o jsonpath='{.data.admin-password}' | base64 -d
```

## 配置与凭据

- 所有可调项都在 `values.yaml`：`server.*` 映射成控制平面的 `CS_*`，`agent.*` 映射成执行节点的
  `CS_*`，键名与 `.env.example` 一致。改动后 `helm upgrade` 会因 `checksum/config` 变更自动滚动
  对应 Pod。
- `auth.agentToken` 与 `auth.adminPassword` 留空时随机生成，升级时通过 `lookup` 复用
  已有 Secret 中的值，不会让在线节点失联。
- **GitOps / `helm template` 场景**：渲染时无法 `lookup` 集群内资源，随机值每次都会变。
  这类部署必须显式设置 `auth.agentToken` 与 `auth.adminPassword`（并放进 Secret 管理的
  values 里），或使用下面的 `config.existingServerSecret` / `config.existingAgentSecret`。
- `config.existingServerSecret` / `config.existingAgentSecret` 指向你自己的 Secret，键名须是
  `CS_*`（见 `.env.example`）；此时 chart 不生成对应 Secret，也不会因配置变更自动滚动 Pod。
- `server.extraEnv` / `agent.extraEnv` 可追加环境变量，用于 chart 未覆盖的键，格式与容器 `env`
  列表相同。注意键名拼错**不会**报错，只会表现为该值没生效。

## 存储

| 卷 | 默认挂载点 | 内容 |
| -- | ---------- | ---- |
| `<release>-server-data` | `/data/crabscheduler-server` | 主 SQLite 数据库、`.workspaces/`、`.run-logs/`、`script-releases/`、`backups/` |
| `<release>-scripts-<id>` | `/app/scripts` | 默认空间的脚本工作区（每个空间一块） |
| StatefulSet `data` | `/data/crabscheduler-agent` | Agent 的发布版本缓存 |

- 服务端数据卷是**唯一**的数据库位置，必须持久化；`server.persistence.enabled=false`
  只用 emptyDir，仅供临时体验。
- chart 创建的 PVC 默认带 `helm.sh/resource-policy: keep`，`helm uninstall` 不会删除
  数据。确认不再需要后手动 `kubectl delete pvc`。把
  `persistenceKeepOnUninstall` 设为 `false` 可恢复 Helm 默认的删除行为。
- 所有卷默认 `ReadWriteOnce`，配上 `strategy: Recreate` 才能在重建时复用同一块卷。
- 卷的可写性依赖 `fsGroup: 10001`（容器运行用户）。存储不支持 `fsGroup`（例如某些 NFS
  驱动）时，需要自行保证 uid 10001 可写，否则服务端启动时报数据库只读。
- `server.workspaces` 只声明要挂载的脚本目录卷；工作空间记录保存在数据库中，由管理员在控制台创建。
  全新安装启动后数据库里没有任何空间，登录控制台会引导创建第一个（脚本目录填上表中对应的
  `mountPath`），创建的第一个空间即为默认空间。每一项都要写 `mountPath`（列表是整体覆盖的），
  路径必须唯一、不嵌套：

```yaml
server:
  workspaces:
    - id: default
      mountPath: /app/scripts
      size: 2Gi
    - id: ops
      mountPath: /srv/workspaces/ops
      size: 1Gi
```

## 访问与 TLS

- `server.env = "production"` 建议配 `cookieSecure = true` 并经 HTTPS 访问。设为 `false` 也能
  启动，但 NOTES、启动日志、网页登录页与控制台顶部会常驻警告（登录态明文传输）；`true` 却在
  明文 HTTP 下访问时，登录接口返回 `426 https_required` 且服务端日志同步报错。反代需保留原始
  `Host` 并转发 `X-Forwarded-Proto: https`（Ingress 通常已设置），服务端据此判断请求是否 HTTPS。
- `server.env = "dev"` 免登录，且只接受 `localhost` 或 IP 形式的 `Host`，域名一律拒绝；
  不要把 dev 模式暴露到集群外。
- 需要固定 NodePort / LoadBalancer 时改 `server.service.type`，并用 `server.service.nodePort`
  指定端口（留空由集群分配）。

## 执行节点

- 用 StatefulSet 而不是 Deployment：Pod 名 `<release>-agent-0` 稳定，Agent 默认用主机名
  作为节点身份，重建后不会在控制台多出一个新节点。**不要**给 `agent.name` 固定值并同时
  扩多副本，那会把多个 Pod 合并成一个节点（chart 会直接拒绝这种组合）。
- 扩容：`helm upgrade --reuse-values --set agent.replicas=3`，每副本自动获得独立 PVC。
- 任务匹配靠标签：默认 `["env=prod"]`，按需改成 `["env=prod","zone=cn-north"]` 等。
- 节点不开放入站端口，只主动连控制平面；`agent.serverUrl` 留空时用集群内
  `http://<release>-server:8080`。
- 明文 HTTP 下同步已发布脚本版本需要信任该主机，chart 已把控制平面 Service 名写进
  `allow_plaintext_release_hosts`；走外网 HTTPS 时无需额外配置。
- 需要往 Pod 里塞工具链、JAR 或凭据时用 `agent.extraVolumes` / `agent.extraVolumeMounts`。
- Agent 收到 SIGTERM 后先停止领取并排空执行中的任务（最多 30 秒），
  `terminationGracePeriodSeconds` 默认 45，缩短它会截断排空过程。

## 升级、回滚与备份

```bash
helm upgrade crabscheduler deploy/helm/crabscheduler -n crabscheduler -f values-prod.yaml
helm rollback crabscheduler 1 -n crabscheduler
```

数据库与执行日志在同一个数据卷里，升级前请备份：

```bash
# 1. 停掉控制平面，保证 SQLite 没有写入
kubectl -n crabscheduler scale deploy/crabscheduler-server --replicas=0

# 2. 用临时 Pod 挂载同一块 PVC 读出数据（RWO 卷同时只能挂一个节点，先停 Pod）
kubectl -n crabscheduler run pvc-reader --image=busybox --restart=Never \
  --overrides='{"spec":{"containers":[{"name":"pvc-reader","image":"busybox","command":["sleep","3600"],"volumeMounts":[{"name":"data","mountPath":"/data"}]}],"volumes":[{"name":"data","persistentVolumeClaim":{"claimName":"crabscheduler-server-data"}}]}}'

kubectl -n crabscheduler wait --for=condition=Ready pod/pvc-reader --timeout=60s
kubectl -n crabscheduler cp pvc-reader:/data ./crabscheduler-data
kubectl -n crabscheduler delete pod pvc-reader

# 3. 恢复控制平面
kubectl -n crabscheduler scale deploy/crabscheduler-server --replicas=1
```

也可以直接用存储层的 VolumeSnapshot，但同样建议先缩到 0 副本再打快照。

恢复时把 `crabscheduler.db`、`crabscheduler.db.workspaces/`、`crabscheduler.db.run-logs/`
与 `script-releases/` 一起还原——只还原数据库会丢掉执行日志与引用。

## 卸载

```bash
helm uninstall crabscheduler -n crabscheduler
```

Deployment / Service / StatefulSet / Secret 会被删除；带 `keep` 注解的 PVC 与服务端
StatefulSet 的 PVC 会保留。确认数据不再需要后：

```bash
kubectl -n crabscheduler delete pvc -l app.kubernetes.io/instance=crabscheduler
```

## 限制与排查

- **不能扩服务端副本**：SQLite 单写、调度循环与部分状态在进程内，多副本会重复触发任务。
  chart 对 `server.replicas > 1` 直接渲染失败。需要更高可用性请依赖 PVC 快照与快速重建。
- **Pod 起不来**：`adminPassword` 短于 12 字节、`CS_AGENT_CAPACITY` 不是数字、`CS_ENV` 不是
  `production`/`dev`，都会在启动时报错；`kubectl logs` 会给出具体变量名。
  键名拼错时不会报错，只会表现为值没生效，核对 `.env.example`。
- **登录后立刻掉线 / 无法登录**：`cookieSecure = true` 却用明文 HTTP 访问。改用 HTTPS，
  或临时 `--set server.env=dev`。
- **Agent 在控制台显示「未启用版本同步」**：`serverUrl` 是明文 HTTP 且主机不在
  `allow_plaintext_release_hosts` 里。改用 HTTPS 或补上主机名。
- **每次升级多出一个离线节点**：把 `agent.name` 显式固定、或改用 StatefulSet（本 chart
  默认）；Deployment + 随机 Pod 名会让主机名每次都变。
