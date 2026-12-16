#[path = "errors/index.rs"]
mod errors;
#[path = "http-client.rs"]
mod http_client;
#[path = "http-client.module.rs"]
mod http_client_module;
#[path = "decorators/inject-http-client.decorator.rs"]
mod inject_http_client_decorator;
#[path = "interfaces/http-client-options.interface.rs"]
mod options;
#[path = "utils/redirect.util.rs"]
mod redirect;
#[path = "interfaces/http-request.interface.rs"]
mod request;
#[path = "interfaces/http-response.interface.rs"]
mod response;
#[path = "interfaces/http-retry-options.interface.rs"]
mod retry;
#[path = "utils/url.util.rs"]
mod url;

pub use errors::{HttpClientError, HttpNetworkError, HttpResponseError};
pub use http_client::{HttpClient, HttpClientInterceptor, HttpHandler, HttpHandlerFuture};
pub use http_client_module::{
    HttpClientAsyncOptions, HttpClientModule, HttpClientOptionsFactory, HttpClientOptionsFuture,
    HttpClientRegisterOptions,
};
pub use inject_http_client_decorator::get_http_client_token;
pub use options::{
    HeaderOverrides, HttpClientModuleOptions, HttpClientOptions, HttpSharedOptions, RedirectMode,
};
pub use request::{HttpBody, HttpRequest, HttpRequestOptions, HttpResponseType};
pub use reqwest::{Body, Method, StatusCode, Url, header};
pub use response::{HttpResponse, HttpResponseData};
pub use retry::{
    HttpBackoff, HttpBackoffOptions, HttpRetryOptions, Jitter, RetryContext, RetryPredicate,
};
pub use tokio_util::sync::CancellationToken;

/// NestJS Axios-compatible name for the injected default HTTP client.
pub use HttpClient as HttpService;
/// NestJS Axios-compatible name for the HTTP client module.
pub use HttpClientModule as HttpModule;
