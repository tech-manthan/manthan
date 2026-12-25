use manthan_protocol::error::{DeviceTokenError, DeviceTokenErrorCode as E};
use manthan_protocol::manthan::auth::{
    DEVICE_CODE_GRANT_TYPE, DeviceApproveRequest, DeviceApproveResponse, DeviceCodeResponse,
};
use pretty_assertions::assert_eq;

use super::*;
use crate::service::DAY;
use crate::{require_admin, secrets::sha256_hex};

impl World {
    async fn device(&self) -> DeviceCodeResponse {
        self.device_from(IP).await.unwrap()
    }

    async fn device_from(&self, ip: &str) -> Result<DeviceCodeResponse, AuthError> {
        let body = request(json!({"client_id": CLIENT}));
        self.svc.device_start(body, from_ip(ip)).await
    }

    async fn decide(
        &self,
        who: &Principal,
        user_code: &str,
        decision: &str,
    ) -> Result<DeviceApproveResponse, AuthError> {
        let body = request(json!({"user_code": user_code, "decision": decision}));
        self.svc.device_decide(who, body, meta()).await
    }

    async fn poll(&self, device_code: &str) -> Result<IssuedTokens, DeviceTokenError> {
        self.poll_as(device_code, CLIENT, DEVICE_CODE_GRANT_TYPE)
            .await
    }

    async fn poll_as(
        &self,
        device_code: &str,
        client: &str,
        grant: &str,
    ) -> Result<IssuedTokens, DeviceTokenError> {
        let body = json!({"grant_type": grant, "device_code": device_code,
            "client_id": client});
        self.svc.device_token(request(body), meta()).await
    }

    /// A session that was started by the device flow.
    async fn device_session(&self, email: &str) -> Principal {
        let who = self.session(email).await;
        let device = self.device().await;
        let approved = self.decide(&who, &device.user_code, "approve").await;
        assert_eq!(approved.unwrap().status, "approved");
        let tokens = self.poll(&device.device_code).await.unwrap();
        self.who(&tokens).await
    }
}

fn refusal(result: Result<IssuedTokens, DeviceTokenError>) -> E {
    result.unwrap_err().error
}

/// T-SESS-06
#[tokio::test]
async fn device_session_cannot_create_key_or_invite() {
    for w in worlds().await {
        let id = w.user("a@x.test", Role::Admin).await;
        let device = w.device_session("a@x.test").await;
        let caller = Caller::User(device.clone());
        for allowed in [false, true] {
            w.flags.set("auth.device_flow.allow_admin", json!(allowed));
            // Not even with the password.
            let body = json!({"name": "k", "current_password": PASSWORD});
            let key = w.svc.create_api_key(&caller, id, request(body), meta());
            assert_eq!(code(key.await), ErrorCode::DeviceSessionNotAllowed);
            let body = request(json!({}));
            let invite = w.svc.create_invite(&caller, body, meta());
            assert_eq!(code(invite.await), ErrorCode::DeviceSessionNotAllowed);
            let admin = require_admin(&device, &*w.flags);
            assert_eq!(admin.is_ok(), allowed);
        }
        let other = w.device().await;
        let approved = w.decide(&device, &other.user_code, "approve").await;
        assert_eq!(code(approved), ErrorCode::DeviceSessionNotAllowed);
    }
}

/// T-DEV-01
#[tokio::test]
async fn device_approve_requires_explicit_decision() {
    for w in worlds().await {
        w.user("a@x.test", Role::Member).await;
        let who = w.session("a@x.test").await;
        let device = w.device().await;
        // The body does not parse, which the gateway answers with `invalid_body`.
        let body = json!({"user_code": device.user_code});
        assert!(serde_json::from_value::<DeviceApproveRequest>(body).is_err());
        let looked_up = w
            .svc
            .device_lookup(&who, &device.user_code, meta())
            .await
            .unwrap();
        assert_eq!(looked_up.status, "pending");
        assert_eq!((&*looked_up.client_id, &*looked_up.ip), (CLIENT, IP));
        let pending = w.poll(&device.device_code).await;
        assert_eq!(refusal(pending), E::AuthorizationPending);

        let denied = w.decide(&who, &device.user_code, "deny").await.unwrap();
        assert_eq!(denied.status, "denied");
        let refused = w.poll(&device.device_code).await;
        assert_eq!(refusal(refused), E::AccessDenied);
        let again = w.decide(&who, &device.user_code, "approve").await;
        assert_eq!(code(again), ErrorCode::InvalidUserCode);
    }
}

/// T-DEV-01
#[tokio::test]
async fn device_code_unknown_client_id_rejected() {
    for w in worlds().await {
        let body = request(json!({"client_id": "evil"}));
        let start = w.svc.device_start(body, meta()).await.unwrap_err();
        // The gateway turns this pair into `invalid_client`.
        assert_eq!(start.code, ErrorCode::InvalidBody);
        assert_eq!(start.param, Some("client_id"));
        let device = w.device().await;
        let code = &device.device_code;
        let token = w.poll_as(code, "evil", DEVICE_CODE_GRANT_TYPE).await;
        assert_eq!(refusal(token), E::InvalidClient);
        let grant = w.poll_as(code, CLIENT, "password").await;
        assert_eq!(refusal(grant), E::UnsupportedGrantType);
        assert_eq!(refusal(w.poll("").await), E::InvalidRequest);
        assert_eq!(refusal(w.poll("unknown").await), E::InvalidGrant);
    }
}

/// T-DEV-02
#[tokio::test]
async fn device_approve_rate_limited_after_10_wrong_codes() {
    for w in worlds().await {
        w.user("a@x.test", Role::Member).await;
        let who = w.session("a@x.test").await;
        w.flags.set("auth.device_flow.code_ttl", json!("30m"));
        let device = w.device().await;
        for i in 0..10 {
            // Lookups and approvals share the counter.
            let wrong = if i % 2 == 0 {
                w.decide(&who, "BBBB-BBBB", "approve").await.map(drop)
            } else {
                let wrong = w.svc.device_lookup(&who, "BBBB-BBBB", meta());
                wrong.await.map(drop)
            };
            assert_eq!(code(wrong), ErrorCode::InvalidUserCode);
        }
        let blocked = w.decide(&who, &device.user_code, "approve").await;
        assert_eq!(code(blocked), ErrorCode::TooManyAttempts);
        w.after(Duration::from_mins(10));
        w.decide(&who, &device.user_code, "approve").await.unwrap();
    }
}

/// T-DEV-03
#[tokio::test]
async fn device_token_issued_once() {
    for w in worlds().await {
        w.user("a@x.test", Role::Member).await;
        let who = w.session("a@x.test").await;
        let device = w.device().await;
        w.decide(&who, &device.user_code, "approve").await.unwrap();
        let polls = join_all((0..5).map(|_| w.poll(&device.device_code))).await;
        let (issued, refused): (Vec<_>, Vec<_>) = polls.into_iter().partition(Result::is_ok);
        assert_eq!(issued.len(), 1);
        assert!(refused.into_iter().all(|r| refusal(r) == E::InvalidGrant));
        assert_eq!(w.audited("device.token_issued").len(), 1);
    }
}

/// T-DEV-03
#[tokio::test]
async fn device_token_slow_down_on_fast_poll() {
    for w in worlds().await {
        let device = w.device().await;
        let first = w.poll(&device.device_code).await;
        assert_eq!(refusal(first), E::AuthorizationPending);
        w.secs(1);
        let fast = w.poll(&device.device_code).await;
        assert_eq!(refusal(fast), E::SlowDown);
        let hash = sha256_hex(&device.device_code);
        let row = w.repos.device_codes.find_by_device_hash(&hash).await;
        let stored = u64::from(row.unwrap().interval_secs);
        assert_eq!(stored, device.interval + 5);
        w.secs(stored);
        let patient = w.poll(&device.device_code).await;
        assert_eq!(refusal(patient), E::AuthorizationPending);
        w.after(Duration::from_mins(10));
        let late = w.poll(&device.device_code).await;
        assert_eq!(refusal(late), E::ExpiredToken);
    }
}

/// T-DOS-08
#[tokio::test]
async fn device_code_creation_rate_limited_per_ip() {
    for w in worlds().await {
        // Five may wait at once, counted per /64.
        for i in 1..=5 {
            let ip = format!("2001:db8::{i}");
            w.device_from(&ip).await.unwrap();
        }
        let sixth = w.device_from("2001:db8::6").await;
        assert_eq!(code(sixth), ErrorCode::TooManyAttempts);
        w.device_from("192.0.2.9").await.unwrap();
        // Ten an hour, however many are pending.
        w.flags
            .set("auth.device_flow.max_pending_per_ip", json!(1000));
        for _ in 0..4 {
            w.device_from("2001:db8::7").await.unwrap();
        }
        let eleventh = w.device_from("2001:db8::7").await;
        assert_eq!(code(eleventh), ErrorCode::TooManyAttempts);
        w.after(DAY);
        w.device_from("2001:db8::7").await.unwrap();
    }
}

/// An approval does not outlive the session that gave it.
#[tokio::test]
async fn device_approval_is_void_after_a_revocation() {
    for w in worlds().await {
        let id = w.user("a@x.test", Role::Member).await;
        let who = w.session("a@x.test").await;
        let device = w.device().await;
        w.decide(&who, &device.user_code, "approve").await.unwrap();
        let revoked = w.svc.revoke_sessions(&Caller::Cli, id, meta());
        revoked.await.unwrap();
        let refused = w.poll(&device.device_code).await;
        assert_eq!(refusal(refused), E::AccessDenied);
    }
}

impl World {
    /// A pending code approved by a fresh login, and the login's tokens.
    async fn approved(&self, email: &str) -> (DeviceCodeResponse, IssuedTokens) {
        let tokens = self.login(email).await;
        let who = self.who(&tokens).await;
        let device = self.device().await;
        self.decide(&who, &device.user_code, "approve")
            .await
            .unwrap();
        (device, tokens)
    }

    /// A second service on the same database: another process, or this one after a restart.
    fn other_process(&self) -> AuthService {
        let (flags, audit, clock) = (&self.flags, &self.audit, &self.clock);
        let (hasher, mailer, dir) = (&self.hasher, &self.mailer, &self.dir);
        build(
            &self.repos,
            flags,
            audit,
            clock,
            hasher,
            mailer,
            dir,
            (&self.idps, &self.orgs),
        )
    }
}

/// The database decides, so a revocation in another process voids the approval too.
#[tokio::test]
async fn device_approval_is_void_after_a_revocation_elsewhere() {
    for w in worlds().await {
        let id = w.user("a@x.test", Role::Member).await;
        let (device, _) = w.approved("a@x.test").await;
        let other = w.other_process();
        other
            .revoke_sessions(&Caller::Cli, id, meta())
            .await
            .unwrap();
        let refused = w.poll(&device.device_code).await;
        assert_eq!(refusal(refused), E::AccessDenied);
    }
}

#[tokio::test]
async fn device_approval_is_void_after_a_revocation_and_a_restart() {
    for mut w in worlds().await {
        let id = w.user("a@x.test", Role::Member).await;
        let (device, _) = w.approved("a@x.test").await;
        let revoked = w.svc.revoke_sessions(&Caller::Cli, id, meta());
        revoked.await.unwrap();
        w.restart();
        let refused = w.poll(&device.device_code).await;
        assert_eq!(refusal(refused), E::AccessDenied);
    }
}

#[tokio::test]
async fn device_approval_is_void_after_the_approving_session_logs_out() {
    for w in worlds().await {
        w.user("a@x.test", Role::Member).await;
        let (device, tokens) = w.approved("a@x.test").await;
        let token = tokens.refresh_token.clone();
        w.svc.logout(token, meta()).await.unwrap();
        let refused = w.poll(&device.device_code).await;
        assert_eq!(refusal(refused), E::AccessDenied);
    }
}

#[tokio::test]
async fn device_approval_is_void_after_reuse_of_the_approving_family() {
    for w in worlds().await {
        w.user("a@x.test", Role::Member).await;
        let (device, tokens) = w.approved("a@x.test").await;
        w.refresh(&tokens).await.unwrap();
        // The old token again, from elsewhere: not a retry, so the family is revoked.
        let stolen = w
            .svc
            .refresh(tokens.refresh_token.clone(), from_ip("198.51.100.7"));
        assert_eq!(code(stolen.await), ErrorCode::InvalidRefreshToken);
        let refused = w.poll(&device.device_code).await;
        assert_eq!(refusal(refused), E::AccessDenied);
    }
}

/// Refreshing the approving session, or revoking an older one, leaves the approval alone.
#[tokio::test]
async fn device_approval_survives_a_refresh_and_older_revocations() {
    for w in worlds().await {
        w.user("a@x.test", Role::Member).await;
        let old = w.login("a@x.test").await;
        w.svc
            .logout(old.refresh_token.clone(), meta())
            .await
            .unwrap();
        w.secs(1);
        let (device, tokens) = w.approved("a@x.test").await;
        w.refresh(&tokens).await.unwrap();
        w.poll(&device.device_code).await.unwrap();
    }
}

#[tokio::test]
async fn device_flow_can_be_turned_off() {
    for w in worlds().await {
        let device = w.device().await;
        w.flags.set("auth.device_flow.enabled", json!(false));
        assert_eq!(code(w.device_from(IP).await), ErrorCode::FeatureDisabled);
        let refused = w.poll(&device.device_code).await;
        assert_eq!(refusal(refused), E::AccessDenied);
    }
}
