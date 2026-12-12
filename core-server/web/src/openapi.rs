use crate::file::FileResponse;
use crate::response::{Created, NoContent};
use crate::routing::RouteInfo;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::sync::Arc;

pub const DEFAULT_OPENAPI_PATH: &str = "/openapi.json";
pub const DEFAULT_SWAGGER_PATH: &str = "/swagger";
pub const BEARER_SCHEME: &str = "bearerAuth";

pub type SchemaFn = fn(&mut SchemaRegistry) -> Value;
pub type SchemaProbe = fn() -> Option<SchemaFn>;

pub trait ApiSchema {
    fn schema(registry: &mut SchemaRegistry) -> Value;
}

#[derive(Debug, Default)]
pub struct SchemaRegistry {
    components: BTreeMap<String, Value>,
}

impl SchemaRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn component(&mut self, name: &str, build: impl FnOnce(&mut Self) -> Value) -> Value {
        if !self.components.contains_key(name) {
            self.components.insert(name.to_owned(), Value::Null);
            let schema = build(self);
            self.components.insert(name.to_owned(), schema);
        }
        json!({ "$ref": format!("#/components/schemas/{name}") })
    }

    pub fn resolve<'a>(&'a self, schema: &'a Value) -> &'a Value {
        schema
            .get("$ref")
            .and_then(Value::as_str)
            .and_then(|r| r.strip_prefix("#/components/schemas/"))
            .and_then(|name| self.components.get(name))
            .unwrap_or(schema)
    }

    pub fn into_components(self) -> BTreeMap<String, Value> {
        self.components
    }
}

pub fn type_name<T: ?Sized>() -> &'static str {
    let full = std::any::type_name::<T>();
    let base = full.split('<').next().unwrap_or(full);
    base.rsplit("::").next().unwrap_or(base)
}

pub fn object(registry: &mut SchemaRegistry, fields: &[(&str, Option<SchemaFn>, bool)]) -> Value {
    let mut properties = Map::new();
    let mut required = Vec::new();
    for (name, schema, is_required) in fields {
        properties.insert(
            (*name).to_owned(),
            schema.map_or_else(|| json!({}), |f| f(registry)),
        );
        if *is_required {
            required.push(Value::String((*name).to_owned()));
        }
    }
    let mut out = json!({ "type": "object", "properties": properties });
    if !required.is_empty() {
        out["required"] = Value::Array(required);
    }
    out
}

pub fn string_enum(values: &[&str]) -> Value {
    json!({ "type": "string", "enum": values })
}

pub fn any() -> Value {
    json!({})
}

macro_rules! primitive {
    ($schema:expr => $($ty:ty),*) => {
        $(impl ApiSchema for $ty {
            fn schema(_: &mut SchemaRegistry) -> Value {
                $schema
            }
        })*
    };
}

primitive!(json!({ "type": "string" }) => String, str, char, std::path::PathBuf);
primitive!(json!({ "type": "boolean" }) => bool);
primitive!(json!({ "type": "integer", "format": "int32" }) => i8, i16, i32, u8, u16, u32);
primitive!(json!({ "type": "integer", "format": "int64" }) => i64, u64, i128, u128, isize, usize);
primitive!(json!({ "type": "number", "format": "float" }) => f32);
primitive!(json!({ "type": "number", "format": "double" }) => f64);
primitive!(json!({}) => Value);
primitive!(json!({ "type": "string", "format": "binary" }) => FileResponse, bytes::Bytes);

impl<T: ApiSchema + ?Sized> ApiSchema for &T {
    fn schema(registry: &mut SchemaRegistry) -> Value {
        T::schema(registry)
    }
}

impl<T: ApiSchema + ?Sized> ApiSchema for Box<T> {
    fn schema(registry: &mut SchemaRegistry) -> Value {
        T::schema(registry)
    }
}

impl<T: ApiSchema + ?Sized> ApiSchema for Arc<T> {
    fn schema(registry: &mut SchemaRegistry) -> Value {
        T::schema(registry)
    }
}

impl<T: ApiSchema> ApiSchema for Option<T> {
    fn schema(registry: &mut SchemaRegistry) -> Value {
        T::schema(registry)
    }
}

impl<T: ApiSchema> ApiSchema for Vec<T> {
    fn schema(registry: &mut SchemaRegistry) -> Value {
        json!({ "type": "array", "items": T::schema(registry) })
    }
}

impl<T: ApiSchema> ApiSchema for [T] {
    fn schema(registry: &mut SchemaRegistry) -> Value {
        json!({ "type": "array", "items": T::schema(registry) })
    }
}

impl<K, V: ApiSchema, S> ApiSchema for HashMap<K, V, S> {
    fn schema(registry: &mut SchemaRegistry) -> Value {
        json!({ "type": "object", "additionalProperties": V::schema(registry) })
    }
}

impl<K, V: ApiSchema> ApiSchema for BTreeMap<K, V> {
    fn schema(registry: &mut SchemaRegistry) -> Value {
        json!({ "type": "object", "additionalProperties": V::schema(registry) })
    }
}

impl<T: ApiSchema, E> ApiSchema for Result<T, E> {
    fn schema(registry: &mut SchemaRegistry) -> Value {
        T::schema(registry)
    }
}

impl<T: ApiSchema> ApiSchema for Created<T> {
    fn schema(registry: &mut SchemaRegistry) -> Value {
        T::schema(registry)
    }
}

impl ApiSchema for NoContent {
    fn schema(_: &mut SchemaRegistry) -> Value {
        Value::Null
    }
}

impl ApiSchema for () {
    fn schema(_: &mut SchemaRegistry) -> Value {
        Value::Null
    }
}

#[doc(hidden)]
pub mod __probe {
    use super::{ApiSchema, SchemaFn};
    use std::marker::PhantomData;

    pub struct Probe<T: ?Sized>(PhantomData<T>);

    impl<T: ?Sized> Probe<T> {
        pub const fn new() -> Self {
            Self(PhantomData)
        }
    }

    pub trait HasSchema {
        fn schema_fn(&self) -> Option<SchemaFn>;
    }

    impl<T: ApiSchema + ?Sized> HasSchema for Probe<T> {
        fn schema_fn(&self) -> Option<SchemaFn> {
            Some(T::schema)
        }
    }

    pub trait NoSchema {
        fn schema_fn(&self) -> Option<SchemaFn>;
    }

    impl<T: ?Sized> NoSchema for &Probe<T> {
        fn schema_fn(&self) -> Option<SchemaFn> {
            None
        }
    }
}

#[derive(Clone, Copy)]
pub struct OperationDoc {
    pub summary: &'static str,
    pub description: &'static str,
    pub input: Option<SchemaProbe>,
    pub json_methods: &'static [&'static str],
    pub form_methods: &'static [&'static str],
    pub path_params: &'static [(&'static str, SchemaProbe)],
    pub upload_data: Option<SchemaProbe>,
    pub upload_data_field: &'static str,
    pub upload_groups: &'static [(&'static str, bool, bool)],
    pub output: Option<SchemaProbe>,
    pub status: u16,
    pub content_type: &'static str,
}

impl OperationDoc {
    pub const EMPTY: Self = Self {
        summary: "",
        description: "",
        input: None,
        json_methods: &[],
        form_methods: &[],
        path_params: &[],
        upload_data: None,
        upload_data_field: "data",
        upload_groups: &[],
        output: None,
        status: 200,
        content_type: "application/json",
    };
}

impl fmt::Debug for OperationDoc {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OperationDoc")
            .field("summary", &self.summary)
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}

impl PartialEq for OperationDoc {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for OperationDoc {}

impl std::hash::Hash for OperationDoc {
    fn hash<H: std::hash::Hasher>(&self, _: &mut H) {}
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApiKeyIn {
    Header,
    Query,
    Cookie,
}

impl ApiKeyIn {
    fn as_str(self) -> &'static str {
        match self {
            Self::Header => "header",
            Self::Query => "query",
            Self::Cookie => "cookie",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SwaggerLogin {
    Bearer {
        format: Option<String>,
    },
    Basic,
    ApiKey {
        name: String,
        location: ApiKeyIn,
    },
    Password {
        token_url: String,
        refresh_url: Option<String>,
        scopes: Vec<(String, String)>,
    },
    ClientCredentials {
        token_url: String,
        scopes: Vec<(String, String)>,
    },
    AuthorizationCode {
        authorization_url: String,
        token_url: String,
        refresh_url: Option<String>,
        scopes: Vec<(String, String)>,
    },
    OpenIdConnect {
        url: String,
    },
}

impl SwaggerLogin {
    pub fn bearer() -> Self {
        Self::Bearer { format: None }
    }

    pub fn jwt() -> Self {
        Self::Bearer {
            format: Some("JWT".to_owned()),
        }
    }

    pub fn basic() -> Self {
        Self::Basic
    }

    pub fn api_key(name: impl Into<String>, location: ApiKeyIn) -> Self {
        Self::ApiKey {
            name: name.into(),
            location,
        }
    }

    pub fn password(token_url: impl Into<String>) -> Self {
        Self::Password {
            token_url: token_url.into(),
            refresh_url: None,
            scopes: Vec::new(),
        }
    }

    pub fn client_credentials(token_url: impl Into<String>) -> Self {
        Self::ClientCredentials {
            token_url: token_url.into(),
            scopes: Vec::new(),
        }
    }

    pub fn authorization_code(
        authorization_url: impl Into<String>,
        token_url: impl Into<String>,
    ) -> Self {
        Self::AuthorizationCode {
            authorization_url: authorization_url.into(),
            token_url: token_url.into(),
            refresh_url: None,
            scopes: Vec::new(),
        }
    }

    pub fn openid_connect(url: impl Into<String>) -> Self {
        Self::OpenIdConnect { url: url.into() }
    }

    #[must_use]
    pub fn scope(mut self, name: impl Into<String>, description: impl Into<String>) -> Self {
        if let Self::Password { scopes, .. }
        | Self::ClientCredentials { scopes, .. }
        | Self::AuthorizationCode { scopes, .. } = &mut self
        {
            scopes.push((name.into(), description.into()));
        }
        self
    }

    #[must_use]
    pub fn refresh_url(mut self, url: impl Into<String>) -> Self {
        if let Self::Password { refresh_url, .. } | Self::AuthorizationCode { refresh_url, .. } =
            &mut self
        {
            *refresh_url = Some(url.into());
        }
        self
    }

    fn scheme_name(&self) -> String {
        match self {
            Self::Bearer { .. } => BEARER_SCHEME.to_owned(),
            Self::Basic => "basicAuth".to_owned(),
            Self::ApiKey { name, location } => format!("apiKey_{}_{}", location.as_str(), name),
            Self::Password { .. } => "oauth2Password".to_owned(),
            Self::ClientCredentials { .. } => "oauth2ClientCredentials".to_owned(),
            Self::AuthorizationCode { .. } => "oauth2AuthorizationCode".to_owned(),
            Self::OpenIdConnect { .. } => "openIdConnect".to_owned(),
        }
    }

    fn scheme(&self) -> Value {
        let scopes = |scopes: &[(String, String)]| -> Value {
            scopes
                .iter()
                .map(|(k, v)| (k.clone(), json!(v)))
                .collect::<Map<String, Value>>()
                .into()
        };
        let with_refresh = |mut flow: Value, refresh: &Option<String>| {
            if let Some(url) = refresh {
                flow["refreshUrl"] = json!(url);
            }
            flow
        };
        match self {
            Self::Bearer { format } => {
                let mut scheme = json!({ "type": "http", "scheme": "bearer" });
                if let Some(format) = format {
                    scheme["bearerFormat"] = json!(format);
                }
                scheme
            }
            Self::Basic => json!({ "type": "http", "scheme": "basic" }),
            Self::ApiKey { name, location } => {
                json!({ "type": "apiKey", "name": name, "in": location.as_str() })
            }
            Self::Password {
                token_url,
                refresh_url,
                scopes: s,
            } => json!({ "type": "oauth2", "flows": { "password": with_refresh(
                json!({ "tokenUrl": token_url, "scopes": scopes(s) }), refresh_url) } }),
            Self::ClientCredentials {
                token_url,
                scopes: s,
            } => json!({ "type": "oauth2", "flows": { "clientCredentials":
                { "tokenUrl": token_url, "scopes": scopes(s) } } }),
            Self::AuthorizationCode {
                authorization_url,
                token_url,
                refresh_url,
                scopes: s,
            } => json!({ "type": "oauth2", "flows": { "authorizationCode": with_refresh(
                json!({ "authorizationUrl": authorization_url, "tokenUrl": token_url, "scopes": scopes(s) }),
                refresh_url) } }),
            Self::OpenIdConnect { url } => {
                json!({ "type": "openIdConnect", "openIdConnectUrl": url })
            }
        }
    }

    fn requirement(&self) -> Value {
        let scopes: Vec<&String> = match self {
            Self::Password { scopes, .. }
            | Self::ClientCredentials { scopes, .. }
            | Self::AuthorizationCode { scopes, .. } => scopes.iter().map(|(k, _)| k).collect(),
            _ => Vec::new(),
        };
        json!({ self.scheme_name(): scopes })
    }
}

#[derive(Debug, Clone)]
pub struct SwaggerSettings {
    pub enabled: Option<bool>,
    pub title: String,
    pub version: String,
    pub openapi_path: String,
    pub ui_path: String,
    pub logins: Vec<SwaggerLogin>,
    pub client_id: Option<String>,
}

impl SwaggerSettings {
    fn effective_logins(&self) -> Vec<SwaggerLogin> {
        if self.logins.is_empty() {
            vec![SwaggerLogin::bearer()]
        } else {
            self.logins.clone()
        }
    }

    pub fn redirect_path(&self) -> String {
        format!("{}/oauth2-redirect.html", self.ui_path.trim_end_matches('/'))
    }
}

impl Default for SwaggerSettings {
    fn default() -> Self {
        Self {
            enabled: None,
            title: "API".to_owned(),
            version: "1.0.0".to_owned(),
            openapi_path: DEFAULT_OPENAPI_PATH.to_owned(),
            ui_path: DEFAULT_SWAGGER_PATH.to_owned(),
            logins: Vec::new(),
            client_id: None,
        }
    }
}

fn probe(p: Option<SchemaProbe>) -> Option<SchemaFn> {
    p.and_then(|f| f())
}

fn openapi_path(path: &str) -> String {
    path.split('/')
        .map(|s| {
            s.strip_prefix("{*")
                .map_or_else(|| s.to_owned(), |rest| format!("{{{rest}"))
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn status_text(status: u16) -> &'static str {
    http::StatusCode::from_u16(status)
        .ok()
        .and_then(|s| s.canonical_reason())
        .unwrap_or("Success")
}

fn problem_response(description: &str) -> Value {
    json!({
        "description": description,
        "content": { crate::problem::PROBLEM_JSON: { "schema": { "$ref": "#/components/schemas/ProblemDetails" } } }
    })
}

pub fn generate(settings: &SwaggerSettings, routes: &[RouteInfo]) -> Value {
    let mut registry = SchemaRegistry::new();
    let mut paths: BTreeMap<String, Map<String, Value>> = BTreeMap::new();
    let mut tags: Vec<String> = Vec::new();
    let mut secured = false;
    let logins = settings.effective_logins();
    let requirements: Vec<Value> = logins.iter().map(SwaggerLogin::requirement).collect();
    for route in routes {
        let method = route.method.as_str().to_lowercase();
        let path = openapi_path(&route.path);
        let doc = route.endpoint.map_or(OperationDoc::EMPTY, |e| e.doc);
        let tag = route
            .endpoint
            .map_or_else(|| "default".to_owned(), |e| e.controller.to_owned());
        if !tags.contains(&tag) {
            tags.push(tag.clone());
        }
        let mut operation = Map::new();
        operation.insert("tags".into(), json!([tag]));
        operation.insert(
            "operationId".into(),
            json!(format!(
                "{}_{method}",
                route.handler.replace("::", "_")
            )),
        );
        if !doc.summary.is_empty() {
            operation.insert("summary".into(), json!(doc.summary));
        }
        let mut description = doc.description.to_owned();
        if let Some(privileges) = &route.privileges {
            if !description.is_empty() {
                description.push_str("\n\n");
            }
            description.push_str(&format!("**Privileges:** `{privileges}`"));
        }
        if !description.is_empty() {
            operation.insert("description".into(), json!(description));
        }

        let mut parameters = Vec::new();
        for (name, schema) in doc.path_params {
            let schema = probe(Some(*schema)).map_or_else(any, |f| f(&mut registry));
            parameters.push(json!({ "name": name, "in": "path", "required": true, "schema": schema }));
        }
        if route.path.contains("{*") && doc.path_params.is_empty() {
            for segment in route.path.split('/') {
                if let Some(name) = segment.strip_prefix("{*").and_then(|s| s.strip_suffix('}')) {
                    parameters.push(json!({ "name": name, "in": "path", "required": true, "schema": { "type": "string" } }));
                }
            }
        }
        let json_input = doc
            .json_methods
            .iter()
            .any(|m| m.eq_ignore_ascii_case(route.method.as_str()));
        let form_input = doc
            .form_methods
            .iter()
            .any(|m| m.eq_ignore_ascii_case(route.method.as_str()));
        if let Some(input) = probe(doc.input) {
            let schema = input(&mut registry);
            if json_input || form_input {
                let media = if form_input {
                    "application/x-www-form-urlencoded"
                } else {
                    "application/json"
                };
                operation.insert(
                    "requestBody".into(),
                    json!({ "required": true, "content": { media: { "schema": schema } } }),
                );
            } else {
                let resolved = registry.resolve(&schema).clone();
                let required: Vec<&str> = resolved
                    .get("required")
                    .and_then(Value::as_array)
                    .map(|r| r.iter().filter_map(Value::as_str).collect())
                    .unwrap_or_default();
                match resolved.get("properties").and_then(Value::as_object) {
                    Some(properties) => {
                        for (name, schema) in properties {
                            parameters.push(json!({
                                "name": name,
                                "in": "query",
                                "required": required.contains(&name.as_str()),
                                "schema": schema,
                            }));
                        }
                    }
                    None => parameters.push(json!({
                        "name": "query",
                        "in": "query",
                        "style": "form",
                        "explode": true,
                        "schema": schema,
                    })),
                }
            }
        }
        if !doc.upload_groups.is_empty() || doc.upload_data.is_some() {
            let mut properties = Map::new();
            let mut required = Vec::new();
            if let Some(data) = probe(doc.upload_data) {
                let schema = data(&mut registry);
                if !schema.is_null() {
                    properties.insert(
                        doc.upload_data_field.to_owned(),
                        json!({ "type": "string", "description": "JSON document", "contentMediaType": "application/json", "x-schema": schema }),
                    );
                }
            }
            for (name, is_required, many) in doc.upload_groups {
                let file = json!({ "type": "string", "format": "binary" });
                let schema = if *many {
                    json!({ "type": "array", "items": file })
                } else {
                    file
                };
                properties.insert((*name).to_owned(), schema);
                if *is_required {
                    required.push(json!(name));
                }
            }
            operation.insert(
                "requestBody".into(),
                json!({ "required": true, "content": { "multipart/form-data": { "schema": {
                    "type": "object", "properties": properties, "required": required
                } } } }),
            );
        }
        if !parameters.is_empty() {
            operation.insert("parameters".into(), Value::Array(parameters));
        }

        let mut responses = Map::new();
        let output = probe(doc.output).map(|f| f(&mut registry));
        let success = match output {
            Some(schema) if !schema.is_null() && doc.status != 204 => json!({
                "description": status_text(doc.status),
                "content": { doc.content_type: { "schema": schema } }
            }),
            None if doc.status != 204 => json!({
                "description": status_text(doc.status),
                "content": { doc.content_type: { "schema": {} } }
            }),
            _ => json!({ "description": status_text(doc.status) }),
        };
        responses.insert(doc.status.to_string(), success);
        if !parameters_empty(&operation) || operation.contains_key("requestBody") {
            responses.insert("400".into(), problem_response("Invalid request"));
        }
        if route.is_protected() {
            secured = true;
            operation.insert("security".into(), Value::Array(requirements.clone()));
            responses.insert("401".into(), problem_response("Authentication required"));
            responses.insert("403".into(), problem_response("Access denied"));
        }
        responses.insert("default".into(), problem_response("Error"));
        operation.insert("responses".into(), Value::Object(responses));
        paths
            .entry(path)
            .or_default()
            .insert(method, Value::Object(operation));
    }

    let mut schemas: Map<String, Value> = registry.into_components().into_iter().collect();
    schemas.insert(
        "ProblemDetails".into(),
        json!({
            "type": "object",
            "properties": {
                "type": { "type": "string" },
                "title": { "type": "string" },
                "status": { "type": "integer" },
                "detail": { "type": "string" },
                "instance": { "type": "string" }
            }
        }),
    );
    let mut components = json!({ "schemas": schemas });
    if secured {
        components["securitySchemes"] = logins
            .iter()
            .map(|l| (l.scheme_name(), l.scheme()))
            .collect::<Map<String, Value>>()
            .into();
    }
    json!({
        "openapi": "3.1.0",
        "info": { "title": settings.title, "version": settings.version },
        "tags": tags.iter().map(|t| json!({ "name": t })).collect::<Vec<_>>(),
        "paths": paths,
        "components": components,
    })
}

fn parameters_empty(operation: &Map<String, Value>) -> bool {
    operation
        .get("parameters")
        .and_then(Value::as_array)
        .is_none_or(Vec::is_empty)
}

fn js_string(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_owned())
}

pub fn swagger_html(settings: &SwaggerSettings) -> String {
    let title = &settings.title;
    let openapi_url = js_string(&settings.openapi_path);
    let redirect = js_string(&settings.redirect_path());
    let client_id = js_string(settings.client_id.as_deref().unwrap_or("swagger-ui"));
    format!(
        r##"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{title} - Swagger UI</title>
<link rel="stylesheet" href="https://cdn.jsdelivr.net/npm/swagger-ui-dist@5/swagger-ui.css">
</head>
<body>
<div id="swagger-ui"></div>
<script src="https://cdn.jsdelivr.net/npm/swagger-ui-dist@5/swagger-ui-bundle.js" crossorigin></script>
<script>
window.ui = SwaggerUIBundle({{ url: {openapi_url}, dom_id: "#swagger-ui", deepLinking: true, persistAuthorization: false, oauth2RedirectUrl: window.location.origin + {redirect} }});
window.ui.initOAuth({{ clientId: {client_id}, usePkceWithAuthorizationCodeGrant: true }});
</script>
</body>
</html>"##
    )
}


pub fn oauth2_redirect_html() -> &'static str {
    r#"<!DOCTYPE html>
<html lang="en">
<head><meta charset="utf-8"><title>Swagger UI: OAuth2 Redirect</title></head>
<body>
<script src="https://cdn.jsdelivr.net/npm/swagger-ui-dist@5/oauth2-redirect.js"></script>
</body>
</html>"#
}
