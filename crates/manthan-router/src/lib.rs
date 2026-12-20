//! Model registry, aliases, request queues, scheduling and routing to backends.
//!
//! The traits are the contract of `docs/specs/interfaces.md` § Router and admission. Workstream
//! 1.E implements them: [`QueueRouter`] over a [`RateLimitStore`], for one server
//! [`MemoryRateLimitStore`]. Fakes are in `testing` (feature `test-util`).

mod admission;
mod limits;
mod queue;
mod registry;
mod router;
mod schedule;
#[cfg(feature = "test-util")]
pub mod testing;

pub use admission::{Admission, AdmissionError, Lease, LeaseGuard, QueueStatus, QueueTicket};
pub use limits::MemoryRateLimitStore;
pub use queue::{QueueRouter, RouterDeps};
pub use router::{QueueStats, RateLimitSnapshot, RateLimitStore, ResolvedModel, Router};
