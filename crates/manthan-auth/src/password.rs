use std::sync::Arc;
use std::time::Duration;

use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{Error as HashError, PasswordHasher as _, PasswordVerifier as _};
use argon2::{ARGON2ID_IDENT, Algorithm, Argon2, Params, Version};
use async_trait::async_trait;
use manthan_config::{PasswordConfig, Secret};
use manthan_protocol::error::ErrorCode;
use tokio::sync::{OnceCell, OwnedSemaphorePermit, Semaphore};

use crate::{AuthError, PasswordCheck, PasswordHasher, SetupError, secrets};

/// OWASP minimum (ADR-0008).
const MIN_M_KIB: u32 = 19_456;

/// ADR-0008 (OWASP): the least memory in KiB for a number of passes.
fn min_m_kib(t: u32) -> u32 {
    match t {
        0 | 1 => 47_104,
        2 => MIN_M_KIB,
        3 => 12_288,
        4 => 9_216,
        _ => 7_168,
    }
}
/// Told to clients that found the hash queue full.
const QUEUE_RETRY_AFTER: Duration = Duration::from_secs(5);

/// The blocking part, so tests can count and time the work that the queue lets through.
trait Kdf: Send + Sync + 'static {
    fn hash(&self, password: &[u8]) -> Result<String, HashError>;
    fn verify(&self, password: &[u8], phc: &str) -> Result<PasswordCheck, HashError>;
}

struct Argon2id(Argon2<'static>);

impl Kdf for Argon2id {
    fn hash(&self, password: &[u8]) -> Result<String, HashError> {
        let hash: PasswordHash = self.0.hash_password(password)?;
        Ok(hash.to_string())
    }

    fn verify(&self, password: &[u8], phc: &str) -> Result<PasswordCheck, HashError> {
        let stored = PasswordHash::new(phc).map_err(|_| HashError::Internal)?;
        let ok = match self.0.verify_password(password, &stored) {
            Ok(()) => true,
            Err(HashError::PasswordInvalid) => false,
            Err(other) => return Err(other),
        };
        let cost = |p: &Params| u64::from(p.m_cost()) * u64::from(p.t_cost());
        let weaker = Params::try_from(&stored).is_ok_and(|p| cost(&p) < cost(self.0.params()));
        Ok(PasswordCheck {
            ok,
            needs_rehash: weaker || stored.algorithm != ARGON2ID_IDENT,
        })
    }
}

/// Runs a [`Kdf`] on blocking threads, at most `slots` at a time.
struct Bounded<K> {
    kdf: Arc<K>,
    slots: Arc<Semaphore>,
    queue_timeout: Duration,
}

impl<K: Kdf> Bounded<K> {
    fn new(kdf: K, slots: u32, queue_timeout: Duration) -> Self {
        Self {
            kdf: Arc::new(kdf),
            slots: Arc::new(Semaphore::new(slots.max(1) as usize)),
            queue_timeout,
        }
    }

    async fn slot(&self) -> Result<OwnedSemaphorePermit, AuthError> {
        let wait = tokio::time::timeout(self.queue_timeout, self.slots.clone().acquire_owned());
        match wait.await {
            Ok(Ok(permit)) => Ok(permit),
            _ => Err(AuthError::too_many(QUEUE_RETRY_AFTER)),
        }
    }

    async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce(&K) -> Result<T, HashError> + Send + 'static,
    ) -> Result<T, AuthError> {
        let permit = self.slot().await?;
        let kdf = Arc::clone(&self.kdf);
        let done = tokio::task::spawn_blocking(move || {
            // Held by the thread, not by the request: a client that hangs up frees no slot early.
            let _permit = permit;
            work(&kdf)
        });
        match done.await {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(error)) => {
                tracing::error!(%error, "password hashing failed");
                Err(ErrorCode::InternalError.into())
            }
            Err(error) => {
                tracing::error!(%error, "password hashing task failed");
                Err(ErrorCode::InternalError.into())
            }
        }
    }
}

/// Argon2id with the parameters of `[auth.password]`.
pub struct Argon2Hasher {
    inner: Bounded<Argon2id>,
    dummy: OnceCell<String>,
}

impl std::fmt::Debug for Argon2Hasher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Argon2Hasher").finish_non_exhaustive()
    }
}

impl Argon2Hasher {
    /// Refuses parameters below the OWASP minimum (ADR-0008): one of its equivalent (m, t) pairs
    /// or stronger, and p >= 1.
    pub fn new(cfg: &PasswordConfig) -> Result<Self, SetupError> {
        let (m, t, p) = (cfg.argon2_m_kib, cfg.argon2_t, cfg.argon2_p);
        let refuse = |reason: String| Err(SetupError::BadPasswordConfig(reason));
        if t == 0 || p == 0 {
            return refuse("argon2_t and argon2_p must be at least 1".to_owned());
        }
        if m < min_m_kib(t) {
            let min = min_m_kib(t);
            return refuse(format!(
                "argon2_m_kib must be at least {min} when argon2_t = {t}"
            ));
        }
        let params = Params::new(cfg.argon2_m_kib, cfg.argon2_t, cfg.argon2_p, Some(32))
            .map_err(|e| SetupError::BadPasswordConfig(e.to_string()))?;
        let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
        Ok(Self {
            inner: Bounded::new(
                Argon2id(argon2),
                cfg.max_concurrent_hashes,
                cfg.hash_queue_timeout,
            ),
            dummy: OnceCell::new(),
        })
    }
}

#[async_trait]
impl PasswordHasher for Argon2Hasher {
    async fn hash(&self, password: Secret<String>) -> Result<String, AuthError> {
        self.inner
            .run(move |kdf| kdf.hash(password.expose().as_bytes()))
            .await
    }

    async fn verify(
        &self,
        password: Secret<String>,
        phc: &str,
    ) -> Result<PasswordCheck, AuthError> {
        let phc = phc.to_owned();
        self.inner
            .run(move |kdf| kdf.verify(password.expose().as_bytes(), &phc))
            .await
    }

    async fn verify_dummy(&self, password: Secret<String>) {
        let dummy = self
            .dummy
            .get_or_try_init(|| self.hash(secrets::new_token()));
        if let Ok(phc) = dummy.await {
            let _ = self.verify(password, phc).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    fn secret(text: &str) -> Secret<String> {
        Secret::new(text.to_owned())
    }

    #[tokio::test]
    async fn argon2_hashes_verify_and_know_when_they_are_weak() {
        let hasher = Argon2Hasher::new(&PasswordConfig::default()).unwrap();
        let phc = hasher.hash(secret("correct horse")).await.unwrap();
        assert!(phc.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"), "{phc}");
        let check = hasher.verify(secret("correct horse"), &phc).await.unwrap();
        assert_eq!((check.ok, check.needs_rehash), (true, false));
        assert!(!hasher.verify(secret("wrong"), &phc).await.unwrap().ok);
        let broken = hasher.verify(secret("x"), "not a hash").await;
        assert_eq!(broken.unwrap_err().code, ErrorCode::InternalError);
        hasher.verify_dummy(secret("x")).await;
        assert!(hasher.dummy.get().is_some());

        let stronger = PasswordConfig {
            argon2_t: 3,
            ..PasswordConfig::default()
        };
        let stronger = Argon2Hasher::new(&stronger).unwrap();
        let check = stronger.verify(secret("correct horse"), &phc).await;
        assert!(check.unwrap().needs_rehash);
    }

    #[test]
    fn weak_parameters_are_refused() {
        let weak = PasswordConfig {
            argon2_m_kib: MIN_M_KIB - 1,
            ..PasswordConfig::default()
        };
        let error = Argon2Hasher::new(&weak).unwrap_err();
        assert!(matches!(error, SetupError::BadPasswordConfig(_)));
    }

    /// ADR-0008: the OWASP table of equivalent (m, t) pairs, and p >= 1.
    #[test]
    fn argon2_parameters_follow_the_owasp_table() {
        let cfg = |m, t, p| PasswordConfig {
            argon2_m_kib: m,
            argon2_t: t,
            argon2_p: p,
            ..PasswordConfig::default()
        };
        let table = [
            (47_104, 1),
            (19_456, 2),
            (12_288, 3),
            (9_216, 4),
            (7_168, 5),
            (7_168, 9),
        ];
        for (m, t) in table {
            assert!(Argon2Hasher::new(&cfg(m, t, 1)).is_ok(), "m={m} t={t}");
            let error = Argon2Hasher::new(&cfg(m - 1, t, 1)).err();
            assert!(
                matches!(error, Some(SetupError::BadPasswordConfig(_))),
                "m={} t={t}",
                m - 1
            );
        }
        assert!(
            Argon2Hasher::new(&cfg(19_456, 1, 1)).is_err(),
            "t=1 needs 46 MiB"
        );
        assert!(Argon2Hasher::new(&cfg(47_104, 0, 1)).is_err());
        assert!(Argon2Hasher::new(&cfg(19_456, 2, 0)).is_err());
    }

    #[derive(Default)]
    struct Counting {
        now: AtomicUsize,
        max: AtomicUsize,
    }

    impl Kdf for Arc<Counting> {
        fn hash(&self, _: &[u8]) -> Result<String, HashError> {
            Ok(String::new())
        }

        fn verify(&self, _: &[u8], _: &str) -> Result<PasswordCheck, HashError> {
            let now = self.now.fetch_add(1, Ordering::SeqCst) + 1;
            self.max.fetch_max(now, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(5));
            self.now.fetch_sub(1, Ordering::SeqCst);
            Ok(PasswordCheck {
                ok: true,
                needs_rehash: false,
            })
        }
    }

    /// T-AUTH-03.
    #[tokio::test(flavor = "multi_thread")]
    async fn auth_hashing_bounded_by_semaphore() {
        let counting = Arc::new(Counting::default());
        let bounded = Bounded::new(Arc::clone(&counting), 2, Duration::from_secs(60));
        let bounded = Arc::new(bounded);
        let tasks: Vec<_> = (0..20)
            .map(|_| {
                let bounded = Arc::clone(&bounded);
                tokio::spawn(async move { bounded.run(|k| k.verify(b"", "")).await })
            })
            .collect();
        for task in tasks {
            assert!(task.await.unwrap().unwrap().ok);
        }
        assert_eq!(counting.max.load(Ordering::SeqCst), 2);
    }

    /// T-AUTH-03: a full hash queue answers 429 after `auth.password.hash_queue_timeout`.
    #[tokio::test]
    async fn a_full_hash_queue_answers_429() {
        let bounded = Bounded::new(Arc::<Counting>::default(), 1, Duration::from_millis(10));
        let _busy = bounded.slot().await.unwrap();
        let error = bounded.run(|k| k.verify(b"", "")).await.unwrap_err();
        assert_eq!(error, AuthError::too_many(QUEUE_RETRY_AFTER));
    }
}
