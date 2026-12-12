//! RFC 9457 Problem Details model, the framework's documented problem types, and the
//! human-readable documentation pages those type URIs resolve to.
//!
//! # Problem type identifiers
//!
//! Framework problem types use the stable relative URI reference `/problems/{slug}`
//! (see [`types`]). When problem docs are enabled on the [`Server`](crate::Server) (the default),
//! the framework serves a human-readable page at exactly that path, so the type URI resolves
//! against the API's own origin. Generic HTTP errors (unknown route, 405, unexpected 500, ...)
//! use `about:blank`, whose `title` is the status code's recommended reason phrase.

use axum::response::{Html, IntoResponse, Response};
use http::{HeaderValue, StatusCode, header};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::fmt;

/// Media type of every Problem Details response.
pub const PROBLEM_JSON: &str = "application/problem+json";

/// Path under which framework problem types are documented and served.
pub const PROBLEM_DOCS_PATH: &str = "/problems";

/// The `type` value for generic HTTP problems.
pub const ABOUT_BLANK: &str = "about:blank";

/// Members defined by RFC 9457; extension members may not use these names.
pub const RESERVED_MEMBERS: [&str; 5] = ["type", "title", "status", "detail", "instance"];

/// An RFC 9457 Problem Details object. It is always serialized as the top-level JSON object.
///
/// The framework's schema requires `type`, `title` and `status`; `detail` and `instance` are
/// optional. Unknown members found while deserializing are kept as extensions, so consumers
/// can ignore members they do not understand.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProblemDetails {
    #[serde(rename = "type", default = "about_blank")]
    problem_type: String,
    title: String,
    status: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    instance: Option<String>,
    #[serde(flatten)]
    extensions: Map<String, Value>,
}

fn about_blank() -> String {
    ABOUT_BLANK.to_owned()
}

/// Error returned when an extension member cannot be added.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProblemError {
    /// The extension name is one of the members RFC 9457 defines.
    ReservedMember(String),
    /// The extension value could not be serialized to JSON.
    Serialization(String),
}

impl fmt::Display for ProblemError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ReservedMember(name) => {
                write!(
                    f,
                    "`{name}` is a standard Problem Details member and cannot be an extension"
                )
            }
            Self::Serialization(error) => write!(f, "extension value is not serializable: {error}"),
        }
    }
}

impl std::error::Error for ProblemError {}

impl ProblemDetails {
    /// Creates a problem with an explicit type URI reference, title and status.
    pub fn new(
        problem_type: impl Into<String>,
        title: impl Into<String>,
        status: StatusCode,
    ) -> Self {
        Self {
            problem_type: problem_type.into(),
            title: title.into(),
            status: status.as_u16(),
            detail: None,
            instance: None,
            extensions: Map::new(),
        }
    }

    /// An `about:blank` problem whose title is the status code's recommended reason phrase.
    pub fn from_status(status: StatusCode) -> Self {
        let title = match status {
            StatusCode::PAYLOAD_TOO_LARGE => "Content Too Large",
            StatusCode::UNPROCESSABLE_ENTITY => "Unprocessable Content",
            StatusCode::RANGE_NOT_SATISFIABLE => "Range Not Satisfiable",
            _ => status.canonical_reason().unwrap_or("Unknown Status"),
        };
        Self::new(ABOUT_BLANK, title, status)
    }

    /// A problem of one of the framework's documented [`types`].
    pub fn from_type(problem_type: &ProblemType) -> Self {
        Self::new(problem_type.uri(), problem_type.title, problem_type.status)
    }

    /// Sets `detail`: a human-readable, client-safe explanation of this occurrence.
    #[must_use]
    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    /// Sets `instance`: a URI reference identifying this occurrence.
    #[must_use]
    pub fn with_instance(mut self, instance: impl Into<String>) -> Self {
        self.instance = Some(instance.into());
        self
    }

    /// Adds an extension member. Fails if `name` is a standard member or the value does not
    /// serialize, so extensions can never conflict with `type`/`title`/`status`/`detail`/`instance`.
    pub fn with_extension(
        mut self,
        name: impl Into<String>,
        value: impl Serialize,
    ) -> Result<Self, ProblemError> {
        let name = name.into();
        if RESERVED_MEMBERS.contains(&name.as_str()) {
            return Err(ProblemError::ReservedMember(name));
        }
        let value =
            serde_json::to_value(value).map_err(|e| ProblemError::Serialization(e.to_string()))?;
        self.extensions.insert(name, value);
        Ok(self)
    }

    /// The `type` URI reference.
    pub fn problem_type(&self) -> &str {
        &self.problem_type
    }

    /// The `title`.
    pub fn title(&self) -> &str {
        &self.title
    }

    /// The `status`, as a [`StatusCode`] (500 if the stored value is not a valid status).
    pub fn status(&self) -> StatusCode {
        StatusCode::from_u16(self.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR)
    }

    /// The `detail`, if any.
    pub fn detail(&self) -> Option<&str> {
        self.detail.as_deref()
    }

    /// The `instance`, if any.
    pub fn instance(&self) -> Option<&str> {
        self.instance.as_deref()
    }

    /// All extension members.
    pub fn extensions(&self) -> &Map<String, Value> {
        &self.extensions
    }

    /// One extension member.
    pub fn extension(&self, name: &str) -> Option<&Value> {
        self.extensions.get(name)
    }
}

impl IntoResponse for ProblemDetails {
    fn into_response(self) -> Response {
        let status = self.status();
        let body = match serde_json::to_vec(&self) {
            Ok(body) => body,
            Err(error) => {
                tracing::error!(%error, "failed to serialize problem details");
                br#"{"type":"about:blank","title":"Internal Server Error","status":500}"#.to_vec()
            }
        };
        let mut response = (status, body).into_response();
        response
            .headers_mut()
            .insert(header::CONTENT_TYPE, HeaderValue::from_static(PROBLEM_JSON));
        response
    }
}

/// A documented, framework-controlled problem type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProblemType {
    /// Stable identifier; the type URI is `/problems/{slug}`.
    pub slug: &'static str,
    /// Stable human-readable summary used as `title`.
    pub title: &'static str,
    /// Recommended HTTP status.
    pub status: StatusCode,
    /// What the problem means and when it is produced.
    pub description: &'static str,
    /// Extension members this type may carry (empty if none).
    pub extensions: &'static str,
}

impl ProblemType {
    /// The stable type URI reference, e.g. `/problems/validation-error`.
    pub fn uri(&self) -> String {
        format!("{PROBLEM_DOCS_PATH}/{}", self.slug)
    }
}

/// The framework's documented problem types.
pub mod types {
    use super::ProblemType;
    use http::StatusCode;

    /// Application validation failed. Carries the `errors` extension.
    pub const VALIDATION_ERROR: ProblemType = ProblemType {
        slug: "validation-error",
        title: "Validation failed",
        status: StatusCode::BAD_REQUEST,
        description: "The request was well-formed but one or more input fields failed application validation rules.",
        extensions: "errors: object mapping each invalid field name to an array of messages.",
    };
    /// The query string could not be deserialized into the endpoint's input type.
    pub const INVALID_QUERY: ProblemType = ProblemType {
        slug: "invalid-query",
        title: "Invalid query string",
        status: StatusCode::BAD_REQUEST,
        description: "The query string is missing required parameters or contains values of the wrong shape.",
        extensions: "",
    };
    /// The request body is not syntactically valid JSON.
    pub const MALFORMED_JSON: ProblemType = ProblemType {
        slug: "malformed-json",
        title: "Malformed JSON body",
        status: StatusCode::BAD_REQUEST,
        description: "The request body could not be parsed as JSON.",
        extensions: "",
    };
    /// A path parameter could not be parsed.
    pub const INVALID_PATH_PARAMETER: ProblemType = ProblemType {
        slug: "invalid-path-parameter",
        title: "Invalid path parameter",
        status: StatusCode::BAD_REQUEST,
        description: "A path parameter has a value that cannot be converted to the expected type.",
        extensions: "",
    };
    /// The request body could not be read.
    pub const INVALID_REQUEST_BODY: ProblemType = ProblemType {
        slug: "invalid-request-body",
        title: "Unreadable request body",
        status: StatusCode::BAD_REQUEST,
        description: "The request body could not be read completely.",
        extensions: "",
    };
    /// Authentication is required (produced by authentication middleware).
    pub const AUTHENTICATION_REQUIRED: ProblemType = ProblemType {
        slug: "authentication-required",
        title: "Authentication required",
        status: StatusCode::UNAUTHORIZED,
        description: "The request lacks valid credentials. The response carries a WWW-Authenticate challenge.",
        extensions: "",
    };
    /// The authenticated caller may not perform the request.
    pub const ACCESS_DENIED: ProblemType = ProblemType {
        slug: "access-denied",
        title: "Access denied",
        status: StatusCode::FORBIDDEN,
        description: "The caller is authenticated but not permitted to perform this request.",
        extensions: "",
    };
    pub const AUTHENTICATION_UNAVAILABLE: ProblemType = ProblemType {
        slug: "authentication-unavailable",
        title: "Authentication service unavailable",
        status: StatusCode::SERVICE_UNAVAILABLE,
        description: "Credentials could not be verified or permissions could not be evaluated because the configured identity or authorization provider is unreachable or failed. Access is denied (fail closed); retry later.",
        extensions: "",
    };
    /// An application resource does not exist.
    pub const RESOURCE_NOT_FOUND: ProblemType = ProblemType {
        slug: "resource-not-found",
        title: "Resource not found",
        status: StatusCode::NOT_FOUND,
        description: "The route exists but the addressed application resource does not. (An unknown route is reported as about:blank 404.)",
        extensions: "",
    };
    /// The request conflicts with the current state of a resource.
    pub const CONFLICT: ProblemType = ProblemType {
        slug: "conflict",
        title: "Conflict",
        status: StatusCode::CONFLICT,
        description: "The request conflicts with the current state of the target resource, e.g. a duplicate unique value.",
        extensions: "",
    };
    /// The request body exceeds the configured limit.
    pub const PAYLOAD_TOO_LARGE: ProblemType = ProblemType {
        slug: "payload-too-large",
        title: "Request body too large",
        status: StatusCode::PAYLOAD_TOO_LARGE,
        description: "The request body exceeds the server's configured body size limit.",
        extensions: "",
    };
    /// A JSON endpoint received a request without `Content-Type: application/json`.
    pub const UNSUPPORTED_MEDIA_TYPE: ProblemType = ProblemType {
        slug: "unsupported-media-type",
        title: "Unsupported media type",
        status: StatusCode::UNSUPPORTED_MEDIA_TYPE,
        description: "The endpoint expects a JSON body; the Content-Type header is missing or is not application/json.",
        extensions: "",
    };
    /// Syntactically valid JSON that does not match the endpoint's input type.
    pub const INCOMPATIBLE_JSON: ProblemType = ProblemType {
        slug: "incompatible-json",
        title: "JSON body does not match the expected shape",
        status: StatusCode::UNPROCESSABLE_ENTITY,
        description: "The body is valid JSON but has missing fields or values of the wrong type for this endpoint.",
        extensions: "",
    };

    pub const MALFORMED_MULTIPART: ProblemType = ProblemType {
        slug: "malformed-multipart",
        title: "Malformed multipart body",
        status: StatusCode::BAD_REQUEST,
        description: "An upload endpoint received a multipart/form-data body that cannot be parsed: a missing or broken boundary, a part without Content-Disposition or field name, a truncated part, or a repeated JSON data part.",
        extensions: "",
    };
    pub const UPLOAD_REJECTED: ProblemType = ProblemType {
        slug: "upload-rejected",
        title: "Upload rejected",
        status: StatusCode::UNPROCESSABLE_ENTITY,
        description: "The multipart body is well-formed but breaks the endpoint's declared upload rules: an undeclared part, a missing required file group or JSON data part, or more files in a group than allowed.",
        extensions: "errors: object mapping each offending part name to an array of messages.",
    };
    pub const UNSUPPORTED_FILE_TYPE: ProblemType = ProblemType {
        slug: "unsupported-file-type",
        title: "Unsupported file type",
        status: StatusCode::UNSUPPORTED_MEDIA_TYPE,
        description: "An uploaded file has an extension or declared media type that its file group does not accept. Client-supplied names and media types are untrusted metadata; content checks belong in an upload scanner.",
        extensions: "errors: object mapping the file group to an array of messages.",
    };
    pub const FILE_TOO_LARGE: ProblemType = ProblemType {
        slug: "file-too-large",
        title: "Upload too large",
        status: StatusCode::PAYLOAD_TOO_LARGE,
        description: "A file, the JSON data part, a part's headers or the number of files exceeds a configured upload limit.",
        extensions: "errors: object mapping the offending part to an array of messages (when a part is known).",
    };
    pub const UPLOAD_TIMEOUT: ProblemType = ProblemType {
        slug: "upload-timeout",
        title: "Upload timed out",
        status: StatusCode::REQUEST_TIMEOUT,
        description: "The upload body was not received completely within the configured upload timeout.",
        extensions: "",
    };
    pub const UPLOAD_CAPACITY_EXHAUSTED: ProblemType = ProblemType {
        slug: "upload-capacity-exhausted",
        title: "Upload capacity exhausted",
        status: StatusCode::SERVICE_UNAVAILABLE,
        description: "Temporary upload storage reached its configured quota; the upload was stopped and its temporary files removed. Retry later.",
        extensions: "",
    };
    pub const RANGE_NOT_SATISFIABLE: ProblemType = ProblemType {
        slug: "range-not-satisfiable",
        title: "Range not satisfiable",
        status: StatusCode::RANGE_NOT_SATISFIABLE,
        description: "A file download received a byte Range that starts beyond the end of the file. The response carries `Content-Range: bytes */<length>`.",
        extensions: "",
    };

    /// Every documented framework problem type.
    pub const ALL: &[ProblemType] = &[
        MALFORMED_MULTIPART,
        UPLOAD_REJECTED,
        UNSUPPORTED_FILE_TYPE,
        FILE_TOO_LARGE,
        UPLOAD_TIMEOUT,
        UPLOAD_CAPACITY_EXHAUSTED,
        RANGE_NOT_SATISFIABLE,
        VALIDATION_ERROR,
        INVALID_QUERY,
        MALFORMED_JSON,
        INVALID_PATH_PARAMETER,
        INVALID_REQUEST_BODY,
        AUTHENTICATION_REQUIRED,
        ACCESS_DENIED,
        AUTHENTICATION_UNAVAILABLE,
        RESOURCE_NOT_FOUND,
        CONFLICT,
        PAYLOAD_TOO_LARGE,
        UNSUPPORTED_MEDIA_TYPE,
        INCOMPATIBLE_JSON,
    ];

    /// Looks a type up by slug.
    pub fn find(slug: &str) -> Option<&'static ProblemType> {
        ALL.iter().find(|t| t.slug == slug)
    }
}

/// `GET /problems`: index of documented problem types.
pub(crate) async fn docs_index() -> Html<String> {
    let mut rows = String::new();
    for t in types::ALL {
        rows.push_str(&format!(
            "<li><a href=\"{uri}\"><code>{uri}</code></a> ({status}) — {title}</li>",
            uri = t.uri(),
            status = t.status.as_u16(),
            title = t.title
        ));
    }
    Html(format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>Problem types</title></head>\
         <body><h1>Problem types</h1><p>Generic HTTP errors use <code>about:blank</code>.</p><ul>{rows}</ul></body></html>"
    ))
}

/// `GET /problems/{slug}`: documentation page of one problem type.
pub(crate) async fn docs_page(axum::extract::Path(slug): axum::extract::Path<String>) -> Response {
    let Some(t) = types::find(&slug) else {
        return ProblemDetails::from_status(StatusCode::NOT_FOUND)
            .with_detail("No problem type is documented under this name.")
            .into_response();
    };
    let extensions = if t.extensions.is_empty() {
        "None."
    } else {
        t.extensions
    };
    Html(format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>{title}</title></head><body>\
         <h1>{title}</h1><dl><dt>Type URI</dt><dd><code>{uri}</code></dd>\
         <dt>Recommended status</dt><dd>{status}</dd><dt>Meaning</dt><dd>{description}</dd>\
         <dt>Extension members</dt><dd>{extensions}</dd></dl></body></html>",
        title = t.title,
        uri = t.uri(),
        status = t.status,
        description = t.description,
    ))
    .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn about_blank_title_is_reason_phrase() {
        let p = ProblemDetails::from_status(StatusCode::METHOD_NOT_ALLOWED);
        assert_eq!(p.problem_type(), "about:blank");
        assert_eq!(p.title(), "Method Not Allowed");
        assert_eq!(p.status(), StatusCode::METHOD_NOT_ALLOWED);
    }

    #[test]
    fn reserved_extension_names_are_rejected() {
        for name in RESERVED_MEMBERS {
            let result =
                ProblemDetails::from_status(StatusCode::BAD_REQUEST).with_extension(name, 1);
            assert_eq!(result, Err(ProblemError::ReservedMember(name.to_owned())));
        }
    }

    #[test]
    fn serializes_flat_without_envelope() {
        let p = ProblemDetails::from_type(&types::VALIDATION_ERROR)
            .with_detail("bad")
            .with_extension("errors", serde_json::json!({"name": ["Name is required."]}))
            .unwrap();
        let v = serde_json::to_value(&p).unwrap();
        assert_eq!(
            v,
            serde_json::json!({
                "type": "/problems/validation-error",
                "title": "Validation failed",
                "status": 400,
                "detail": "bad",
                "errors": {"name": ["Name is required."]}
            })
        );
    }

    #[test]
    fn unknown_members_are_tolerated_when_consuming() {
        let p: ProblemDetails = serde_json::from_str(
            r#"{"type":"https://x.test/p","title":"T","status":409,"balance":30,"accounts":["/a/1"]}"#,
        )
        .unwrap();
        assert_eq!(p.status(), StatusCode::CONFLICT);
        assert_eq!(p.extension("balance"), Some(&serde_json::json!(30)));
    }

    #[test]
    fn missing_type_defaults_to_about_blank() {
        let p: ProblemDetails =
            serde_json::from_str(r#"{"title":"Not Found","status":404}"#).unwrap();
        assert_eq!(p.problem_type(), ABOUT_BLANK);
    }

    #[test]
    fn type_slugs_are_unique_and_uris_stable() {
        let mut slugs: Vec<_> = types::ALL.iter().map(|t| t.slug).collect();
        slugs.sort_unstable();
        slugs.dedup();
        assert_eq!(slugs.len(), types::ALL.len());
        assert_eq!(types::CONFLICT.uri(), "/problems/conflict");
    }
}
