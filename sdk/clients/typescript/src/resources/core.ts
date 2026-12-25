// The OpenAI-shaped resources (chat, completions, embeddings, models) and the signed-in
// person's own resources (account, API keys, invites, flags, sign-in, public info).

import type { Manthan, RequestOptions } from '../client.ts';
import type { Stream } from '../streaming.ts';
import type {
  ApiKey,
  AuthConfig,
  ChatCompletion,
  ChatCompletionChunk,
  ChatCompletionRequest,
  ClientFlags,
  CompletionRequest,
  CreateApiKeyRequest,
  CreateInviteRequest,
  CreatedApiKey,
  CreatedInvite,
  EmbeddingRequest,
  EmbeddingResponse,
  Invite,
  LoginRequest,
  Model,
  ModelList,
  Page,
  PublicInfo,
  TextCompletion,
  TokenResponse,
  User,
} from '../generated/types.ts';

/** Query of list endpoints: `limit` (1–200) and `after` (the previous page's `last_id`). */
export interface PageQuery {
  limit?: number;
  after?: string;
  [key: string]: string | number | boolean | null | undefined;
}

/** Per-call options: extra headers, timeout, retries, an abort signal. */
export type CallOptions = Omit<RequestOptions, 'body' | 'query'>;

/** A resource bound to a client. */
export class Resource {
  protected readonly client: Manthan;
  constructor(client: Manthan) {
    this.client = client;
  }
}

/** Encodes one path segment. */
export function seg(value: string): string {
  return encodeURIComponent(value);
}

/** `client.chat.completions`: `POST /v1/chat/completions`. */
export class ChatCompletions extends Resource {
  /** A chat completion; with `stream: true`, a {@link Stream} of chunks. */
  create(body: ChatCompletionRequest & { stream?: false | null }, options?: CallOptions): Promise<ChatCompletion>;
  create(body: ChatCompletionRequest & { stream: true }, options?: CallOptions): Promise<Stream<ChatCompletionChunk>>;
  create(
    body: ChatCompletionRequest,
    options?: CallOptions,
  ): Promise<ChatCompletion | Stream<ChatCompletionChunk>>;
  create(body: ChatCompletionRequest, options: CallOptions = {}): Promise<ChatCompletion | Stream<ChatCompletionChunk>> {
    if (body.stream) return this.client.stream('POST', '/v1/chat/completions', { ...options, body });
    return this.client.request('POST', '/v1/chat/completions', { ...options, body });
  }
}

/** `client.chat`. */
export class Chat extends Resource {
  readonly completions = new ChatCompletions(this.client);
}

/** `client.completions`: `POST /v1/completions` (legacy text completions). */
export class Completions extends Resource {
  /** A text completion; with `stream: true`, a {@link Stream} of partial completions. */
  create(body: CompletionRequest & { stream?: false | null }, options?: CallOptions): Promise<TextCompletion>;
  create(body: CompletionRequest & { stream: true }, options?: CallOptions): Promise<Stream<TextCompletion>>;
  create(body: CompletionRequest, options?: CallOptions): Promise<TextCompletion | Stream<TextCompletion>>;
  create(body: CompletionRequest, options: CallOptions = {}): Promise<TextCompletion | Stream<TextCompletion>> {
    if (body.stream) return this.client.stream('POST', '/v1/completions', { ...options, body });
    return this.client.request('POST', '/v1/completions', { ...options, body });
  }
}

/** `client.embeddings`: `POST /v1/embeddings`. */
export class Embeddings extends Resource {
  /** Embeds one input or a list of inputs. */
  create(body: EmbeddingRequest, options: CallOptions = {}): Promise<EmbeddingResponse> {
    return this.client.request('POST', '/v1/embeddings', { ...options, body });
  }
}

/** `client.models`: the models the caller may use. */
export class Models extends Resource {
  /** `GET /v1/models`. */
  list(options: CallOptions = {}): Promise<ModelList> {
    return this.client.request('GET', '/v1/models', options);
  }
  /** `GET /v1/models/{model}`. */
  retrieve(model: string, options: CallOptions = {}): Promise<Model> {
    return this.client.request('GET', `/v1/models/${seg(model)}`, options);
  }
}

/** `client.me`: the caller's account, plan, limits and today's usage. */
export class Me extends Resource {
  /** `GET /v1/me`: includes `plan` (the limits) and `usage_today`. */
  retrieve(options: CallOptions = {}): Promise<User> {
    return this.client.request('GET', '/v1/me', options);
  }
}

/** `client.apiKeys`: the caller's own API keys (needs a signed-in session, not a key). */
export class ApiKeys extends Resource {
  /** `GET /v1/me/api-keys`. */
  list(query: PageQuery = {}, options: CallOptions = {}): Promise<Page<ApiKey>> {
    return this.client.request('GET', '/v1/me/api-keys', { ...options, query });
  }
  /** `POST /v1/me/api-keys`: the answer carries the secret `key`, shown only once. */
  create(body: CreateApiKeyRequest, options: CallOptions = {}): Promise<CreatedApiKey> {
    return this.client.request('POST', '/v1/me/api-keys', { ...options, body });
  }
  /** `DELETE /v1/me/api-keys/{key_id}`. */
  revoke(keyId: string, options: CallOptions = {}): Promise<void> {
    return this.client.request('DELETE', `/v1/me/api-keys/${seg(keyId)}`, options);
  }
}

/** `client.invites`: invites the caller made. */
export class Invites extends Resource {
  /** `GET /v1/me/invites`. */
  list(query: PageQuery = {}, options: CallOptions = {}): Promise<Page<Invite>> {
    return this.client.request('GET', '/v1/me/invites', { ...options, query });
  }
  /** `POST /v1/me/invites`: the answer carries the `code` and `url`, shown only once. */
  create(body: CreateInviteRequest, options: CallOptions = {}): Promise<CreatedInvite> {
    return this.client.request('POST', '/v1/me/invites', { ...options, body });
  }
  /** `DELETE /v1/me/invites/{invite_id}`. */
  revoke(inviteId: string, options: CallOptions = {}): Promise<void> {
    return this.client.request('DELETE', `/v1/me/invites/${seg(inviteId)}`, options);
  }
}

/** `client.flags`: the client-visible feature flags, evaluated for the caller. */
export class Flags extends Resource {
  /** `GET /v1/flags`. */
  list(options: CallOptions = {}): Promise<ClientFlags> {
    return this.client.request('GET', '/v1/flags', options);
  }
}

/** `client.auth`: password sign-in for scripts that need a session (key management, admin). */
export class Auth extends Resource {
  /**
   * `POST /auth/login` with the tokens in the body. On success the client uses the access
   * token from then on, and refreshes it once when it expires.
   */
  async login(body: Omit<LoginRequest, 'token_delivery'>, options: CallOptions = {}): Promise<TokenResponse> {
    const tokens = await this.client.request<TokenResponse>('POST', '/auth/login', {
      ...options,
      body: { ...body, token_delivery: 'body' },
    });
    this.client.useTokens(tokens);
    return tokens;
  }
  /** `POST /auth/refresh`. */
  refresh(): Promise<TokenResponse> {
    return this.client.refresh();
  }
  /** `POST /auth/logout`: ends the session of the refresh token. */
  async logout(options: CallOptions = {}): Promise<void> {
    const refresh = this.client.refreshToken;
    await this.client.request('POST', '/auth/logout', {
      ...options,
      body: refresh ? { refresh_token: refresh } : {},
    });
    this.client.refreshToken = null;
    this.client.apiKey = null;
  }
  /** `GET /auth/config`: how people can sign up and sign in. */
  config(options: CallOptions = {}): Promise<AuthConfig> {
    return this.client.request('GET', '/auth/config', options);
  }
}

/** `client.public`: what the server shows everyone. */
export class Public extends Resource {
  /** `GET /public/info`: the front page data (needs the front page switched on). */
  info(options: CallOptions = {}): Promise<PublicInfo> {
    return this.client.request('GET', '/public/info', options);
  }
}
