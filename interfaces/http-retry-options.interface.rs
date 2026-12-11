use crate::HttpClientError;
use reqwest::{
    Method, StatusCode,
    header::{HeaderMap, RETRY_AFTER},
};
use std::{
    sync::Arc,
    time::{Duration, SystemTime},
};

#[derive(Clone, Copy, Debug, Default)]
pub enum Jitter {
    #[default]
    Full,
    Equal,
    None,
}

#[derive(Clone, Default)]
pub struct HttpBackoffOptions {
    pub delay: Option<Duration>,
    pub factor: Option<f64>,
    pub max_delay: Option<Duration>,
    pub jitter: Option<Jitter>,
}

impl HttpBackoffOptions {
    fn over(self, layer: &Self) -> Self {
        Self {
            delay: layer.delay.or(self.delay),
            factor: layer.factor.or(self.factor),
            max_delay: layer.max_delay.or(self.max_delay),
            jitter: layer.jitter.or(self.jitter),
        }
    }
}

#[derive(Clone, Copy)]
pub struct RetryContext<'a> {
    pub attempt: u32,
    pub status: Option<StatusCode>,
    pub error: Option<&'a HttpClientError>,
}

pub type RetryPredicate = Arc<dyn for<'a> Fn(RetryContext<'a>) -> bool + Send + Sync>;
pub type HttpBackoff = Arc<dyn for<'a> Fn(RetryContext<'a>) -> Duration + Send + Sync>;

#[derive(Clone, Default)]
pub struct HttpRetryOptions {
    /// Total attempts, including the first.
    pub attempts: Option<u32>,
    pub methods: Option<Vec<Method>>,
    pub status_codes: Option<Vec<StatusCode>>,
    pub backoff: HttpBackoffOptions,
    pub backoff_fn: Option<HttpBackoff>,
    pub retry_if: Option<RetryPredicate>,
}

impl HttpRetryOptions {
    pub fn single_attempt() -> Self {
        Self {
            attempts: Some(1),
            ..Default::default()
        }
    }

    pub(crate) fn over(self, layer: &Self) -> Self {
        let replaces_backoff = layer.backoff.delay.is_some()
            || layer.backoff.factor.is_some()
            || layer.backoff.max_delay.is_some()
            || layer.backoff.jitter.is_some();
        Self {
            attempts: layer.attempts.or(self.attempts),
            methods: layer.methods.clone().or(self.methods),
            status_codes: layer.status_codes.clone().or(self.status_codes),
            backoff: self.backoff.over(&layer.backoff),
            backoff_fn: if replaces_backoff {
                layer.backoff_fn.clone()
            } else {
                layer.backoff_fn.clone().or(self.backoff_fn)
            },
            retry_if: layer.retry_if.clone().or(self.retry_if),
        }
    }

    pub(crate) fn validate(&self) -> Result<(), HttpClientError> {
        if self
            .backoff
            .factor
            .is_some_and(|factor| !factor.is_finite() || factor < 0.0)
        {
            return Err(HttpClientError::InvalidOptions(
                "backoff.factor must be finite and nonnegative".into(),
            ));
        }
        Ok(())
    }

    pub(crate) fn allows(&self, method: &Method, attempt: u32) -> bool {
        attempt < self.attempts.unwrap_or(3)
            && self.methods.as_ref().map_or_else(
                || {
                    matches!(
                        *method,
                        Method::GET | Method::HEAD | Method::OPTIONS | Method::PUT | Method::DELETE
                    )
                },
                |methods| methods.contains(method),
            )
    }

    pub(crate) fn response_delay(
        &self,
        status: StatusCode,
        headers: &HeaderMap,
        attempt: u32,
    ) -> Option<Duration> {
        let candidate = self.status_codes.as_ref().map_or_else(
            || matches!(status.as_u16(), 408 | 429 | 500 | 502 | 503 | 504),
            |codes| codes.contains(&status),
        );
        if !candidate {
            return None;
        }
        let context = RetryContext {
            attempt,
            status: Some(status),
            error: None,
        };
        if !self.wants_retry(context) {
            return None;
        }
        if let Some(after) = retry_after(headers) {
            return (after <= self.max_delay()).then_some(after);
        }
        Some(self.delay(context))
    }

    pub(crate) fn error_delay(&self, error: &HttpClientError, attempt: u32) -> Option<Duration> {
        let context = RetryContext {
            attempt,
            status: None,
            error: Some(error),
        };
        self.wants_retry(context).then(|| self.delay(context))
    }

    fn wants_retry(&self, context: RetryContext<'_>) -> bool {
        self.retry_if
            .as_ref()
            .is_none_or(|predicate| predicate(context))
    }

    fn max_delay(&self) -> Duration {
        self.backoff.max_delay.unwrap_or(Duration::from_secs(30))
    }

    fn delay(&self, context: RetryContext<'_>) -> Duration {
        if let Some(compute) = &self.backoff_fn {
            return compute(context);
        }
        let max_delay = self.max_delay();
        let base = self
            .backoff
            .delay
            .unwrap_or(Duration::from_millis(200))
            .as_secs_f64();
        let growth = self
            .backoff
            .factor
            .unwrap_or(2.0)
            .powf(f64::from(context.attempt - 1));
        if base == 0.0 {
            return Duration::ZERO;
        }
        let ceiling = (base * growth).min(max_delay.as_secs_f64());
        let jitter = match self.backoff.jitter.unwrap_or_default() {
            Jitter::None => 1.0,
            Jitter::Full => rand::random::<f64>(),
            Jitter::Equal => 0.5 + rand::random::<f64>() / 2.0,
        };
        Duration::try_from_secs_f64(ceiling * jitter).unwrap_or(max_delay)
    }
}

fn retry_after(headers: &HeaderMap) -> Option<Duration> {
    let value = headers.get(RETRY_AFTER)?.to_str().ok()?.trim();
    value
        .parse::<u64>()
        .ok()
        .map(Duration::from_secs)
        .or_else(|| {
            httpdate::parse_http_date(value)
                .ok()
                .map(|date| date.duration_since(SystemTime::now()).unwrap_or_default())
        })
}
