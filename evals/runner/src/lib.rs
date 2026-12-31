//! The agent eval runner. Each task of `evals/tasks/` runs in a fresh
//! temporary copy of its sample repo; the agent (`manthan-agent-core` with the real tools,
//! permissions and stores) works on it against the model under test, then the task's checker
//! decides. Results: pass rate, tokens, time and tool-call errors, as JSON and markdown.
//!
//! How to run it: `evals/README.md`.

pub mod agent;
pub mod check;
pub mod report;
pub mod setup;
pub mod suite;
pub mod task;
pub mod workdir;
