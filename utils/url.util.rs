use crate::{HttpClientError, Url};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use std::collections::{BTreeMap, HashSet};

const PATH_SEGMENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~')
    .remove(b'!')
    .remove(b'\'')
    .remove(b'(')
    .remove(b')')
    .remove(b'*');

pub(crate) fn parse_base_url(base: Option<&str>) -> Result<Option<Url>, HttpClientError> {
    base.map(|base| {
        let url = absolute(base)?;
        if url.query().is_some() || url.fragment().is_some() {
            return Err(invalid("base_url must omit the query and fragment"));
        }
        Ok(url)
    })
    .transpose()
}

pub(crate) fn resolve_url(
    base: Option<&Url>,
    path: &str,
    params: &BTreeMap<String, String>,
    query: &[(String, String)],
) -> Result<Url, HttpClientError> {
    let path = apply_params(path, params)?;
    let mut url = match Url::parse(&path) {
        Ok(url) => url,
        Err(url::ParseError::RelativeUrlWithoutBase) => {
            let base = base.ok_or_else(|| invalid("relative request URL requires base_url"))?;
            if path.is_empty() {
                base.clone()
            } else {
                absolute(&format!(
                    "{}/{}",
                    base.as_str().trim_end_matches('/'),
                    path.trim_start_matches('/')
                ))?
            }
        }
        Err(_) => return Err(invalid("request URL is invalid")),
    };
    check_url(&url, base)?;
    if !query.is_empty() {
        url.query_pairs_mut().extend_pairs(query);
    }
    Ok(url)
}

fn absolute(input: &str) -> Result<Url, HttpClientError> {
    let url = Url::parse(input).map_err(|_| invalid("URL must be absolute"))?;
    check_url(&url, None)?;
    Ok(url)
}

pub(crate) fn check_url(url: &Url, base: Option<&Url>) -> Result<(), HttpClientError> {
    if !matches!(url.scheme(), "http" | "https") || !url.has_host() {
        return Err(invalid("URL must use http or https and include a host"));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(invalid(
            "send credentials in headers instead of URL userinfo",
        ));
    }
    if base.is_some_and(|base| base.origin() != url.origin()) {
        return Err(invalid("request URL must use the client's base origin"));
    }
    Ok(())
}

fn apply_params(path: &str, params: &BTreeMap<String, String>) -> Result<String, HttpClientError> {
    let boundary = path.find(['?', '#']).unwrap_or(path.len());
    let (path, suffix) = path.split_at(boundary);
    let mut used = HashSet::new();
    let mut segments = Vec::new();
    for segment in path.split('/') {
        let Some(place) = segment.strip_prefix(':') else {
            segments.push(segment.to_string());
            continue;
        };
        if !place
            .as_bytes()
            .first()
            .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_')
        {
            segments.push(segment.to_string());
            continue;
        }
        let end = place
            .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .unwrap_or(place.len());
        let (name, rest) = place.split_at(end);
        let value = params
            .get(name)
            .ok_or_else(|| invalid(&format!("missing path parameter {name}")))?;
        if matches!(value.as_str(), "" | "." | "..") {
            return Err(invalid(&format!("invalid value for path parameter {name}")));
        }
        used.insert(name);
        segments.push(format!(
            "{}{rest}",
            utf8_percent_encode(value, PATH_SEGMENT)
        ));
    }
    if let Some(unused) = params.keys().find(|name| !used.contains(name.as_str())) {
        return Err(invalid(&format!("unused path parameter {unused}")));
    }
    Ok(segments.join("/") + suffix)
}

fn invalid(message: &str) -> HttpClientError {
    HttpClientError::InvalidOptions(message.into())
}
