---
title: Kubernetes (Helm)
description: Install Manthan Server on Kubernetes with the Helm chart - gateway replicas with autoscaling, GPU workers, KEDA, CloudNativePG, Valkey, cert-manager, external-dns and Prometheus.
sidebar:
  order: 4
---

The chart is in `deploy/helm/manthan` of the repository. It installs:

| Part | Kind | On by default |
|---|---|---|
| Gateway: the server, several replicas, with a small Caddy container in each pod | Deployment, Service, HorizontalPodAutoscaler, PodDisruptionBudget | yes |
| GPU workers: vLLM or SGLang pods that register themselves | StatefulSet, headless Service | no (`workers.enabled`) |
| Worker autoscaling on the gateway's queue depth | KEDA ScaledObject | no (`workers.keda.enabled`) |
| Postgres | CloudNativePG `Cluster` | no (`postgres.cnpg.enabled`); otherwise an external database |
| Valkey | StatefulSet | no (`valkey.enabled`); otherwise an external Valkey |
| Ingress with TLS from cert-manager and DNS from external-dns | Ingress, Certificate | no (`ingress.enabled`) |
| Cloudflare Tunnel connector | Deployment | no (`cloudflared.enabled`) |
| Metrics for Prometheus, alert rules and a Grafana dashboard | ServiceMonitor, PrometheusRule, ConfigMap | no (`metrics.*`) |
| Network policies | NetworkPolicy | no (`networkPolicy.enabled`) |

The chart never makes a Secret: you make one, and the chart refers to it.

## What you need

- Kubernetes 1.28 or newer, `kubectl` and Helm 3.12 or newer.
- The server image (and the worker image for GPUs) in a registry the cluster can pull from:
  [Container images](../docker/) shows how to build them; push them to your own registry.
- Whichever operators you turn on: CloudNativePG, KEDA, cert-manager, external-dns, the
  Prometheus operator, the NVIDIA (or AMD) GPU operator for GPU nodes.

## Step 1: the Secret

Make the values (each command prints one; keep them private):

```bash
openssl rand -hex 32                        # proxy-secret, valkey-password, engine-key, metrics-token
openssl rand -base64 32                     # sealing-key
openssl genpkey -algorithm ed25519 > jwt.pem   # jwt-key
```

Then the Secret, in the namespace you install into (`<ns>` is yours):

```bash
kubectl create namespace <ns>
kubectl -n <ns> create secret generic manthan-secrets \
  --from-literal=proxy-secret="$(openssl rand -hex 32)" \
  --from-literal=sealing-key="$(openssl rand -base64 32)" \
  --from-file=jwt-key=jwt.pem \
  --from-literal=database-url='postgres://<user>:<password>@<host>:5432/<database>' \
  --from-literal=valkey-url='redis://:<password>@<host>:6379/0'
rm jwt.pem
```

| Key | Needed when |
|---|---|
| `proxy-secret`, `jwt-key`, `sealing-key` | always |
| `database-url` | without `postgres.cnpg.enabled` (with it, the operator's Secret is used) |
| `valkey-url` | `config.clusterMode = cluster` without `valkey.enabled` |
| `valkey-password` | with `valkey.enabled` (letters and digits only, as it goes into a URL) |
| `worker-tokens`, `engine-key` | with `workers.enabled`: one token per worker pod, comma-separated; pod *N* uses entry *N* (counted from 0) |
| `metrics-token` | with `metrics.enabled` |

The key names can be changed under `secrets.keys`. A Secret managed elsewhere (External Secrets,
Sealed Secrets, a vault) works the same as long as it has these keys.

## Step 2: values

Write `my-values.yaml`. A gateway with an external Postgres and Valkey, an Ingress and a
certificate:

```yaml
image:
  repository: <registry>/manthan-server    # where you pushed it
  tag: "<version>-slim"
config:
  publicUrl: https://llm.example.com
  trustedProxies: [10.244.0.0/16]          # your pod network (the Ingress controller pods)
  toml: |
    [[models]]
    name = "gpu-chat"                       # example
    backend = "openai_compat"
    engine = "vllm"
    capabilities = ["chat", "completions", "tools"]
    max_context = 16384

    [flags.auth.signup]
    mode = "invite_only"
secrets:
  existingSecret: manthan-secrets
ingress:
  enabled: true
  className: nginx
  host: llm.example.com
  externalDns: { enabled: true }
  certManager: { mode: annotation, issuerName: letsencrypt-prod }
```

Every value, with its default and an explanation, is in `deploy/helm/manthan/values.yaml`;
`values.schema.json` rejects misspelt keys. `deploy/helm/manthan/ci/` has three complete
examples (smallest, everything on, Cloudflare Tunnel).

## Step 3: install

```bash
helm lint deploy/helm/manthan -f my-values.yaml
helm upgrade --install manthan deploy/helm/manthan -n <ns> -f my-values.yaml
kubectl -n <ns> rollout status deploy/manthan
```

Make the first admin and sign in at the public URL:

```bash
kubectl -n <ns> exec -i deploy/manthan -c server -- \
  manthan-server admin create-user --email <you@example.com> --admin --password-stdin <<< '<a long password>'
```

## How the gateway pod works

Each gateway pod has two containers. The server listens only on loopback inside the pod
(`gateway.serverPort`). Caddy in front of it listens on `gateway.port` (Service, Ingress,
cloudflared) and `gateway.internalPort` (workers and probes), and adds the proxy secret, so the
server believes the client address in `X-Forwarded-For`. `/internal/` (worker registration) is
refused on the public port. Liveness uses `/healthz`, readiness `/readyz` (the database, Valkey
and the models are checked), so a replica that loses the database leaves the Service.

An init container copies the Secret's files into a memory volume as files of the server's user
with mode 0600, and the pods run without Kubernetes' per-Service environment variables
(`enableServiceLinks: false`), which would otherwise clash with the server's `MANTHAN_*`
settings when the release is named `manthan`.

`config.trustedProxies` must cover the addresses of the Ingress controller pods: the server takes
the rightmost `X-Forwarded-For` entry that is not one of them as the client.

With `config.clusterMode: cluster` (the default) the replicas share rate limits, sessions and
flag changes through Valkey, and the background jobs run on one replica at a time. The HPA scales
on CPU between `gateway.autoscaling.minReplicas` and `maxReplicas`; scale-down waits 5 minutes,
because streams can be long. The PodDisruptionBudget keeps at least one replica during node
drains.

## GPU workers

```yaml
workers:
  enabled: true
  image: { repository: <registry>/manthan-worker, accelerator: cuda }   # rocm for AMD
  engine: vllm                       # or sglang
  replicas: 2
  model: Qwen/Qwen3-8B               # example
  modelName: gpu-chat                # the `name` in config.toml
  engineArgs: --max-model-len 16384 --gpu-memory-utilization 0.90
  gpuResource: nvidia.com/gpu        # amd.com/gpu for ROCm
  nodeSelector: { nvidia.com/gpu.present: "true" }
```

Each worker pod gets a GPU, a volume for the Hugging Face cache (so a restart does not download
the model again) and its own worker token. It starts the engine, waits for `/health`, then
registers with the gateway as `http://<pod>.<release>-worker.<ns>.svc.cluster.local:<port>/v1`;
the chart allows exactly that address pattern (`cluster.workers.allowed_base_urls`). Turn on
registration once:

```bash
kubectl -n <ns> exec deploy/manthan -c server -- manthan-server flags set ops.workers.registration true
```

With `workers.keda.enabled`, KEDA scales the workers between `minReplicas` and `maxReplicas` on
the Prometheus query `workers.keda.query` (by default `sum(manthan_queue_depth)`, the requests
waiting at the gateway). The Secret's `worker-tokens` must have at least `maxReplicas` tokens.

## Postgres and Valkey in the cluster

- `postgres.cnpg.enabled: true` makes a CloudNativePG `Cluster` (`postgres.cnpg.instances`
  instances, a primary and streaming replicas). The gateway reads the connection URI from the
  operator's Secret `<release>-pg-app`. Backups: configure CloudNativePG's own backup to object
  storage (`spec.backup`), see [Upgrades and backups](../upgrades-and-backups/).
- `valkey.enabled: true` runs one Valkey with a volume. Valkey holds nothing that is not
  rebuilt, so one instance is enough; for more, use a managed Valkey and `valkey-url`.

## Metrics and dashboard

```yaml
metrics:
  enabled: true
  serviceMonitor: { enabled: true, labels: { release: kube-prometheus-stack } }
  prometheusRule: { enabled: true, labels: { release: kube-prometheus-stack } }
  grafanaDashboard: { enabled: true }
```

Each gateway pod then serves `/metrics` on `metrics.port`, protected by the `metrics-token`
bearer token, which the ServiceMonitor sends. The dashboard ConfigMap carries the label
Grafana's dashboard sidecar watches (`grafana_dashboard: "1"`) and shows requests, errors, time
to first token, tokens per second, queue depth and wait, rate limits, backend and worker
health, sign-in failures, mail and lost writes. `prometheusRule` adds the alert rules described
in [Monitoring and alerts](../../admin/monitoring/#the-alerts); the ServiceMonitor sets
`job="manthan"`, which they select.

## Network policies

With `networkPolicy.enabled`, the gateway accepts its public port only from the Ingress
controller's namespace (`networkPolicy.ingressControllerNamespace`) and cloudflared, its
internal port only from the workers, and metrics only from `networkPolicy.monitoringNamespace`.
Postgres, Valkey and the workers accept connections only from the gateway. Your cluster's network
plugin must enforce NetworkPolicy (most do; check yours).

## Uninstall

```bash
helm uninstall manthan -n <ns>
```

Volumes made from StatefulSet templates (worker caches, Valkey) and the CloudNativePG volumes are
kept; delete their PersistentVolumeClaims when you no longer need the data.
