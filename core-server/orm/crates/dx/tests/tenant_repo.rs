use dx::{Db, DxModel, DxRepo, Error, Records, Tenancy, Tenants};
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, DxModel)]
#[dx(table = "repo_users")]
struct User {
    #[dx(primary_key, generated)]
    id: i64,
    #[dx(tenant_key, length = 50)]
    tenant: String,
    #[dx(length = 50)]
    name: String,
    age: i64,
}

#[derive(Debug, Clone, PartialEq, DxModel)]
#[dx(table = "repo_departments")]
struct Department {
    #[dx(primary_key, generated)]
    id: i64,
    #[dx(length = 50)]
    title: String,
}

#[derive(DxRepo)]
struct MyRepo {
    user: Records<User>,
    department: Records<Department>,
}

fn user(name: &str, age: i64) -> User {
    User {
        id: 0,
        tenant: String::new(),
        name: name.to_owned(),
        age,
    }
}

async fn business(repo: &MyRepo, prefix: &str) -> dx::Result<()> {
    repo.user.insert(&user(&format!("{prefix}-a"), 20)).await?;
    repo.user.insert(&user(&format!("{prefix}-b"), 30)).await?;
    repo.department
        .insert(&Department {
            id: 0,
            title: "sales".into(),
        })
        .await?;

    let found = repo
        .user
        .first(|u| u.name.eq(format!("{prefix}-a")))
        .await?
        .expect("user");
    assert_eq!(found.age, 20);

    let older = repo
        .user
        .filter(|u| u.age.gt(25))
        .order_by(|u| u.name.asc())
        .to_list()
        .await?;
    assert_eq!(older.len(), 1);

    let changed = repo
        .user
        .update(|u| u.name.eq(format!("{prefix}-b")), |u| vec![u.age.set(31)])
        .await?;
    assert_eq!(changed, 1);
    assert_eq!(repo.user.count().await?, 2);
    Ok(())
}

#[tokio::test]
async fn shared_database_isolates_tenants_by_field() {
    let db = Db::connect("sqlite::memory:").await.unwrap();
    let tenants = Tenants::new(db, Tenancy::Field).unwrap();

    let acme = tenants.repo::<MyRepo>("acme").await.unwrap();
    let globex = tenants.repo::<MyRepo>("globex").await.unwrap();
    business(&acme, "acme").await.unwrap();
    business(&globex, "globex").await.unwrap();

    let rows = acme.user.to_list().await.unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|u| u.tenant == "acme"));
    assert!(acme.user.first(|u| u.name.eq("globex-a")).await.unwrap().is_none());
}

#[tokio::test]
async fn one_instance_per_tenant() {
    let db = Db::connect("sqlite::memory:").await.unwrap();
    let tenants = Arc::new(Tenants::new(db, Tenancy::Field).unwrap());

    let handles: Vec<_> = (0..16)
        .map(|_| {
            let tenants = tenants.clone();
            tokio::spawn(async move { tenants.repo::<MyRepo>("acme").await.unwrap() })
        })
        .collect();
    let mut repos = Vec::new();
    for handle in handles {
        repos.push(handle.await.unwrap());
    }
    assert!(repos.iter().all(|r| Arc::ptr_eq(r, &repos[0])));

    let other = tenants.repo::<MyRepo>("globex").await.unwrap();
    assert!(!Arc::ptr_eq(&other, &repos[0]));

    tenants.forget("acme");
    let fresh = tenants.repo::<MyRepo>("acme").await.unwrap();
    assert!(!Arc::ptr_eq(&fresh, &repos[0]));
}

#[tokio::test]
async fn single_tenant_mode_runs_same_code() {
    let db = Db::connect("sqlite::memory:").await.unwrap();
    let tenants = Tenants::new(db, Tenancy::None).unwrap();
    let repo = tenants.repo::<MyRepo>("").await.unwrap();
    business(&repo, "x").await.unwrap();
    assert!(Arc::ptr_eq(&repo, &tenants.repo::<MyRepo>("other").await.unwrap()));
}

#[tokio::test]
async fn silo_is_not_implemented() {
    let db = Db::connect("sqlite::memory:").await.unwrap();
    let err = Tenants::new(db, "silo".parse().unwrap()).err().unwrap();
    assert!(matches!(err, Error::Unsupported(m) if m.contains("not implemented")));
}

#[tokio::test]
async fn bridge_mode_on_postgres() {
    let Ok(url) = std::env::var("DX_REPO_PG_URL") else {
        return;
    };
    let db = Db::connect(&url).await.unwrap();
    let tenants = Tenants::new(db, Tenancy::Schema).unwrap();
    let suffix = std::process::id();
    let a = format!("t_a_{suffix}");
    let b = format!("t_b_{suffix}");
    let ra = tenants.repo::<MyRepo>(&a).await.unwrap();
    let rb = tenants.repo::<MyRepo>(&b).await.unwrap();
    business(&ra, "a").await.unwrap();
    business(&rb, "b").await.unwrap();
    assert!(ra.user.first(|u| u.name.eq("b-a")).await.unwrap().is_none());
    assert!(Arc::ptr_eq(&ra, &tenants.repo::<MyRepo>(&a).await.unwrap()));
}

#[tokio::test]
async fn shared_mode_on_postgres() {
    let Ok(url) = std::env::var("DX_REPO_PG_URL") else {
        return;
    };
    let db = Db::connect(&url).await.unwrap();
    let tenants = Tenants::new(db, Tenancy::Field).unwrap();
    let suffix = std::process::id();
    let a = format!("t_a_{suffix}");
    let b = format!("t_b_{suffix}");
    let ra = tenants.repo::<MyRepo>(&a).await.unwrap();
    let rb = tenants.repo::<MyRepo>(&b).await.unwrap();
    business(&ra, &a).await.unwrap();
    business(&rb, &b).await.unwrap();
    assert!(ra.user.first(|u| u.name.eq(format!("{b}-a"))).await.unwrap().is_none());
    assert!(ra.user.to_list().await.unwrap().iter().all(|u| u.tenant == a));
    assert!(Arc::ptr_eq(&ra, &tenants.repo::<MyRepo>(&a).await.unwrap()));
}
