use crate::{
    HttpBody, HttpClientError, HttpClientOptions, HttpNetworkError, HttpRequest,
    HttpRequestOptions, HttpResponse, HttpResponseData, HttpResponseError, HttpResponseType,
    HttpRetryOptions, redirect, response, url,
};
use reqwest::{
    Client, ClientBuilder, Method, Response,
    header::{CONTENT_TYPE, HeaderMap, HeaderValue},
};
use std::{future::Future, ops::ControlFlow, pin::Pin, sync::Arc, time::Duration};

pub type HttpHandlerFuture =
    Pin<Box<dyn Future<Output = Result<Response, HttpClientError>> + Send>>;
pub type HttpHandler = Arc<dyn Fn(HttpRequest) -> HttpHandlerFuture + Send + Sync>;
pub type HttpClientInterceptor =
    Arc<dyn Fn(HttpRequest, HttpHandler) -> HttpHandlerFuture + Send + Sync>;

#[derive(Clone)]
pub struct HttpClient {
    options: HttpClientOptions,
    base: Option<reqwest::Url>,
    handler: HttpHandler,
}

macro_rules! verb {
    ($name:ident, $method:ident) => {
        pub async fn $name(
            &self,
            path: &str,
            mut options: HttpRequestOptions,
        ) -> Result<HttpResponse, HttpClientError> {
            options.method = Some(Method::$method);
            self.request(path, options).await
        }
    };
}

impl HttpClient {
    pub fn new(options: HttpClientOptions) -> Result<Self, HttpClientError> {
        Self::with_builder(options, Client::builder())
    }

    /// Supply a Reqwest builder for custom proxy, TLS and pool configuration.
    pub fn with_builder(
        options: HttpClientOptions,
        builder: ClientBuilder,
    ) -> Result<Self, HttpClientError> {
        let base = url::parse_base_url(options.base_url.as_deref())?;
        if let Some(retry) = &options.shared.retry {
            retry.validate()?;
        }
        let transport = builder
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .build()
            .map_err(|source| network(source, Arc::new(())))?;
        let origin = base.clone();
        let terminal: HttpHandler = Arc::new(move |request| {
            let transport = transport.clone();
            let origin = origin.clone();
            Box::pin(async move { redirect::send(&transport, origin.as_ref(), request).await })
        });
        let handler = options
            .interceptors
            .iter()
            .rev()
            .fold(terminal, |next, interceptor| {
                let interceptor = interceptor.clone();
                Arc::new(move |request| interceptor(request, next.clone()))
            });
        Ok(Self {
            options,
            base,
            handler,
        })
    }

    verb!(get, GET);
    verb!(post, POST);
    verb!(put, PUT);
    verb!(patch, PATCH);
    verb!(delete, DELETE);
    verb!(head, HEAD);
    verb!(options, OPTIONS);

    pub async fn request(
        &self,
        path: &str,
        options: HttpRequestOptions,
    ) -> Result<HttpResponse, HttpClientError> {
        let shared = self.options.shared.clone().over(&options.shared);
        let retry = shared.retry.unwrap_or_default();
        retry.validate()?;
        let settings = AttemptOptions {
            response_type: options.response_type,
            throw_on_http_error: shared.throw_on_http_error.unwrap_or(true),
            retry,
        };
        let timeout = shared.timeout.filter(|limit| !limit.is_zero());
        let user_signal = options.signal.unwrap_or_default();
        let method = options.method.unwrap_or(Method::GET);
        if options.body.is_some() && matches!(method, Method::GET | Method::HEAD) {
            return Err(HttpClientError::InvalidOptions(
                "GET and HEAD take query parameters instead of a body".into(),
            ));
        }
        let mut headers = HeaderMap::new();
        shared.headers.apply(&mut headers);
        let body = match options.body {
            Some(HttpBody::Raw(body)) => Some(body),
            Some(HttpBody::Json(value)) => {
                if !headers.contains_key(CONTENT_TYPE) {
                    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
                }
                Some(reqwest::Body::from(
                    serde_json::to_vec(&value).map_err(HttpClientError::Encode)?,
                ))
            }
            None => None,
        };
        let mut request = HttpRequest {
            method,
            url: url::resolve_url(self.base.as_ref(), path, &options.params, &options.query)?,
            headers,
            body,
            signal: user_signal.child_token(),
            attempt: 1,
            context: options.context,
            attempt_id: Arc::new(()),
            redirect: shared.redirect.unwrap_or_default(),
        };
        loop {
            let attempt = request.attempt;
            let marker = request.attempt_id.clone();
            let attempt_signal = request.signal.clone();
            let retry = if settings.retry.allows(&request.method, attempt) {
                request.replay()
            } else {
                None
            };
            let operation = self.attempt(request, &settings, retry.is_some());
            let result = tokio::select! {
                biased;
                () = user_signal.cancelled() => Err((HttpClientError::Cancelled, false)),
                result = within_timeout(timeout, operation) => result,
            };
            let delay = match result {
                Ok(ControlFlow::Break(response)) => return Ok(response),
                Ok(ControlFlow::Continue(delay)) => delay,
                Err((error, own_timeout)) => {
                    attempt_signal.cancel();
                    if retry.is_none() || !(own_timeout || error.transient_in(&marker)) {
                        return Err(error);
                    }
                    let Some(delay) = settings.retry.error_delay(&error, attempt) else {
                        return Err(error);
                    };
                    delay
                }
            };
            attempt_signal.cancel();
            tokio::select! {
                biased;
                () = user_signal.cancelled() => return Err(HttpClientError::Cancelled),
                () = tokio::time::sleep(delay) => {}
            }
            let mut next = retry.expect("a retry always has a replayable request");
            next.attempt += 1;
            next.signal = user_signal.child_token();
            next.attempt_id = Arc::new(());
            request = next;
        }
    }

    async fn attempt(
        &self,
        request: HttpRequest,
        settings: &AttemptOptions,
        can_retry: bool,
    ) -> Result<Attempt, HttpClientError> {
        let attempt = request.attempt;
        let method = request.method.clone();
        let marker = request.attempt_id.clone();
        let response = (self.handler)(request).await?;
        let status = response.status();
        if !status.is_success()
            && can_retry
            && let Some(delay) = settings
                .retry
                .response_delay(status, response.headers(), attempt)
        {
            return Ok(ControlFlow::Continue(delay));
        }
        let url = response.url().clone();
        let headers = response.headers().clone();
        let data = if settings.throw_on_http_error && !status.is_success() {
            let body = response
                .bytes()
                .await
                .map_err(|error| network(error, marker))?;
            return Err(Box::new(HttpResponseError {
                status,
                headers,
                body,
            })
            .into());
        } else if matches!(
            settings.response_type,
            HttpResponseType::Response | HttpResponseType::Stream
        ) {
            HttpResponseData::Raw(response)
        } else if method == Method::HEAD || matches!(status.as_u16(), 204 | 205 | 304) {
            HttpResponseData::Empty
        } else {
            let body = response
                .bytes()
                .await
                .map_err(|error| network(error, marker))?;
            response::parse(body, &headers, settings.response_type)?
        };
        Ok(ControlFlow::Break(HttpResponse {
            status,
            headers,
            data,
            url,
            attempt,
        }))
    }
}

struct AttemptOptions {
    response_type: HttpResponseType,
    throw_on_http_error: bool,
    retry: HttpRetryOptions,
}

type Attempt = ControlFlow<HttpResponse, Duration>;

fn network(source: reqwest::Error, attempt: Arc<()>) -> HttpClientError {
    HttpNetworkError::Transport {
        source: source.without_url(),
        attempt,
    }
    .into()
}

async fn within_timeout<T>(
    timeout: Option<Duration>,
    work: impl Future<Output = Result<T, HttpClientError>>,
) -> Result<T, (HttpClientError, bool)> {
    match timeout {
        Some(limit) => tokio::time::timeout(limit, work)
            .await
            .map_err(|_| (HttpClientError::Timeout(limit), true))?,
        None => work.await,
    }
    .map_err(|error| (error, false))
}
