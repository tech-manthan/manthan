---
title: SCIM with Okta
description: Step by step, connect an Okta app to a Manthan organisation so Okta adds and removes its members and teams.
sidebar:
  order: 18
---

This guide connects Okta to one Manthan organisation. When you assign people to the app in
Okta, they become members; when you unassign or deactivate them, they stop being members.
Okta groups you push become teams.

## You need

- An Okta account where you are a super admin or application admin.
- A Manthan server reachable over HTTPS from the internet, with `orgs.enabled` and
  `orgs.scim.enabled` on, and an organisation you administer
  ([SCIM provisioning](../scim/#before-you-start)).
- A SCIM token for the organisation ([Create a SCIM token](../scim/#create-a-scim-token)). Keep
  it ready; it is shown once.

## 1. Create the app in Okta

1. In the Okta Admin Console, open **Applications** → **Applications** → **Create App
   Integration**.
2. Choose **SWA - Secure Web Authentication** (or **SAML 2.0** if you also set up single sign-on
   with it), then **Next**.
3. Name it **Manthan**. As the app URL, use `https://<your public URL>/`. Save.
4. On the app's **General** tab, choose **Edit** under **App Settings**, set **Provisioning** to
   **SCIM**, and **Save**. A **Provisioning** tab appears.

## 2. Connect it to Manthan

1. Open **Provisioning** → **Integration** → **Edit**.
2. **SCIM connector base URL**: `https://<your public URL>/scim/v2`
3. **Unique identifier field for users**: `userName`
4. **Supported provisioning actions**: tick **Push New Users**, **Push Profile Updates** and
   **Push Groups**.
5. **Authentication Mode**: **HTTP Header**. Paste the `mks_…` token as the **Bearer** token.
6. Choose **Test Connector Configuration**. It should list *Create Users*, *Update User
   Attributes*, *Push Groups* and *Deactivate Users* as found. Close it and **Save**.

## 3. Choose what Okta does

1. Open **Provisioning** → **To App** → **Edit**.
2. Tick **Create Users**, **Update User Attributes** and **Deactivate Users**. Leave **Sync
   Password** off: Manthan does not take passwords from Okta. **Save**.
3. On **To App**, check the attribute mappings: `userName` should come from the Okta username or
   primary email, which must be an email address.

## 4. Assign people and groups

1. **Assignments** → **Assign** → **Assign to People** (or **Assign to Groups**). Okta creates
   each assigned person in Manthan right away.
2. To turn Okta groups into teams: **Push Groups** → **Push Groups** → **Find groups by name**,
   pick the group, and **Save**. Membership changes in the group follow.

## 5. Check it worked

In Manthan, `GET /v1/orgs/<org_id>/members` (or the organisation's member list) shows the
assigned people with source `scim`. The audit log has `org.scim.user.create` entries.

Unassigning someone in Okta, or deactivating them, removes them from the organisation at once
and revokes their API keys for it ([what happens](../organisations/#when-someone-leaves-or-is-removed)).

## If it does not work

- **Test Connector Configuration fails with 401**: the token was mistyped or revoked; create a
  new one.
- **It fails with 403**: turn on `orgs.enabled` and `orgs.scim.enabled`.
- **It cannot connect**: Okta must reach `https://<your public URL>` from the internet. Open
  `https://<your public URL>/healthz` from a phone on mobile data to check.
- **A user fails with "uniqueness"**: they are already a member (added by hand). Remove them in
  Manthan, or leave them: Okta's next update links them.
