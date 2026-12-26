# Image variants for `docker buildx bake`. Run from the repository root:
#
#   docker buildx bake -f deploy/docker/docker-bake.hcl server          # CPU server, both arches
#   docker buildx bake -f deploy/docker/docker-bake.hcl workers         # the four GPU worker images
#   docker buildx bake -f deploy/docker/docker-bake.hcl --print         # show what would be built
#
# Nothing is pushed unless `--push` is given. The registry comes from REGISTRY (for example
# "ghcr.io/<owner>"); empty means local names only.

variable "REGISTRY" { default = "" }
variable "VERSION" { default = "dev" }
variable "REVISION" { default = "unknown" }
variable "SOURCE" { default = "" }
variable "PLATFORMS" { default = "linux/amd64,linux/arm64" }
variable "VLLM_CUDA_IMAGE" { default = "vllm/vllm-openai:v0.36.0" }
variable "VLLM_ROCM_IMAGE" { default = "rocm/vllm:latest" }
variable "SGLANG_CUDA_IMAGE" { default = "lmsysorg/sglang:v1.0.0" }
variable "SGLANG_ROCM_IMAGE" { default = "lmsysorg/sglang:v1.0.0-rocm720-mi30x" }

function "name" {
  params = [repo, tag]
  result = REGISTRY == "" ? "${repo}:${tag}" : "${REGISTRY}/${repo}:${tag}"
}

group "default" { targets = ["server", "server-slim"] }
group "workers" { targets = ["worker-vllm-cuda", "worker-vllm-rocm", "worker-sglang-cuda", "worker-sglang-rocm"] }

target "_common" {
  context = "."
  args = {
    VERSION  = VERSION
    REVISION = REVISION
    SOURCE   = SOURCE
  }
}

target "server" {
  inherits   = ["_common"]
  dockerfile = "deploy/docker/Dockerfile"
  target     = "server"
  platforms  = split(",", PLATFORMS)
  tags       = [name("manthan-server", VERSION)]
}

target "server-slim" {
  inherits   = ["_common"]
  dockerfile = "deploy/docker/Dockerfile"
  target     = "server-slim"
  platforms  = split(",", PLATFORMS)
  tags       = [name("manthan-server", "${VERSION}-slim")]
}

# GPU workers are built for linux/amd64 only: the engines' GPU builds are made for it.
target "_worker" {
  inherits   = ["_common"]
  dockerfile = "deploy/docker/worker.Dockerfile"
  platforms  = ["linux/amd64"]
}

target "worker-vllm-cuda" {
  inherits = ["_worker"]
  args     = { ENGINE_IMAGE = VLLM_CUDA_IMAGE, ENGINE = "vllm" }
  tags     = [name("manthan-worker", "${VERSION}-vllm-cuda")]
}

target "worker-vllm-rocm" {
  inherits = ["_worker"]
  args     = { ENGINE_IMAGE = VLLM_ROCM_IMAGE, ENGINE = "vllm" }
  tags     = [name("manthan-worker", "${VERSION}-vllm-rocm")]
}

target "worker-sglang-cuda" {
  inherits = ["_worker"]
  args     = { ENGINE_IMAGE = SGLANG_CUDA_IMAGE, ENGINE = "sglang" }
  tags     = [name("manthan-worker", "${VERSION}-sglang-cuda")]
}

target "worker-sglang-rocm" {
  inherits = ["_worker"]
  args     = { ENGINE_IMAGE = SGLANG_ROCM_IMAGE, ENGINE = "sglang" }
  tags     = [name("manthan-worker", "${VERSION}-sglang-rocm")]
}
