---
title: Choosing a way to deploy
description: Run Manthan Server as a container - one container, Docker Compose on one machine, or Kubernetes with Helm - and how to reach it from the internet.
sidebar:
  order: 1
---

Manthan Server runs the same way in every set-up: one binary, configured by `manthan.toml`, by
`MANTHAN_*` environment variables and by secret files. The container images package that binary.
Pick the row that matches what you have:

| You have | Use | Page |
|---|---|---|
| One computer, no containers | the installers for macOS, Linux or Windows | [Getting started](../../getting-started/first-run/) |
| One machine with Docker | Docker Compose: server, Postgres, Valkey, Caddy for HTTPS, and llama.cpp or vLLM | [Docker Compose](../compose/) |
| A Kubernetes cluster | the Helm chart: several gateway replicas, GPU workers, autoscaling | [Kubernetes (Helm)](../kubernetes/) |
| Only the images | `docker run` with your own database | [Container images](../docker/) |

## Reaching it from the internet

| Way | When | Page |
|---|---|---|
| Your domain pointing at the machine, Caddy (Compose) or an Ingress with cert-manager (Kubernetes) fetching the certificate | the machine or cluster has a public address and ports 80 and 443 open | [Docker Compose](../compose/), [Kubernetes (Helm)](../kubernetes/) |
| Cloudflare Tunnel | no public address, behind NAT, or you do not want to open ports | [Cloudflare Tunnel](../cloudflare-tunnel/) |
| Tailscale Funnel | one machine without containers | [Make it public](../../getting-started/go-public/) |

Opening a server to the internet is a decision for the owner. Before you do: sign-up is
`invite_only`, API keys are required with low limits per key, and `doctor` passes (see
[Make it public](../../getting-started/go-public/)).

## What is in each image

| Image | Contains | For |
|---|---|---|
| `manthan-server:<version>` | the server, the web console, the web chat, these docs, and llama.cpp's `llama-server` (CPU build) | small GGUF models the server starts itself, on `linux/amd64` and `linux/arm64` |
| `manthan-server:<version>-slim` | the same without llama.cpp | installations whose models run on GPU workers or another OpenAI-compatible server |
| `manthan-worker:<version>-vllm-cuda`, `-vllm-rocm`, `-sglang-cuda`, `-sglang-rocm` | the official vLLM or SGLang image plus the script that registers it with the server | GPU machines ([GPU worker](../../admin/gpu-worker/) explains workers) |

The images are built from this repository; where they are published (a registry of your own
or a public one) is up to whoever runs the build. See [Container images](../docker/).

Next: [Upgrades and backups with containers](../upgrades-and-backups/).
