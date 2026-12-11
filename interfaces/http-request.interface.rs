use crate::{CancellationToken, HttpSharedOptions, RedirectMode};
use reqwest::{Body, Method, Url, header::HeaderMap};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

pub enum HttpBody {
    Raw(Body),
    Json(Value),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HttpResponseType {
    #[default]
    Auto,
    Json,
    Text,
    Bytes,
    Stream,
    Response,
}

#[derive(Default)]
pub struct HttpRequestOptions {
    pub method: Option<Method>,
    pub query: Vec<(String, String)>,
    pub params: BTreeMap<String, String>,
    pub body: Option<HttpBody>,
    pub response_type: HttpResponseType,
    pub signal: Option<CancellationToken>,
    pub context: Map<String, Value>,
    pub shared: HttpSharedOptions,
}

/// Request passed through the interceptor chain once per attempt.
pub struct HttpRequest {
    pub method: Method,
    pub url: Url,
    pub headers: HeaderMap,
    pub body: Option<Body>,
    pub signal: CancellationToken,
    pub attempt: u32,
    pub context: Map<String, Value>,
    pub(crate) attempt_id: std::sync::Arc<()>,
    pub(crate) redirect: RedirectMode,
}

impl HttpRequest {
    pub(crate) fn replay(&self) -> Option<Self> {
        Some(Self {
            method: self.method.clone(),
            url: self.url.clone(),
            headers: self.headers.clone(),
            body: match &self.body {
                Some(body) => Some(replay_body(body)?),
                None => None,
            },
            signal: self.signal.clone(),
            attempt: self.attempt,
            context: self.context.clone(),
            attempt_id: self.attempt_id.clone(),
            redirect: self.redirect,
        })
    }
}

pub(crate) fn replay_body(body: &Body) -> Option<Body> {
    body.as_bytes().map(|body| Body::from(body.to_vec()))
}
