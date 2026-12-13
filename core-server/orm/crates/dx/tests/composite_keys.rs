use dx::{Dialect, DxModel, IndexDef, Model, Record, TenantContext};

#[derive(Debug, Clone, DxModel)]
#[dx(table = "dxk_members")]
#[dx(unique(columns(team_id, member_code)))]
#[dx(unique(name = "ux_dxk_members_alias", columns(team_id, alias)))]
#[dx(index(columns(team_id, joined_order)))]
#[dx(index(name = "ix_dxk_members_named", columns(display_name, team_id)))]
struct Member {
    #[dx(primary_key)]
    team_id: i64,
    #[dx(primary_key)]
    user_id: i64,
    #[dx(length = 50)]
    member_code: String,
    #[dx(length = 100)]
    display_name: String,
    joined_order: i64,
    #[dx(length = 50)]
    alias: Option<String>,
}

#[derive(Debug, Clone, DxModel)]
#[dx(table = "dxk_evolve")]
struct EvolveV1 {
    #[dx(primary_key)]
    id: i64,
    a: i64,
    b: i64,
}

#[derive(Debug, Clone, DxModel)]
#[dx(table = "dxk_evolve")]
#[dx(unique(columns(a, b)))]
struct EvolveV2 {
    #[dx(primary_key)]
    id: i64,
    a: i64,
    b: i64,
}

#[derive(Debug, Clone, DxModel)]
#[dx(table = "dxk_evolve")]
#[dx(index(name = "ux_dxk_evolve_a_b", columns(b, a)))]
struct EvolveConflict {
    #[dx(primary_key)]
    id: i64,
    a: i64,
    b: i64,
}

fn member(team: i64, user: i64, code: &str, alias: Option<&str>) -> Member {
    Member {
        team_id: team,
        user_id: user,
        member_code: code.into(),
        display_name: format!("user {user}"),
        joined_order: user,
        alias: alias.map(str::to_owned),
    }
}

fn evolve(id: i64, a: i64, b: i64) -> EvolveV1 {
    EvolveV1 { id, a, b }
}

trait Harness {
    fn dialect(&self) -> Dialect;
    fn sync_model<M: Model>(&mut self) -> dx::Result<Vec<String>>;
    fn put<M: Record>(&mut self, item: &M) -> dx::Result<()>;
    fn batch(&mut self, sql: &str);
    fn drop_table(&mut self, table: &str) {
        let sql = match self.dialect() {
            Dialect::Mssql => format!("IF OBJECT_ID(N'{table}') IS NOT NULL DROP TABLE [{table}]"),
            _ => format!("DROP TABLE IF EXISTS \"{table}\""),
        };
        self.batch(&sql);
    }
}

impl Harness for dx::sqlite::Database {
    fn dialect(&self) -> Dialect {
        Dialect::Sqlite
    }
    fn sync_model<M: Model>(&mut self) -> dx::Result<Vec<String>> {
        Ok(self.sync::<M>(dx::sqlite::SyncMode::Additive)?.statements)
    }
    fn put<M: Record>(&mut self, item: &M) -> dx::Result<()> {
        self.insert(item, &TenantContext::Global).map(|_| ())
    }
    fn batch(&mut self, sql: &str) {
        self.setup_batch(sql).unwrap();
    }
}

#[test]
fn macro_emits_composite_index_metadata() {
    assert_eq!(Member::META.primary_key(), vec!["team_id", "user_id"]);
    assert_eq!(
        Member::META.indexes,
        &[
            IndexDef {
                name: "ux_dxk_members_team_id_member_code",
                columns: &["team_id", "member_code"],
                unique: true,
            },
            IndexDef {
                name: "ux_dxk_members_alias",
                columns: &["team_id", "alias"],
                unique: true,
            },
            IndexDef {
                name: "ix_dxk_members_team_id_joined_order",
                columns: &["team_id", "joined_order"],
                unique: false,
            },
            IndexDef {
                name: "ix_dxk_members_named",
                columns: &["display_name", "team_id"],
                unique: false,
            },
        ]
    );
}

#[test]
fn mssql_unique_index_on_nullable_column_is_filtered() {
    let statements =
        dx::schema::plan_indexes(&Member::META, Dialect::Mssql, &TenantContext::Global, &[])
            .unwrap();
    assert_eq!(statements.len(), 4);
    assert_eq!(
        statements[1],
        "CREATE UNIQUE INDEX [ux_dxk_members_alias] ON [dxk_members] ([team_id], [alias]) WHERE [alias] IS NOT NULL"
    );
    assert!(!statements[0].contains("WHERE"));
    let pg = dx::schema::plan_indexes(&Member::META, Dialect::Postgres, &TenantContext::Global, &[])
        .unwrap();
    assert_eq!(
        pg[0],
        "CREATE UNIQUE INDEX \"ux_dxk_members_team_id_member_code\" ON \"dxk_members\" (\"team_id\", \"member_code\")"
    );
}

fn scenario(db: &mut impl Harness) {
    db.drop_table("dxk_members");
    db.drop_table("dxk_evolve");

    let created = db.sync_model::<Member>().unwrap();
    let index_statements = created
        .iter()
        .filter(|s| s.starts_with("CREATE UNIQUE INDEX") || s.starts_with("CREATE INDEX"))
        .count();
    assert_eq!(index_statements, 4, "{created:#?}");
    assert!(
        db.sync_model::<Member>().unwrap().is_empty(),
        "second sync must be a no-op"
    );

    db.put(&member(1, 1, "A", None)).unwrap();
    db.put(&member(1, 2, "B", None)).unwrap();

    let pk = db.put(&member(1, 1, "C", None)).unwrap_err();
    assert!(pk.is_duplicate(), "composite primary key: {pk:?}");

    let uk = db.put(&member(1, 3, "A", None)).unwrap_err();
    assert!(uk.is_duplicate(), "composite unique: {uk:?}");

    db.put(&member(2, 3, "A", None)).unwrap();

    db.put(&member(1, 4, "D", Some("x"))).unwrap();
    let alias = db.put(&member(1, 5, "E", Some("x"))).unwrap_err();
    assert!(alias.is_duplicate(), "unique with nullable column: {alias:?}");
    db.put(&member(2, 5, "E", Some("x"))).unwrap();

    db.sync_model::<EvolveV1>().unwrap();
    db.put(&evolve(1, 1, 1)).unwrap();
    db.put(&evolve(2, 1, 2)).unwrap();
    let added = db.sync_model::<EvolveV2>().unwrap();
    assert_eq!(added.len(), 1, "{added:#?}");
    assert!(added[0].starts_with("CREATE UNIQUE INDEX"), "{added:#?}");
    assert!(db.sync_model::<EvolveV2>().unwrap().is_empty());
    let late = db.put(&evolve(3, 1, 1)).unwrap_err();
    assert!(late.is_duplicate(), "unique added to an existing table: {late:?}");

    let conflict = db.sync_model::<EvolveConflict>().unwrap_err();
    assert!(
        conflict.to_string().contains("different definition"),
        "{conflict}"
    );

    db.drop_table("dxk_members");
    db.drop_table("dxk_evolve");
}

#[test]
fn sqlite_composite_keys_and_indexes() {
    let mut db = dx::sqlite::Database::memory().unwrap();
    scenario(&mut db);
}

#[test]
fn sqlite_unique_on_existing_duplicates_fails_sync() {
    let mut db = dx::sqlite::Database::memory().unwrap();
    db.sync_model::<EvolveV1>().unwrap();
    db.put(&evolve(1, 7, 7)).unwrap();
    db.put(&evolve(2, 7, 7)).unwrap();
    assert!(db.sync_model::<EvolveV2>().is_err());
    assert!(
        db.sync_model::<EvolveV1>().unwrap().is_empty(),
        "failed sync must roll back"
    );
}

#[cfg(feature = "servers")]
mod servers {
    use super::*;
    use dx::servers::{Mssql, MssqlAuth, MssqlConfig, Postgres};

    fn urls() -> (url::Url, url::Url) {
        let path =
            std::env::var("DX_TEST_CONFIG").unwrap_or_else(|_| "D:/bk/gx/dbtest.txt".into());
        let text = std::fs::read_to_string(path)
            .expect("DX_TEST_CONFIG must point to the local DB test file");
        let find = |prefix: &str| {
            text.lines()
                .find(|l| l.trim().starts_with(prefix))
                .and_then(|l| url::Url::parse(l.trim()).ok())
                .expect("database URL missing; details redacted")
        };
        (find("sqlserver://"), find("postgresql://"))
    }

    fn decode(text: &str) -> String {
        let bytes = text.as_bytes();
        let mut out = Vec::with_capacity(bytes.len());
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'%'
                && let Some(hex) = text.get(i + 1..i + 3)
                && let Ok(byte) = u8::from_str_radix(hex, 16)
            {
                out.push(byte);
                i += 3;
                continue;
            }
            out.push(bytes[i]);
            i += 1;
        }
        String::from_utf8(out).expect("credentials must be UTF-8")
    }

    impl Harness for Postgres {
        fn dialect(&self) -> Dialect {
            Dialect::Postgres
        }
        fn sync_model<M: Model>(&mut self) -> dx::Result<Vec<String>> {
            Ok(self.sync::<M>()?.statements)
        }
        fn put<M: Record>(&mut self, item: &M) -> dx::Result<()> {
            self.insert(item, &TenantContext::Global).map(|_| ())
        }
        fn batch(&mut self, sql: &str) {
            self.setup_batch(sql).unwrap();
        }
    }

    impl Harness for Mssql {
        fn dialect(&self) -> Dialect {
            Dialect::Mssql
        }
        fn sync_model<M: Model>(&mut self) -> dx::Result<Vec<String>> {
            Ok(self.sync::<M>()?.statements)
        }
        fn put<M: Record>(&mut self, item: &M) -> dx::Result<()> {
            let command = dx::model_ops::insert(item, Dialect::Mssql, &TenantContext::Global)?;
            self.execute(&command)
                .map(|_| ())
                .map_err(|e| e.enrich_with_model(&M::META))
        }
        fn batch(&mut self, sql: &str) {
            self.setup_batch(sql).unwrap();
        }
    }

    #[test]
    #[ignore = "requires explicit local DB test configuration"]
    fn postgres_composite_keys_and_indexes() {
        let (_, url) = urls();
        let mut db = Postgres::connect(url.as_str()).expect("PostgreSQL connection failed; URL redacted");
        scenario(&mut db);
    }

    #[test]
    #[ignore = "requires explicit local DB test configuration"]
    fn mssql_composite_keys_and_indexes() {
        let (url, _) = urls();
        let mut config = MssqlConfig::new();
        config.host(url.host_str().expect("MSSQL host missing"));
        config.port(url.port().unwrap_or(1433));
        config.authentication(MssqlAuth::sql_server(
            decode(url.username()),
            decode(url.password().unwrap_or("")),
        ));
        for (k, v) in url.query_pairs() {
            if k.eq_ignore_ascii_case("database") {
                config.database(v.as_ref());
            }
        }
        config.trust_cert();
        let mut db = Mssql::connect(config).expect("MSSQL connection failed; credentials redacted");
        scenario(&mut db);
    }
}
