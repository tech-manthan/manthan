//! The resource tree: OpenAI-shaped calls, the caller's own resources, and the admin API.
//! Each resource borrows the [`Client`]; get one with `client.chat()`, `client.admin().users()`.

use reqwest::Method;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use manthan_protocol::manthan::ListPage;
use manthan_protocol::manthan::admin::{
    AdminModel, AdminStats, AdminUser, AuditEntry, CreateUserRequest, ModelAlias,
    UpdateModelRequest, UpdateUserRequest, UsageBucket, UsageEvent, WaitlistDecisionRequest,
    WaitlistEntry,
};
use manthan_protocol::manthan::auth::{AuthConfig, TokenResponse};
use manthan_protocol::manthan::flags::{
    ClientFlags, FlagExplanation, FlagRule, FlagView, RuleRequest, SetOverrideRequest,
};
use manthan_protocol::manthan::me::{
    ApiKey, CreateApiKeyRequest, CreateInviteRequest, CreatedApiKey, CreatedInvite, Invite, Plan,
    User,
};
use manthan_protocol::manthan::public::PublicInfo;
use manthan_protocol::openai::chat::{ChatCompletion, ChatCompletionChunk, ChatCompletionRequest};
use manthan_protocol::openai::completions::{CompletionRequest, TextCompletion};
use manthan_protocol::openai::embeddings::{EmbeddingRequest, EmbeddingResponse};
use manthan_protocol::openai::models::{Model, ModelList};

use crate::{Client, EventStream, Query, Result, seg};

/// A list that is not paginated: `{"object": "list", "data": [...]}`.
#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
pub struct List<T> {
    /// `list`.
    pub object: String,
    /// The items.
    pub data: Vec<T>,
}

const NONE: Option<&()> = None;

impl Client {
    async fn get<T: DeserializeOwned>(&self, path: &str, query: Query<'_>) -> Result<T> {
        self.request(Method::GET, path, query, NONE).await
    }

    async fn post<T: DeserializeOwned>(
        &self,
        path: &str,
        body: &(impl Serialize + Sync),
    ) -> Result<T> {
        self.request(Method::POST, path, &[], Some(body)).await
    }

    async fn delete<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        self.request(Method::DELETE, path, &[], NONE).await
    }

    /// `client.chat()`.
    #[must_use]
    pub fn chat(&self) -> Chat<'_> {
        Chat(self)
    }
    /// `client.completions()`.
    #[must_use]
    pub fn completions(&self) -> Completions<'_> {
        Completions(self)
    }
    /// `client.embeddings()`.
    #[must_use]
    pub fn embeddings(&self) -> Embeddings<'_> {
        Embeddings(self)
    }
    /// `client.models()`.
    #[must_use]
    pub fn models(&self) -> Models<'_> {
        Models(self)
    }
    /// `client.me()`.
    #[must_use]
    pub fn me(&self) -> Me<'_> {
        Me(self)
    }
    /// `client.api_keys()`.
    #[must_use]
    pub fn api_keys(&self) -> ApiKeys<'_> {
        ApiKeys(self)
    }
    /// `client.invites()`.
    #[must_use]
    pub fn invites(&self) -> Invites<'_> {
        Invites(self)
    }
    /// `client.flags()`.
    #[must_use]
    pub fn flags(&self) -> Flags<'_> {
        Flags(self)
    }
    /// `client.auth()`.
    #[must_use]
    pub fn auth(&self) -> Auth<'_> {
        Auth(self)
    }
    /// `client.public()`.
    #[must_use]
    pub fn public(&self) -> Public<'_> {
        Public(self)
    }
    /// `client.admin()`.
    #[must_use]
    pub fn admin(&self) -> Admin<'_> {
        Admin(self)
    }
}

/// `POST /v1/chat/completions`.
#[derive(Debug, Clone, Copy)]
pub struct Chat<'a>(&'a Client);

impl Chat<'_> {
    /// A chat completion (sent with `stream: false`).
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn create(&self, request: &ChatCompletionRequest) -> Result<ChatCompletion> {
        let mut request = request.clone();
        request.stream = Some(false);
        self.0.post("/v1/chat/completions", &request).await
    }

    /// A streamed chat completion (sent with `stream: true`).
    ///
    /// # Errors
    /// As [`Client::request`]; errors inside the stream come as items.
    pub async fn create_stream(
        &self,
        request: &ChatCompletionRequest,
    ) -> Result<EventStream<ChatCompletionChunk>> {
        let mut request = request.clone();
        request.stream = Some(true);
        self.0
            .stream(Method::POST, "/v1/chat/completions", Some(&request))
            .await
    }
}

/// `POST /v1/completions` (legacy text completions).
#[derive(Debug, Clone, Copy)]
pub struct Completions<'a>(&'a Client);

impl Completions<'_> {
    /// A text completion.
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn create(&self, request: &CompletionRequest) -> Result<TextCompletion> {
        let mut request = request.clone();
        request.stream = Some(false);
        self.0.post("/v1/completions", &request).await
    }

    /// A streamed text completion.
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn create_stream(
        &self,
        request: &CompletionRequest,
    ) -> Result<EventStream<TextCompletion>> {
        let mut request = request.clone();
        request.stream = Some(true);
        self.0
            .stream(Method::POST, "/v1/completions", Some(&request))
            .await
    }
}

/// `POST /v1/embeddings`.
#[derive(Debug, Clone, Copy)]
pub struct Embeddings<'a>(&'a Client);

impl Embeddings<'_> {
    /// Embeds one input or a list of inputs.
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn create(&self, request: &EmbeddingRequest) -> Result<EmbeddingResponse> {
        self.0.post("/v1/embeddings", request).await
    }
}

/// The models the caller may use.
#[derive(Debug, Clone, Copy)]
pub struct Models<'a>(&'a Client);

impl Models<'_> {
    /// `GET /v1/models`.
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn list(&self) -> Result<ModelList> {
        self.0.get("/v1/models", &[]).await
    }
    /// `GET /v1/models/{model}`.
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn retrieve(&self, model: &str) -> Result<Model> {
        self.0.get(&format!("/v1/models/{}", seg(model)), &[]).await
    }
}

/// The caller's account, plan, limits and today's usage.
#[derive(Debug, Clone, Copy)]
pub struct Me<'a>(&'a Client);

impl Me<'_> {
    /// `GET /v1/me`: includes `plan` (the limits) and `usage_today`.
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn retrieve(&self) -> Result<User> {
        self.0.get("/v1/me", &[]).await
    }
}

/// The caller's own API keys (needs a signed-in session, not a key).
#[derive(Debug, Clone, Copy)]
pub struct ApiKeys<'a>(&'a Client);

impl ApiKeys<'_> {
    /// `GET /v1/me/api-keys` (`limit`, `after`).
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn list(&self, query: Query<'_>) -> Result<ListPage<ApiKey>> {
        self.0.get("/v1/me/api-keys", query).await
    }
    /// `POST /v1/me/api-keys`: the answer carries the secret `key`, shown only once.
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn create(&self, request: &CreateApiKeyRequest) -> Result<CreatedApiKey> {
        self.0.post("/v1/me/api-keys", request).await
    }
    /// `DELETE /v1/me/api-keys/{key_id}`.
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn revoke(&self, key_id: &str) -> Result<()> {
        self.0
            .delete(&format!("/v1/me/api-keys/{}", seg(key_id)))
            .await
    }
}

/// Invites the caller made.
#[derive(Debug, Clone, Copy)]
pub struct Invites<'a>(&'a Client);

impl Invites<'_> {
    /// `GET /v1/me/invites`.
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn list(&self, query: Query<'_>) -> Result<ListPage<Invite>> {
        self.0.get("/v1/me/invites", query).await
    }
    /// `POST /v1/me/invites`: the answer carries the `code` and `url`, shown only once.
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn create(&self, request: &CreateInviteRequest) -> Result<CreatedInvite> {
        self.0.post("/v1/me/invites", request).await
    }
    /// `DELETE /v1/me/invites/{invite_id}`.
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn revoke(&self, invite_id: &str) -> Result<()> {
        self.0
            .delete(&format!("/v1/me/invites/{}", seg(invite_id)))
            .await
    }
}

/// The client-visible feature flags, evaluated for the caller.
#[derive(Debug, Clone, Copy)]
pub struct Flags<'a>(&'a Client);

impl Flags<'_> {
    /// `GET /v1/flags`.
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn list(&self) -> Result<ClientFlags> {
        self.0.get("/v1/flags", &[]).await
    }
}

/// Password sign-in for programs that need a session (key management, admin).
#[derive(Debug, Clone, Copy)]
pub struct Auth<'a>(&'a Client);

impl Auth<'_> {
    /// `POST /auth/login` with the tokens in the body. The client uses the access token from
    /// then on, and refreshes it once when it expires.
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn login(&self, email: &str, password: &str) -> Result<TokenResponse> {
        let body = json!({"email": email, "password": password, "token_delivery": "body"});
        let tokens: TokenResponse = self.0.post("/auth/login", &body).await?;
        self.0.use_tokens(&tokens);
        Ok(tokens)
    }
    /// `POST /auth/refresh`.
    ///
    /// # Errors
    /// As [`Client::refresh`].
    pub async fn refresh(&self) -> Result<TokenResponse> {
        self.0.refresh().await
    }
    /// `POST /auth/logout`: ends the session of the refresh token.
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn logout(&self) -> Result<()> {
        let body = match self.0.refresh_token_for_logout() {
            Some(token) => json!({"refresh_token": token}),
            None => json!({}),
        };
        let _: Value = self.0.post("/auth/logout", &body).await?;
        self.0.set_api_key(None);
        Ok(())
    }
    /// `GET /auth/config`: how people can sign up and sign in.
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn config(&self) -> Result<AuthConfig> {
        self.0.get("/auth/config", &[]).await
    }
}

/// What the server shows everyone.
#[derive(Debug, Clone, Copy)]
pub struct Public<'a>(&'a Client);

impl Public<'_> {
    /// `GET /public/info` (needs the front page switched on).
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn info(&self) -> Result<PublicInfo> {
        self.0.get("/public/info", &[]).await
    }
}

/// The admin API (`/admin/*`); needs an admin's signed-in session.
#[derive(Debug, Clone, Copy)]
pub struct Admin<'a>(&'a Client);

impl<'a> Admin<'a> {
    /// People.
    #[must_use]
    pub fn users(&self) -> AdminUsers<'a> {
        AdminUsers(self.0)
    }
    /// Invites of everyone.
    #[must_use]
    pub fn invites(&self) -> AdminInvites<'a> {
        AdminInvites(self.0)
    }
    /// Registered models.
    #[must_use]
    pub fn models(&self) -> AdminModels<'a> {
        AdminModels(self.0)
    }
    /// Plans and quotas.
    #[must_use]
    pub fn plans(&self) -> AdminPlans<'a> {
        AdminPlans(self.0)
    }
    /// Every flag.
    #[must_use]
    pub fn flags(&self) -> AdminFlags<'a> {
        AdminFlags(self.0)
    }

    /// `DELETE /admin/api-keys/{key_id}`.
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn revoke_api_key(&self, key_id: &str) -> Result<()> {
        self.0
            .delete(&format!("/admin/api-keys/{}", seg(key_id)))
            .await
    }
    /// `GET /admin/waitlist`.
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn waitlist(&self, query: Query<'_>) -> Result<ListPage<WaitlistEntry>> {
        self.0.get("/admin/waitlist", query).await
    }
    /// `POST /admin/waitlist/{wl_id}/approve` or `/deny`.
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn decide_waitlist(
        &self,
        id: &str,
        approve: bool,
        request: &WaitlistDecisionRequest,
    ) -> Result<WaitlistEntry> {
        let verb = if approve { "approve" } else { "deny" };
        self.0
            .post(&format!("/admin/waitlist/{}/{verb}", seg(id)), request)
            .await
    }
    /// `GET /admin/model-aliases`.
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn aliases(&self) -> Result<List<ModelAlias>> {
        self.0.get("/admin/model-aliases", &[]).await
    }
    /// `PUT /admin/model-aliases/{alias}`: creates or retargets an alias.
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn set_alias(&self, alias: &str, model: &str) -> Result<ModelAlias> {
        let path = format!("/admin/model-aliases/{}", seg(alias));
        self.0
            .request(Method::PUT, &path, &[], Some(&json!({"model": model})))
            .await
    }
    /// `DELETE /admin/model-aliases/{alias}`.
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn delete_alias(&self, alias: &str) -> Result<()> {
        self.0
            .delete(&format!("/admin/model-aliases/{}", seg(alias)))
            .await
    }
    /// `GET /admin/usage`: totals by `group_by` (`day`, `user`, `model`, `api_key`).
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn usage(&self, query: Query<'_>) -> Result<ListPage<UsageBucket>> {
        self.0.get("/admin/usage", query).await
    }
    /// `GET /admin/usage/events`: single requests.
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn usage_events(&self, query: Query<'_>) -> Result<ListPage<UsageEvent>> {
        self.0.get("/admin/usage/events", query).await
    }
    /// `GET /admin/audit`.
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn audit(&self, query: Query<'_>) -> Result<ListPage<AuditEntry>> {
        self.0.get("/admin/audit", query).await
    }
    /// `GET /admin/stats`.
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn stats(&self) -> Result<AdminStats> {
        self.0.get("/admin/stats", &[]).await
    }
    /// `GET /admin/catalog/{path}` (curated, search, repos/…/files, downloads, ollama).
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn catalog_get(&self, path: &str, query: Query<'_>) -> Result<Value> {
        self.0
            .get(
                &format!("/admin/catalog/{}", path.trim_start_matches('/')),
                query,
            )
            .await
    }
    /// `POST /admin/catalog/downloads`: starts a download (`accept_license: true` required).
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn catalog_download(&self, request: &Value) -> Result<Value> {
        self.0.post("/admin/catalog/downloads", request).await
    }
    /// `DELETE /admin/catalog/downloads/{download_id}`.
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn catalog_cancel(&self, download_id: &str) -> Result<Value> {
        self.0
            .delete(&format!("/admin/catalog/downloads/{}", seg(download_id)))
            .await
    }
}

/// `/admin/users`.
#[derive(Debug, Clone, Copy)]
pub struct AdminUsers<'a>(&'a Client);

impl AdminUsers<'_> {
    /// `GET /admin/users` (`q`, `role`, `status`, `plan`, `include_deleted`, pagination).
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn list(&self, query: Query<'_>) -> Result<ListPage<AdminUser>> {
        self.0.get("/admin/users", query).await
    }
    /// `POST /admin/users`.
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn create(&self, request: &CreateUserRequest) -> Result<AdminUser> {
        self.0.post("/admin/users", request).await
    }
    /// `GET /admin/users/{user_id}`.
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn retrieve(&self, user_id: &str) -> Result<AdminUser> {
        self.0
            .get(&format!("/admin/users/{}", seg(user_id)), &[])
            .await
    }
    /// `PATCH /admin/users/{user_id}`.
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn update(&self, user_id: &str, request: &UpdateUserRequest) -> Result<AdminUser> {
        let path = format!("/admin/users/{}", seg(user_id));
        self.0
            .request(Method::PATCH, &path, &[], Some(request))
            .await
    }
    /// `DELETE /admin/users/{user_id}` (soft delete).
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn delete(&self, user_id: &str) -> Result<()> {
        self.0
            .delete(&format!("/admin/users/{}", seg(user_id)))
            .await
    }
    /// `POST /admin/users/{user_id}/revoke-sessions`.
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn revoke_sessions(&self, user_id: &str) -> Result<Value> {
        self.0
            .post(
                &format!("/admin/users/{}/revoke-sessions", seg(user_id)),
                &json!({}),
            )
            .await
    }
    /// `GET /admin/users/{user_id}/api-keys`.
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn api_keys(&self, user_id: &str, query: Query<'_>) -> Result<ListPage<ApiKey>> {
        self.0
            .get(&format!("/admin/users/{}/api-keys", seg(user_id)), query)
            .await
    }
}

/// `/admin/invites`.
#[derive(Debug, Clone, Copy)]
pub struct AdminInvites<'a>(&'a Client);

impl AdminInvites<'_> {
    /// `GET /admin/invites`.
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn list(&self, query: Query<'_>) -> Result<ListPage<Invite>> {
        self.0.get("/admin/invites", query).await
    }
    /// `POST /admin/invites`.
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn create(&self, request: &CreateInviteRequest) -> Result<CreatedInvite> {
        self.0.post("/admin/invites", request).await
    }
    /// `DELETE /admin/invites/{invite_id}`.
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn revoke(&self, invite_id: &str) -> Result<()> {
        self.0
            .delete(&format!("/admin/invites/{}", seg(invite_id)))
            .await
    }
}

/// `/admin/models`.
#[derive(Debug, Clone, Copy)]
pub struct AdminModels<'a>(&'a Client);

impl AdminModels<'_> {
    /// `GET /admin/models`.
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn list(&self) -> Result<List<AdminModel>> {
        self.0.get("/admin/models", &[]).await
    }
    /// `GET /admin/models/{model_id}`.
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn retrieve(&self, model_id: &str) -> Result<AdminModel> {
        self.0
            .get(&format!("/admin/models/{}", seg(model_id)), &[])
            .await
    }
    /// `PATCH /admin/models/{model_id}`.
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn update(&self, model_id: &str, request: &UpdateModelRequest) -> Result<AdminModel> {
        let path = format!("/admin/models/{}", seg(model_id));
        self.0
            .request(Method::PATCH, &path, &[], Some(request))
            .await
    }
    /// `POST /admin/models/{model_id}/load`.
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn load(&self, model_id: &str) -> Result<AdminModel> {
        self.0
            .post(&format!("/admin/models/{}/load", seg(model_id)), &json!({}))
            .await
    }
    /// `POST /admin/models/{model_id}/unload`.
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn unload(&self, model_id: &str, force: bool) -> Result<AdminModel> {
        self.0
            .post(
                &format!("/admin/models/{}/unload", seg(model_id)),
                &json!({"force": force}),
            )
            .await
    }
}

/// `/admin/plans`.
#[derive(Debug, Clone, Copy)]
pub struct AdminPlans<'a>(&'a Client);

impl AdminPlans<'_> {
    /// `GET /admin/plans`.
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn list(&self) -> Result<List<Plan>> {
        self.0.get("/admin/plans", &[]).await
    }
    /// `POST /admin/plans`.
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn create(&self, request: &Value) -> Result<Plan> {
        self.0.post("/admin/plans", request).await
    }
    /// `PATCH /admin/plans/{plan_id}`.
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn update(&self, plan_id: &str, request: &Value) -> Result<Plan> {
        let path = format!("/admin/plans/{}", seg(plan_id));
        self.0
            .request(Method::PATCH, &path, &[], Some(request))
            .await
    }
    /// `DELETE /admin/plans/{plan_id}`.
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn delete(&self, plan_id: &str) -> Result<()> {
        self.0
            .delete(&format!("/admin/plans/{}", seg(plan_id)))
            .await
    }
}

/// `/admin/flags`.
#[derive(Debug, Clone, Copy)]
pub struct AdminFlags<'a>(&'a Client);

impl AdminFlags<'_> {
    /// `GET /admin/flags` (`prefix`).
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn list(&self, query: Query<'_>) -> Result<List<FlagView>> {
        self.0.get("/admin/flags", query).await
    }
    /// `GET /admin/flags/{key}`.
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn retrieve(&self, key: &str) -> Result<FlagView> {
        self.0.get(&format!("/admin/flags/{}", seg(key)), &[]).await
    }
    /// `PUT /admin/flags/{key}/override`.
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn set_override(&self, key: &str, request: &SetOverrideRequest) -> Result<FlagView> {
        let path = format!("/admin/flags/{}/override", seg(key));
        self.0.request(Method::PUT, &path, &[], Some(request)).await
    }
    /// `DELETE /admin/flags/{key}/override`.
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn clear_override(&self, key: &str) -> Result<FlagView> {
        self.0
            .delete(&format!("/admin/flags/{}/override", seg(key)))
            .await
    }
    /// `GET /admin/flags/{key}/explain` (`user`).
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn explain(&self, key: &str, query: Query<'_>) -> Result<FlagExplanation> {
        self.0
            .get(&format!("/admin/flags/{}/explain", seg(key)), query)
            .await
    }
    /// `POST /admin/flags/{key}/rules`.
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn create_rule(&self, key: &str, request: &RuleRequest) -> Result<FlagRule> {
        self.0
            .post(&format!("/admin/flags/{}/rules", seg(key)), request)
            .await
    }
    /// `DELETE /admin/flags/{key}/rules/{rule_id}`.
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn delete_rule(&self, key: &str, rule_id: &str) -> Result<()> {
        self.0
            .delete(&format!("/admin/flags/{}/rules/{}", seg(key), seg(rule_id)))
            .await
    }
}

impl Client {
    fn refresh_token_for_logout(&self) -> Option<String> {
        self.inner
            .refresh
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
    }
}
