//! Test doubles: a sandbox that records what it was asked and changes nothing, and a proxy
//! that only keeps its allow-list.

use std::sync::{Mutex, PoisonError};

use async_trait::async_trait;

use crate::{
    CommandSpec, DomainAllowList, EgressProxy, Mechanism, ProxyHandle, Sandbox, SandboxError,
    SandboxPolicy, SandboxStatus,
};

/// Records every `wrap` call and returns the command unchanged.
#[derive(Debug, Default)]
pub struct RecordingSandbox {
    calls: Mutex<Vec<(CommandSpec, SandboxPolicy)>>,
    /// When set, `status` reports unavailable with this reason and `wrap` fails for any mode
    /// but `off`.
    pub unavailable: Option<String>,
}

impl RecordingSandbox {
    /// A sandbox that reports unavailable with `reason`.
    #[must_use]
    pub fn unavailable_because(reason: &str) -> Self {
        Self {
            unavailable: Some(reason.to_owned()),
            ..Self::default()
        }
    }

    /// The calls so far.
    #[must_use]
    pub fn calls(&self) -> Vec<(CommandSpec, SandboxPolicy)> {
        self.calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl Sandbox for RecordingSandbox {
    fn mechanism(&self) -> Mechanism {
        Mechanism::Fake
    }

    fn status(&self) -> SandboxStatus {
        match &self.unavailable {
            Some(reason) => SandboxStatus::Unavailable {
                reason: reason.clone(),
            },
            None => SandboxStatus::Available {
                mechanism: Mechanism::Fake.as_str().to_owned(),
            },
        }
    }

    fn wrap(
        &self,
        command: CommandSpec,
        policy: &SandboxPolicy,
        _proxy: Option<&ProxyHandle>,
    ) -> Result<CommandSpec, SandboxError> {
        if let Some(reason) = &self.unavailable
            && policy.mode != crate::SandboxMode::Off
        {
            return Err(SandboxError::Unavailable(reason.clone()));
        }
        self.calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((command.clone(), policy.clone()));
        Ok(command)
    }
}

/// A proxy that listens nowhere; `allows` answers from its current list.
#[derive(Debug, Default)]
pub struct FakeProxy {
    allow: Mutex<Option<DomainAllowList>>,
    refused: Mutex<Vec<String>>,
}

impl FakeProxy {
    /// Whether the current list allows `host`; records a refusal like the real proxy.
    pub fn request(&self, host: &str) -> bool {
        let ok = self
            .allow
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .is_some_and(|l| l.allows(host));
        if !ok {
            self.refused
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(host.to_owned());
        }
        ok
    }
}

#[async_trait]
impl EgressProxy for FakeProxy {
    async fn start(&self, allow: DomainAllowList) -> Result<ProxyHandle, SandboxError> {
        *self.allow.lock().unwrap_or_else(PoisonError::into_inner) = Some(allow);
        Ok(ProxyHandle {
            url: "http://127.0.0.1:9".to_owned(),
            port: 9,
            unix_socket: None,
        })
    }

    async fn update(&self, allow: DomainAllowList) -> Result<(), SandboxError> {
        *self.allow.lock().unwrap_or_else(PoisonError::into_inner) = Some(allow);
        Ok(())
    }

    fn refused(&self) -> Vec<String> {
        self.refused
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    async fn stop(&self) {
        *self.allow.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
}
