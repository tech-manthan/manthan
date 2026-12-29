// The Manthan agent's app-server client: start threads, run turns, stream events and answer
// approvals over JSON-RPC (protocol in docs/specs/app-server.md).

export * from './generated.ts';
export { AgentClient } from './client.ts';
export type {
  ApprovalHandler,
  ClientOptions,
  InputHandler,
  RequestOptions,
  SpawnOptions,
  TurnResult,
} from './client.ts';
export { ConnectionClosed, RpcError } from './errors.ts';
export { lineTransport, parseMessage } from './jsonrpc.ts';
export type { ErrorObject, Message, Transport } from './jsonrpc.ts';
