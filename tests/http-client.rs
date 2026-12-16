use nest_core::{
    Injectable, Module, NestFactory, NestFactoryOptions,
    injector::instance_wrapper::{DependencySpec, InjectionToken},
    interfaces::module_definition_interface::{
        ModuleDefinition, ModuleMetadata, NativeModule, NativeProvider,
    },
};
use nest_http_client::{
    CancellationToken, HttpBackoffOptions, HttpBody, HttpClient, HttpClientAsyncOptions,
    HttpClientError, HttpClientInterceptor, HttpClientModule, HttpClientModuleOptions,
    HttpClientOptions, HttpClientRegisterOptions, HttpModule, HttpRequestOptions, HttpResponseData,
    HttpResponseType, HttpRetryOptions, HttpService, HttpSharedOptions, Jitter, Method,
    RedirectMode, get_http_client_token,
    header::{HeaderName, HeaderValue},
};
use serde_json::json;
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    task::JoinHandle,
};

#[derive(Clone, Debug)]
struct Received {
    method: String,
    path: String,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

struct Fixture {
    origin: String,
    received: Arc<Mutex<Vec<Received>>>,
    accept: JoinHandle<()>,
}

struct Reply {
    status: &'static str,
    headers: Vec<(&'static str, String)>,
    body: &'static str,
    delay: Duration,
}

impl Reply {
    fn new(status: &'static str, body: &'static str) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body,
            delay: Duration::ZERO,
        }
    }

    fn header(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.headers.push((name, value.into()));
        self
    }
}

impl Fixture {
    async fn start(handler: impl Fn(&Received) -> Option<Reply> + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let received = Arc::new(Mutex::new(Vec::new()));
        let handler = Arc::new(handler);
        let list = received.clone();
        let accept = tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let list = list.clone();
                let handler = handler.clone();
                tokio::spawn(async move {
                    let _ = respond(socket, &list, &*handler).await;
                });
            }
        });
        Self {
            origin,
            received,
            accept,
        }
    }

    fn records(&self) -> Vec<Received> {
        self.received.lock().unwrap().clone()
    }

    fn named(&self) -> HttpClientOptions {
        HttpClientOptions {
            base_url: Some(format!("{}/v1", self.origin)),
            ..Default::default()
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.accept.abort();
    }
}

async fn respond(
    socket: TcpStream,
    records: &Mutex<Vec<Received>>,
    handler: &(dyn Fn(&Received) -> Option<Reply> + Send + Sync),
) -> std::io::Result<()> {
    let mut stream = BufReader::new(socket);
    let mut line = String::new();
    stream.read_line(&mut line).await?;
    let mut words = line.split_ascii_whitespace();
    let Some(method) = words.next() else {
        return Ok(());
    };
    let method = method.to_string();
    let path = words.next().unwrap().to_string();
    let mut headers = BTreeMap::new();
    loop {
        line.clear();
        if stream.read_line(&mut line).await? == 0 || line == "\r\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            headers.insert(name.to_ascii_lowercase(), value.trim().to_owned());
        }
    }
    let mut body = vec![
        0;
        headers
            .get("content-length")
            .and_then(|value| value.parse().ok())
            .unwrap_or(0)
    ];
    stream.read_exact(&mut body).await?;
    let request = Received {
        method,
        path,
        headers,
        body,
    };
    let reply = handler(&request);
    records.lock().unwrap().push(request);
    let Some(reply) = reply else {
        return Ok(());
    };
    let mut head = format!(
        "HTTP/1.1 {}\r\nConnection: close\r\nContent-Length: {}\r\n",
        reply.status,
        reply.body.len(),
    );
    for (name, value) in reply.headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    stream.get_mut().write_all(head.as_bytes()).await?;
    tokio::time::sleep(reply.delay).await;
    stream.get_mut().write_all(reply.body.as_bytes()).await?;
    Ok(())
}

#[derive(Default)]
struct App;
#[derive(Default)]
struct Endpoints;

fn header(name: &'static str) -> HeaderName {
    HeaderName::from_static(name)
}

fn intercept(order: Arc<Mutex<Vec<&'static str>>>, name: &'static str) -> HttpClientInterceptor {
    Arc::new(move |request, next| {
        order.lock().unwrap().push(name);
        Box::pin(async move { next(request).await })
    })
}

#[tokio::test]
async fn resolves_named_and_default_clients_with_async_di_and_header_precedence() {
    let server = Fixture::start(|_| {
        Some(
            Reply::new("200 OK", r#"{"success":true}"#)
                .header("content-type", "application/vnd.orders+json"),
        )
    })
    .await;
    let trace = Arc::new(Mutex::new(Vec::new()));
    let mut defaults = HttpClientModuleOptions::default();
    defaults
        .shared
        .headers
        .set(header("x-environment"), HeaderValue::from_static("root"));
    defaults.shared.headers.set(
        header("authorization"),
        HeaderValue::from_static("root-credential"),
    );
    defaults.interceptors.push(intercept(trace.clone(), "root"));
    let root = HttpClientModule::for_root_async(Vec::new(), Vec::new(), move |_| {
        std::future::ready(Ok(defaults.clone()))
    });

    let endpoint = InjectionToken::named("test-billing-url");
    let mut endpoints = ModuleMetadata::new::<Endpoints>("Endpoints");
    endpoints.providers.push(NativeProvider::value(
        endpoint.clone(),
        "BillingUrl",
        Arc::new(format!("{}/v1", server.origin)),
    ));
    endpoints.exports.push(endpoint.clone());
    let endpoint_module = ModuleDefinition::static_module(endpoints);

    let named_trace = trace.clone();
    let named = HttpClientModule::register_async(HttpClientAsyncOptions {
        name: Some("billing".into()),
        global: false,
        imports: vec![endpoint_module],
        inject: vec![DependencySpec::required(endpoint)],
        use_factory: Arc::new(move |mut args| {
            let named_trace = named_trace.clone();
            Box::pin(async move {
                let url = args.pop().flatten().unwrap().downcast::<String>().unwrap();
                let mut options = HttpClientOptions {
                    base_url: Some((*url).clone()),
                    interceptors: vec![intercept(named_trace, "named")],
                    ..Default::default()
                };
                options
                    .shared
                    .headers
                    .set(header("x-environment"), HeaderValue::from_static("named"));
                Ok(options)
            })
        }),
    });
    let default_client = HttpClientModule::register(HttpClientRegisterOptions {
        client: server.named(),
        ..Default::default()
    });
    let mut app = ModuleMetadata::new::<App>("App");
    app.imports = vec![root, named, default_client];
    let definition = ModuleDefinition::static_module(app);
    let context = NestFactory::createApplicationContext(&definition, NestFactoryOptions::default())
        .await
        .unwrap();
    let client = context
        .get(&get_http_client_token(Some("billing")), None)
        .unwrap()
        .one()
        .unwrap()
        .downcast::<HttpClient>()
        .unwrap();
    let default_client = context
        .get(&get_http_client_token(None), None)
        .unwrap()
        .one()
        .unwrap()
        .downcast::<HttpClient>()
        .unwrap();
    assert!(!Arc::ptr_eq(&client, &default_client));

    let mut request = HttpRequestOptions {
        params: BTreeMap::from([("sku".into(), "a/b ?".into())]),
        query: vec![("tag".into(), "a".into()), ("tag".into(), "b".into())],
        ..Default::default()
    };
    request.shared.headers.remove(header("authorization"));
    request
        .shared
        .headers
        .set(header("x-environment"), HeaderValue::from_static("request"));
    let result = client
        .get("/orders/:sku?existing=1", request)
        .await
        .unwrap()
        .into_json::<serde_json::Value>()
        .unwrap();
    assert_eq!(result, json!({"success": true}));
    let records = server.records();
    assert_eq!(
        records[0].path,
        "/v1/orders/a%2Fb%20%3F?existing=1&tag=a&tag=b"
    );
    assert_eq!(records[0].headers["x-environment"], "request");
    assert!(!records[0].headers.contains_key("authorization"));
    assert_eq!(*trace.lock().unwrap(), ["root", "named"]);
    assert!(matches!(
        client.get("/orders/:sku", Default::default()).await,
        Err(HttpClientError::InvalidOptions(_))
    ));
    context.close(None).await.unwrap();
}

#[tokio::test]
async fn retries_transient_failures_and_keeps_post_single_attempt_by_default() {
    let calls = Arc::new(AtomicUsize::new(0));
    let handler_count = calls.clone();
    let server = Fixture::start(move |request| {
        if request.method == "POST" {
            return Some(Reply::new("503 Unavailable", "retry later").header("retry-after", "0"));
        }
        match handler_count.fetch_add(1, Ordering::SeqCst) {
            0 => None,
            1 => Some(Reply::new("503 Unavailable", "retry").header("retry-after", "0")),
            _ => Some(Reply::new("200 OK", "ok")),
        }
    })
    .await;
    let trace = Arc::new(Mutex::new(Vec::new()));
    let receiver = trace.clone();
    let mut options = server.named();
    options.shared.retry = Some(HttpRetryOptions {
        backoff: HttpBackoffOptions {
            delay: Some(Duration::ZERO),
            jitter: Some(Jitter::None),
            ..Default::default()
        },
        ..Default::default()
    });
    options.interceptors.push(Arc::new(move |request, next| {
        receiver.lock().unwrap().push(request.attempt);
        Box::pin(async move { next(request).await })
    }));
    let client = HttpClient::new(options).unwrap();
    let response = client.get("health", Default::default()).await.unwrap();
    assert_eq!(response.attempt, 3);
    assert!(matches!(response.data, HttpResponseData::Text(data) if data == "ok"));
    assert_eq!(*trace.lock().unwrap(), [1, 2, 3]);

    let options = HttpRequestOptions {
        body: Some(HttpBody::Json(json!({"qty": 2}))),
        ..Default::default()
    };
    let failure = client.post("orders", options).await.unwrap_err();
    let HttpClientError::Response(failure) = failure else {
        panic!("{failure:?}");
    };
    assert_eq!(failure.status.as_u16(), 503);
    assert_eq!(failure.body, "retry later");
    let records = server.records();
    assert_eq!(records.len(), 4);
    assert_eq!(records[3].body, br#"{"qty":2}"#);

    let override_retry = HttpRequestOptions {
        body: Some(HttpBody::Json(json!({"qty": 2}))),
        shared: HttpSharedOptions {
            retry: Some(HttpRetryOptions {
                attempts: Some(2),
                methods: Some(vec![Method::POST]),
                ..Default::default()
            }),
            ..Default::default()
        },
        ..Default::default()
    };
    assert!(
        matches!(client.post("orders", override_retry).await, Err(HttpClientError::Response(error)) if error.status.as_u16() == 503)
    );
    let records = server.records();
    assert_eq!(records.len(), 6);
    assert_eq!(records[4].body, records[5].body);
}

#[tokio::test]
async fn a_streaming_request_body_is_sent_once() {
    let server = Fixture::start(|_| {
        Some(Reply::new("503 Unavailable", "retry later").header("retry-after", "0"))
    })
    .await;
    let client = HttpClient::new(server.named()).unwrap();
    let stream = futures_util::stream::once(async {
        Ok::<_, std::io::Error>(bytes::Bytes::from_static(b"stream"))
    });
    let mut options = HttpRequestOptions {
        body: Some(HttpBody::Raw(nest_http_client::Body::wrap_stream(stream))),
        ..Default::default()
    };
    options
        .shared
        .headers
        .set(header("content-length"), HeaderValue::from_static("6"));
    assert!(
        matches!(client.put("upload", options).await, Err(HttpClientError::Response(error)) if error.status.as_u16() == 503)
    );
    let records = server.records();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].body, b"stream");
}

#[tokio::test]
async fn timeout_includes_buffering_and_raw_response_remains_readable() {
    let server = Fixture::start(|_| {
        let mut reply = Reply::new("200 OK", "slow body");
        reply.delay = Duration::from_millis(240);
        Some(reply)
    })
    .await;
    let client = HttpClient::new(server.named()).unwrap();
    let shared = HttpSharedOptions {
        timeout: Some(Duration::from_millis(100)),
        retry: Some(HttpRetryOptions::single_attempt()),
        ..Default::default()
    };
    let result = client
        .get(
            "slow",
            HttpRequestOptions {
                shared: shared.clone(),
                ..Default::default()
            },
        )
        .await;
    assert!(matches!(result, Err(HttpClientError::Timeout(_))));
    let result = client
        .get(
            "slow",
            HttpRequestOptions {
                shared,
                response_type: HttpResponseType::Stream,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let HttpResponseData::Raw(body) = result.data else {
        panic!("expected streaming response");
    };
    assert_eq!(body.text().await.unwrap(), "slow body");
}

#[tokio::test]
async fn retries_are_cancelled_and_retry_after_above_cap_is_returned() {
    let server = Fixture::start(|request| {
        let delay = if request.path.ends_with("cap") {
            "60"
        } else {
            "10"
        };
        Some(Reply::new("429 Too Many Requests", "wait").header("retry-after", delay))
    })
    .await;
    let client = HttpClient::new(server.named()).unwrap();
    assert!(
        matches!(client.get("cap", Default::default()).await, Err(HttpClientError::Response(error)) if error.status.as_u16() == 429)
    );
    let token = CancellationToken::new();
    let cancel = token.clone();
    let captured = server.received.clone();
    tokio::spawn(async move {
        while captured.lock().unwrap().len() < 2 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        cancel.cancel();
    });
    let result = tokio::time::timeout(
        Duration::from_secs(2),
        client.get(
            "retry",
            HttpRequestOptions {
                signal: Some(token),
                ..Default::default()
            },
        ),
    )
    .await
    .unwrap();
    assert!(matches!(result, Err(HttpClientError::Cancelled)));
    assert_eq!(server.records().len(), 2);
}

#[tokio::test]
async fn uses_fetch_redirect_semantics_and_preserves_base_origin() {
    let destination = Fixture::start(|_| Some(Reply::new("200 OK", "away"))).await;
    let other = destination.origin.clone();
    let server = Fixture::start(move |request| {
        Some(match request.path.as_str() {
            "/v1/cross" => {
                Reply::new("307 Temporary Redirect", "").header("location", format!("{other}/away"))
            }
            "/v1/same" => Reply::new("303 See Other", "").header("location", "/final"),
            _ => Reply::new("200 OK", "done"),
        })
    })
    .await;
    let client = HttpClient::new(server.named()).unwrap();
    let mut options = HttpRequestOptions::default();
    options
        .shared
        .headers
        .set(header("x-api-key"), HeaderValue::from_static("example"));
    assert!(matches!(
        client.get("cross", options).await,
        Err(HttpClientError::Network(_))
    ));
    assert!(destination.records().is_empty());
    let body = HttpRequestOptions {
        body: Some(HttpBody::Json(json!({"test": true}))),
        ..Default::default()
    };
    let response = client.post("same", body).await.unwrap();
    assert_eq!(response.url.path(), "/final");
    let records = server.records();
    assert_eq!(records[2].method, "GET");
    assert!(records[2].body.is_empty());
    assert!(!records[2].headers.contains_key("content-type"));

    let manual = HttpRequestOptions {
        response_type: HttpResponseType::Response,
        shared: HttpSharedOptions {
            redirect: Some(RedirectMode::Manual),
            throw_on_http_error: Some(false),
            ..Default::default()
        },
        ..Default::default()
    };
    assert_eq!(
        client.get("cross", manual).await.unwrap().status.as_u16(),
        307
    );
    assert!(destination.records().is_empty());
}

#[tokio::test]
async fn rejects_invalid_json_and_does_not_retry_interceptor_errors() {
    let server = Fixture::start(|_| {
        Some(Reply::new("200 OK", "bad json").header("content-type", "application/json"))
    })
    .await;
    let client = HttpClient::new(server.named()).unwrap();
    assert!(matches!(
        client.get("parse", Default::default()).await,
        Err(HttpClientError::Parse(_))
    ));
    let failures = Arc::new(AtomicUsize::new(0));
    let counter = failures.clone();
    let mut options = server.named();
    options.interceptors.push(Arc::new(move |_, _| {
        counter.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Err(HttpClientError::Timeout(Duration::from_secs(1))) })
    }));
    assert!(matches!(
        HttpClient::new(options)
            .unwrap()
            .get("never", Default::default())
            .await,
        Err(HttpClientError::Timeout(_))
    ));
    assert_eq!(failures.load(Ordering::SeqCst), 1);
}

struct StaticImportConsumer(Arc<HttpService>);

#[Injectable]
impl StaticImportConsumer {
    fn new(http: Arc<HttpService>) -> Self {
        Self(http)
    }
}

#[Module(imports = [HttpModule], providers = [StaticImportConsumer])]
#[derive(Default)]
struct StaticImportApp;

#[tokio::test]
async fn static_http_module_injects_the_default_client_and_makes_a_request() {
    let server = Fixture::start(|_| {
        Some(Reply::new("200 OK", r#"{"healthy":true}"#).header("content-type", "application/json"))
    })
    .await;
    let app = NestFactory::createApplicationContext(
        &StaticImportApp::definition(),
        NestFactoryOptions::default(),
    )
    .await
    .unwrap();
    let consumer = app
        .get(&InjectionToken::of::<StaticImportConsumer>(), None)
        .unwrap()
        .one()
        .unwrap()
        .downcast::<StaticImportConsumer>()
        .unwrap();
    let result = consumer
        .0
        .get(&format!("{}/health", server.origin), Default::default())
        .await
        .unwrap();
    assert_eq!(result.status.as_u16(), 200);
    assert!(
        matches!(result.data, HttpResponseData::Json(value) if value == json!({"healthy": true}))
    );
    app.close(None).await.unwrap();
}
