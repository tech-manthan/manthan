{{/* Names and labels. */}}
{{- define "manthan.name" -}}
{{- default .Chart.Name .Values.nameOverride | trunc 63 | trimSuffix "-" }}
{{- end }}

{{- define "manthan.fullname" -}}
{{- if .Values.fullnameOverride }}
{{- .Values.fullnameOverride | trunc 63 | trimSuffix "-" }}
{{- else }}
{{- $name := default .Chart.Name .Values.nameOverride }}
{{- if contains $name .Release.Name }}
{{- .Release.Name | trunc 63 | trimSuffix "-" }}
{{- else }}
{{- printf "%s-%s" .Release.Name $name | trunc 63 | trimSuffix "-" }}
{{- end }}
{{- end }}
{{- end }}

{{- define "manthan.labels" -}}
helm.sh/chart: {{ printf "%s-%s" .Chart.Name .Chart.Version | replace "+" "_" }}
app.kubernetes.io/name: {{ include "manthan.name" . }}
app.kubernetes.io/instance: {{ .Release.Name }}
app.kubernetes.io/version: {{ .Chart.AppVersion | quote }}
app.kubernetes.io/managed-by: {{ .Release.Service }}
{{- end }}

{{- define "manthan.selector" -}}
app.kubernetes.io/name: {{ include "manthan.name" .root }}
app.kubernetes.io/instance: {{ .root.Release.Name }}
app.kubernetes.io/component: {{ .component }}
{{- end }}

{{- define "manthan.serviceAccountName" -}}
{{- if .Values.serviceAccount.create }}
{{- default (include "manthan.fullname" .) .Values.serviceAccount.name }}
{{- else }}
{{- default "default" .Values.serviceAccount.name }}
{{- end }}
{{- end }}

{{- define "manthan.image" -}}
{{- $tag := .Values.image.tag | default (printf "%s%s" .Chart.AppVersion (ternary "-slim" "" (eq .Values.image.flavour "slim"))) }}
{{- printf "%s:%s" .Values.image.repository $tag }}
{{- end }}

{{- define "manthan.workerImage" -}}
{{- $w := .Values.workers }}
{{- $tag := $w.image.tag | default (printf "%s-%s-%s" .Chart.AppVersion $w.engine $w.image.accelerator) }}
{{- printf "%s:%s" $w.image.repository $tag }}
{{- end }}

{{- define "manthan.workerService" -}}
{{- printf "%s-worker" (include "manthan.fullname" .) | trunc 63 | trimSuffix "-" }}
{{- end }}

{{- define "manthan.cnpgName" -}}
{{- printf "%s-pg" (include "manthan.fullname" .) | trunc 50 | trimSuffix "-" }}
{{- end }}

{{- define "manthan.valkeyName" -}}
{{- printf "%s-valkey" (include "manthan.fullname" .) | trunc 63 | trimSuffix "-" }}
{{- end }}

{{/* The keys of the referenced Secret that the gateway mounts as files. */}}
{{- define "manthan.gatewaySecretKeys" -}}
{{- $k := .Values.secrets.keys }}
{{- $keys := list $k.proxySecret }}
{{- if $k.jwtKey }}{{ $keys = append $keys $k.jwtKey }}{{ end }}
{{- if $k.sealingKey }}{{ $keys = append $keys $k.sealingKey }}{{ end }}
{{- if not .Values.postgres.cnpg.enabled }}{{ $keys = append $keys $k.databaseUrl }}{{ end }}
{{- if and (eq .Values.config.clusterMode "cluster") (not .Values.valkey.enabled) }}{{ $keys = append $keys $k.valkeyUrl }}{{ end }}
{{- if .Values.workers.enabled }}{{ $keys = append $keys $k.workerTokens }}{{ $keys = append $keys $k.engineKey }}{{ end }}
{{- if .Values.metrics.enabled }}{{ $keys = append $keys $k.metricsToken }}{{ end }}
{{- toJson $keys }}
{{- end }}

{{/* Stops rendering with a clear message when a required value is missing. */}}
{{- define "manthan.validate" -}}
{{- if not .Values.config.publicUrl }}{{ fail "config.publicUrl is required (the URL people use)" }}{{ end }}
{{- if not .Values.secrets.existingSecret }}{{ fail "secrets.existingSecret is required: the Secret with the server's keys (see the chart README)" }}{{ end }}
{{- if and (gt (int .Values.gateway.replicas) 1) (ne .Values.config.clusterMode "cluster") }}{{ fail "more than one gateway replica needs config.clusterMode = cluster" }}{{ end }}
{{- if and .Values.gateway.autoscaling.enabled (ne .Values.config.clusterMode "cluster") }}{{ fail "gateway.autoscaling needs config.clusterMode = cluster" }}{{ end }}
{{- if and .Values.workers.enabled (or (not .Values.workers.model) (not .Values.workers.modelName)) }}{{ fail "workers.model and workers.modelName are required with workers.enabled" }}{{ end }}
{{- if and .Values.workers.keda.enabled (not .Values.workers.keda.prometheusAddress) }}{{ fail "workers.keda.prometheusAddress is required with workers.keda.enabled" }}{{ end }}
{{- if and .Values.ingress.enabled (not .Values.ingress.host) }}{{ fail "ingress.host is required with ingress.enabled" }}{{ end }}
{{- if and .Values.cloudflared.enabled (not .Values.cloudflared.tokenSecret.name) }}{{ fail "cloudflared.tokenSecret.name is required with cloudflared.enabled" }}{{ end }}
{{- if and .Values.metrics.serviceMonitor.enabled (not .Values.metrics.enabled) }}{{ fail "metrics.serviceMonitor needs metrics.enabled" }}{{ end }}
{{- end }}
