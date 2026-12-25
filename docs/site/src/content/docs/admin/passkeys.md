---
title: Passkeys
description: Sign in with a fingerprint, face or device PIN, how passkeys are tied to the server's address, and what to do after changing public_url.
sidebar:
  order: 12
---

A passkey signs someone in with their device's lock (fingerprint, face, PIN) or a security
key, without a password. It counts as both steps of [two-step sign-in](../two-step-sign-in/).

## Turn it on

Turn on **Passkeys** in **Settings** → **Sign-in methods** (flag
`auth.providers.passkey.enabled`). The server must be opened over HTTPS at its `public_url`
(browsers allow passkeys on `http://localhost` only for testing).

People add passkeys on **Your account** → **Passkeys** (up to 20 each), rename and remove them
there, and then use **Sign in with a passkey** on the sign-in page. The last way to sign in
cannot be removed: the server answers `409 last_sign_in_method`.

## Passkeys belong to the address

A passkey is made for one host name: the host of `public_url` (its relying party id). If you
move the server to another host name, for example from a `*.ts.net` address to your own
domain, every passkey made before stops working.

After such a move:

1. People sign in another way (password, email link, provider).
2. **Your account** marks the old passkeys **Old address** and asks them to add a new
   passkey on each device.
3. They remove the old ones.

A change of port or path does not matter; only the host name does.

## Troubleshooting

| What people see | Why |
|---|---|
| "Passkeys need this page to be opened at the server’s own address over HTTPS" | The page was opened at another address than `public_url`, or over plain HTTP. |
| "The passkey request was cancelled or timed out" | They closed the browser prompt, or waited more than about five minutes. |
| "This device already has a passkey for your account" | One per device is enough. |
