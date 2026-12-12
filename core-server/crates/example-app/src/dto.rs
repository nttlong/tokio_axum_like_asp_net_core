use unvs::web::dto;

#[dto(input)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelloInput {
    pub name: String,
}

#[dto(output)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelloOutput {
    pub message: String,
}

#[dto(output)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UrlOutput {
    pub url: String,
}

#[dto(input)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchUserInput {
    pub name: String,
}

#[dto(output)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchUserOutput {
    pub id: i64,
    pub name: String,
}

#[dto(output)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct User {
    pub id: i64,
    pub name: String,
    pub email: String,
}

#[dto(input)]
#[derive(Debug, Clone)]
pub struct CreateUserInput {
    pub name: String,
    pub email: String,
}

#[dto(input)]
#[derive(Debug, Clone)]
pub struct UpdateUserInput {
    pub name: String,
    pub email: String,
}

#[dto(input)]
#[derive(Debug, Clone, Default)]
pub struct PatchUserInput {
    pub name: Option<String>,
    pub email: Option<String>,
}

#[dto(output)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdminStats {
    pub users: usize,
}

#[dto(output)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestInfo {
    pub request_id: String,
    pub method: String,
    pub relative_url: String,
    pub matched_route: Option<String>,
    pub content_type: Option<String>,
    pub body_bytes: usize,
    pub client_ip: Option<String>,
    pub audit: String,
}

#[dto]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateOrderInput {
    pub customer: String,
    pub items: Vec<OrderItem>,
}

#[dto]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrderItem {
    pub sku: String,
    pub quantity: u32,
}

#[dto]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Order {
    pub id: u64,
    pub customer: String,
    pub items: Vec<OrderItem>,
    pub request_id: Option<String>,
}

#[dto(output)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateOrderOutput {
    pub id: u64,
    pub location: String,
}

#[dto(output)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadOutput {
    pub name: String,
    pub bytes: usize,
    pub chunks: usize,
}

#[dto(output)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileList {
    pub files: Vec<String>,
}

#[dto(input)]
#[derive(Debug, Clone, Default)]
pub struct DocumentMetadata {
    pub title: String,
    #[serde(default)]
    pub tags: Vec<String>,
}

#[dto(output)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentOutput {
    pub name: String,
    pub title: String,
    pub size: u64,
    pub content_type: String,
    pub tenant: Option<String>,
    pub uploaded_by: String,
}
