# Privacy Policy

> **Draft, not legal advice, needs a lawyer's review.** Not published. Written for the owner of
> this server to review. Every value in `[SQUARE BRACKETS]` is a placeholder to fill in. Before
> publishing, check each statement below against the settings the live server actually uses
> (the defaults are noted; an admin can change them).

Last updated: [DATE]

This policy explains what [SERVICE NAME] ("we", "us"), run by [COMPANY OR PERSON NAME] at
[ADDRESS], collects when you use the service at [SERVICE URL], why, how long we keep it, and what
you can ask us to do with it. Contact: [PRIVACY CONTACT EMAIL].

## The short version

- We run the AI models on our own machines (or on machines we rent). Your prompts are **not** sent
  to an outside AI company, unless an admin connects an outside model provider; if so, the model
  list says which models those are. [REMOVE THIS CLAUSE IF NO OUTSIDE PROVIDER IS EVER USED]
- We do **not** log the text of your prompts and answers by default. If an admin turns prompt
  logging on for your account, your account page says so.
- Saved chats are kept until you delete them, unless we set an automatic deletion period (below).
- We do not use advertising or analytics trackers, and we do not sell your data.
- We do not train models on your prompts or chats. [CONFIRM]

## What we collect

**Account details.** Your email address, display name, role and plan, when you signed up and how
(open sign-up, invite or waitlist), whether your email is verified, and who invited you.

**Sign-in data.** Depending on the method you use:
- a password, stored only as a one-way hash (Argon2id), never in readable form;
- passkeys: the public key and device label your browser gives us (never your fingerprint or face);
- authenticator app (two-step sign-in): an encrypted secret and hashed recovery codes;
- sign-in with [LIST THE PROVIDERS YOU TURN ON: Google / GitHub / Microsoft / Apple / GitLab /
  your company's provider / LDAP]: the provider's account id for you, the email address and name
  it sends, whether it says the email is verified, and group names if your organisation uses
  them. We do not keep the provider's access tokens after sign-in.

**Sessions and security records.** For each signed-in session and API key: when it was created and
last used, the IP address and browser or app name (user agent). We record security events in an
audit log (for example sign-ins, failed sign-ins, password changes, admin actions), with the IP
address. API keys are stored only as a hash and shown to you once.

**Usage records.** For each request to a model: time, model, which API key, the number of tokens
in and out, timing and whether it succeeded. **Not** the text of the prompt or the answer. We use
these for quotas, plan limits, billing [IF APPLICABLE] and capacity planning.

**What you send to the models.** Prompts, images, audio and files you send are processed in memory
to produce an answer. Whether they are stored depends on the feature:
- API requests (`/v1/chat/completions` and similar): not stored, except a stored response when you
  use the Responses API with storage on, which keeps the conversation so you can continue it.
- Web chat [IF TURNED ON]: your chats, projects, uploaded files and shared links are stored so you
  can come back to them, until you delete them or the automatic deletion period ends.
- Uploaded files (Files API, chat uploads): stored until you delete them or they expire.
- Memory [IF TURNED ON]: memory is **off by default**. When it is on, you have your own switch and
  can see and delete everything remembered.
- Web search and page fetching in chat [IF TURNED ON]: the search words go to our search service
  [SEARXNG INSTANCE, which passes them on to search engines such as ...], and the page address is
  fetched from the website itself.

**Email.** We send account emails (verification, password reset, sign-in links and codes,
invites, security notices) through [EMAIL PROVIDER NAME]. They receive your address and the
message.

**Other.** If you join the waitlist: your email and a note if you write one. If you report
content to us [IF REPORTS ARE ON]: your report and what it points to.

**Cookies.** Only the cookies needed to keep you signed in and protect forms against cross-site
attacks. No advertising or analytics cookies. If we turn on a CAPTCHA, [CAPTCHA PROVIDER, e.g.
Cloudflare Turnstile] may set its own cookies on the sign-up or sign-in page; its privacy policy
applies.

## Why we use it (legal bases)

[ADAPT TO YOUR JURISDICTION. For the EU/UK, typical bases:] to provide the service you signed up
for (contract); to keep the service secure and stop abuse (legitimate interest); to meet legal
obligations; and with your consent where we ask for it (for example memory).

## How long we keep it

| Data | Kept for (default) |
|---|---|
| Account | Until you (on your account page, or by asking us) or an admin delete the account |
| Usage records | [90] days (setting `privacy.usage_retention_days`) |
| Audit log | [365] days (setting `privacy.audit_retention_days`) |
| Web chats | Until you delete them; or [PERIOD] without changes if automatic deletion is set (`chat.retention`, default: no automatic deletion) |
| Uploaded files | Until you delete them, or their expiry time |
| Sessions | Until you sign out, they expire, or are revoked |
| Server logs | [PERIOD]; logs never contain prompt text unless prompt logging is on for your account |
| Backups | [PERIOD] |

## Who we share it with

We share data only with the service providers we need: hosting [HOSTING PROVIDER], network access
[e.g. Tailscale / Cloudflare], email [EMAIL PROVIDER], CAPTCHA [IF USED], web search [IF USED],
GPU rental [IF USED, e.g. RunPod: prompts are processed on rented GPU machines we control]. We share
it with authorities only when the law requires it. If you use the service through an
organisation, the organisation's admins can see your membership, role and usage.

## Where it is stored

[COUNTRY/REGION]. [IF DATA LEAVES THE EU/UK: describe the transfer mechanism.]

## Your choices and rights

You can see and change your account details on your account page, delete your chats, files and
memory, revoke sessions and API keys, and remove sign-in methods. [IF THE FLAGS
`features.account_export` AND `features.account_delete` ARE ON:] You can also make privacy
requests yourself on your account page, under **Your data**: **Download my data** gives you a
copy of your data as a JSON file, and **Delete my account** deletes your account. Deleting
ends your sessions and API keys at once, deletes your personal chats, projects, files and chat
memory, removes your email, name, password and other sign-in methods, and keeps only anonymous
usage counts; chats and files you made in an organisation stay with that organisation. [ALWAYS:]
You can also write to [PRIVACY CONTACT EMAIL] for a copy of your data or to delete your account,
for example if you can no longer sign in. [ADD THE RIGHTS OF YOUR
JURISDICTION, e.g. GDPR access, correction, deletion, objection, portability, and the right to
complain to a supervisory authority.]

## Children

The service is not for children under [13/16]. [ADAPT]

## Changes

We will post changes here and, for important changes, tell you by email before they apply.
