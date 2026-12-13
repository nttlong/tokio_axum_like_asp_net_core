use dx::{Db, DbOptions, DxModel, Error, Provider};

#[derive(Debug, Clone, PartialEq, DxModel)]
#[dx(table = "facade_items")]
struct Item {
    #[dx(primary_key, generated)]
    id: i64,
    #[dx(length = 50, unique)]
    code: String,
    qty: i64,
}

fn item(code: &str, qty: i64) -> Item {
    Item {
        id: 0,
        code: code.to_owned(),
        qty,
    }
}

#[tokio::test]
async fn one_api_covers_crud_and_transactions() {
    let db = Db::connect("sqlite::memory:").await.unwrap();
    assert_eq!(db.provider(), Provider::Sqlite);
    db.sync::<Item>().await.unwrap();

    let a = db.insert(&item("a", 1)).await.unwrap();
    db.insert(&item("b", 2)).await.unwrap();
    assert!(a > 0);

    let found = db
        .first(Item::query().r#where(Item::COL.code.eq("a")))
        .await
        .unwrap()
        .unwrap();
    assert_eq!((found.id, found.qty), (a, 1));
    assert_eq!(db.count(Item::query()).await.unwrap(), 2);

    let changed = db
        .update(Item::update().set(Item::COL.qty.set(10)).r#where(Item::COL.code.eq("b")))
        .await
        .unwrap();
    assert_eq!(changed, 1);
    let all = db.select(Item::query()).await.unwrap();
    assert_eq!(all.iter().map(|i| i.qty).sum::<i64>(), 11);

    let failed = db
        .transaction(|tx| {
            tx.insert(&item("c", 3))?;
            tx.insert(&item("a", 4))?;
            Ok(())
        })
        .await;
    assert!(failed.is_err());
    assert_eq!(db.count(Item::query()).await.unwrap(), 2);

    db.transaction(|tx| {
        tx.insert(&item("d", 5))?;
        tx.delete(&Item::query().r#where(Item::COL.code.eq("a")))
    })
    .await
    .unwrap();
    let codes: Vec<String> = db.select(Item::query()).await.unwrap().into_iter().map(|i| i.code).collect();
    assert_eq!(codes.len(), 2);
    assert!(codes.contains(&"d".to_owned()) && !codes.contains(&"a".to_owned()));
}

#[tokio::test]
async fn options_build_urls_and_reject_unknown_providers() {
    let pg = DbOptions {
        provider: Some("postgres".into()),
        server: Some("127.0.0.1".into()),
        username: Some("app".into()),
        password: Some("p@ss:1".into()),
        database: Some("main".into()),
        ..DbOptions::default()
    };
    assert_eq!(pg.url().unwrap(), "postgres://app:p%40ss%3A1@127.0.0.1:5432/main");

    let lite = DbOptions {
        provider: Some("sqlite".into()),
        ..DbOptions::default()
    };
    assert_eq!(lite.url().unwrap(), "sqlite::memory:");

    assert!(matches!(
        Db::connect("mongodb://x").await,
        Err(Error::Unsupported(_))
    ));
}
