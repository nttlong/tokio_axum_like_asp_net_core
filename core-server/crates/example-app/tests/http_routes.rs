mod common;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use common::{
    MockUserService, TempDir, build_test_router, build_test_router_with_mock, empty, json, send,
    test_server,
};
use example_app::dto::{HelloInput, HelloOutput};
use serde_json::json;
use unvs::web::prelude::*;
use unvs::web::{BuildError, RequestContextAccessor};

#[tokio::test]
async fn hello_get_and_post_return_the_specified_json() {
    let app = build_test_router().await;
    let get = send(&app, empty(Method::GET, "/api/users/hello?name=John")).await;
    let post = send(
        &app,
        json(Method::POST, "/api/users/hello", r#"{"name":"John"}"#),
    )
    .await;
    for response in [get, post] {
        assert_eq!(response.status, StatusCode::OK);
        assert_eq!(response.content_type(), "application/json");
        assert_eq!(response.text(), r#"{"message":"Hello John"}"#);
    }
}

#[tokio::test]
async fn get_and_post_call_the_same_business_method() {
    let mock = Arc::new(MockUserService::new());
    let app = build_test_router_with_mock(Arc::clone(&mock)).await;
    let get = send(&app, empty(Method::GET, "/api/users/search?name=Long")).await;
    let post = send(
        &app,
        json(Method::POST, "/api/users/search", r#"{"name":"Long"}"#),
    )
    .await;
    assert_eq!(get.json(), json!({"id": 100, "name": "Long"}));
    assert_eq!(post.json(), get.json());
    assert_eq!(mock.calls(), 2);
}

#[tokio::test]
async fn url_reports_the_original_relative_url() {
    let app = build_test_router().await;
    let response = send(&app, empty(Method::GET, "/api/users/url?x=1&y=%20z")).await;
    assert_eq!(response.json(), json!({"url": "/api/users/url?x=1&y=%20z"}));
}

#[tokio::test]
async fn crud_with_path_parameters_and_all_methods() {
    let app = build_test_router().await;
    let created = send(
        &app,
        json(
            Method::POST,
            "/api/users",
            r#"{"name":"Ann","email":"ann@x.test"}"#,
        ),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED);
    let id = created.json()["id"].as_i64().unwrap();

    let fetched = send(&app, empty(Method::GET, &format!("/api/users/{id}"))).await;
    assert_eq!(
        fetched.json(),
        json!({"id": id, "name": "Ann", "email": "ann@x.test"})
    );

    let updated = send(
        &app,
        json(
            Method::PUT,
            &format!("/api/users/{id}"),
            r#"{"name":"Anna","email":"anna@x.test"}"#,
        ),
    )
    .await;
    assert_eq!(updated.json()["name"], "Anna");

    let patched = send(
        &app,
        json(
            Method::PATCH,
            &format!("/api/users/{id}"),
            r#"{"name":"Annie"}"#,
        ),
    )
    .await;
    assert_eq!(
        patched.json(),
        json!({"id": id, "name": "Annie", "email": "anna@x.test"})
    );

    let count = send(&app, empty(Method::GET, "/api/users/count")).await;
    assert_eq!(count.json(), json!({"users": 1}));

    let deleted = send(&app, empty(Method::DELETE, &format!("/api/users/{id}"))).await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    assert!(deleted.body.is_empty());
    let gone = send(&app, empty(Method::DELETE, &format!("/api/users/{id}"))).await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn multiple_path_parameters() {
    let app = build_test_router().await;
    let created = send(
        &app,
        json(
            Method::POST,
            "/api/users",
            r#"{"name":"Binh","email":"b@x.test"}"#,
        ),
    )
    .await;
    let id = created.json()["id"].as_i64().unwrap();
    let en = send(
        &app,
        empty(Method::GET, &format!("/api/users/{id}/greeting/en")),
    )
    .await;
    assert_eq!(en.json(), json!({"message": "Hello Binh"}));
    let vi = send(
        &app,
        empty(Method::GET, &format!("/api/users/{id}/greeting/vi")),
    )
    .await;
    assert_eq!(vi.json(), json!({"message": "Xin chao Binh"}));
}

#[tokio::test]
async fn explicit_input_status_and_media_type_overrides() {
    let app = build_test_router().await;
    let lookup = send(&app, empty(Method::POST, "/api/users/lookup?name=Q")).await;
    assert_eq!(lookup.status, StatusCode::OK);
    assert_eq!(lookup.json(), json!({"id": 100, "name": "Q"}));

    let queued = send(
        &app,
        json(Method::POST, "/api/users/greetings", r#"{"name":"Z"}"#),
    )
    .await;
    assert_eq!(queued.status, StatusCode::ACCEPTED);
    assert_eq!(queued.json(), json!({"message": "Hello Z"}));

    let text = send(&app, empty(Method::GET, "/api/users/greeting.txt?name=T")).await;
    assert_eq!(text.status, StatusCode::OK);
    assert_eq!(text.content_type(), "text/plain; charset=utf-8");
    assert_eq!(text.text(), "Hello T");
}

#[tokio::test]
async fn head_is_served_by_get_without_body() {
    let app = build_test_router().await;
    let response = send(&app, empty(Method::HEAD, "/api/users/hello?name=John")).await;
    assert_eq!(response.status, StatusCode::OK);
    assert!(response.body.is_empty());
}

#[tokio::test]
async fn application_middleware_applies_to_every_response() {
    let app = build_test_router().await;
    for uri in ["/api/users/hello?name=a", "/nope", "/api/users/hello"] {
        let response = send(&app, empty(Method::GET, uri)).await;
        assert_eq!(
            response.headers[header::X_CONTENT_TYPE_OPTIONS],
            "nosniff",
            "{uri}"
        );
    }
}

#[tokio::test]
async fn group_middleware_applies_only_to_its_group() {
    let app = build_test_router().await;
    let open = send(&app, empty(Method::GET, "/api/users/count")).await;
    assert_eq!(open.status, StatusCode::OK);

    let denied = send(&app, empty(Method::GET, "/api/admin/stats")).await;
    assert_eq!(denied.status, StatusCode::UNAUTHORIZED);

    let allowed = Request::builder()
        .uri("/api/admin/stats")
        .header(
            header::AUTHORIZATION,
            format!("Bearer {}", example_app::DEMO_ADMIN_TOKEN),
        )
        .body(Body::empty())
        .unwrap();
    let allowed = send(&app, allowed).await;
    assert_eq!(allowed.status, StatusCode::OK);
    assert_eq!(allowed.json(), json!({"users": 0}));
}

#[controller("/api/users")]
struct ShadowController;

#[routes]
impl ShadowController {
    #[route(path = "/hello", methods = [GET])]
    async fn hello(&self, input: HelloInput) -> HelloOutput {
        HelloOutput {
            message: input.name,
        }
    }
}

#[tokio::test]
async fn duplicate_routes_fail_before_listening() {
    let dir = TempDir::new("dup");
    let mut server = test_server(&dir);
    server.add_controller::<ShadowController>();
    let Err(error) = server.build_router().await else {
        panic!("build fails");
    };
    assert!(
        matches!(&error, BuildError::DuplicateRoute { method, path, .. } if method == "GET" && path == "/api/users/hello"),
        "{error}"
    );
}

#[tokio::test]
async fn request_context_is_available_to_controllers_and_services() {
    let app = build_test_router().await;
    let get = send(&app, empty(Method::GET, "/api/diagnostics/request?trace=1")).await;
    let info = get.json();
    assert_eq!(info["method"], "GET");
    assert_eq!(info["relative_url"], "/api/diagnostics/request?trace=1");
    assert_eq!(info["matched_route"], "/api/diagnostics/request");
    assert_eq!(
        info["audit"],
        format!(
            "{} GET /api/diagnostics/request?trace=1",
            info["request_id"].as_str().unwrap()
        )
    );
    assert_eq!(
        get.headers["x-request-id"].to_str().unwrap(),
        info["request_id"].as_str().unwrap()
    );

    let body = r#"{"payload":"abc"}"#;
    let post = send(&app, json(Method::POST, "/api/diagnostics/request", body)).await;
    assert_eq!(post.json()["body_bytes"], body.len());
    assert_eq!(post.json()["content_type"], "application/json");
}

#[tokio::test]
async fn orders_are_created_and_read_back() {
    let app = build_test_router().await;
    let created = send(
        &app,
        json(
            Method::POST,
            "/api/orders/create",
            r#"{"customer":"c1","items":[{"sku":"A","quantity":2}]}"#,
        ),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED);
    let location = created.json()["location"].as_str().unwrap().to_owned();
    let order = send(&app, empty(Method::GET, &location)).await;
    assert_eq!(order.status, StatusCode::OK);
    assert_eq!(order.json()["customer"], "c1");
    assert_eq!(
        order.json()["request_id"],
        created.headers["x-request-id"].to_str().unwrap()
    );

    let invalid = send(
        &app,
        json(
            Method::POST,
            "/api/orders/create",
            r#"{"customer":"","items":[]}"#,
        ),
    )
    .await;
    assert_eq!(invalid.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        invalid.json()["errors"],
        json!({"customer": ["Customer is required."], "items": ["At least one item is required."]})
    );

    let missing = send(&app, empty(Method::GET, "/api/orders/999")).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn streaming_upload_and_download() {
    let app = build_test_router().await;
    let chunks: Vec<Result<axum::body::Bytes, std::io::Error>> = vec![
        Ok(axum::body::Bytes::from_static(b"hello ")),
        Ok(axum::body::Bytes::from_static(b"streaming ")),
        Ok(axum::body::Bytes::from_static(b"world")),
    ];
    let upload = Request::builder()
        .method(Method::PUT)
        .uri("/api/files/greeting.bin")
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .body(Body::from_stream(futures::stream::iter(chunks)))
        .unwrap();
    let uploaded = send(&app, upload).await;
    assert_eq!(uploaded.status, StatusCode::OK, "{}", uploaded.text());
    assert_eq!(uploaded.json()["bytes"], 21);
    assert!(uploaded.json()["chunks"].as_u64().unwrap() >= 1);

    let downloaded = send(&app, empty(Method::GET, "/api/files/greeting.bin")).await;
    assert_eq!(downloaded.content_type(), "application/octet-stream");
    assert_eq!(&downloaded.body[..], b"hello streaming world");

    let list = send(&app, empty(Method::GET, "/api/files")).await;
    assert_eq!(list.json(), json!({"files": ["greeting.bin"]}));

    let traversal = send(&app, empty(Method::GET, "/api/files/..")).await;
    assert!(traversal.status.is_client_error() || traversal.status.is_server_error());
}

#[tokio::test]
async fn accessor_is_the_same_instance_for_every_consumer() {
    let app = build_test_router().await;
    let accessor = app.app.graph().get::<RequestContextAccessor>().unwrap();
    let again = app.app.graph().get::<RequestContextAccessor>().unwrap();
    assert!(Arc::ptr_eq(&accessor, &again));
    assert!(accessor.current().is_err());
}
