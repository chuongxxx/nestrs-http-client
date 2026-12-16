use crate::{HttpClient, HttpClientModuleOptions, HttpClientOptions, get_http_client_token};
use nest_core::{
    injector::{
        instance_wrapper::{DependencySpec, InjectionToken, Instance, NativeConstructor, Provider},
        module::ProviderRegistration,
    },
    interfaces::module_definition_interface::{
        ModuleDefinition, ModuleMetadata, NativeModule, NativeProvider,
    },
};
use std::{future::Future, pin::Pin, sync::Arc};

pub type HttpClientOptionsFuture =
    Pin<Box<dyn Future<Output = Result<HttpClientOptions, String>> + Send>>;
pub type HttpClientOptionsFactory =
    Arc<dyn Fn(Vec<Option<Instance>>) -> HttpClientOptionsFuture + Send + Sync>;

#[derive(Default)]
pub struct HttpClientRegisterOptions {
    pub name: Option<String>,
    pub global: bool,
    pub imports: Vec<ModuleDefinition>,
    pub client: HttpClientOptions,
}

pub struct HttpClientAsyncOptions {
    pub name: Option<String>,
    pub global: bool,
    pub imports: Vec<ModuleDefinition>,
    pub inject: Vec<DependencySpec>,
    pub use_factory: HttpClientOptionsFactory,
}

#[derive(Default)]
struct HttpClientRootModule;

#[derive(Default)]
pub struct HttpClientModule;

impl NativeModule for HttpClientModule {
    fn definition() -> ModuleDefinition {
        let mut module = ModuleMetadata::new::<Self>("HttpClientModule");
        let token = get_http_client_token(None);
        let constructor = NativeConstructor::sync(Vec::new(), |_| {
            let client =
                HttpClient::new(HttpClientOptions::default()).map_err(|error| error.to_string())?;
            Ok(Arc::new(client) as Instance)
        });
        module
            .providers
            .push(provider(token.clone(), "HttpClient", constructor));
        module.exports.push(token);
        ModuleDefinition::static_module(module)
    }
}

impl HttpClientModule {
    pub fn for_root(options: HttpClientModuleOptions) -> ModuleDefinition {
        root_module(
            Vec::new(),
            NativeProvider::value(
                InjectionToken::of::<HttpClientModuleOptions>(),
                "HttpClientModuleOptions",
                Arc::new(options),
            ),
        )
    }

    pub fn for_root_async<F, Fut>(
        imports: Vec<ModuleDefinition>,
        inject: Vec<DependencySpec>,
        factory: F,
    ) -> ModuleDefinition
    where
        F: Fn(Vec<Option<Instance>>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<HttpClientModuleOptions, String>> + Send + 'static,
    {
        let constructor = NativeConstructor {
            dependencies: inject,
            properties: Vec::new(),
            factory: Arc::new(move |args| {
                let result = factory(args);
                Box::pin(async move { Ok(Arc::new(result.await?) as Instance) })
            }),
        };
        root_module(
            imports,
            provider(
                InjectionToken::of::<HttpClientModuleOptions>(),
                "HttpClientModuleOptions",
                constructor,
            ),
        )
    }

    pub fn register(options: HttpClientRegisterOptions) -> ModuleDefinition {
        let client = options.client;
        Self::register_async(HttpClientAsyncOptions {
            name: options.name,
            global: options.global,
            imports: options.imports,
            inject: Vec::new(),
            use_factory: Arc::new(move |_| {
                let options = client.clone();
                Box::pin(std::future::ready(Ok(options)))
            }),
        })
    }

    pub fn register_async(mut options: HttpClientAsyncOptions) -> ModuleDefinition {
        let token = get_http_client_token(options.name.as_deref());
        let use_factory = options.use_factory;
        options
            .inject
            .push(DependencySpec::optional(InjectionToken::of::<
                HttpClientModuleOptions,
            >()));
        let constructor = NativeConstructor {
            dependencies: options.inject,
            properties: Vec::new(),
            factory: Arc::new(move |mut args| {
                let global = args.pop().flatten();
                let create_options = use_factory(args);
                Box::pin(async move {
                    let mut options = create_options.await?;
                    if let Some(global) = global {
                        let global = global
                            .downcast::<HttpClientModuleOptions>()
                            .map_err(|_| "HTTP client defaults did not match the DI token")?;
                        options.shared = global.shared.clone().over(&options.shared);
                        options.interceptors = global
                            .interceptors
                            .iter()
                            .cloned()
                            .chain(options.interceptors)
                            .collect();
                    }
                    let client = HttpClient::new(options).map_err(|error| error.to_string())?;
                    Ok(Arc::new(client) as Instance)
                })
            }),
        };
        let mut module = ModuleMetadata::new::<Self>("HttpClientModule");
        module.imports = options.imports;
        module.global = options.global;
        module
            .providers
            .push(provider(token.clone(), "HttpClient", constructor));
        module.exports.push(token);
        ModuleDefinition::dynamic_module(module)
    }
}

fn root_module(imports: Vec<ModuleDefinition>, registration: NativeProvider) -> ModuleDefinition {
    let mut module = ModuleMetadata::new::<HttpClientRootModule>("HttpClientRootModule");
    module.imports = imports;
    module.global = true;
    module.providers.push(registration);
    module
        .exports
        .push(InjectionToken::of::<HttpClientModuleOptions>());
    ModuleDefinition::dynamic_module(module)
}

fn provider(token: InjectionToken, name: &str, constructor: NativeConstructor) -> NativeProvider {
    let inject = constructor
        .dependencies
        .iter()
        .map(|dependency| dependency.token.clone())
        .collect();
    NativeProvider::new(ProviderRegistration::custom(
        token,
        name,
        Provider::Factory { inject },
    ))
    .with_constructor(constructor)
}
