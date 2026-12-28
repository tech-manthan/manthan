//! Approvals for an agent driven by the app-server: the client answers them (an
//! `approval/request` server request, or `thread/op` `approve`), so the agent's own
//! [`ApprovalUi`] never answers.

use async_trait::async_trait;
use manthan_agent_protocol::{ApprovalDecision, ApprovalRequest};
use manthan_permissions::ApprovalUi;

/// An [`ApprovalUi`] that waits until the turn ends or the client answers through
/// `Op::Approve`, whichever comes first (the core waits for both).
#[derive(Debug, Clone, Copy, Default)]
pub struct ClientApprovals;

#[async_trait]
impl ApprovalUi for ClientApprovals {
    async fn ask(&self, _request: ApprovalRequest) -> ApprovalDecision {
        std::future::pending().await
    }
}
