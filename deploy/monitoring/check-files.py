#!/usr/bin/env python3
"""Offline checks of the monitoring files. Standard library only, no network, no Docker.

- Every dashboard is valid JSON with a unique uid, unique panel ids, a grid position and the
  data source variable.
- Every manthan_* metric used in alert rules, rule tests, dashboards and the docs page exists in
  the server code, so a renamed metric cannot silently break an alert.
- Every alert has a unit test in which it fires, is described in the docs page, and every
  alert named in the Alertmanager inhibit rules exists.

Run from anywhere: python3 deploy/monitoring/check-files.py
"""

import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
MON = ROOT / "deploy" / "monitoring"
RULES = [
    ROOT / "deploy" / "helm" / "manthan" / "alerts" / "manthan.rules.yaml",
    MON / "prometheus" / "rules" / "host.rules.yml",
]
TESTS = sorted((MON / "prometheus" / "tests").glob("*.test.yml"))
DASHBOARDS = [
    ROOT / "deploy" / "helm" / "manthan" / "dashboards" / "manthan.json",
    *sorted((MON / "grafana" / "dashboards").glob("*.json")),
]
DOCS = ROOT / "docs" / "site" / "src" / "content" / "docs" / "admin" / "monitoring.md"
ALERTMANAGER = MON / "alertmanager" / "alertmanager.yml"

errors: list[str] = []


def fail(message: str) -> None:
    errors.append(message)


def rel(path: Path) -> str:
    return str(path.relative_to(ROOT))


def metrics_in_code() -> set[str]:
    names: set[str] = set()
    for path in (ROOT / "crates").glob("*/src/**/*.rs"):
        if "/tests/" in str(path):
            continue
        names.update(re.findall(r'"(manthan_[a-z0-9_]+)"', path.read_text(encoding="utf-8")))
    return names


def base_metric(name: str) -> str:
    return re.sub(r"_(bucket|sum|count)$", "", name)


def check_metrics(known: set[str], path: Path, text: str) -> None:
    # Label values such as job="manthan" are not metrics; metric names have an underscore.
    for name in sorted(set(re.findall(r"\bmanthan_[a-z0-9_]+", text))):
        if name not in known and base_metric(name) not in known:
            fail(f"{rel(path)}: metric {name} does not exist in crates/*/src")


def check_dashboards(known: set[str]) -> None:
    uids: dict[str, Path] = {}
    for path in DASHBOARDS:
        try:
            board = json.loads(path.read_text(encoding="utf-8"))
        except json.JSONDecodeError as error:
            fail(f"{rel(path)}: invalid JSON: {error}")
            continue
        uid = board.get("uid")
        if not uid or not board.get("title"):
            fail(f"{rel(path)}: needs a uid and a title")
        elif uid in uids:
            fail(f"{rel(path)}: uid {uid} also used by {rel(uids[uid])}")
        else:
            uids[uid] = path
        variables = [v.get("name") for v in board.get("templating", {}).get("list", [])]
        if "datasource" not in variables:
            fail(f"{rel(path)}: needs the datasource variable")
        ids = set()
        for panel in board.get("panels", []):
            title = panel.get("title", "?")
            if panel.get("id") in ids:
                fail(f"{rel(path)}: panel id {panel.get('id')} used twice")
            ids.add(panel.get("id"))
            if not {"x", "y", "w", "h"} <= set(panel.get("gridPos", {})):
                fail(f"{rel(path)}: panel {title!r} has no full gridPos")
            if panel.get("datasource", {}).get("uid") != "${datasource}":
                fail(f"{rel(path)}: panel {title!r} must use the datasource variable")
            targets = panel.get("targets") or []
            if not targets or not all(t.get("expr") for t in targets):
                fail(f"{rel(path)}: panel {title!r} has a query without expr")
            if len({t.get("refId") for t in targets}) != len(targets):
                fail(f"{rel(path)}: panel {title!r} repeats a refId")
        check_metrics(known, path, path.read_text(encoding="utf-8"))


def fired_in_tests() -> set[str]:
    """Alert names with at least one non-empty exp_alerts in the rule tests."""
    fired: set[str] = set()
    for path in TESTS:
        current = None
        for line in path.read_text(encoding="utf-8").splitlines():
            match = re.match(r"\s+alertname: (\w+)\s*$", line)
            if match:
                current = match.group(1)
            elif current and re.match(r"\s+- exp_labels:", line):
                fired.add(current)
    return fired


def main() -> int:
    known = metrics_in_code()
    if len(known) < 20:
        fail(f"found only {len(known)} metric names in crates/*/src; is the layout different?")
    alerts: list[str] = []
    for path in RULES:
        text = path.read_text(encoding="utf-8")
        alerts += re.findall(r"^\s+- alert: (\w+)\s*$", text, flags=re.MULTILINE)
        check_metrics(known, path, text)
    if len(alerts) != len(set(alerts)):
        fail("an alert name is used twice in the rule files")
    for path in TESTS:
        check_metrics(known, path, path.read_text(encoding="utf-8"))
    check_dashboards(known)

    fired = fired_in_tests()
    docs = DOCS.read_text(encoding="utf-8") if DOCS.exists() else ""
    if not docs:
        fail(f"{rel(DOCS)} is missing")
    check_metrics(known, DOCS, docs)
    for alert in alerts:
        if alert not in fired:
            fail(f"alert {alert} has no test in deploy/monitoring/prometheus/tests where it fires")
        if docs and f"`{alert}`" not in docs:
            fail(f"alert {alert} is not described in {rel(DOCS)}")
    for name in fired - set(alerts):
        fail(f"the rule tests expect {name}, which no rule file defines")
    inhibit = ALERTMANAGER.read_text(encoding="utf-8").split("inhibit_rules:", 1)[-1]
    for group in re.findall(r'alertname=~?"([^"]+)"', inhibit):
        for name in group.split("|"):
            if name not in alerts:
                fail(f"{rel(ALERTMANAGER)}: inhibit rule names unknown alert {name}")

    for error in errors:
        print(f"FAIL: {error}", file=sys.stderr)
    if errors:
        return 1
    print(f"monitoring files ok: {len(alerts)} alerts, {len(DASHBOARDS)} dashboards")
    return 0


if __name__ == "__main__":
    sys.exit(main())
