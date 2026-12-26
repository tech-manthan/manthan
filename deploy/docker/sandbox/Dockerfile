# syntax=docker/dockerfile:1
# The runner image of the web chat's `run_code` tool: Python 3 and Node.js, and a small runner
# that reads one JSON request on stdin and answers one JSON line on stdout. Manthan starts one
# throwaway container of it per run, with no network, a read-only root, a tmpfs work directory,
# no capabilities and a non-root user (see docs/site admin page "Run code").
#
# Build: `just sandbox-image` (tag from the recipe; set the same in `chat.run_code.image`).
FROM python:3.13-slim

# Node.js from Debian. No compilers, no network tools, no package managers for the user.
RUN apt-get update \
    && apt-get install -y --no-install-recommends nodejs \
    && rm -rf /var/lib/apt/lists/* /usr/share/doc /usr/share/man \
    && pip uninstall -y pip setuptools wheel 2>/dev/null || true

COPY runner.py /opt/manthan/runner.py
RUN chmod 0555 /opt/manthan/runner.py

ENV PYTHONDONTWRITEBYTECODE=1 PYTHONUNBUFFERED=1 HOME=/work
USER 65534:65534
WORKDIR /work
ENTRYPOINT ["python3", "-I", "/opt/manthan/runner.py"]
