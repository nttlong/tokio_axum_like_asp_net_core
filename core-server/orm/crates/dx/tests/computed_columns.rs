use dx::sql_types::Text;
use dx::{Db, Dialect, DxModel, DxRepo, Records, Tenancy, TenantContext, Tenants, Value};

#[derive(Debug, Clone, PartialEq, DxModel)]
#[dx(table = "people")]
#[dx(computed(full_name = concat(first, " ", last_name)))]
#[dx(computed(display = concat(last_name, ", ", first, " (", nick, ")")))]
struct Person {
    #[dx(primary_key, generated)]
    id: i64,
    #[dx(tenant_key, length = 50)]
    tenant: String,
    #[dx(length = 50)]
    first: String,
    #[dx(length = 50)]
    last_name: String,
    #[dx(length = 50)]
    nick: Option<String>,
    age: i64,
}

#[derive(DxRepo)]
struct PeopleRepo {
    person: Records<Person>,
}

fn person(first: &str, last: &str, nick: Option<&str>, age: i64) -> Person {
    Person {
        id: 0,
        tenant: String::new(),
        first: first.into(),
        last_name: last.into(),
        nick: nick.map(Into::into),
        age,
    }
}

async fn seed(repo: &PeopleRepo) {
    for p in [
        person("Jonny", "Walker", Some("JW"), 40),
        person("Anna", "Jonnyson", None, 30),
        person("Bob", "Smith", None, 25),
        person("O'Neil", "Shaq", None, 50),
    ] {
        repo.person.insert(&p).await.unwrap();
    }
}

async fn business(repo: &PeopleRepo) {
    let names = repo
        .person
        .filter(|p| p.full_name.contains("jonny"))
        .order_by(|p| p.full_name.asc())
        .select(|p| p.full_name)
        .await
        .unwrap();
    assert_eq!(names, vec!["Anna Jonnyson", "Jonny Walker"]);

    let exact = repo
        .person
        .first(|p| p.full_name.eq("Bob Smith"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(exact.age, 25);

    let quoted = repo
        .person
        .filter(|p| p.full_name.starts_with("o'neil"))
        .count()
        .await
        .unwrap();
    assert_eq!(quoted, 1);

    let rows = repo
        .person
        .filter(|p| p.age.gte(30).and(p.full_name.contains("walker").not()))
        .order_by(|p| p.age.desc())
        .select(|p| (p.id, p.full_name, p.age))
        .await
        .unwrap();
    let shown: Vec<_> = rows.iter().map(|(_, n, a)| (n.as_str(), *a)).collect();
    assert_eq!(shown, vec![("O'Neil Shaq", 50), ("Anna Jonnyson", 30)]);

    let display = repo
        .person
        .filter(|p| p.first.is_in(["Jonny", "Bob"]))
        .order_by(|p| p.first.asc())
        .select(|p| p.display)
        .await
        .unwrap();
    assert_eq!(display, vec!["Smith, Bob ()", "Walker, Jonny (JW)"]);

    let suffix = String::from(" !");
    let inline = repo
        .person
        .filter(|p| p.first.concat(" ").concat(p.last_name).ilike("%jonny%"))
        .order_by(|p| p.last_name.concat(p.first).asc())
        .select(|p| (p.first.concat(" ").concat(p.last_name).concat(&suffix), p.age))
        .await
        .unwrap();
    assert_eq!(
        inline,
        vec![("Anna Jonnyson !".to_string(), 30), ("Jonny Walker !".to_string(), 40)]
    );

    let mixed = repo
        .person
        .filter(|p| p.full_name.concat(" #").concat(p.nick).eq("Jonny Walker #JW"))
        .count()
        .await
        .unwrap();
    assert_eq!(mixed, 1);

    let labels = repo
        .person
        .filter(|p| p.first.concat(" - ").concat(p.age.cast::<Text>()).eq("Bob - 25"))
        .select(|p| p.first.concat(" #").concat(p.age.to_text()))
        .await
        .unwrap();
    assert_eq!(labels, vec!["Bob #25"]);

    let by_age = repo
        .person
        .filter(|p| p.age.to_text().starts_with("4"))
        .select(|p| p.age.to_text())
        .await
        .unwrap();
    assert_eq!(by_age, vec!["40"]);
}

#[test]
fn concat_renders_for_every_dialect() {
    let query = Person::query().filter(Person::COL.full_name.contains("jonny"));
    let tenant = TenantContext::Field(Value::Text("t".into()));
    let render = |d| query.build_project(&Person::COL.full_name, d, &tenant).unwrap().sql().to_string();

    let pg = render(Dialect::Postgres);
    assert!(pg.contains(r#"(COALESCE("first", '') || ' ' || COALESCE("last_name", '')) AS "c0""#), "{pg}");
    assert!(pg.contains(r#"LOWER((COALESCE("first", '') || ' ' || COALESCE("last_name", ''))) LIKE $2"#), "{pg}");

    let ms = render(Dialect::Mssql);
    assert!(ms.contains("CONCAT([first], N' ', [last_name]) AS [c0]"), "{ms}");
    assert!(ms.contains("LOWER(CONCAT([first], N' ', [last_name])) LIKE @P2"), "{ms}");

    let cast = Person::query().filter(Person::COL.age.cast::<Text>().eq("40"));
    let pg_cast = cast.build_select(Dialect::Postgres, &tenant).unwrap().sql().to_string();
    assert!(pg_cast.contains(r#"(COALESCE(CAST("age" AS TEXT), '')) = $2"#), "{pg_cast}");
    let ms_cast = cast.build_select(Dialect::Mssql, &tenant).unwrap().sql().to_string();
    assert!(ms_cast.contains("CONCAT(CAST([age] AS NVARCHAR(4000)), N'') = @P2"), "{ms_cast}");

    let lite = render(Dialect::Sqlite);
    assert!(lite.contains(r#"(COALESCE("first", '') || ' ' || COALESCE("last_name", ''))"#), "{lite}");
}

#[tokio::test]
async fn computed_columns_on_sqlite() {
    let db = Db::connect("sqlite::memory:").await.unwrap();
    let tenants = Tenants::new(db, Tenancy::Field).unwrap();
    let repo = tenants.repo::<PeopleRepo>("acme").await.unwrap();
    seed(&repo).await;
    business(&repo).await;

    let other = tenants.repo::<PeopleRepo>("globex").await.unwrap();
    let none = other
        .person
        .filter(|p| p.full_name.contains("jonny"))
        .select(|p| p.full_name)
        .await
        .unwrap();
    assert!(none.is_empty());
}

#[tokio::test]
async fn computed_columns_on_postgres() {
    let Ok(url) = std::env::var("DX_REPO_PG_URL") else {
        return;
    };
    for tenancy in [Tenancy::Field, Tenancy::Schema] {
        let db = Db::connect(&url).await.unwrap();
        let tenants = Tenants::new(db, tenancy).unwrap();
        let tenant = format!("cc_{}_{:?}", std::process::id(), tenancy).to_lowercase();
        let repo = tenants.repo::<PeopleRepo>(&tenant).await.unwrap();
        seed(&repo).await;
        business(&repo).await;
    }
}
