#!/usr/bin/env bash
curl -fsS http://127.0.0.1:7313/internal/healthz
exit $?
