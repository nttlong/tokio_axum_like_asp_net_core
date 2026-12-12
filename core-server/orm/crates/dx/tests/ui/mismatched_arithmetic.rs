use dx::{DxModel,dx_query};
#[derive(DxModel)]#[dx(table="users")]
struct User {#[dx(primary_key)]id:i64,name:String}
dx_query!(QUERY,[User],"SELECT u.id + u.name AS invalid FROM users AS u");
fn main(){}
