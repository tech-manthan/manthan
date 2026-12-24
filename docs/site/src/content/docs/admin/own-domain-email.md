---
title: Send email from your own domain
description: End-to-end guide from no domain to delivered mail - buy a domain, pick a provider (Amazon SES recommended), add SPF, DKIM and DMARC, configure Manthan and send a test.
sidebar:
  order: 8
---

This guide takes you from "no domain, no mail provider" to "the server's mails arrive in
people's inboxes from `no-reply@example.com`". Do the steps in order; each one takes minutes,
except waiting for DNS and for the provider's review. You can stay on the log mailer until you
are done: nothing in Manthan changes before step 8.

Replace `example.com` with your domain and `your-server.example` with your server's address
everywhere below.

## 1. Why your own domain

Mail from `Manthan <no-reply@example.com>` looks professional and is trusted by mail providers,
because you can prove with DNS records that you sent it. Mail from a personal address (a Gmail
account) or from a domain you do not control lands in spam more often, has low daily limits, and
cannot be signed for your name.

The same domain can also give the server its address, for example `https://ai.example.com`: see
[Use your own domain for the server](../../getting-started/own-domain/).

## 2. Buy a domain

Any domain registrar works; Manthan does not depend on one. When you choose:

- Pick a name you will keep: changing it later means new DNS records and new links.
- Check that the registrar lets you edit DNS records (`TXT`, `CNAME`, `MX`), or that you can point
  the domain at a DNS host that does (Cloudflare, Amazon Route 53 and many others).
- Turn on auto-renewal and the registrar's lock against transfers. An expired domain stops your
  mail at once and can be bought by someone else.
- A mailbox is optional. Manthan only **sends**; for reading replies you can use any mailbox
  (the registrar's, Zoho Mail, Google Workspace, ...) and set it as `email.reply_to`.

## 3. Choose a mail provider

| | Best for | Notes |
|---|---|---|
| **Amazon SES** (recommended) | any size, open sign-up | very low cost per mail, good deliverability, bounce and complaint tracking; starts in a sandbox until you ask for production access |
| **Resend** | quick start | simple domain setup, free tier for small volume |
| Brevo, Postmark, Zoho Mail | if you already use them | settings in [Email providers](../email-providers/) |
| Gmail with an app password | trying things out only | personal address, about 500 recipients a day, not your domain |

The rest of this guide uses Amazon SES; [Resend](#resend-instead-of-ses) follows the same steps
with different names.

## 4. Create the provider account

Create the account yourself, with an email address and payment method you control. For AWS:

- Sign up for an AWS account, turn on multi-factor sign-in for the root user, and use an IAM
  user or IAM Identity Center for daily work instead of the root user.
- Set a billing alarm (AWS Budgets) so a mistake cannot run up costs unnoticed.

Manthan never needs your AWS console password or AWS access keys: only SMTP credentials, created
in step 7.

## 5. Verify your domain with the provider

In the AWS console, open **Amazon SES** in the region you want to send from (for example
`eu-west-1` or `us-east-1`; SES identities, limits and credentials are per region), then:

1. **Configuration** → **Identities** → **Create identity** → **Domain** → `example.com`.
2. Under **Verifying your domain**, keep **Easy DKIM** with **RSA_2048_BIT** and **DKIM
   signatures** enabled.
3. Optional but recommended: **Use a custom MAIL FROM domain**, for example
   `bounce.example.com`, with **Use default MAIL FROM domain** on MX failure.
4. Create the identity. SES now lists the DNS records to add.

## 6. Add the DNS records

Add these at your DNS host. Copy the exact names and values from the provider; the ones here
show the shape.

**DKIM** (three records for SES; proves the message was signed by your domain):

```text
<token1>._domainkey.example.com.  CNAME  <token1>.dkim.amazonses.com.
<token2>._domainkey.example.com.  CNAME  <token2>.dkim.amazonses.com.
<token3>._domainkey.example.com.  CNAME  <token3>.dkim.amazonses.com.
```

**Custom MAIL FROM** (only if you chose it in step 5; makes SPF match your domain):

```text
bounce.example.com.  MX   10 feedback-smtp.<region>.amazonses.com.
bounce.example.com.  TXT  "v=spf1 include:amazonses.com ~all"
```

**SPF** for the domain itself: needed only if you also send from `example.com` with other
services (a mailbox provider). There may be only **one** SPF record per name: merge the
`include:` parts into it instead of adding a second record, for example
`"v=spf1 include:amazonses.com include:<your mailbox provider> ~all"`.

**DMARC** (tells receivers what to do when a message fails DKIM and SPF for your domain). Start
with `p=none`, which only collects reports:

```text
_dmarc.example.com.  TXT  "v=DMARC1; p=none; rua=mailto:dmarc-reports@example.com"
```

After a week or two of reports without surprises, change `p=none` to `p=quarantine` (and later
`p=reject`).

Some DNS hosts add the domain to the name for you: then enter only `_dmarc` or
`<token1>._domainkey`, not the full name. A Cloudflare-hosted domain must keep these records
**DNS only** (grey cloud), not proxied.

### Check the records

DNS changes take from a minute to a few hours to show. Check what the world sees:

```bash title="macOS and Linux"
dig +short CNAME <token1>._domainkey.example.com
dig +short TXT _dmarc.example.com
dig +short MX bounce.example.com
dig +short TXT bounce.example.com
```

```powershell title="Windows (PowerShell)"
Resolve-DnsName -Type CNAME <token1>._domainkey.example.com
Resolve-DnsName -Type TXT _dmarc.example.com
Resolve-DnsName -Type MX bounce.example.com
nslookup -type=TXT bounce.example.com
```

Each should print the value you added. In SES the identity turns **Verified** and DKIM
**Successful** once SES sees them (usually within an hour, at most 72 hours).

## 7. Amazon SES step by step

### SMTP credentials, not IAM keys

SES has its own SMTP user name and password. They are not your AWS access key ID and secret
key, and they work only in the region they were created in.

1. In SES, open **SMTP settings** and note the **SMTP endpoint**:
   `email-smtp.<region>.amazonaws.com`.
2. Press **Create SMTP credentials**. SES creates an IAM user whose only permission is to send
   mail (`ses:SendRawEmail`).
3. Copy the **SMTP user name** and **SMTP password** now: the password is shown only once.
   If it is lost, delete the IAM user's credentials and create new ones.

### Leave the sandbox

A new SES account is in the **sandbox**: it can send only to verified addresses and domains, at
most 200 messages a day and one a second.

- While you test, verify your own address too (**Create identity** → **Email address**) and send
  the test message to it. A test to an unverified address fails with "refused the message"
  (`rejected`).
- To send to everyone, open **Account dashboard** → **Request production access**. Say what the
  mail is: transactional only (address confirmation, password reset, invites, security notices),
  sent to people who signed up or were invited, no marketing, with bounces and complaints
  watched. AWS usually answers within a day.

### Watch bounces and complaints

SES reviews accounts at about 5 % bounces or 0.1 % complaints and can pause sending above that.

- **Account dashboard** → **Reputation metrics** shows both rates.
- The account-level **suppression list** is on by default: addresses that bounced or complained
  are not sent to again.
- For alerts, add a **configuration set** with an event destination (Amazon SNS to your own
  email, or CloudWatch with an alarm) for bounces and complaints.

## 8. Put the settings into Manthan

Non-secret settings go in the config file:

```toml
[email]
mailer = "smtp"
from = "Manthan <no-reply@example.com>"
reply_to = "Support <support@example.com>"    # optional: a mailbox you read
smtp.host = "email-smtp.<region>.amazonaws.com"
smtp.port = 587
smtp.tls = "starttls"
smtp.username = "<SMTP user name>"
```

The SMTP password is a secret: put it in an owner-only file and name the file in
`MANTHAN_EMAIL__SMTP__PASSWORD_FILE` (commands for macOS, Linux and Windows are in
[Where the password goes](../email/#where-the-password-goes)). The server refuses a password in
the TOML file. Keep the password file, `.env` files and the data folder out of git; if a
password ever lands in a commit, create new SMTP credentials and delete the old ones.

Every setting can also come from the environment instead of the file, for example
`MANTHAN_EMAIL__SMTP__HOST`; see [Configuration](../../getting-started/configuration/).

Restart the server: `[email]` is read at start.

## 9. Run doctor and send a test email

```bash
manthan-server --config <config> doctor
```

The `smtp` line should say that STARTTLS and authentication succeeded. `doctor` signs in to the
mail server and disconnects; it sends nothing.

Then open the admin console, **Settings** → **Email**, and press **Send test email** (empty
address = your own). The page shows whether SES accepted the message, or what it refused and
what to check. In the sandbox, send it to an address you verified.

## 10. Troubleshooting

| Problem | What to do |
|---|---|
| The test mail is in spam | Check that DKIM is **Successful** in SES and that DMARC exists. Send a real-looking message to yourself and look at the headers: `dkim=pass` and `dmarc=pass` should appear. New domains need a little time to build a reputation |
| DKIM stays pending or failing | The `CNAME` names are wrong (often the domain added twice: `<token>._domainkey.example.com.example.com`), or the record is proxied. Check with `dig` as above |
| `connect` or `timeout` in doctor | Your network may block outgoing port 587 (some home and cloud networks do; most block 25). Try port 465 with `smtp.tls = "tls"`, or SES's alternative ports 2587 (STARTTLS) and 2465 (TLS) |
| `auth` | The SMTP user name or password is wrong, from another region, or the password file has quotes or spaces in it. Create new SMTP credentials if unsure |
| `rejected` | `from` is not on a verified domain, or (sandbox) the recipient is not verified |
| Accepted, never arrives | Look in the SES account dashboard for bounces, and in the recipient's spam folder; check that the address is not on the suppression list |

More checks for each error are in [Email providers](../email-providers/#when-the-test-fails).

## Resend instead of SES

The steps are the same, with these differences:

- **Verify the domain:** **Domains** → **Add domain**. Resend shows a DKIM `TXT` record and an `MX`
  and SPF `TXT` for its sending subdomain. Add DMARC as above.
- **No sandbox:** you can send to anyone once the domain is verified, within your plan's limits.
- **Credentials:** create an API key with **Sending access**; it is the SMTP password.
- **Settings:** `smtp.host = "smtp.resend.com"`, `smtp.port = 587`, `smtp.tls = "starttls"`,
  `smtp.username = "resend"`.
