//! The sign-in methods beyond the password: the second step, passkeys, email links and codes,
//! external providers, LDAP, linked identities and the admin's providers.

use std::collections::BTreeMap;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use manthan_config::IdentityProviderConfig;
use manthan_db::{IdpKind, MembershipSource, NewMembership, NewOrganization, OrgRepo as _};
use manthan_protocol::ids::ChallengeId;
use manthan_protocol::manthan::signin::{
    MfaMethod, MfaRequired, Passkey, PasskeyOptions, ProviderKind, RecoveryCodes, TotpSetup,
};
use pretty_assertions::assert_eq;
use uuid::Uuid;

use super::*;
use crate::identity::{CallbackParams, ExternalIdentity};
use crate::signin::{SignIn as _, SignedIn};
use crate::testing::{FAKE_IDP_CODE, FAKE_IDP_PASSWORD, FakeIdentityProvider, SoftAuthenticator};
use crate::totp;

const ORIGIN: &str = "https://manthan.test";

fn tokens(signed: SignedIn) -> IssuedTokens {
    match signed {
        SignedIn::Tokens(t) => t,
        SignedIn::SecondStep(s) => panic!("expected tokens, got a second step: {s:?}"),
    }
}

fn second(signed: SignedIn) -> MfaRequired {
    match signed {
        SignedIn::SecondStep(s) => s,
        SignedIn::Tokens(_) => panic!("expected a second step"),
    }
}

impl World {
    async fn password(&self, email: &str) -> Result<SignedIn, AuthError> {
        let body = json!({"email": email, "password": PASSWORD, "token_delivery": "body"});
        self.svc.password_login(request(body), meta()).await
    }

    /// Sets up and turns on an authenticator; answers its secret and the recovery codes.
    async fn enable_totp(&self, who: &Principal) -> (Vec<u8>, RecoveryCodes) {
        self.flags.set("auth.mfa.totp.enabled", json!(true));
        let setup: TotpSetup = self
            .svc
            .totp_setup(Some(who), request(json!({})), meta())
            .await
            .unwrap();
        let secret = totp::base32_decode(&setup.secret).unwrap();
        let code = self.code_now(&secret);
        let codes = self
            .svc
            .totp_enable(Some(who), request(json!({"code": code})), meta())
            .await
            .unwrap();
        // The next code: the one just used cannot be used again.
        self.secs(30);
        (secret, codes)
    }

    fn code_now(&self, secret: &[u8]) -> String {
        let secs = u64::try_from(self.now().as_secs()).unwrap();
        totp::code_at(secret, totp::step_at(secs))
    }

    async fn verify(&self, challenge: ChallengeId, body: Value) -> Result<SignedIn, AuthError> {
        let mut body = body;
        body["challenge_id"] = json!(challenge);
        body["token_delivery"] = json!("body");
        self.svc.mfa_verify(request(body), meta()).await
    }

    fn fake_idp(
        &self,
        slug: &str,
        kind: IdpKind,
        subject: &str,
        email: &str,
    ) -> Arc<FakeIdentityProvider> {
        let idp = FakeIdentityProvider::new(slug, kind, subject, email);
        self.idps.add(idp.clone());
        idp
    }

    /// An admin-made provider row with a fake behind it.
    async fn provider(&self, admin: &Principal, slug: &str, kind: &str, preset: Value, jit: bool) {
        let body = json!({"slug": slug, "kind": kind, "preset": preset, "display_name": slug,
            "settings": {"client_id": "manthan"}, "secret": "s3cret", "enabled": true,
            "jit_provisioning": jit});
        self.svc
            .create_provider(admin, request(body), meta())
            .await
            .unwrap();
    }

    /// Runs the redirect flow with the fake provider.
    async fn sso(&self, slug: &str) -> Result<SignedIn, AuthError> {
        let to = self.svc.sso_start(slug, meta()).await?;
        let state = to
            .query_pairs()
            .find(|(k, _)| k == "state")
            .unwrap()
            .1
            .into_owned();
        let callback = CallbackParams(BTreeMap::from([
            ("state".to_owned(), state),
            ("code".to_owned(), FAKE_IDP_CODE.to_owned()),
        ]));
        self.svc.sso_finish(slug, callback, meta()).await
    }

    async fn admin(&self) -> Principal {
        self.user("root@x.test", Role::Admin).await;
        self.session("root@x.test").await
    }
}

#[tokio::test]
async fn an_authenticator_app_becomes_the_second_step() {
    for w in worlds().await {
        w.user("a@x.test", Role::Member).await;
        let who = w.session("a@x.test").await;
        let (secret, codes) = w.enable_totp(&who).await;
        assert_eq!(codes.codes.len(), 10);
        assert_eq!(w.audited("auth.mfa.totp.enable").len(), 1);

        let step = second(w.password("a@x.test").await.unwrap());
        assert_eq!(step.methods, [MfaMethod::Totp, MfaMethod::RecoveryCode]);
        assert!(!step.setup_required);
        // The old trait never hands out tokens without the second step.
        let old = w.try_login("a@x.test", PASSWORD, IP).await;
        assert_eq!(code(old), ErrorCode::ReauthenticationRequired);

        let wrong = w.verify(step.challenge_id, json!({"code": "000000"})).await;
        assert_eq!(code(wrong), ErrorCode::InvalidCredentials);
        let good = w.code_now(&secret);
        let t = tokens(
            w.verify(step.challenge_id, json!({"code": good}))
                .await
                .unwrap(),
        );
        assert_eq!(w.who(&t).await.user.email, "a@x.test");
        // Single use, and the code cannot be replayed on a new sign-in.
        let again = w.verify(step.challenge_id, json!({"code": good})).await;
        assert_eq!(code(again), ErrorCode::InvalidToken);
        let step = second(w.password("a@x.test").await.unwrap());
        let replay = w.verify(step.challenge_id, json!({"code": good})).await;
        assert_eq!(code(replay), ErrorCode::InvalidCredentials);

        // A recovery code works once, in any case and spacing.
        let rc = codes.codes[0].to_uppercase();
        tokens(
            w.verify(step.challenge_id, json!({"recovery_code": rc}))
                .await
                .unwrap(),
        );
        let step = second(w.password("a@x.test").await.unwrap());
        let used = w
            .verify(step.challenge_id, json!({"recovery_code": rc}))
            .await;
        assert_eq!(code(used), ErrorCode::InvalidCredentials);

        // Five wrong codes use the sign-in up.
        let step = second(w.password("a@x.test").await.unwrap());
        for _ in 0..5 {
            let _ = w.verify(step.challenge_id, json!({"code": "000000"})).await;
        }
        let late = w
            .verify(step.challenge_id, json!({"code": w.code_now(&secret)}))
            .await;
        assert_eq!(code(late), ErrorCode::InvalidToken);

        // Turning it off needs a code or the password.
        let off = w.svc.totp_disable(&who, request(json!({})), meta()).await;
        assert_eq!(code(off), ErrorCode::InvalidCredentials);
        let body = json!({"current_password": PASSWORD});
        w.svc
            .totp_disable(&who, request(body), meta())
            .await
            .unwrap();
        tokens(w.password("a@x.test").await.unwrap());
    }
}

#[tokio::test]
async fn a_required_second_step_is_set_up_during_sign_in() {
    for w in worlds().await {
        w.user("a@x.test", Role::Member).await;
        w.flags.set("auth.mfa.required", json!(true));
        let refused = w.password("a@x.test").await;
        assert_eq!(code(refused), ErrorCode::FeatureDisabled);
        w.flags.set("auth.mfa.totp.enabled", json!(true));

        let step = second(w.password("a@x.test").await.unwrap());
        assert!(step.setup_required);
        assert_eq!(step.methods, [MfaMethod::Totp]);
        let early = w.verify(step.challenge_id, json!({})).await;
        assert_eq!(code(early), ErrorCode::InvalidStateChange);

        let challenge = json!({"challenge_id": step.challenge_id});
        let setup = w
            .svc
            .totp_setup(None, request(challenge), meta())
            .await
            .unwrap();
        assert!(setup.otpauth_uri.starts_with("otpauth://totp/"));
        let secret = totp::base32_decode(&setup.secret).unwrap();
        let body = json!({"challenge_id": step.challenge_id, "code": w.code_now(&secret)});
        let codes = w
            .svc
            .totp_enable(None, request(body), meta())
            .await
            .unwrap();
        assert_eq!(codes.codes.len(), 10);
        tokens(w.verify(step.challenge_id, json!({})).await.unwrap());

        // An organisation's rule asks the same.
        w.flags.set("auth.mfa.required", json!(false));
        w.user("b@x.test", Role::Member).await;
        tokens(w.password("b@x.test").await.unwrap());
        let bob = w.repos.users.get_by_email("b@x.test").await.unwrap().id;
        let org = Uuid::now_v7();
        let new = NewOrganization {
            id: org,
            slug: "acme".into(),
            display_name: "Acme".into(),
            plan_id: None,
            created_by: Some(bob),
            created_at: w.now(),
        };
        let owner = NewMembership {
            id: Uuid::now_v7(),
            org_id: org,
            user_id: bob,
            role: manthan_db::OrgRole::Owner,
            source: MembershipSource::Manual,
            created_at: w.now(),
        };
        w.orgs.create(new, owner).await.unwrap();
        let patch = manthan_db::OrganizationPatch {
            require_mfa: Some(true),
            ..Default::default()
        };
        w.orgs.update(org, patch, w.now()).await.unwrap();
        assert!(second(w.password("b@x.test").await.unwrap()).setup_required);
    }
}

#[tokio::test]
async fn passkeys_register_sign_in_and_go_stale_with_the_host() {
    for w in worlds().await {
        w.user("a@x.test", Role::Member).await;
        let who = w.session("a@x.test").await;
        let off = w.svc.passkey_register_start(&who, meta()).await;
        assert_eq!(code(off), ErrorCode::FeatureDisabled);
        w.flags.set("auth.providers.passkey.enabled", json!(true));

        let mut device = SoftAuthenticator::new(ORIGIN, "manthan.test");
        let options: PasskeyOptions = w.svc.passkey_register_start(&who, meta()).await.unwrap();
        assert_eq!(options.public_key["rp"]["id"], "manthan.test");
        let challenge = URL_SAFE_NO_PAD
            .decode(options.public_key["challenge"].as_str().unwrap())
            .unwrap();
        let credential = device.create(&challenge, who.user.id.as_bytes());
        let body = json!({"challenge_id": options.challenge_id, "name": "Laptop",
            "credential": credential});
        let added: Passkey = w
            .svc
            .passkey_register_finish(&who, request(body), meta())
            .await
            .unwrap();
        assert_eq!((added.name.as_str(), added.outdated), ("Laptop", false));

        // A passkey sign-in is already two factors.
        let start = w
            .svc
            .passkey_login_start(request(json!({})), meta())
            .await
            .unwrap();
        let challenge = URL_SAFE_NO_PAD
            .decode(start.public_key["challenge"].as_str().unwrap())
            .unwrap();
        let answer = device.get(&challenge, Some(who.user.id.as_bytes()));
        let body = json!({"challenge_id": start.challenge_id, "credential": answer,
            "token_delivery": "body"});
        let t = tokens(
            w.svc
                .passkey_login_finish(request(body.clone()), meta())
                .await
                .unwrap(),
        );
        assert_eq!(w.who(&t).await.user.email, "a@x.test");
        // The same answer again: the challenge is used up.
        let again = w.svc.passkey_login_finish(request(body), meta()).await;
        assert_eq!(code(again), ErrorCode::InvalidToken);

        // Now the password needs a second step, and the passkey can be it.
        let step = second(w.password("a@x.test").await.unwrap());
        assert_eq!(step.methods, [MfaMethod::Passkey]);
        let start = w
            .svc
            .passkey_login_start(
                request(json!({"mfa_challenge_id": step.challenge_id})),
                meta(),
            )
            .await
            .unwrap();
        let allowed = start.public_key["allowCredentials"]
            .as_array()
            .unwrap()
            .len();
        assert_eq!(allowed, 1);
        let challenge = URL_SAFE_NO_PAD
            .decode(start.public_key["challenge"].as_str().unwrap())
            .unwrap();
        let answer = device.get(&challenge, None);
        let body = json!({"challenge_id": start.challenge_id, "credential": answer,
            "token_delivery": "body"});
        tokens(
            w.svc
                .passkey_login_finish(request(body), meta())
                .await
                .unwrap(),
        );

        // A passkey made for another host does not sign in, and shows as outdated.
        let mut other = SoftAuthenticator::new("https://old.test", "old.test");
        let options = w.svc.passkey_register_start(&who, meta()).await.unwrap();
        let challenge = URL_SAFE_NO_PAD
            .decode(options.public_key["challenge"].as_str().unwrap())
            .unwrap();
        let body = json!({"challenge_id": options.challenge_id,
            "credential": other.create(&challenge, b"x")});
        let wrong_host = w
            .svc
            .passkey_register_finish(&who, request(body), meta())
            .await;
        assert_eq!(code(wrong_host), ErrorCode::InvalidBody);

        let list = w.svc.passkeys(&who).await.unwrap();
        assert_eq!(list.len(), 1);
        let renamed = w
            .svc
            .rename_passkey(&who, list[0].id, request(json!({"name": "Phone"})))
            .await
            .unwrap();
        assert_eq!(renamed.name, "Phone");
        w.svc
            .delete_passkey(&who, list[0].id, meta())
            .await
            .unwrap();
        assert_eq!(w.svc.passkeys(&who).await.unwrap().len(), 0);
    }
}

#[tokio::test]
async fn email_links_and_codes_sign_in_and_tell_nothing() {
    for w in worlds().await {
        w.user("a@x.test", Role::Member).await;
        let start = |email: &str, method: &str| {
            let body = json!({"email": email, "method": method});
            w.svc.email_login_start(request(body), meta())
        };
        assert_eq!(
            code(start("a@x.test", "link").await),
            ErrorCode::FeatureDisabled
        );
        w.flags
            .set("auth.providers.magic_link.enabled", json!(true));
        w.flags
            .set("auth.providers.email_code.enabled", json!(true));

        let known = start("a@x.test", "link").await.unwrap();
        let unknown = start("nobody@x.test", "link").await.unwrap();
        assert_eq!(known, unknown);
        let mails = w.mails(EmailKind::SignInLink).await;
        assert_eq!(mails.len(), 1);
        let token = secret_of(&mails[0]);
        let body = json!({"token": token, "token_delivery": "body"});
        let t = tokens(
            w.svc
                .email_login_finish(request(body.clone()), meta())
                .await
                .unwrap(),
        );
        assert_eq!(w.who(&t).await.user.email, "a@x.test");
        let reused = w.svc.email_login_finish(request(body), meta()).await;
        assert_eq!(code(reused), ErrorCode::InvalidToken);

        let started = start("a@x.test", "code").await.unwrap();
        let ghost = start("nobody@x.test", "code").await.unwrap();
        assert!(started.challenge_id.is_some() && ghost.challenge_id.is_some());
        let mail = w.mails(EmailKind::SignInCode).await.pop().unwrap();
        let typed = mail
            .text_body
            .lines()
            .find_map(|l| l.strip_prefix("Code: "))
            .unwrap()
            .to_owned();
        let finish = |id: Option<ChallengeId>, code: &str| {
            let body = json!({"challenge_id": id, "code": code, "token_delivery": "body"});
            w.svc.email_login_finish(request(body), meta())
        };
        // The ghost challenge never finishes.
        assert_eq!(
            code(finish(ghost.challenge_id, &typed).await),
            ErrorCode::InvalidCredentials
        );
        assert_eq!(
            code(finish(started.challenge_id, "000000").await),
            ErrorCode::InvalidCredentials
        );
        tokens(finish(started.challenge_id, &typed).await.unwrap());

        // After the per-address limit, every address answers 429 alike.
        for _ in 0..5 {
            let _ = start("c@x.test", "code").await;
        }
        assert_eq!(
            code(start("c@x.test", "code").await),
            ErrorCode::TooManyAttempts
        );
    }
}

/// T-SIGN-01: accounts made on first sign-in with a provider share the per-IP sign-up limit.
#[tokio::test]
async fn external_sign_up_counts_toward_the_per_ip_limit() {
    for w in worlds().await {
        let admin = w.admin().await;
        let idp = w.fake_idp("google", IdpKind::Oidc, "g-1", "one@x.test");
        w.provider(&admin, "google", "oidc", json!("google"), true)
            .await;
        w.flags.set("auth.providers.social.enabled", json!(true));
        w.flags.set("auth.sso.jit_provisioning", json!(true));
        w.flags.set("auth.signup.mode", json!("open"));
        w.flags.set("auth.signup.per_ip_limit", json!(1));
        tokens(w.sso("google").await.unwrap());
        // The same account signs in again: no new sign-up, so the limit does not apply.
        tokens(w.sso("google").await.unwrap());
        idp.set_identity(ExternalIdentity {
            subject: "g-2".into(),
            email: "two@x.test".into(),
            email_verified: true,
            display_name: String::new(),
            groups: vec![],
        });
        let blocked = w.sso("google").await.unwrap_err();
        assert_eq!(blocked.code, ErrorCode::TooManyAttempts);
        assert!(w.repos.users.get_by_email("two@x.test").await.is_err());
    }
}

#[tokio::test]
async fn external_sign_in_links_makes_accounts_and_maps_groups() {
    for w in worlds().await {
        let admin = w.admin().await;
        w.fake_idp("google", IdpKind::Oidc, "g-1", "new@x.test");
        w.provider(&admin, "google", "oidc", json!("google"), true)
            .await;
        assert_eq!(code(w.sso("google").await), ErrorCode::FeatureDisabled);
        w.flags.set("auth.providers.social.enabled", json!(true));

        let methods = w.svc.methods().await.unwrap();
        assert_eq!(methods.providers.len(), 1);
        assert_eq!(methods.providers[0].kind, ProviderKind::Oidc);

        // No account, no just-in-time accounts: refused.
        assert_eq!(code(w.sso("google").await), ErrorCode::SignupClosed);
        w.flags.set("auth.sso.jit_provisioning", json!(true));
        // Sign-up mode still applies.
        assert_eq!(code(w.sso("google").await), ErrorCode::SignupClosed);
        w.flags.set("auth.signup.mode", json!("open"));
        let t = tokens(w.sso("google").await.unwrap());
        let who = w.who(&t).await;
        assert_eq!(who.user.email, "new@x.test");
        assert!(who.user.email_verified);
        // The second time it is the same account, through the link.
        let again = w.who(&tokens(w.sso("google").await.unwrap())).await;
        assert_eq!(again.user.id, who.user.id);
        let linked = w.svc.identities(&who).await.unwrap();
        assert_eq!(linked.len(), 1);
        // The only way in cannot be removed.
        let last = w.svc.unlink_identity(&who, linked[0].id, meta()).await;
        assert_eq!(code(last), ErrorCode::LastSignInMethod);

        // Linking by email needs its flag and both addresses verified.
        w.user("a@x.test", Role::Member).await;
        let corp = w.fake_idp("corp", IdpKind::Oidc, "c-1", "a@x.test");
        w.provider(&admin, "corp", "oidc", Value::Null, false).await;
        w.flags.set("auth.providers.oidc.enabled", json!(true));
        assert_eq!(code(w.sso("corp").await), ErrorCode::SignupClosed);
        w.flags
            .set("auth.account_linking.by_verified_email", json!(true));
        corp.set_identity(ExternalIdentity {
            subject: "c-1".into(),
            email: "a@x.test".into(),
            email_verified: false,
            display_name: String::new(),
            groups: vec![],
        });
        assert_eq!(code(w.sso("corp").await), ErrorCode::SignupClosed);
        corp.set_identity(ExternalIdentity {
            subject: "c-1".into(),
            email: "a@x.test".into(),
            email_verified: true,
            display_name: String::new(),
            groups: vec!["devs".into()],
        });

        // Groups to roles, through the provider's rules.
        let ada = w.repos.users.get_by_email("a@x.test").await.unwrap().id;
        let org = Uuid::now_v7();
        let root = w.repos.users.get_by_email("root@x.test").await.unwrap().id;
        let new = NewOrganization {
            id: org,
            slug: "acme".into(),
            display_name: "Acme".into(),
            plan_id: None,
            created_by: Some(root),
            created_at: w.now(),
        };
        let owner = NewMembership {
            id: Uuid::now_v7(),
            org_id: org,
            user_id: root,
            role: manthan_db::OrgRole::Owner,
            source: MembershipSource::Manual,
            created_at: w.now(),
        };
        w.orgs.create(new, owner).await.unwrap();
        let rows = w.svc.admin_providers(&admin).await.unwrap();
        let corp_id = rows.iter().find(|p| p.slug == "corp").unwrap().id;
        let rules = json!({"client_id": "manthan",
            "group_roles": [{"group": "devs", "org": "acme", "role": "admin"}]});
        let body = json!({"settings": rules});
        w.svc
            .update_provider(&admin, corp_id, request(body), meta())
            .await
            .unwrap();
        let t = tokens(w.sso("corp").await.unwrap());
        assert_eq!(w.who(&t).await.user.id, ada);
        let m = w.orgs.membership(org, ada).await.unwrap();
        assert_eq!(
            (m.role, m.source),
            (manthan_db::OrgRole::Admin, MembershipSource::Sso)
        );
        // Out of the group: the membership it made goes.
        corp.set_identity(ExternalIdentity {
            subject: "c-1".into(),
            email: "a@x.test".into(),
            email_verified: true,
            display_name: String::new(),
            groups: vec![],
        });
        tokens(w.sso("corp").await.unwrap());
        assert!(w.orgs.membership(org, ada).await.is_err());

        // A state that was never issued, or a denied sign-in.
        let bad = CallbackParams(BTreeMap::from([("state".to_owned(), "nope".to_owned())]));
        assert_eq!(
            code(w.svc.sso_finish("corp", bad, meta()).await),
            ErrorCode::InvalidToken
        );
        let audited = w.audited("auth.login.success");
        assert!(audited.iter().any(|d| d["method"] == "sso"));
    }
}

#[tokio::test]
async fn ldap_checks_the_directory_password() {
    for w in worlds().await {
        let admin = w.admin().await;
        w.user("a@x.test", Role::Member).await;
        w.fake_idp("dir", IdpKind::Ldap, "uid-1", "a@x.test");
        let body = json!({"slug": "dir", "kind": "ldap", "display_name": "Directory",
            "settings": {}, "enabled": true});
        w.svc
            .create_provider(&admin, request(body), meta())
            .await
            .unwrap();
        w.flags.set("auth.providers.ldap.enabled", json!(true));
        w.flags
            .set("auth.account_linking.by_verified_email", json!(true));
        let login = |password: &str| {
            let body = json!({"username": "ada", "password": password, "token_delivery": "body"});
            w.svc.ldap_login("dir", request(body), meta())
        };
        assert_eq!(code(login("wrong").await), ErrorCode::InvalidCredentials);
        let t = tokens(login(FAKE_IDP_PASSWORD).await.unwrap());
        assert_eq!(w.who(&t).await.user.email, "a@x.test");
        // A redirect start is not for directories.
        assert_eq!(
            code(w.svc.sso_start("dir", meta()).await),
            ErrorCode::NotFound
        );
        for _ in 0..10 {
            let _ = login("wrong").await;
        }
        assert_eq!(
            code(login(FAKE_IDP_PASSWORD).await),
            ErrorCode::TooManyAttempts
        );
    }
}

#[tokio::test]
async fn admins_manage_providers_and_config_rows_stay_read_only() {
    for w in worlds().await {
        let admin = w.admin().await;
        w.user("m@x.test", Role::Member).await;
        let member = w.session("m@x.test").await;
        assert_eq!(
            code(w.svc.admin_providers(&member).await),
            ErrorCode::AdminRequired
        );

        // Secrets never go in settings; SAML waits; slugs are checked.
        w.fake_idp("gh", IdpKind::OAuth, "1", "x@x.test");
        let bad = [
            json!({"slug": "gh", "kind": "oauth", "display_name": "GitHub",
                "settings": {"client_secret": "x"}}),
            json!({"slug": "Bad Slug", "kind": "oauth", "display_name": "GitHub"}),
            json!({"slug": "gh", "kind": "oauth", "display_name": "GitHub",
                "settings": {"group_roles": [{"group": "a"}]}}),
        ];
        for body in bad {
            let refused = w.svc.create_provider(&admin, request(body), meta()).await;
            assert_eq!(code(refused), ErrorCode::InvalidBody);
        }
        let saml = json!({"slug": "okta", "kind": "saml", "display_name": "Okta"});
        let refused = w.svc.create_provider(&admin, request(saml), meta()).await;
        assert_eq!(code(refused), ErrorCode::NotImplemented);

        w.provider(&admin, "gh", "oauth", json!("github"), false)
            .await;
        let dup = json!({"slug": "gh", "kind": "oauth", "display_name": "Again"});
        let refused = w.svc.create_provider(&admin, request(dup), meta()).await;
        assert_eq!(code(refused), ErrorCode::AlreadyExists);
        let rows = w.svc.admin_providers(&admin).await.unwrap();
        assert!(rows[0].has_secret);
        assert_eq!(rows[0].source, "admin");

        // From config: written at start, read-only but for `enabled`.
        let config = BTreeMap::from([(
            "keycloak".to_owned(),
            IdentityProviderConfig {
                kind: Some(ProviderKind::Oidc),
                display_name: "Keycloak".into(),
                enabled: true,
                ..IdentityProviderConfig::default()
            },
        )]);
        assert_eq!(w.svc.sync_identity_providers(&config).await.unwrap(), 1);
        let rows = w.svc.admin_providers(&admin).await.unwrap();
        let kc = rows.iter().find(|p| p.slug == "keycloak").unwrap();
        assert_eq!(kc.source, "config");
        let rename = json!({"display_name": "Other"});
        let refused = w
            .svc
            .update_provider(&admin, kc.id, request(rename), meta())
            .await;
        assert_eq!(code(refused), ErrorCode::ReadOnlyResource);
        let off = json!({"enabled": false});
        let updated = w
            .svc
            .update_provider(&admin, kc.id, request(off), meta())
            .await;
        assert!(!updated.unwrap().enabled);
        let refused = w.svc.delete_provider(&admin, kc.id, meta()).await;
        assert_eq!(code(refused), ErrorCode::ReadOnlyResource);

        let gh = rows.iter().find(|p| p.slug == "gh").unwrap().id;
        w.svc.delete_provider(&admin, gh, meta()).await.unwrap();
        assert_eq!(w.audited("identity_provider.delete").len(), 1);
    }
}
