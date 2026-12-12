//! In-memory HTTP tests through the real router pipeline with `Router::oneshot`: no listener,
//! no network, no database (AC04, AC05, AC07).

mod common;

use axum::body::{Body, to_bytes};
use axum::http::{Method, Request, StatusCode, header};
use common::{MockUserService, build_test_router, build_test_router_with_mock, empty, json, send};
use framework_core::prelude::*;
use serde_json::json;
use tower::ServiceExt;

// ---------- AC07: the specification's tests ----------

#[tokio::test]
async fn test_search_post() {
    let app = build_test_router();
    let request = Request::builder()
        .method("POST")
        .uri("/api/users/search")
        .header("content-type", "application/json")
        .body(Body::from(r#"{"name":"Long"}"#))
        .unwrap();
    let response = app.oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-type"], "application/json");
    let body = to_bytes(response.into_body(), 65536).await.unwrap();
    let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json, serde_json::json!({"id":100,"name":"Long"}));
}

#[tokio::test]
async fn test_search_get() {
    let app = build_test_router();
    let request = Request::builder()
        .method("GET")
        .uri("/api/users/search?name=Long")
        .body(Body::empty())
        .unwrap();
    let response = app.oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-type"], "application/json");
    let body = to_bytes(response.into_body(), 65536).await.unwrap();
    let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json, serde_json::json!({"id":100,"name":"Long"}));
}

// ---------- AC04: GET and POST invoke the same business function ----------

#[tokio::test]
async fn get_and_post_call_the_same_handler() {
    let mock = Arc::new(MockUserService::new());
    let app = build_test_router_with_mock(mock.clone());

    let get = send(&app, empty(Method::GET, "/api/v2/users/search?name=Long")).await;
    let post = send(
        &app,
        json(Method::POST, "/api/v2/users/search", r#"{"name":"Long"}"#),
    )
    .await;
    for response in [&get, &post] {
        assert_eq!(response.status, StatusCode::OK);
        assert_eq!(response.content_type(), "application/json");
        assert_eq!(response.json(), json!({"id": 100, "name": "Long"}));
    }
    assert_eq!(
        mock.calls(),
        2,
        "both adapters invoked search_mockable with the injected mock"
    );
}

// ---------- AC05: prefixes, path parameters, remaining methods ----------

#[tokio::test]
async fn one_handler_path_under_two_prefixes() {
    let app = build_test_router();
    for uri in ["/api/users/search?name=A", "/api/v2/users/search?name=A"] {
        let response = send(&app, empty(Method::GET, uri)).await;
        assert_eq!(response.status, StatusCode::OK, "{uri}");
    }
    let unprefixed = send(&app, empty(Method::GET, "/search?name=A")).await;
    assert_eq!(unprefixed.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn crud_with_path_parameters_and_all_methods() {
    let app = build_test_router();

    // POST on the group root ("/" handler path → /api/users): 201 + JSON.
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
    assert_eq!(created.content_type(), "application/json");
    let id = created.json()["id"].as_i64().unwrap();
    assert_eq!(
        created.json(),
        json!({"id": id, "name": "Ann", "email": "ann@x.test"})
    );

    // GET /{id}
    let fetched = send(&app, empty(Method::GET, &format!("/api/users/{id}"))).await;
    assert_eq!(fetched.status, StatusCode::OK);
    assert_eq!(fetched.json()["name"], "Ann");

    // PUT /{id}: full replacement from a JSON body.
    let put = send(
        &app,
        json(
            Method::PUT,
            &format!("/api/users/{id}"),
            r#"{"name":"Anna","email":"anna@x.test"}"#,
        ),
    )
    .await;
    assert_eq!(put.status, StatusCode::OK);
    assert_eq!(
        put.json(),
        json!({"id": id, "name": "Anna", "email": "anna@x.test"})
    );

    // PATCH /{id}: partial update.
    let patch = send(
        &app,
        json(
            Method::PATCH,
            &format!("/api/users/{id}"),
            r#"{"name":"Annie"}"#,
        ),
    )
    .await;
    assert_eq!(patch.status, StatusCode::OK);
    assert_eq!(
        patch.json(),
        json!({"id": id, "name": "Annie", "email": "anna@x.test"})
    );

    // DELETE /{id}: 204 without body or content type.
    let deleted = send(&app, empty(Method::DELETE, &format!("/api/users/{id}"))).await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    assert!(deleted.body.is_empty());
    assert!(deleted.headers.get(header::CONTENT_TYPE).is_none());

    let gone = send(&app, empty(Method::GET, &format!("/api/users/{id}"))).await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);
}

#[derive(serde::Deserialize)]
struct Filter {
    tag: String,
}

#[derive(serde::Serialize)]
struct Membership {
    org: String,
    id: u32,
    tag: Option<String>,
}

/// Path parameters are bound by name, in any argument order.
#[route(path = "/orgs/{org}/members/{id}", methods = [GET, DELETE, PUT])]
async fn membership(id: u32, filter: Filter, org: String) -> Membership {
    Membership {
        org,
        id,
        tag: Some(filter.tag),
    }
}

/// `input = query` overrides the JSON default for POST.
#[route(path = "/orgs/{org}/ping", methods = [POST], input = query)]
async fn ping(org: String, filter: Filter) -> Membership {
    Membership {
        org,
        id: 0,
        tag: Some(filter.tag),
    }
}

fn org_router() -> axum::Router {
    let mut group = Route::new("/v1");
    group
        .add_handler(membership_route())
        .add_handler(ping_route());
    let mut server = Server::new("127.0.0.1", 0);
    server.add_route(group);
    server.build_router().unwrap()
}

#[tokio::test]
async fn multiple_path_parameters_and_default_input_sources() {
    let app = org_router();

    // GET and DELETE read the DTO from the query string.
    for method in [Method::GET, Method::DELETE] {
        let response = send(
            &app,
            empty(method.clone(), "/v1/orgs/acme/members/42?tag=x"),
        )
        .await;
        assert_eq!(response.status, StatusCode::OK, "{method}");
        assert_eq!(
            response.json(),
            json!({"org": "acme", "id": 42, "tag": "x"})
        );
    }
    // PUT reads it from the JSON body.
    let put = send(
        &app,
        json(Method::PUT, "/v1/orgs/acme/members/7", r#"{"tag":"y"}"#),
    )
    .await;
    assert_eq!(put.json(), json!({"org": "acme", "id": 7, "tag": "y"}));

    let pinged = send(&app, empty(Method::POST, "/v1/orgs/acme/ping?tag=z")).await;
    assert_eq!(pinged.json(), json!({"org": "acme", "id": 0, "tag": "z"}));

    // A bad value in a multi-parameter path names the parameter, not its Rust type.
    let bad = send(&app, empty(Method::GET, "/v1/orgs/acme/members/x?tag=t")).await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        bad.json()["detail"],
        "Path parameter `id` has an invalid value."
    );
}

#[tokio::test]
async fn head_is_served_by_get_without_body() {
    let app = build_test_router();
    let response = send(&app, empty(Method::HEAD, "/api/users/search?name=Long")).await;
    assert_eq!(response.status, StatusCode::OK);
    assert!(response.body.is_empty());
}

// ---------- middleware ----------

#[tokio::test]
async fn application_middleware_applies_to_every_response() {
    let app = build_test_router();
    for request in [
        empty(Method::GET, "/api/users/search?name=A"),
        empty(Method::GET, "/missing"),
    ] {
        let response = send(&app, request).await;
        assert_eq!(response.headers["x-content-type-options"], "nosniff");
    }
}

#[tokio::test]
async fn route_group_middleware_applies_only_to_its_group() {
    let app = build_test_router();
    let public = send(&app, empty(Method::GET, "/api/users/search?name=A")).await;
    assert_eq!(
        public.status,
        StatusCode::OK,
        "no auth outside the admin group"
    );

    let admin = Request::builder()
        .uri("/api/admin/stats")
        .header(
            header::AUTHORIZATION,
            format!("Bearer {}", example_app::DEMO_ADMIN_TOKEN),
        )
        .body(Body::empty())
        .unwrap();
    let admin = send(&app, admin).await;
    assert_eq!(admin.status, StatusCode::OK);
    assert_eq!(admin.json(), json!({"users": 0}));
}

#[tokio::test]
async fn duplicate_registration_is_a_build_error() {
    let mut server = example_app::build_server("127.0.0.1", 0, example_app::production_injector());
    let mut again = Route::new("/api/users");
    again.add_handler(example_app::handlers::search_route());
    server.add_route(again);
    let error = server.build_router().unwrap_err();
    assert!(
        error
            .to_string()
            .contains("duplicate route GET /api/users/search"),
        "unexpected error: {error}"
    );
}
