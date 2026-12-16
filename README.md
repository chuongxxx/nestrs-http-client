# Nest HTTP Client

Rust adaptation of `@nestjs/http-client` using the same Reqwest transport as
the Axios port. The upstream baseline is version 1.0.0 at commit
`ee411e4d7995c05b155109f19587185660cf359e`.
`HttpClientModule::register` exports a default or named client.
Use `get_http_client_token(Some("billing"))` to inject a named client.
`for_root` provides app-wide defaults. `register_async` and `for_root_async`
resolve option factories through Nest Core DI.

Clients retry GET, HEAD, OPTIONS, PUT and DELETE by default on transient failures.
Timeouts apply to each attempt through the response body. Raw and streaming
responses return a Reqwest response after the headers arrive. The caller owns
consumption of that body. Set `HttpRetryOptions::single_attempt()` for work whose
caller already coordinates retries.

A client with a base URL sends requests to its origin and follows same-origin
redirects by default. Request options support repeated query keys, path
parameters, cancellation, per-request headers and interceptor context.
`HttpClient::with_builder` accepts Reqwest TLS, proxy and pool configuration.

Orders Demo resolves its named Outbox client through Nest Core and lets the
Outbox relay schedule redelivery.

### No-options static import

Use `#[Module(imports = [HttpModule], providers = [AppService])]` to inject the
default `Arc<HttpService>` into `AppService`'s constructor. `HttpModule` and
`HttpService` are aliases of `HttpClientModule` and `HttpClient`. Use an
absolute request URL unless you configure a base URL with
`HttpClientModule::register(...)` or `register_async(...)`.
