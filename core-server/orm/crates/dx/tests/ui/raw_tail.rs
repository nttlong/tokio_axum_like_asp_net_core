use dx::{DxModel,dx_query};
#[derive(DxModel)]#[dx(table="users")]
struct User {#[dx(primary_key)]id:i64}
dx_query!(QUERY,[User],"SELECT u.id FROM users AS u; DROP TABLE users");
fn main(){}
