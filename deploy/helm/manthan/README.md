# manthan Helm chart

Manthan Server on Kubernetes: gateway replicas (with HPA, PDB and a Caddy container that adds
the proxy secret), GPU workers (vLLM or SGLang StatefulSet, optional KEDA scaling), optional
CloudNativePG and Valkey, Ingress with cert-manager and external-dns, Cloudflare Tunnel,
ServiceMonitor, PrometheusRule (`alerts/manthan.rules.yaml`, shared with `deploy/monitoring`) and Grafana dashboard, NetworkPolicies. Guide: the docs site, **Deploy with
containers > Kubernetes (Helm)** (`docs/site/src/content/docs/deploy/kubernetes.md`).

Required values: `config.publicUrl` and `secrets.existingSecret` (a Secret you make; the chart
never makes secrets). Every value is explained in `values.yaml` and checked by
`values.schema.json`.

```bash
helm lint deploy/helm/manthan -f deploy/helm/manthan/ci/full-values.yaml --strict
helm template t deploy/helm/manthan -f deploy/helm/manthan/ci/minimal-values.yaml
```

`ci/` holds the values files the checks use: `minimal-values.yaml`, `full-values.yaml` (every
option on) and `tunnel-values.yaml`.
