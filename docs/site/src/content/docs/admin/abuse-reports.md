---
title: Abuse reports
description: Let people report chats, messages, shared links and people, and act on the reports from the console.
sidebar:
  order: 7
---

People who use the web chat can tell you about content or behaviour that breaks your rules. You
read the reports in the console and decide what to do. Every decision is in the audit log.

Reports are **off by default**. Turn them on before you open sign-up to the public.

## Turn reports on

In the console: **People** → **Reports** → **Who can report**, switch on
"Let signed-in people report chats, messages, shared links and people". Or:

```bash
manthan-server --config <config> flags set abuse.reports.enabled true --note "reports on"
```

| Flag | Default | What it does |
|---|---|---|
| `abuse.reports.enabled` | off | Shows **Report** in the web chat and accepts reports. Can be set per role, plan or person. |
| `abuse.reports.per_day` | 10 | Reports one person may file in 24 hours. Past it they get `429 too_many_attempts`. |

Turning the flag off again hides the button and refuses new reports. Reports filed earlier stay in
the console, so you can still decide them.

## What people can report

Only signed-in people can report, from the web chat. API keys cannot file reports.

- **A message**: the flag button under an answer in their own chats, and under every message on a
  shared chat page.
- **A shared chat**: **Report this chat** at the top of a shared page.
- A chat or a person: through the API, `POST /v1/reports` with `target_kind` `conversation` or
  `user`.

They pick a reason (spam, harassment, sexual content, illegal content, something else) and may add
a note of up to 2,000 characters. Nobody can report themselves, and an item that does not exist is
refused with `404`. The reported person is not told who reported them.

## Decide a report

Console: **People** → **Reports**. The list shows reports waiting for a decision, newest first.
Use **Show** (waiting, resolved, dismissed, all) and **What was reported** to filter.

Each row shows:

- what was reported, its id, and a short text of it as it is **now** (up to 500 characters). "No
  longer exists" means it was deleted after the report.
- the account behind it (the owner of the chat, message or link, or the reported person).
- the reason and the reporter's note, when it was filed, and who filed it.

Then:

- **Dismiss**: nothing changes for the reported item.
- **Act on it**, with one action:
  - **No action, just close it**: marks it resolved.
  - **Revoke the shared link** (shared links only): the link stops working at once.
  - **Disable the account behind it**: as **People** → **Disable**. Their sessions end and their
    API keys stop working. You cannot disable the last admin. Enable the account again under
    **People** if it was a mistake.

You can add a note for the audit log. A report is decided once; a second decision is refused with
`409 already_decided`.

The same through the API (admin session):

```bash
curl -s -H "Authorization: Bearer $ADMIN_TOKEN" "$MANTHAN_URL/admin/reports?status=open&kind=share_link"
curl -s -H "Authorization: Bearer $ADMIN_TOKEN" -H 'content-type: application/json' \
  -d '{"status":"resolved","action":"revoke_share","note":"scam link"}' \
  "$MANTHAN_URL/admin/reports/<report_id>/resolve"
```

## What is recorded

- The audit log gets `report.resolve` with the decision, the action and the target. Disabling the
  person also writes `user.update`.
- The metric `manthan_abuse_reports_total{kind}` counts filed reports.

## Privacy

- Admins see a short text of what was reported. Tell your users this in your privacy notice.
- When the reporter's account is erased, the report stays for the record, but who filed it and
  their note are removed.
- When the reported item is deleted, the report keeps only its id.

## Ban tools on the command line

When the console cannot be reached, run these on the server host. Each is audited as `cli`:

```bash
manthan-server --config <config> admin disable-user --email sam@example.test
manthan-server --config <config> admin enable-user --email sam@example.test
manthan-server --config <config> admin sign-out --email sam@example.test     # end every session
manthan-server --config <config> admin revoke-keys --email sam@example.test  # revoke all API keys
```

See also [Moderation](../moderation/), to check prompts before they reach a model, and
[Incidents](../incidents/#an-abusive-user).
