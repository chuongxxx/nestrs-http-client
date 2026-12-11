use bytes::Bytes;
use reqwest::{StatusCode, header::HeaderMap};
use std::{fmt, sync::Arc, time::Duration};

#[derive(Debug, thiserror::Error)]
pub enum HttpClientError {
    #[error("invalid HTTP client or request options: {0}")]
    InvalidOptions(String),
    #[error(transparent)]
    Network(#[from] HttpNetworkError),
    #[error("HTTP request timed out after {0:?}")]
    Timeout(Duration),
    #[error("HTTP request was cancelled")]
    Cancelled,
    #[error(transparent)]
    Response(#[from] Box<HttpResponseError>),
    #[error("could not parse HTTP response as JSON")]
    Parse(#[source] serde_json::Error),
    #[error("could not encode JSON request body")]
    Encode(#[source] serde_json::Error),
    #[error("HTTP interceptor failed: {0}")]
    Interceptor(String),
}

#[derive(Debug, thiserror::Error)]
pub enum HttpNetworkError {
    #[error("HTTP transport failed: {source}")]
    Transport {
        #[source]
        source: reqwest::Error,
        #[doc(hidden)]
        attempt: Arc<()>,
    },
    #[error("HTTP redirect refused: {0}")]
    Redirect(&'static str),
}

impl HttpClientError {
    pub(crate) fn transient_in(&self, attempt: &Arc<()>) -> bool {
        matches!(self, Self::Network(HttpNetworkError::Transport { source, attempt: owner })
            if Arc::ptr_eq(owner, attempt)
                && (source.is_connect() || source.is_request() || source.is_body() || source.is_timeout()))
    }
}

/// The status, headers and body of a rejected HTTP response.
pub struct HttpResponseError {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Bytes,
}

impl fmt::Debug for HttpResponseError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("HttpResponseError")
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}

impl fmt::Display for HttpResponseError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "HTTP server returned {}", self.status)
    }
}

impl std::error::Error for HttpResponseError {}
