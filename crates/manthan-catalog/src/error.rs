//! Catalog errors, each with its api.md code.

use manthan_protocol::error::ErrorCode;

/// Why a catalog call failed. Messages never hold a resolved path, a URL query or the token.
#[derive(thiserror::Error, Clone, Debug, PartialEq, Eq)]
pub enum CatalogError {
    /// The flag that gates the route is off.
    #[error("this feature is turned off (flag {0})")]
    Disabled(&'static str),
    /// A field is wrong; `param` names it.
    #[error("{message}")]
    Invalid {
        /// The field.
        param: String,
        /// What is wrong.
        message: String,
    },
    /// `accept_license` was not `true`.
    #[error("the model's licence must be accepted (accept_license: true)")]
    LicenseNotAccepted,
    /// Over `models.catalog.max_download_bytes`.
    #[error("the download is {bytes} bytes; the limit is {max}")]
    TooLarge {
        /// Asked.
        bytes: u64,
        /// Allowed.
        max: u64,
    },
    /// Not enough free disk.
    #[error("not enough free disk space: {needed_mb} MiB needed, {free_mb} MiB free")]
    InsufficientStorage {
        /// Needed, margin included.
        needed_mb: u64,
        /// Free now.
        free_mb: u64,
    },
    /// Hugging Face or a download host failed.
    #[error("{0}")]
    Upstream(String),
    /// A metadata call took longer than `catalog.api_timeout`.
    #[error("Hugging Face did not answer in time")]
    Timeout,
    /// No such repo, revision, manifest or job.
    #[error("not found")]
    NotFound,
    /// A model or live job with this name exists.
    #[error("{0}")]
    AlreadyExists(String),
    /// The job already finished.
    #[error("the download already finished")]
    Finished,
    /// The files are in place and the model is being registered: too late to cancel.
    #[error("the model is already being registered; delete it on the Models page instead")]
    Registering,
    /// The file is not a GGUF llama.cpp can read.
    #[error("{0}")]
    Incompatible(String),
    /// A bug or a local I/O failure; details are in the log.
    #[error("{0}")]
    Internal(String),
}

impl CatalogError {
    /// A bad field.
    pub fn invalid(param: &str, message: impl Into<String>) -> Self {
        Self::Invalid {
            param: param.to_owned(),
            message: message.into(),
        }
    }

    /// The api.md code.
    pub fn code(&self) -> ErrorCode {
        match self {
            Self::Disabled(_) => ErrorCode::FeatureDisabled,
            Self::Invalid { .. } => ErrorCode::InvalidBody,
            Self::LicenseNotAccepted => ErrorCode::LicenseNotAccepted,
            Self::TooLarge { .. } => ErrorCode::DownloadTooLarge,
            Self::InsufficientStorage { .. } => ErrorCode::InsufficientStorage,
            Self::Upstream(_) => ErrorCode::UpstreamError,
            Self::Timeout => ErrorCode::BackendTimeout,
            Self::NotFound => ErrorCode::NotFound,
            Self::AlreadyExists(_) => ErrorCode::AlreadyExists,
            Self::Finished | Self::Registering => ErrorCode::DownloadFinished,
            Self::Incompatible(_) => ErrorCode::IncompatibleModelFile,
            Self::Internal(_) => ErrorCode::InternalError,
        }
    }

    /// The `param` of the error body.
    pub fn param(&self) -> Option<String> {
        match self {
            Self::Disabled(flag) => Some((*flag).to_owned()),
            Self::Invalid { param, .. } => Some(param.clone()),
            Self::LicenseNotAccepted => Some("accept_license".to_owned()),
            Self::AlreadyExists(_) => Some("name".to_owned()),
            _ => None,
        }
    }
}

impl From<manthan_db::RepoError> for CatalogError {
    fn from(error: manthan_db::RepoError) -> Self {
        match error {
            manthan_db::RepoError::NotFound => Self::NotFound,
            // The partial unique index on live jobs (a race the name check did not see).
            manthan_db::RepoError::Conflict("model_name") => {
                Self::AlreadyExists("a running download is already called that".to_owned())
            }
            other => Self::Internal(format!("database: {other}")),
        }
    }
}
