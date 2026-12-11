use crate::{HttpClientError, HttpResponseType};
use bytes::Bytes;
use reqwest::{
    StatusCode, Url,
    header::{CONTENT_TYPE, HeaderMap},
};
use serde::de::DeserializeOwned;
use serde_json::Value;

#[derive(Debug)]
pub enum HttpResponseData {
    Empty,
    Json(Value),
    Text(String),
    Bytes(Bytes),
    /// The response body is unread. Consume it with Reqwest's streaming API.
    Raw(reqwest::Response),
}

#[derive(Debug)]
pub struct HttpResponse {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub data: HttpResponseData,
    pub url: Url,
    pub attempt: u32,
}

impl HttpResponse {
    pub fn ok(&self) -> bool {
        self.status.is_success()
    }

    pub fn status_text(&self) -> &str {
        self.status.canonical_reason().unwrap_or_default()
    }

    pub fn into_json<T: DeserializeOwned>(self) -> Result<T, HttpClientError> {
        match self.data {
            HttpResponseData::Json(value) => serde_json::from_value(value),
            HttpResponseData::Text(value) => serde_json::from_str(&value),
            HttpResponseData::Bytes(value) => serde_json::from_slice(&value),
            HttpResponseData::Empty => serde_json::from_value(Value::Null),
            HttpResponseData::Raw(_) => {
                return Err(HttpClientError::InvalidOptions(
                    "read a streamed response before parsing JSON".into(),
                ));
            }
        }
        .map_err(HttpClientError::Parse)
    }
}

pub(crate) fn parse(
    body: Bytes,
    headers: &HeaderMap,
    response_type: HttpResponseType,
) -> Result<HttpResponseData, HttpClientError> {
    let json = headers
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .is_some_and(|value| {
            let mime = value.trim().to_ascii_lowercase();
            mime == "application/json" || mime.ends_with("+json")
        });
    match response_type {
        HttpResponseType::Bytes => Ok(HttpResponseData::Bytes(body)),
        HttpResponseType::Text => Ok(HttpResponseData::Text(
            String::from_utf8_lossy(&body).into_owned(),
        )),
        _ if body.is_empty() => Ok(HttpResponseData::Empty),
        HttpResponseType::Json | HttpResponseType::Auto
            if response_type == HttpResponseType::Json || json =>
        {
            serde_json::from_slice(&body)
                .map(HttpResponseData::Json)
                .map_err(HttpClientError::Parse)
        }
        _ => Ok(HttpResponseData::Text(
            String::from_utf8_lossy(&body).into_owned(),
        )),
    }
}
