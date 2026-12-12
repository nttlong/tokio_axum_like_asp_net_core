use dx::{DxModel,dx_query};
#[derive(DxModel)]#[dx(table="users")]
struct User {#[dx(primary_key)]id:i64}
dx_query!(QUERY,[User],"SELECT u.secret AS secret FROM users AS u");
fn main(){}
