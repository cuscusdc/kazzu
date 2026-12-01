use thiserror::Error;

pub type Result<T, E = BackendError> = std::result::Result<T, E>;

#[derive(Debug, Error)]
pub enum BackendError {
    #[error("provider is unavailable: {0}")]
    Unavailable(String),
    #[error("provider request failed: {0}")]
    Provider(String),
    #[error("authentication required: {0}")]
    AuthenticationRequired(String),
    #[error("provider rate limit reached: {0}")]
    RateLimited(String),
    #[error("network request failed: {0}")]
    Network(#[from] reqwest::Error),
    #[error("invalid stream URL: {0}")]
    InvalidUrl(String),
    #[error("audio output unavailable: {0}")]
    Output(String),
    #[error("audio decode failed: {0}")]
    Decode(String),
}
