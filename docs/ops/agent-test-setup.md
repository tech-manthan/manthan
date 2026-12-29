# Test set-up for the agent's optional checks

Most of the agent's tests need nothing beyond `just check`. A few checks need an outside program,
a library or a credential. Each one skips with a clear message when its tool is missing, and
**fails** instead of skipping when its `..._REQUIRE` variable is set to `1`. CI sets that variable,
so a check cannot pass there by quietly skipping.

| Check | Needs | Where it runs |
|---|---|---|
| PDF page images | pdfium shared library | locally and in CI |
| Video frames | `ffmpeg` | locally and in CI |
| Audio and video transcripts | `whisper.cpp` (`whisper-cli`) and a Whisper model file | locally |
| Linux sandbox (bubblewrap, Landlock, seccomp) | Linux | CI job `sandbox`, or a Linux container |
| Windows sandbox (AppContainer) | Windows | CI job `sandbox` |
| Real GitHub MCP server | `github-mcp-server` and a GitHub token | locally, only when you run it |

## Media tools (macOS)

```sh
brew install ffmpeg whisper-cpp github-mcp-server
```

**Whisper model.** The server's transcription set-up downloads `ggml-base.en.bin` (MIT, 148 MB) into
`models/` (git-ignored): run `scripts/download-models.sh whisper`. The tests use that file.

**pdfium.** It is not in Homebrew. Use the prebuilt library from the pdfium-binaries project, which
the `pdfium-render` crate recommends. pdfium is under BSD-3-Clause and Apache-2.0 terms; the
archive's `LICENSE` and `licenses/` folder list them all.

```sh
release=chromium/8230   # latest on 2026-12-29
curl -fL -o pdfium-mac-arm64.tgz \
  "https://github.com/bblanchon/pdfium-binaries/releases/download/$release/pdfium-mac-arm64.tgz"
shasum -a 256 pdfium-mac-arm64.tgz
# chromium/8230: ff40366e606f1e8fc60a1bc263794f386ec6ce0c891f714d87f2e7c38e324110
mkdir -p pdfium && tar -xzf pdfium-mac-arm64.tgz -C pdfium
mkdir -p ~/.manthan/lib/pdfium
cp pdfium/lib/libpdfium.dylib pdfium/LICENSE ~/.manthan/lib/pdfium/
cp -R pdfium/licenses ~/.manthan/lib/pdfium/
```

Use `pdfium-mac-x64.tgz` on an Intel Mac, `pdfium-linux-x64.tgz` on Linux and
`pdfium-win-x64.tgz` on Windows. The agent finds the library through `[media] pdfium_library`
in `config.toml`. When that is not set, it looks in `~/.manthan/lib/pdfium/` and then in the usual
system library folders.

How the agent uses these programs, and its `[media]` settings, is on the docs page `cli/media`.

Variables for the tests:

| Variable | Meaning |
|---|---|
| `MANTHAN_TEST_PDFIUM_LIBRARY` | path of the pdfium library (default: the lookup above) |
| `MANTHAN_TEST_WHISPER_MODEL` | path of the Whisper model (default: `models/ggerganov__whisper.cpp__ggml-base.en.bin`) |
| `MANTHAN_TEST_MEDIA_REQUIRE=1` | fail instead of skip when pdfium or `ffmpeg` is missing |
| `MANTHAN_TEST_WHISPER_REQUIRE=1` | fail instead of skip when `whisper-cli` or the Whisper model is missing |

Run them all locally with
`MANTHAN_TEST_MEDIA_REQUIRE=1 MANTHAN_TEST_WHISPER_REQUIRE=1 cargo test -p manthan-media`.
The CI job `media` (the last job of `.github/workflows/ci.yml`) installs `ffmpeg` and the
pdfium library (its download checked against a SHA-256) and runs `cargo test -p manthan-media`
with `MANTHAN_TEST_MEDIA_REQUIRE=1`; the Whisper test skips there.

The sample files in `crates/manthan-media/tests/samples/` are made by the crate itself
(`MANTHAN_MEDIA_WRITE_SAMPLES=1 cargo test -p manthan-media --test samples`), except
`table.xls`, `speech.mp3` and `clip.mp4`, which `make-samples.sh` there builds (it needs
`ffmpeg`, macOS `say` and the Python package `xlwt`).

## Sandbox tests on Linux and Windows

The CI workflow has a job named `sandbox` that runs `cargo test -p manthan-sandbox --locked` on
Linux, Windows and macOS with `MANTHAN_SANDBOX_REQUIRE=1` (an unavailable mechanism fails the
run instead of skipping), and the bash tool's sandbox tests on Linux and macOS. On Linux it
installs bubblewrap first.
Ubuntu 24.04 blocks unprivileged user namespaces through AppArmor, so the job lifts that
restriction for the run. Landlock and seccomp need no set-up on its kernel.

To run the Linux tests on a Mac, use a Linux container. This is for tests only: inference always
runs natively. The page [`cli/sandbox`](../site/src/content/docs/cli/sandbox.md) on the docs site
gives the exact command.

## Real GitHub MCP server

Tests run against a recorded fake of GitHub's MCP server, and need no network. One extra check
runs the real `github-mcp-server` against github.com. It runs only when you start it; CI never
runs it.

**Which token.** Use a **fine-grained personal access token** that can only read one repository:

1. On GitHub, open **Settings → Developer settings → Personal access tokens → Fine-grained
   tokens → Generate new token**.
2. **Name:** for example `manthan-mcp-test`. **Expiration:** 30 days.
3. **Repository access:** *Only select repositories*. Pick one repository with at least one
   issue and one pull request. This project's own repository works.
4. **Repository permissions** (all *Read-only*): **Contents**, **Issues**, **Pull requests**.
   **Metadata** (read-only) is added on its own. Leave everything else at *No access*. Grant no
   account permissions.
5. Generate it and copy it.

Store it in a file that only you can read. Never put it in the repository, in `.env` or in a chat.
After copying the token, run:

```sh
umask 077 && pbpaste > ~/.manthan/github-mcp-test-token && pbcopy < /dev/null
```

Then run the check:

```sh
MANTHAN_TEST_GITHUB_TOKEN_FILE=~/.manthan/github-mcp-test-token \
MANTHAN_TEST_GITHUB_REPO=<owner>/<repository> \
  cargo test -p manthan-mcp --test github_live -- --ignored
```

The check starts `github-mcp-server stdio` with the token in its environment, lists its tools,
reads the repository's issues and pull requests through the agent, and makes no changes. To
withdraw access, delete the token on the same GitHub page and remove the file.
