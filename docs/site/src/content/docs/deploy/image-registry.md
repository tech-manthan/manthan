---
title: Publish images to a registry
description: Set up a container registry (GitHub Container Registry, or another one such as Docker Hub) so the release workflow pushes signed Manthan images with an SBOM, then pull an image and check its signature.
sidebar:
  order: 6
---

The workflow `.github/workflows/images.yml` builds the images on every pull request but pushes
nothing. On a version tag (`v*`) it builds every image, pushes it to your registry with an SBOM
and build provenance, and signs it with [cosign](https://docs.sigstore.dev/) (keyless, through
GitHub's OIDC token: there is no signing key to keep). It pushes only when you have told it
where to, with the repository variable `IMAGE_REGISTRY`. Without it a tag build stops with
"set the repository variable IMAGE_REGISTRY".

Publishing images is the owner's decision: a tag build pushes to the registry you set, and the
signature is recorded in the public Sigstore transparency log (Rekor), which shows the image
name and the repository it was built from.

## What gets pushed

`<registry>` is the value of `IMAGE_REGISTRY`; `<version>` is the tag without its `v`
(tag `v0.4.0` gives `0.4.0`).

| Image | What it is |
|---|---|
| `<registry>/manthan-server:<version>` | the server with llama.cpp, `linux/amd64` and `linux/arm64` |
| `<registry>/manthan-server:<version>-slim` | the server without llama.cpp, both architectures |
| `<registry>/manthan-worker:<version>-vllm-cuda` | GPU worker, vLLM on NVIDIA (`linux/amd64`) |
| `<registry>/manthan-worker:<version>-vllm-rocm` | GPU worker, vLLM on AMD |
| `<registry>/manthan-worker:<version>-sglang-cuda` | GPU worker, SGLang on NVIDIA |
| `<registry>/manthan-worker:<version>-sglang-rocm` | GPU worker, SGLang on AMD |

The worker images are built only on tags, after the server images.

## Option A: GitHub Container Registry (ghcr.io)

This is the simplest path when the repository is on GitHub: the workflow logs in with its own
`GITHUB_TOKEN` (the job has `packages: write`), so you create no token for pushing.

1. Decide the owner: your user name or your organisation, **in lower case** (ghcr.io refuses
   upper-case names). The registry value is `ghcr.io/<owner>`, for example `ghcr.io/example`.
2. In the repository: **Settings** → **Secrets and variables** → **Actions** → **Variables** →
   **New repository variable**. Name `IMAGE_REGISTRY`, value `ghcr.io/<owner>`. Do not set
   `IMAGE_REGISTRY_USER` or `IMAGE_REGISTRY_TOKEN`; they are not used for ghcr.io.
3. For an organisation, check **Organisation settings** → **Packages** → **Package creation**
   allows members to create packages (public, private or both, as you want).
4. Push a tag (see [Run a tag build](#run-a-tag-build)). The first push creates the packages
   `manthan-server` and `manthan-worker`, **private**, linked to the repository.
5. If a package with that name already existed before (made by hand or by another
   repository), open it on GitHub → **Package settings** → **Manage Actions access** and add
   this repository with the **Write** role; otherwise the push fails with `denied`.
6. To let anyone pull without logging in: package → **Package settings** → **Change
   visibility** → **Public**. Keep it private to restrict who can pull.

To pull a private package, make a personal access token (classic) with only the
`read:packages` scope (**Settings** → **Developer settings** → **Personal access tokens**), then:

```bash
printf '%s' "$GHCR_TOKEN" | docker login ghcr.io -u <your-github-user> --password-stdin
```

## Option B: another registry (Docker Hub, Quay, a private registry)

Any registry that accepts OCI images and artifacts works (cosign stores the signature next to
the image, as a tag `sha256-<digest>.sig`). Docker Hub as the example:

1. Create the repositories `manthan-server` and `manthan-worker` in your namespace (Docker Hub
   creates them on the first push too, as public unless your plan defaults to private).
2. Create an access token: Docker Hub → **Account settings** → **Personal access tokens** →
   **Generate new token**, access **Read & Write**. Copy it now; it is shown once.
   On Quay this is a robot account with write permission; on a private registry, a user that
   can push.
3. In the GitHub repository: **Settings** → **Secrets and variables** → **Actions**:
   - **Variables** → `IMAGE_REGISTRY` = `docker.io/<namespace>` (always with the host first:
     the workflow logs in to the part before the first `/`, here `docker.io`; for Quay
     `quay.io/<namespace>`, for your own `registry.example.com/<path>`).
   - **Variables** → `IMAGE_REGISTRY_USER` = the user name (on Quay the robot's name, such as
     `<namespace>+manthan`).
   - **Secrets** → `IMAGE_REGISTRY_TOKEN` = the token from step 2.

## Run a tag build

1. Make sure `main` is green and holds what you want to release.
2. Tag and push the tag:

   ```bash
   git tag v0.4.0
   git push origin v0.4.0
   ```

   Running the workflow by hand (**Actions** → **Images** → **Run workflow**) builds but never
   pushes: only a tag pushes.
3. Watch it: on GitHub **Actions** → **Images**, or with the GitHub CLI:

   ```bash
   gh run list --workflow images.yml --limit 3
   gh run watch <run-id>
   ```

   The job **server images** builds both server images for both architectures (expect an hour
   or more the first time; later runs reuse the build cache), pushes them and signs them. Then
   four **GPU worker images** jobs do the same for each worker image.
4. If **Log in to the registry** fails: check `IMAGE_REGISTRY` starts with the host, and for
   Option B that the user and the token are right and the token can write. If the push fails
   with `denied` on ghcr.io, see step 5 of Option A.

## Check it works

Pull the image:

```bash
docker pull <registry>/manthan-server:0.4.0
docker run --rm <registry>/manthan-server:0.4.0 --version
```

Check the signature (install cosign first, for example `brew install cosign`). The identity is
the workflow file at the tag, the issuer is GitHub's OIDC service:

```bash
cosign verify <registry>/manthan-server:0.4.0 \
  --certificate-identity "https://github.com/<owner>/<repo>/.github/workflows/images.yml@refs/tags/v0.4.0" \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com
```

It prints `The cosign claims were validated` and the signature details. Any other identity,
or an image that was not signed by this workflow, fails. To accept any tag of this repository,
use `--certificate-identity-regexp '^https://github.com/<owner>/<repo>/.github/workflows/images.yml@refs/tags/v'`
in place of `--certificate-identity`.

Read the SBOM (the list of packages in the image) and the build provenance, which buildx
attached to the image:

```bash
docker buildx imagetools inspect <registry>/manthan-server:0.4.0 --format '{{ json .SBOM }}' | head -40
docker buildx imagetools inspect <registry>/manthan-server:0.4.0 --format '{{ json .Provenance }}' | head -40
```

Both print JSON per architecture (`linux/amd64`, `linux/arm64`). In Compose, the Helm chart or
`docker run`, use the image by its version tag, or pin it by digest
(`<registry>/manthan-server@sha256:...`, shown by `docker buildx imagetools inspect`).

## Turning it off

Delete the variable `IMAGE_REGISTRY`: tag builds then stop before pushing. Revoke the token
(Option B) at the registry and delete the secret `IMAGE_REGISTRY_TOKEN`.
