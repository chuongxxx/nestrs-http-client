use crate::HttpClient;
use nest_core::injector::instance_wrapper::InjectionToken;

pub fn get_http_client_token(name: Option<&str>) -> InjectionToken {
    match name {
        Some(name) => InjectionToken::named(format!("HttpClient:{name}")),
        None => InjectionToken::of::<HttpClient>(),
    }
}
