# Helm chart on a local kind cluster (2026-12-26)

Packaging workstream (3.E). kind v0.33.0 (Kubernetes v1.37.0, one node) on Docker Desktop, the
locally built `manthan-server:local-slim` (linux/arm64) loaded into the node; Postgres as a
plain test Deployment; the chart's Valkey; 2 gateway replicas in cluster mode; metrics on;
network policies on; an Ingress object (no controller); model `backend = "mock"`. Free disk
stayed above 10 GB. The cluster was deleted afterwards.

## Static checks

```text
$ for f in deploy/helm/manthan/ci/*.yaml; do helm lint deploy/helm/manthan --strict -f $f; done
1 chart(s) linted, 0 chart(s) failed      (x3: full, minimal, tunnel)
$ helm template ... | kubeconform -strict -ignore-missing-schemas -kubernetes-version 1.31.0
full:    20 resources, Valid: 16, Skipped: 4 (CRDs: Cluster, ScaledObject, Certificate, ServiceMonitor)
minimal:  4 resources, Valid: 4
tunnel:  14 resources, Valid: 14
$ helm template t deploy/helm/manthan          # without the required values
Error: execution error ... config.publicUrl is required (the URL people use)
```

The rendered Caddyfiles (both client-address modes) pass `caddy adapt`.

## Problems found in the cluster and fixed in the chart

1. **Every gateway pod crashed at start**: Kubernetes adds `<SERVICE>_SERVICE_HOST`,
   `<SERVICE>_PORT_…` variables for each Service; with the release named `manthan` they were
   `MANTHAN_PORT`, `MANTHAN_VALKEY_SERVICE_HOST` and so on, which the server refuses as unknown
   settings (`unknown field valkey_service_host`). Fix: `enableServiceLinks: false` on every pod.
2. **Probes answered 421**: kubelet calls the pod by its IP, and the server answers only for the
   public URL's host and loopback names. Fix: the internal Caddy listener (probes, workers) sets
   `Host: localhost`. The same applied to the Compose `vllm` worker, which now registers through
   an internal Caddy listener.
3. **`doctor` failed on file modes**: Secret files are mounted root-owned (0440 with the pod's
   group) and the emptyDir data folder is 0777. Fix: an init container copies the secrets into a
   memory volume as 0600 files of user 10001, and `data.dir` is a sub-folder the server makes 0700.

## Result after the fixes

```text
$ kubectl -n mtest rollout status deploy/manthan
deployment "manthan" successfully rolled out
manthan-59559545c5-46vg5   2/2     Running
manthan-59559545c5-k6z54   2/2     Running
manthan-valkey-0           1/1     Running

# through the Service's public port (kubectl port-forward svc/manthan 18095:8080)
GET  /healthz                         -> {"status":"ok"}
POST /internal/workers/register       -> 404 (refused on the public port)
admin create-user (kubectl exec, password on stdin)   -> created usr_…
POST /auth/login, POST /v1/me/api-keys                -> 200, 201
POST /v1/chat/completions (mock-chat) x4              -> 'tok0 tok1 tok2 …'

# metrics listener on each pod
GET :9464/metrics without token -> 401; with the metrics-token -> 157 manthan_* lines

$ kubectl -n mtest exec <pod> -c server -- manthan-server doctor --offline
[ok  ] cluster: cluster mode: Postgres, Valkey and a shared JWT key are set
doctor: 10 ok, 4 warn, 0 fail, 8 skipped

# NetworkPolicy: a pod in another namespace cannot reach Valkey
valkey-cli -h manthan-valkey.mtest.svc.cluster.local ping   -> timed out (exit 143)
```

Not tried in kind: CloudNativePG, KEDA, cert-manager, external-dns, the Prometheus operator
(operators not installed; their objects are checked by `helm lint`/`helm template` only) and GPU
workers (no GPU).
