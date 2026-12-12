use dx::sqlite::{Database, SyncMode};
use dx::{DbError, DbErrorType, Dialect, DxModel, TenantContext};

#[derive(Debug, DxModel)]
#[dx(table = "accounts")]
struct Account {
    #[dx(primary_key, generated)]
    id: i64,
    #[dx(length = 12, unique)]
    username: String,
}

#[derive(Debug, DxModel)]
#[dx(table = "orders")]
struct Order {
    #[dx(primary_key, generated)]
    id: i64,
    #[dx(fk(table = "accounts", column = "id", on_delete = "RESTRICT"))]
    account_id: i64,
    #[dx(length = 64)]
    item: String,
}

#[test]
fn sqlite_live_db_error_inspection() {
    let mut db = Database::memory().unwrap();
    db.sync::<Account>(SyncMode::Additive).unwrap();
    db.sync::<Order>(SyncMode::Additive).unwrap();
    let tenant = TenantContext::Global;

    let acc_id = db
        .insert(
            &Account {
                id: 0,
                username: "alice".into(),
            },
            &tenant,
        )
        .unwrap();

    // 1. Duplicate UNIQUE constraint
    let dup_err = db
        .insert(
            &Account {
                id: 0,
                username: "alice".into(),
            },
            &tenant,
        )
        .unwrap_err();
    let d = dup_err.duplicate_error().expect("expected duplicate error");
    assert_eq!(d.error_type, DbErrorType::Duplicate);
    assert_eq!(d.dialect, Some(Dialect::Sqlite));
    assert_eq!(d.driver_code.as_deref(), Some("2067"));
    assert_eq!(d.struct_name.as_deref(), Some("Account"));
    assert_eq!(d.table.as_deref(), Some("accounts"));
    assert_eq!(d.db_cols, vec!["username"]);
    assert_eq!(d.fields, vec!["username"]);

    // 2. Foreign Key violation (insert referencing nonexistent parent)
    let fk_err = db
        .insert(
            &Order {
                id: 0,
                account_id: 99999,
                item: "Coffee".into(),
            },
            &tenant,
        )
        .unwrap_err();
    let r = fk_err.reference_error().expect("expected reference error");
    assert_eq!(r.error_type, DbErrorType::Reference);
    assert_eq!(r.dialect, Some(Dialect::Sqlite));
    assert_eq!(r.driver_code.as_deref(), Some("787"));
    assert_eq!(r.struct_name.as_deref(), Some("Order"));
    assert_eq!(r.table.as_deref(), Some("orders"));
    assert_eq!(r.db_cols, vec!["account_id"]);
    assert_eq!(r.fields, vec!["account_id"]);
    assert_eq!(r.ref_table.as_deref(), Some("accounts"));
    assert_eq!(r.ref_cols, vec!["id"]);

    // 3. Field length exceeded (LimitFieldSize)
    let len_err = db
        .insert(
            &Account {
                id: 0,
                username: "this_username_is_way_too_long".into(),
            },
            &tenant,
        )
        .unwrap_err();
    let l = len_err
        .limit_field_size_error()
        .expect("expected limit field size error");
    assert_eq!(l.error_type, DbErrorType::LimitFieldSize);
    assert_eq!(l.struct_name.as_deref(), Some("Account"));
    assert_eq!(l.table.as_deref(), Some("accounts"));
    assert_eq!(l.db_cols, vec!["username"]);
    assert_eq!(l.fields, vec!["username"]);

    // 4. Delete parent still referenced by child (ON DELETE RESTRICT)
    db.insert(
        &Order {
            id: 0,
            account_id: acc_id,
            item: "Tea".into(),
        },
        &tenant,
    )
    .unwrap();
    let del_err = db
        .delete_where(&Account::query().r#where(Account::COL.id.eq(acc_id)), &tenant)
        .unwrap_err();
    assert!(del_err.is_reference());
    assert_eq!(
        del_err.reference_error().unwrap().table.as_deref(),
        Some("accounts")
    );
}

#[test]
fn postgres_and_mssql_db_error_parsers() {
    // PostgreSQL 23505 Duplicate
    let pg_dup = DbError::from_postgres(
        "23505",
        "duplicate key value violates unique constraint \"sy_users_username_key\"",
        Some("Key (username)=(root) already exists."),
        Some("sy_users"),
        None,
        Some("sy_users_username_key"),
    );
    assert!(pg_dup.is_duplicate());
    assert_eq!(pg_dup.table.as_deref(), Some("sy_users"));
    assert_eq!(pg_dup.db_cols, vec!["username"]);
    assert_eq!(pg_dup.constraint.as_deref(), Some("sy_users_username_key"));

    // PostgreSQL 23503 FK insert
    let pg_fk = DbError::from_postgres(
        "23503",
        "insert or update on table \"hr_departments\" violates foreign key constraint \"fk_dept_type\"",
        Some("Key (department_type_id)=(bad) is not present in table \"hr_department_types\"."),
        Some("hr_departments"),
        None,
        Some("fk_dept_type"),
    );
    assert!(pg_fk.is_reference());
    assert_eq!(pg_fk.db_cols, vec!["department_type_id"]);
    assert_eq!(pg_fk.ref_table.as_deref(), Some("hr_department_types"));

    // PostgreSQL 23502 Required
    let pg_req = DbError::from_postgres(
        "23502",
        "null value in column \"code\" violates not-null constraint",
        None,
        Some("hr_employees"),
        Some("code"),
        None,
    );
    assert!(pg_req.is_required());
    assert_eq!(pg_req.db_cols, vec!["code"]);

    // MSSQL 2627 Duplicate
    let ms_dup = DbError::from_mssql(
        2627,
        "Violation of UNIQUE KEY constraint 'UQ_sy_users_username'. Cannot insert duplicate key in object 'dbo.sy_users'.",
    );
    assert!(ms_dup.is_duplicate());
    assert_eq!(ms_dup.constraint.as_deref(), Some("UQ_sy_users_username"));
    assert_eq!(ms_dup.table.as_deref(), Some("sy_users"));

    // MSSQL 547 FK Reference
    let ms_fk = DbError::from_mssql(
        547,
        "The INSERT statement conflicted with the FOREIGN KEY constraint \"FK_dept_type\". The conflict occurred in database \"test\", table \"dbo.hr_department_types\", column 'id'.",
    );
    assert!(ms_fk.is_reference());
    assert_eq!(ms_fk.constraint.as_deref(), Some("FK_dept_type"));
    assert_eq!(ms_fk.ref_table.as_deref(), Some("hr_department_types"));
    assert_eq!(ms_fk.db_cols, vec!["id"]);

    // MSSQL 2628 LimitFieldSize
    let ms_len = DbError::from_mssql(
        2628,
        "String or binary data would be truncated in table 'test.dbo.sy_users', column 'username'.",
    );
    assert!(ms_len.is_limit_field_size());
    assert_eq!(ms_len.table.as_deref(), Some("sy_users"));
    assert_eq!(ms_len.db_cols, vec!["username"]);
}
