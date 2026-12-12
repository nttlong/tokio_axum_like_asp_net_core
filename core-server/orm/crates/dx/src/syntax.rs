//! Optional, owned runtime AST/DSL compilation. No leaked strings or global registry.
use crate::*;
use dx_compiler::Artifact;
pub use dx_compiler::{Expr, Field, Join, Projection, Query, Source};
use std::collections::{BTreeMap, BTreeSet};

fn invalid(message: impl Into<String>) -> Error {
    Error::Validation(message.into())
}
#[derive(Clone, Debug)]
pub struct ColumnDef {
    pub name: String,
    pub ty: DataType,
    pub nullable: bool,
    pub primary: bool,
    pub tenant: bool,
}
impl ColumnDef {
    pub fn new(name: impl Into<String>, ty: DataType) -> Self {
        Self {
            name: name.into(),
            ty,
            nullable: false,
            primary: false,
            tenant: false,
        }
    }
    pub fn nullable(mut self) -> Self {
        self.nullable = true;
        self
    }
    pub fn primary(mut self) -> Self {
        self.primary = true;
        self
    }
    pub fn tenant(mut self) -> Self {
        self.tenant = true;
        self
    }
}
/// Backend-owned allowlist, supplied manually or from DxModel metadata. No DB required.
#[derive(Clone, Debug, Default)]
pub struct Catalog {
    tables: BTreeMap<String, Vec<ColumnDef>>,
}
impl Catalog {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn register<M: Model>(&mut self) -> Result<&mut Self> {
        self.table(
            M::META.table,
            M::META
                .columns
                .iter()
                .map(|c| ColumnDef {
                    name: c.name.into(),
                    ty: c.ty,
                    nullable: c.nullable,
                    primary: c.primary,
                    tenant: c.tenant,
                })
                .collect(),
        )
    }
    pub fn table(&mut self, name: impl Into<String>, columns: Vec<ColumnDef>) -> Result<&mut Self> {
        let name = name.into();
        if name.is_empty()
            || name.len() > 256
            || name.chars().any(char::is_control)
            || columns.is_empty()
            || columns.len() > 512
            || self.tables.len() >= 128
        {
            return Err(invalid("invalid catalog table/column limits"));
        }
        let mut names = BTreeSet::new();
        for c in &columns {
            if c.name.is_empty()
                || c.name.len() > 256
                || c.name.chars().any(char::is_control)
                || !names.insert(&c.name)
            {
                return Err(invalid("invalid/duplicate catalog column"));
            }
        }
        if self.tables.contains_key(&name) {
            return Err(invalid("duplicate catalog table"));
        }
        self.tables.insert(name, columns);
        Ok(self)
    }
    fn column(&self, f: &Field) -> Result<&ColumnDef> {
        self.tables
            .get(&f.table)
            .and_then(|cols| cols.iter().find(|c| c.name == f.column))
            .ok_or_else(|| invalid(format!("unknown catalog field {}.{}", f.table, f.column)))
    }
}
#[derive(Clone, Debug, Default)]
pub struct CompileOptions {
    pub tenant_key: Option<String>,
    pub normalize: Vec<String>,
}
impl CompileOptions {
    pub fn field_tenant(name: impl Into<String>) -> Self {
        Self {
            tenant_key: Some(name.into()),
            ..Self::default()
        }
    }
}
#[derive(Clone, Debug)]
pub struct Ast {
    query: Query,
    quotes: String,
}
pub fn analyze(dsl: &str) -> Result<Ast> {
    analyze_with_quotes(dsl, "")
}
pub fn analyze_with_quotes(dsl: &str, quotes: &str) -> Result<Ast> {
    Ok(Ast {
        query: dx_compiler::dsl::analyze(dsl, quotes).map_err(invalid)?,
        quotes: quotes.into(),
    })
}
pub fn analyze_sql(sql: &str, quotes: &str) -> Result<Ast> {
    Ok(Ast {
        query: dx_compiler::analyze_runtime_sql(sql, quotes).map_err(invalid)?,
        quotes: quotes.into(),
    })
}
impl Ast {
    pub fn query(&self) -> &Query {
        &self.query
    }
    /// Add a backend-authored expression without mutating the base AST.
    pub fn filter(&self, expression: &str) -> Result<Self> {
        Ok(Self {
            query: dx_compiler::dsl::add_filter(&self.query, expression, &self.quotes)
                .map_err(invalid)?,
            quotes: self.quotes.clone(),
        })
    }
    /// Inspection only. Execution uses compile(catalog).prepare(policy,tenant).
    pub fn to_sql(&self, dialect: Dialect) -> Result<String> {
        let a = dx_compiler::compile_query_normalized(self.query.clone(), None, &[])
            .map_err(invalid)?;
        Ok(a.sql[index(dialect)].clone())
    }
    pub fn compile(
        &self,
        id: impl Into<String>,
        catalog: &Catalog,
        options: &CompileOptions,
    ) -> Result<CompiledSyntax> {
        let id = id.into();
        if id.is_empty() || id.len() > 128 || id.chars().any(char::is_control) {
            return Err(invalid("invalid query ID"));
        }
        let artifact = dx_compiler::compile_query_normalized(
            self.query.clone(),
            options.tenant_key.as_deref(),
            &options.normalize,
        )
        .map_err(invalid)?;
        for (table, _) in &artifact.tables {
            if !catalog.tables.contains_key(table) {
                return Err(invalid(format!("unregistered table {table}")));
            }
        }
        let mut tenant_type = None;
        if let Some(key) = &options.tenant_key {
            for (table, _) in &artifact.tables {
                let c = catalog.column(&Field {
                    table: table.clone(),
                    occurrence: String::new(),
                    column: key.clone(),
                    nullable: false,
                })?;
                if !c.tenant || c.nullable || tenant_type.is_some_and(|ty| ty != c.ty) {
                    return Err(invalid("incompatible or unmarked tenant key"));
                }
                tenant_type = Some(c.ty);
            }
        }
        for (field, _) in &artifact.access {
            catalog.column(field)?;
        }
        validate_query(&artifact.query, &artifact, catalog)?;
        let parameters = artifact
            .parameters
            .iter()
            .map(|(name, expr)| {
                let (ty, _) = infer(expr, &artifact, catalog, 0)?;
                Ok((name.clone(), ty))
            })
            .collect::<Result<Vec<_>>>()?;
        let mut outputs = Vec::new();
        for p in &artifact.query.outputs {
            let expanded = dx_compiler::expanded(&p.expr, &artifact.query);
            let (ty, _) = infer(&expanded, &artifact, catalog, 0)?;
            let nullable = scoped_nullable(&p.expr, &artifact.query, &artifact, catalog, 0)?;
            if artifact.normalized.contains_key(&p.alias) && ty != DataType::Text {
                return Err(invalid("normalize output requires text"));
            }
            let unique = artifact.query.joins.is_empty()
                && artifact.query.groups.is_empty()
                && if let Expr::Field(f) = &p.expr {
                    !f.table.starts_with("@derived:")
                        && catalog.column(f)?.primary
                        && catalog.tables[&f.table]
                            .iter()
                            .filter(|c| c.primary)
                            .count()
                            == 1
                } else {
                    false
                };
            outputs.push(Output {
                alias: p.alias.clone(),
                ty,
                nullable,
                sources: dx_compiler::fields(&expanded),
                unique,
                normalized_alias: artifact.normalized.get(&p.alias).cloned(),
            });
        }
        let groups = artifact
            .query
            .groups
            .iter()
            .map(|g| format!("{g:?}"))
            .collect();
        let mut fingerprint = artifact.fingerprint;
        for (table, _) in &artifact.tables {
            for c in &catalog.tables[table] {
                for b in c.name.bytes().chain([
                    c.ty as u8,
                    c.nullable as u8,
                    c.primary as u8,
                    c.tenant as u8,
                ]) {
                    fingerprint = (fingerprint ^ b as u64).wrapping_mul(0x100000001b3);
                }
            }
        }
        Ok(CompiledSyntax {
            id,
            artifact,
            outputs,
            parameters,
            groups,
            fingerprint,
        })
    }
}
fn index(d: Dialect) -> usize {
    match d {
        Dialect::Mssql => 0,
        Dialect::Postgres => 1,
        Dialect::Sqlite => 2,
    }
}
#[derive(Clone, Debug)]
pub struct Output {
    pub alias: String,
    pub ty: DataType,
    pub nullable: bool,
    pub sources: Vec<Field>,
    pub unique: bool,
    pub normalized_alias: Option<String>,
}
#[derive(Clone, Debug)]
pub struct CompiledSyntax {
    id: String,
    artifact: Artifact,
    outputs: Vec<Output>,
    parameters: Vec<(String, DataType)>,
    groups: Vec<String>,
    fingerprint: u64,
}
impl CompiledSyntax {
    pub fn tables(&self) -> &[(String, String)] {
        &self.artifact.tables
    }
    pub fn access_fields(&self) -> &[(Field, Purpose)] {
        &self.artifact.access
    }
    pub fn output_fields(&self) -> &[Output] {
        &self.outputs
    }
    pub fn auto_group(&self) -> bool {
        self.artifact.query.auto_group
    }
    pub fn fingerprint(&self) -> u64 {
        self.fingerprint
    }
    pub fn sql(&self, d: Dialect) -> &str {
        &self.artifact.sql[index(d)]
    }
    pub fn prepare(
        &self,
        d: Dialect,
        bindings: &[(&str, Value)],
        tenant: &TenantContext,
        request: &Request,
        policy: &dyn Policy,
    ) -> Result<Command> {
        let field = source_field;
        let tables = self
            .artifact
            .tables
            .iter()
            .map(|(t, a)| Table {
                name: t,
                occurrence: a,
            })
            .collect::<Vec<_>>();
        let access = self
            .artifact
            .access
            .iter()
            .map(|(f, p)| AccessField {
                source: field(f),
                purpose: *p,
            })
            .collect::<Vec<_>>();
        let sources = self
            .outputs
            .iter()
            .map(|o| o.sources.iter().map(field).collect::<Vec<_>>())
            .collect::<Vec<_>>();
        let outputs = self
            .outputs
            .iter()
            .zip(&sources)
            .map(|(o, refs)| OutputField {
                alias: &o.alias,
                ty: o.ty,
                nullable: o.nullable,
                sources: refs,
                unique: o.unique,
                filterable: true,
                sortable: true,
                normalized_alias: o.normalized_alias.as_deref(),
            })
            .collect::<Vec<_>>();
        let parameters = self
            .parameters
            .iter()
            .map(|(n, ty)| Parameter {
                name: n,
                ty: *ty,
                nullable: false,
            })
            .collect::<Vec<_>>();
        let schema = self
            .artifact
            .schema_sql
            .each_ref()
            .map(|parts| parts.iter().map(String::as_str).collect::<Vec<_>>());
        let groups = self.groups.iter().map(String::as_str).collect::<Vec<_>>();
        CompiledQuery {
            artifact_version: 2,
            id: &self.id,
            fingerprint: self.fingerprint,
            sql: SqlSet {
                mssql: &self.artifact.sql[0],
                postgres: &self.artifact.sql[1],
                sqlite: &self.artifact.sql[2],
            },
            schema_sql: SchemaSqlSet {
                mssql: &schema[0],
                postgres: &schema[1],
                sqlite: &schema[2],
            },
            tables: &tables,
            access: &access,
            outputs: &outputs,
            parameters: &parameters,
            auto_group: self.auto_group(),
            group_expressions: &groups,
            field_tenant: self.artifact.tenant.is_some(),
        }
        .prepare(d, bindings, tenant, request, policy)
    }
}
fn same(a: DataType, b: DataType) -> Result<()> {
    if a == b {
        Ok(())
    } else {
        Err(invalid("expression type mismatch"))
    }
}
fn source_field(f: &Field) -> SourceField<'_> {
    SourceField {
        table: &f.table,
        occurrence: &f.occurrence,
        field: &f.column,
    }
}
fn infer(e: &Expr, a: &Artifact, catalog: &Catalog, depth: usize) -> Result<(DataType, bool)> {
    if depth > 64 {
        return Err(invalid("expression/parameter inference depth exceeded"));
    }
    let nested = |e: &Expr| infer(e, a, catalog, depth + 1);
    Ok(match e {
        Expr::Field(f) => {
            let c = catalog.column(f)?;
            (c.ty, c.nullable || f.nullable)
        }
        Expr::Number(_) => (DataType::I64, false),
        Expr::Text(_) => (DataType::Text, false),
        Expr::Bool(_) => (DataType::Bool, false),
        Expr::Param(n) => nested(
            &a.parameters
                .iter()
                .find(|(name, _)| name == n)
                .ok_or_else(|| invalid("parameter type cannot be inferred"))?
                .1,
        )?,
        Expr::Binary(l, op, r) => {
            let (lt, ln) = nested(l)?;
            let (rt, rn) = nested(r)?;
            same(lt, rt)?;
            (
                match op.as_str() {
                    "AND" | "OR" => {
                        same(lt, DataType::Bool)?;
                        DataType::Bool
                    }
                    "=" | "<>" | "!=" | ">" | "<" | ">=" | "<=" => DataType::Bool,
                    "+" | "-" | "*" | "/" => {
                        same(lt, DataType::I64)?;
                        DataType::I64
                    }
                    _ => return Err(invalid("unsupported operator")),
                },
                ln || rn,
            )
        }
        Expr::Unary(op, e) => {
            let (t, n) = nested(e)?;
            same(
                t,
                if op == "NOT" {
                    DataType::Bool
                } else {
                    DataType::I64
                },
            )?;
            (t, n)
        }
        Expr::Case(arms, other) => {
            let (t, mut nullable) = nested(other)?;
            for (guard, value) in arms {
                same(nested(guard)?.0, DataType::Bool)?;
                let (v, n) = nested(value)?;
                same(t, v)?;
                nullable |= n;
            }
            (t, nullable)
        }
        Expr::Function(name, args) => match name.as_str() {
            "COUNT" => {
                if !matches!(&args[0], Expr::Star) {
                    nested(&args[0])?;
                }
                (DataType::I64, false)
            }
            "SUM" => {
                same(nested(&args[0])?.0, DataType::I64)?;
                (DataType::I64, true)
            }
            "MIN" | "MAX" => {
                let (t, _) = nested(&args[0])?;
                (t, true)
            }
            "COALESCE" => {
                let (t, mut null) = nested(&args[0])?;
                for e in args.iter().skip(1) {
                    let (v, n) = nested(e)?;
                    same(t, v)?;
                    null &= n;
                }
                (t, null)
            }
            _ => return Err(Error::Unsupported(format!("runtime function {name}"))),
        },
        Expr::Star => {
            return Err(invalid(
                "wildcard requires explicit catalog expansion; use named fields",
            ));
        }
    })
}
fn validate_query(q: &Query, a: &Artifact, catalog: &Catalog) -> Result<()> {
    let check = |e: &Expr, boolean: bool| -> Result<()> {
        let e = dx_compiler::expanded(e, q);
        let (t, _) = infer(&e, a, catalog, 0)?;
        if boolean {
            same(t, DataType::Bool)?;
        }
        Ok(())
    };
    for p in &q.outputs {
        check(&p.expr, false)?;
    }
    for j in &q.joins {
        check(&j.on, true)?;
    }
    if let Some(e) = &q.predicate {
        check(e, true)?;
    }
    if let Some(e) = &q.having {
        check(e, true)?;
    }
    for e in &q.groups {
        check(e, false)?;
    }
    for s in std::iter::once(&q.source).chain(q.joins.iter().map(|j| &j.source)) {
        if let Some(inner) = &s.derived {
            validate_query(inner, a, catalog)?;
        }
    }
    Ok(())
}

fn scoped_nullable(e: &Expr, q: &Query, a: &Artifact, c: &Catalog, depth: usize) -> Result<bool> {
    if depth > 64 {
        return Err(invalid("nullable inference depth exceeded"));
    }
    let nested = |e: &Expr| scoped_nullable(e, q, a, c, depth + 1);
    Ok(match e {
        Expr::Field(f) if f.table.starts_with("@derived:") => {
            let source = std::iter::once(&q.source)
                .chain(q.joins.iter().map(|j| &j.source))
                .find(|s| s.alias == f.occurrence)
                .ok_or_else(|| invalid("unknown derived source"))?;
            let inner = source
                .derived
                .as_ref()
                .ok_or_else(|| invalid("missing derived AST"))?;
            let projection = inner
                .outputs
                .iter()
                .find(|p| p.alias == f.column)
                .ok_or_else(|| invalid("unknown derived output"))?;
            f.nullable || scoped_nullable(&projection.expr, inner, a, c, depth + 1)?
        }
        Expr::Binary(x, _, y) => nested(x)? || nested(y)?,
        Expr::Unary(_, e) => nested(e)?,
        Expr::Case(arms, other) => {
            let mut n = nested(other)?;
            for (_, e) in arms {
                n |= nested(e)?;
            }
            n
        }
        Expr::Function(name, args) if name == "COALESCE" => {
            let mut n = true;
            for e in args {
                n &= nested(e)?;
            }
            n
        }
        _ => infer(&dx_compiler::expanded(e, q), a, c, 0)?.1,
    })
}
