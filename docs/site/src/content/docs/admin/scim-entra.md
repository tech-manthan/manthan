---
title: SCIM with Microsoft Entra ID
description: Step by step, connect a Microsoft Entra ID enterprise application to a Manthan organisation so Entra adds and removes its members and teams.
sidebar:
  order: 19
---

This guide connects Microsoft Entra ID (formerly Azure Active Directory) to one Manthan
organisation. People and groups you assign to the application become members and teams;
people you unassign, disable or delete stop being members.

## You need

- A Microsoft Entra tenant where you are at least an **Application Administrator**. Automatic
  provisioning to a non-gallery app needs a Microsoft Entra ID P1 or P2 licence.
- A Manthan server reachable over HTTPS from the internet, with `orgs.enabled` and
  `orgs.scim.enabled` on, and an organisation you administer
  ([SCIM provisioning](../scim/#before-you-start)).
- A SCIM token for the organisation ([Create a SCIM token](../scim/#create-a-scim-token)). Keep
  it ready; it is shown once.

## 1. Create the enterprise application

1. In the Microsoft Entra admin center, open **Identity** → **Applications** → **Enterprise
   applications** → **New application**.
2. Choose **Create your own application**, name it **Manthan**, pick **Integrate any other
   application you don't find in the gallery (Non-gallery)**, and **Create**.

## 2. Connect it to Manthan

1. In the new application, open **Provisioning** (then **Get started** or **Connect your
   application**, depending on your portal version).
2. **Provisioning Mode**: **Automatic**.
3. Under **Admin Credentials**:
   - **Tenant URL**: `https://<your public URL>/scim/v2`
   - **Secret Token**: the `mks_…` token
4. Choose **Test Connection**. It should say the credentials are authorised. **Save**.

## 3. Check the mappings

1. Under **Mappings**, open **Provision Microsoft Entra ID Users**.
2. Make sure `userName` comes from an attribute that holds the person's email address
   (`userPrincipalName` when it is their email, otherwise `mail`), and that
   `emails[type eq "work"].value` comes from `mail`.
3. Keep `active` (mapped from `Switch([IsSoftDeleted], …)`) and `externalId` (from `objectId`
   or `mailNickname`). Other attributes are accepted and ignored.
4. Leave **Provision Microsoft Entra ID Groups** enabled if groups should become teams.

## 4. Assign people and groups, and start

1. Open **Users and groups** → **Add user/group** and assign the people or groups who should be
   in the organisation.
2. Back in **Provisioning**, under **Settings**, set **Scope** to **Sync only assigned users and
   groups**.
3. Set **Provisioning Status** to **On** and **Save**.

Entra runs a provisioning cycle about every 40 minutes; the first can take longer. To try one
person at once, use **Provision on demand** in the application's **Provisioning** page.

## 5. Check it worked

In Manthan, `GET /v1/orgs/<org_id>/members` shows the assigned people with source `scim`, and the
audit log has `org.scim.user.create` entries. In Entra, **Provisioning logs** lists each action
and its result.

Unassigning, disabling or deleting someone in Entra removes them from the organisation on the
next cycle and revokes their API keys for it
([what happens](../organisations/#when-someone-leaves-or-is-removed)).

## If it does not work

- **Test Connection fails with 401**: the token was mistyped or revoked; create a new one.
- **It fails with 403**: turn on `orgs.enabled` and `orgs.scim.enabled`.
- **It cannot connect**: Entra must reach `https://<your public URL>` from the internet over
  HTTPS with a valid certificate.
- **Provisioning logs show "invalidValue"**: `userName` was not an email address; fix the
  mapping in step 3.
- **"uniqueness"**: the person is already a member, added by hand. Entra's next cycle links them
  when it finds them by `userName`.
