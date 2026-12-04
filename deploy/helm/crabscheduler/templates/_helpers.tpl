{{/*
基础命名与标签。所有资源名都以 release 全名为前缀，避免同一命名空间内撞名。
*/}}

{{- define "crabscheduler.name" -}}
{{- default .Chart.Name .Values.nameOverride | trunc 63 | trimSuffix "-" -}}
{{- end -}}

{{- define "crabscheduler.fullname" -}}
{{- if .Values.fullnameOverride -}}
{{- .Values.fullnameOverride | trunc 63 | trimSuffix "-" -}}
{{- else -}}
{{- $name := default .Chart.Name .Values.nameOverride -}}
{{- if contains $name .Release.Name -}}
{{- .Release.Name | trunc 63 | trimSuffix "-" -}}
{{- else -}}
{{- printf "%s-%s" .Release.Name $name | trunc 63 | trimSuffix "-" -}}
{{- end -}}
{{- end -}}
{{- end -}}

{{- define "crabscheduler.chart" -}}
{{- printf "%s-%s" .Chart.Name .Chart.Version | replace "+" "_" | trunc 63 | trimSuffix "-" -}}
{{- end -}}

{{- define "crabscheduler.server.selectorLabels" -}}
app.kubernetes.io/name: {{ include "crabscheduler.name" . }}
app.kubernetes.io/instance: {{ .Release.Name }}
app.kubernetes.io/component: server
{{- end -}}

{{- define "crabscheduler.agent.selectorLabels" -}}
app.kubernetes.io/name: {{ include "crabscheduler.name" . }}
app.kubernetes.io/instance: {{ .Release.Name }}
app.kubernetes.io/component: agent
{{- end -}}

{{- define "crabscheduler.labels" -}}
helm.sh/chart: {{ include "crabscheduler.chart" . }}
app.kubernetes.io/version: {{ .Chart.AppVersion | quote }}
app.kubernetes.io/managed-by: {{ .Release.Service }}
{{- with .Values.commonLabels }}
{{ toYaml . }}
{{- end }}
{{- end -}}

{{- define "crabscheduler.server.labels" -}}
{{ include "crabscheduler.labels" . }}
{{ include "crabscheduler.server.selectorLabels" . }}
{{- end -}}

{{- define "crabscheduler.agent.labels" -}}
{{ include "crabscheduler.labels" . }}
{{ include "crabscheduler.agent.selectorLabels" . }}
{{- end -}}

{{/* 控制平面 Service 名，同时也是 Agent 的默认 server_url 主机。 */}}
{{- define "crabscheduler.serverServiceName" -}}
{{- printf "%s-server" (include "crabscheduler.fullname" .) -}}
{{- end -}}

{{- define "crabscheduler.serverUrl" -}}
{{- if .Values.agent.serverUrl -}}
{{- .Values.agent.serverUrl -}}
{{- else -}}
{{- printf "http://%s:%v" (include "crabscheduler.serverServiceName" .) .Values.server.port -}}
{{- end -}}
{{- end -}}

{{/* 控制平面配置 Secret：chart 自建，或用户提供的 existingServerSecret。 */}}
{{- define "crabscheduler.serverConfigSecretName" -}}
{{- if .Values.config.existingServerSecret -}}
{{- .Values.config.existingServerSecret -}}
{{- else -}}
{{- printf "%s-server-config" (include "crabscheduler.fullname" .) -}}
{{- end -}}
{{- end -}}

{{/* 执行节点配置 Secret：chart 自建，或用户提供的 existingAgentSecret。 */}}
{{- define "crabscheduler.agentConfigSecretName" -}}
{{- if .Values.config.existingAgentSecret -}}
{{- .Values.config.existingAgentSecret -}}
{{- else -}}
{{- printf "%s-agent-config" (include "crabscheduler.fullname" .) -}}
{{- end -}}
{{- end -}}

{{- define "crabscheduler.serviceAccountName" -}}
{{- if .Values.serviceAccount.create -}}
{{- default (include "crabscheduler.fullname" .) .Values.serviceAccount.name -}}
{{- else -}}
{{- default "default" .Values.serviceAccount.name -}}
{{- end -}}
{{- end -}}

{{- define "crabscheduler.serverDataClaimName" -}}
{{- if .Values.server.persistence.existingClaim -}}
{{- .Values.server.persistence.existingClaim -}}
{{- else -}}
{{- printf "%s-server-data" (include "crabscheduler.fullname" .) -}}
{{- end -}}
{{- end -}}

{{/* 入参：dict "ctx" $ "workspace" $ws */}}
{{- define "crabscheduler.workspaceClaimName" -}}
{{- if .workspace.existingClaim -}}
{{- .workspace.existingClaim -}}
{{- else -}}
{{- /* 工作空间 ID 允许下划线，资源名不允许，这里统一换成连字符。 */ -}}
{{- printf "%s-scripts-%s" (include "crabscheduler.fullname" .ctx) (.workspace.id | replace "_" "-") -}}
{{- end -}}
{{- end -}}

{{/* 工作空间是否使用 PVC：显式 persistence=false 才退化为 emptyDir。 */}}
{{- define "crabscheduler.workspaceUsesPvc" -}}
{{- $usePvc := true -}}
{{- if hasKey . "persistence" -}}
{{- $usePvc = .persistence -}}
{{- end -}}
{{- if $usePvc -}}true{{- else -}}false{{- end -}}
{{- end -}}

{{/*
配置文件的校验放在渲染阶段，把「能装上但起不来」变成「装不上并说明原因」。
*/}}
{{- define "crabscheduler.validate" -}}
{{- if ne (int .Values.server.replicas) 1 -}}
{{- fail "server.replicas 只能为 1：SQLite 单写 + 进程内调度器与内存态日志，多副本会重复触发任务。需要高可用请用 PVC 快照与 Ingress 多入口。" -}}
{{- end -}}
{{- if ne (toString .Values.server.env) "production" -}}
{{- if ne (toString .Values.server.env) "dev" -}}
{{- fail "server.env 只能是 production 或 dev" -}}
{{- end -}}
{{- end -}}
{{- if and (eq (toString .Values.server.env) "production") (not .Values.server.cookieSecure) -}}
{{- fail "server.env = production 时 server.cookieSecure 必须为 true，且控制台需经 HTTPS 访问；本机明文体验请设 server.env = dev。" -}}
{{- end -}}
{{- if not .Values.server.workspaces -}}
{{- fail "server.workspaces 至少要有一个工作空间" -}}
{{- end -}}
{{- $paths := list -}}
{{- $ids := list -}}
{{- range .Values.server.workspaces -}}
{{- if not .id -}}
{{- fail "server.workspaces 的每一项都必须有 id" -}}
{{- end -}}
{{- if has .id $ids -}}
{{- fail (printf "工作空间 id %q 重复：id 是 CS_WORKSPACES 的键，必须唯一" .id) -}}
{{- end -}}
{{- $ids = append $ids .id -}}
{{- if not .mountPath -}}
{{- fail (printf "工作空间 %q 缺少 mountPath（列表项是整体覆盖的，请把 mountPath 一起写上）" .id) -}}
{{- end -}}
{{- if not (regexMatch "^[a-z][a-z0-9_-]{0,47}$" (toString .id)) -}}
{{- fail (printf "工作空间 id %q 不合法：以小写字母开头，最多 48 个字符，只用小写字母、数字、- 和 _" .id) -}}
{{- end -}}
{{- if not (hasPrefix "/" .mountPath) -}}
{{- fail (printf "工作空间 %q 的 mountPath 必须是绝对路径" .id) -}}
{{- end -}}
{{- if has .mountPath $paths -}}
{{- fail (printf "工作空间目录 %q 重复，路径必须唯一" .mountPath) -}}
{{- end -}}
{{- $paths = append $paths .mountPath -}}
{{- end -}}
{{- if and (gt (int .Values.agent.replicas) 1) .Values.agent.name -}}
{{- fail "agent.replicas > 1 时不能设置 agent.name：节点身份只由名称决定，同名会被合并成一个节点。" -}}
{{- end -}}
{{- if or (lt (int .Values.agent.capacity) 1) (gt (int .Values.agent.capacity) 256) -}}
{{- fail "agent.capacity 取值 1–256" -}}
{{- end -}}
{{- end -}}
