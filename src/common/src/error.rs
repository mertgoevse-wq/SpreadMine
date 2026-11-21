//! Error types for SpreadMine

use thiserror::Error;

#[derive(Error, Debug)]
pub enum SpreadMineError {
    #[error("Invalid configuration: {0}")]
    Config(String),

    #[error("Network error: {0}")]
    Network(#[from] std::io::Error),

    #[error("Serialization error: {0}")]
    Serialization(#[from] serde_json::Error),

    #[error("Bitcoin error: {0}")]
    Bitcoin(String),

    #[error("Cryptography error: {0}")]
    Crypto(String),

    #[error("Invalid input: {0}")]
    InvalidInput(String),

    #[error("Not implemented: {0}")]
    NotImplemented(String),
}

pub type Result<T> = std::result::Result<T, SpreadMineError>;
