# Crabscheduler Helm chart

部署 Crabscheduler：控制平面 `cs-server`（Deployment，固定单副本）与执行节点 `cs-agent`
（StatefulSet，Pod 名稳定）。

```bash
helm upgrade --install crabscheduler . \
  --namespace crabscheduler --create-namespace \
  --set ingress.enabled=true \
  --set 'ingress.hosts[0].host=crabscheduler.example.com' \
  --set 'ingress.tls[0].secretName=crabscheduler-tls' \
  --set 'ingress.tls[0].hosts[0]=crabscheduler.example.com'
```

完整说明（配置来源与凭据、存储、扩容、备份、排查）见
[`docs/kubernetes.md`](../../../docs/kubernetes.md)。所有可调项见 `values.yaml`。

几个不能改的前提：

- `server.replicas` 只能是 1：SQLite 单写、调度循环在进程内。
- 配置是 `CS_*` 环境变量：chart 写进两个 Secret（`<release>-server-config`、
  `<release>-agent-config`），容器用 `envFrom` 注入，值不会出现在 `kubectl describe pod` 里。
- `agent.replicas > 1` 时不能固定 `agent.name`，否则多个 Pod 会被合并成一个节点。
