//! Structured, RDBMS-agnostic database error inspection (Go `dx.DbError` parity).
use crate::{Dialect, ModelMeta};
use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DbErrorType {
    Duplicate,
    Reference,
    Required,
    LimitFieldSize,
    NotFound,
    Syntax,
    System,
    Unknown,
}

impl DbErrorType {
    pub fn as_code(self) -> &'static str {
        match self {
            DbErrorType::Duplicate => "DUPLICATE",
            DbErrorType::Reference => "REFERENCES",
            DbErrorType::Required => "REQUIRED",
            DbErrorType::LimitFieldSize => "LIMIT_FIELD_SIZE",
            DbErrorType::NotFound => "NOTFOUND",
            DbErrorType::Syntax => "ERR_SYNTAX",
            DbErrorType::System => "SYSTEM",
            DbErrorType::Unknown => "UNKNOWN",
        }
    }
}

/// Detailed database error parsed from SQLite, PostgreSQL, or MSSQL drivers
/// and optionally enriched with `ModelMeta` (`struct_name`, `fields`, `ref_table`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DbError {
    pub error_type: DbErrorType,
    pub dialect: Option<Dialect>,
    pub driver_code: Option<String>,
    pub struct_name: Option<String>,
    pub table: Option<String>,
    pub db_cols: Vec<String>,
    pub fields: Vec<String>,
    pub constraint: Option<String>,
    pub ref_table: Option<String>,
    pub ref_cols: Vec<String>,
    pub message: String,
    pub detail: Option<String>,
}

impl fmt::Display for DbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}] {}", self.error_type.as_code(), self.message)?;
        if let Some(table) = &self.table {
            write!(f, " (table={table}")?;
            if !self.db_cols.is_empty() {
                write!(f, ", cols={}", self.db_cols.join(","))?;
            }
            if let Some(ref_t) = &self.ref_table {
                write!(f, ", ref_table={ref_t}")?;
            }
            write!(f, ")")?;
        }
        Ok(())
    }
}

impl DbError {
    pub fn new(error_type: DbErrorType, message: impl Into<String>) -> Self {
        Self {
            error_type,
            dialect: None,
            driver_code: None,
            struct_name: None,
            table: None,
            db_cols: Vec::new(),
            fields: Vec::new(),
            constraint: None,
            ref_table: None,
            ref_cols: Vec::new(),
            message: message.into(),
            detail: None,
        }
    }

    pub fn is_duplicate(&self) -> bool {
        self.error_type == DbErrorType::Duplicate
    }
    pub fn is_reference(&self) -> bool {
        self.error_type == DbErrorType::Reference
    }
    pub fn is_required(&self) -> bool {
        self.error_type == DbErrorType::Required
    }
    pub fn is_limit_field_size(&self) -> bool {
        self.error_type == DbErrorType::LimitFieldSize
    }
    pub fn is_not_found(&self) -> bool {
        self.error_type == DbErrorType::NotFound
    }

    /// Enriches `struct_name`, `table`, `fields`, and (for FK errors) `ref_table`/`ref_cols`
    /// using the `DxModel` metadata.
    pub fn enrich_with_model(&mut self, meta: &ModelMeta) {
        if self.struct_name.is_none() {
            self.struct_name = Some(meta.name.to_string());
        }
        if self.table.is_none() {
            self.table = Some(meta.table.to_string());
        }
        if self.fields.is_empty() && !self.db_cols.is_empty() {
            for col_name in &self.db_cols {
                if let Some(col) = meta.columns.iter().find(|c| c.name == col_name) {
                    self.fields.push(col.field.to_string());
                }
            }
        }
        // For SQLite FK errors where the driver omits column/ref_table, populate from ModelMeta FKs.
        if self.error_type == DbErrorType::Reference && self.ref_table.is_none() {
            let fks: Vec<_> = meta.columns.iter().filter(|c| c.fk.is_some()).collect();
            if fks.len() == 1 {
                let c = fks[0];
                let fk = c.fk.unwrap();
                if self.db_cols.is_empty() {
                    self.db_cols.push(c.name.to_string());
                }
                if self.fields.is_empty() {
                    self.fields.push(c.field.to_string());
                }
                self.ref_table = Some(fk.table.to_string());
                self.ref_cols.push(fk.column.to_string());
            } else if !self.db_cols.is_empty() {
                if let Some(c) = meta
                    .columns
                    .iter()
                    .find(|c| self.db_cols.iter().any(|dc| dc == c.name))
                {
                    if let Some(fk) = c.fk {
                        self.ref_table = Some(fk.table.to_string());
                        self.ref_cols.push(fk.column.to_string());
                    }
                }
            }
        }
    }

    /// Parses a SQLite error (extended code + message) into a structured `DbError`.
    pub fn from_sqlite(extended_code: Option<i32>, message: &str) -> Self {
        let lower = message.to_lowercase();
        let error_type = match extended_code {
            Some(2067) | Some(1555) => DbErrorType::Duplicate,
            Some(787) => DbErrorType::Reference,
            Some(1299) => DbErrorType::Required,
            Some(5) | Some(6) => DbErrorType::System,
            _ if lower.contains("unique constraint failed")
                || lower.contains("primary key constraint failed") =>
            {
                DbErrorType::Duplicate
            }
            _ if lower.contains("foreign key constraint failed") => DbErrorType::Reference,
            _ if lower.contains("not null constraint failed") => DbErrorType::Required,
            _ if lower.contains("syntax error") || lower.contains("no such column")
                || lower.contains("no such table") =>
            {
                DbErrorType::Syntax
            }
            _ if lower.contains("database is locked") || lower.contains("database is busy") => {
                DbErrorType::System
            }
            _ => DbErrorType::Unknown,
        };

        let mut err = Self::new(error_type, message);
        err.dialect = Some(Dialect::Sqlite);
        err.driver_code = extended_code.map(|c| c.to_string());

        // Parse "UNIQUE constraint failed: table.col1, table.col2" or "NOT NULL constraint failed: table.col"
        if let Some((_, rest)) = message.split_once("constraint failed:") {
            for part in rest.split(',') {
                let item = part.trim();
                if let Some((t, c)) = item.split_once('.') {
                    if err.table.is_none() {
                        err.table = Some(t.trim().to_string());
                    }
                    let col = c.trim().to_string();
                    if !col.is_empty() && !err.db_cols.contains(&col) {
                        err.db_cols.push(col);
                    }
                }
            }
        }
        err
    }

    /// Parses a PostgreSQL error (SQLSTATE code + structured fields from `postgres::error::DbError`).
    pub fn from_postgres(
        sqlstate: &str,
        message: &str,
        detail: Option<&str>,
        table: Option<&str>,
        column: Option<&str>,
        constraint: Option<&str>,
    ) -> Self {
        let error_type = match sqlstate {
            "23505" => DbErrorType::Duplicate,
            "23503" => DbErrorType::Reference,
            "23502" => DbErrorType::Required,
            "22001" => DbErrorType::LimitFieldSize,
            "42601" | "42703" | "42P01" | "42883" => DbErrorType::Syntax,
            c if c.starts_with("08") || c.starts_with("53") || c.starts_with("57") || c == "40P01" => {
                DbErrorType::System
            }
            _ => DbErrorType::Unknown,
        };

        let mut err = Self::new(error_type, message);
        err.dialect = Some(Dialect::Postgres);
        err.driver_code = Some(sqlstate.to_string());
        err.table = table.map(str::to_string);
        err.constraint = constraint.map(str::to_string);
        err.detail = detail.map(str::to_string);

        if let Some(col) = column {
            if !col.is_empty() {
                err.db_cols.push(col.to_string());
            }
        }

        // Parse Postgres DETAIL:
        //   "Key (username)=(alice) already exists."
        //   "Key (department_type_id)=(bad) is not present in table \"hr_department_types\"."
        //   "Key (id)=(1) is still referenced from table \"hr_employees\"."
        if let Some(d) = detail {
            if err.db_cols.is_empty() {
                if let Some(after_key) = d.strip_prefix("Key (") {
                    if let Some((cols_str, _)) = after_key.split_once(")=(") {
                        for col in cols_str.split(',') {
                            let c = col.trim().trim_matches('"');
                            if !c.is_empty() {
                                err.db_cols.push(c.to_string());
                            }
                        }
                    }
                }
            }
            for marker in [
                "is not present in table \"",
                "is still referenced from table \"",
            ] {
                if let Some((_, rest)) = d.split_once(marker) {
                    if let Some((ref_t, _)) = rest.split_once('"') {
                        err.ref_table = Some(ref_t.to_string());
                    }
                }
            }
        }
        err
    }

    /// Parses an MSSQL Server error number and message into a structured `DbError`.
    pub fn from_mssql(number: u32, message: &str) -> Self {
        let error_type = match number {
            2601 | 2627 => DbErrorType::Duplicate,
            547 => DbErrorType::Reference,
            515 => DbErrorType::Required,
            8152 | 2628 => DbErrorType::LimitFieldSize,
            102 | 207 | 208 => DbErrorType::Syntax,
            1205 | 18456 | 4060 => DbErrorType::System,
            _ => DbErrorType::Unknown,
        };

        let mut err = Self::new(error_type, message);
        err.dialect = Some(Dialect::Mssql);
        err.driver_code = Some(number.to_string());

        // Extract constraint / table / column from standard SQL Server messages:
        // - 2627: "Violation of UNIQUE KEY constraint 'UQ_...'. Cannot insert duplicate key in object 'dbo.sy_users'."
        // - 547:  "... conflicted with the FOREIGN KEY constraint \"FK_...\". The conflict occurred in database ..., table \"dbo.hr_department_types\", column 'id'."
        // - 515:  "Cannot insert the value NULL into column 'username', table 'db.dbo.sy_users'; ..."
        // - 2628: "String or binary data would be truncated in table 'db.dbo.sy_users', column 'code'."
        if let Some(c) = extract_between(message, "constraint '", "'")
            .or_else(|| extract_between(message, "constraint \"", "\""))
        {
            err.constraint = Some(c.to_string());
        }
        if let Some(col) = extract_between(message, "column '", "'") {
            err.db_cols.push(col.to_string());
        }
        if error_type == DbErrorType::Reference {
            if let Some(ref_t) = extract_between(message, "table \"", "\"")
                .or_else(|| extract_between(message, "table '", "'"))
            {
                err.ref_table = Some(strip_schema_prefix(ref_t));
            }
        } else if let Some(tbl) = extract_between(message, "object '", "'")
            .or_else(|| extract_between(message, "table '", "'"))
            .or_else(|| extract_between(message, "table \"", "\""))
        {
            err.table = Some(strip_schema_prefix(tbl));
        }

        err
    }
}

fn extract_between<'a>(haystack: &'a str, start: &str, end: &str) -> Option<&'a str> {
    let (_, rest) = haystack.split_once(start)?;
    let (mid, _) = rest.split_once(end)?;
    Some(mid)
}

fn strip_schema_prefix(name: &str) -> String {
    name.rsplit('.').next().unwrap_or(name).to_string()
}
