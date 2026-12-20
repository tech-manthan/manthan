//! `QueueRouter` over the mock backend, the in-memory database and a fake clock. Queue times use
//! tokio's paused time.

mod admission;
mod bench;
mod models;
mod queue;
