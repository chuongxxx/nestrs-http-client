use crate::{
    HttpClientError, HttpNetworkError, HttpRequest, RedirectMode, Url, request::replay_body,
    url::check_url,
};
use reqwest::{
    Client, Method, Response, StatusCode,
    header::{
        AUTHORIZATION, CONTENT_ENCODING, CONTENT_LANGUAGE, CONTENT_LENGTH, CONTENT_LOCATION,
        CONTENT_TYPE, COOKIE, LOCATION, PROXY_AUTHORIZATION,
    },
};

pub(crate) async fn send(
    transport: &Client,
    base: Option<&Url>,
    mut request: HttpRequest,
) -> Result<Response, HttpClientError> {
    check_url(&request.url, base)?;
    for redirects in 0..=20 {
        let replay = request.body.as_ref().map(replay_body);
        let mut builder = transport
            .request(request.method.clone(), request.url.clone())
            .headers(request.headers.clone());
        if let Some(body) = request.body.take() {
            builder = builder.body(body);
        }
        let response = builder
            .send()
            .await
            .map_err(|source| HttpNetworkError::Transport {
                source: source.without_url(),
                attempt: request.attempt_id.clone(),
            })?;
        let status = response.status();
        let Some(location) = response.headers().get(LOCATION) else {
            return Ok(response);
        };
        if request.redirect == RedirectMode::Manual
            || !matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308)
        {
            return Ok(response);
        }
        if request.redirect == RedirectMode::Error {
            return Err(blocked("redirects are disabled"));
        }
        if redirects == 20 {
            return Err(blocked("too many redirects"));
        }
        let next = location
            .to_str()
            .ok()
            .and_then(|value| request.url.join(value).ok())
            .ok_or_else(|| blocked("invalid Location header"))?;
        let cross_origin = next.origin() != request.url.origin();
        if cross_origin && base.is_some() && request.redirect == RedirectMode::Default {
            return Err(blocked("redirect crossed the base origin"));
        }
        check_url(&next, None).map_err(|_| blocked("redirect URL was invalid"))?;
        if cross_origin {
            for header in [AUTHORIZATION, COOKIE, PROXY_AUTHORIZATION] {
                request.headers.remove(header);
            }
        }
        if redirect_as_get(status, &request.method) {
            request.method = Method::GET;
            for header in [
                CONTENT_ENCODING,
                CONTENT_LANGUAGE,
                CONTENT_LENGTH,
                CONTENT_LOCATION,
                CONTENT_TYPE,
            ] {
                request.headers.remove(header);
            }
        } else if let Some(replay) = replay {
            request.body =
                Some(replay.ok_or_else(|| blocked("request body cannot be sent again"))?);
        }
        request.url = next;
    }
    unreachable!("redirect loop returns at the configured limit")
}

fn redirect_as_get(status: StatusCode, method: &Method) -> bool {
    (status == StatusCode::SEE_OTHER && !matches!(*method, Method::GET | Method::HEAD))
        || (matches!(status.as_u16(), 301 | 302) && *method == Method::POST)
}

fn blocked(message: &'static str) -> HttpClientError {
    HttpNetworkError::Redirect(message).into()
}
