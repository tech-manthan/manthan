# Legal drafts

> **Draft, not legal advice, needs a lawyer's review.** None of these is published. They must not
> be linked from the product, the docs site or the website until the owner and a lawyer have
> reviewed them and every `[PLACEHOLDER]` is filled in.

- [Terms of Service](terms-of-service.md)
- [Privacy Policy](privacy-policy.md)
- [Acceptable Use Policy](acceptable-use-policy.md) (always carries the Gemma Prohibited Use Policy
  and links the Gemma Terms of Use)

## Placeholders to decide

Service name, company or person, postal address, contact, privacy and abuse email addresses,
service URL (no domain yet), status page URL, jurisdiction and courts, minimum age, pricing page,
hosting, email, CAPTCHA, web-search and GPU-rental providers, log and backup retention, and the
liability cap.

## What the drafts assume about the product (checked against the code on 2026-12-26)

- Prompt text is never logged unless `privacy.log_prompts` is on for that person, and then
  `GET /v1/me` shows `prompt_logging` to them.
- Usage records hold counts and timings, not text; deleted after `privacy.usage_retention_days`
  (default 90). Audit log after `privacy.audit_retention_days` (default 365).
- Chats are kept until deleted unless `chat.retention` is set (default `0s` = keep). Memory is off
  by default (`chat.memory.enabled`), with a per-person switch.
- Passwords are Argon2id hashes; API keys, invite codes and recovery codes are stored as hashes;
  authenticator secrets and provider secrets are sealed.
- Cookies: sign-in and CSRF cookies only. No analytics or advertising scripts in the console, the
  docs site or the website.
- Account deletion is an admin action (`POST /admin/users/{user_id}/anonymise`); there is no
  self-service "delete my account" or "export my data" yet, so the privacy policy points people
  to an email address. See the request list in `docs/phases/requests.md`.

Re-check these against the live settings before publishing: the flags can be changed by an admin.
