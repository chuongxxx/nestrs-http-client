use crate::{HttpClientInterceptor, HttpRetryOptions};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use std::{collections::HashMap, time::Duration};

#[derive(Clone, Default)]
pub struct HeaderOverrides(HashMap<HeaderName, Option<Vec<HeaderValue>>>);

impl HeaderOverrides {
    pub fn set(&mut self, name: HeaderName, value: HeaderValue) {
        self.set_all(name, vec![value]);
    }

    pub fn set_all(&mut self, name: HeaderName, values: Vec<HeaderValue>) {
        self.0.insert(name, Some(values));
    }

    pub fn remove(&mut self, name: HeaderName) {
        self.0.insert(name, None);
    }

    pub(crate) fn over(mut self, layer: &Self) -> Self {
        self.0.extend(layer.0.clone());
        self
    }

    pub(crate) fn apply(&self, headers: &mut HeaderMap) {
        for (name, values) in &self.0 {
            headers.remove(name);
            if let Some(values) = values {
                for value in values {
                    headers.append(name.clone(), value.clone());
                }
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum RedirectMode {
    /// Keep redirects on the configured base origin. Without a base, follow them.
    #[default]
    Default,
    Follow,
    Error,
    Manual,
}

#[derive(Clone, Default)]
pub struct HttpSharedOptions {
    pub headers: HeaderOverrides,
    /// Limit per attempt. Zero disables an inherited timeout.
    pub timeout: Option<Duration>,
    pub retry: Option<HttpRetryOptions>,
    pub throw_on_http_error: Option<bool>,
    pub redirect: Option<RedirectMode>,
}

impl HttpSharedOptions {
    pub(crate) fn over(self, layer: &Self) -> Self {
        let retry = match (self.retry, &layer.retry) {
            (Some(base), Some(layer)) => Some(base.over(layer)),
            (base, layer) => layer.clone().or(base),
        };
        Self {
            headers: self.headers.over(&layer.headers),
            timeout: layer.timeout.or(self.timeout),
            retry,
            throw_on_http_error: layer.throw_on_http_error.or(self.throw_on_http_error),
            redirect: layer.redirect.or(self.redirect),
        }
    }
}

#[derive(Clone, Default)]
pub struct HttpClientModuleOptions {
    pub shared: HttpSharedOptions,
    pub interceptors: Vec<HttpClientInterceptor>,
}

#[derive(Clone, Default)]
pub struct HttpClientOptions {
    pub base_url: Option<String>,
    pub shared: HttpSharedOptions,
    pub interceptors: Vec<HttpClientInterceptor>,
}
