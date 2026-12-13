//! Type-safe, LINQ-style query & mutation builder compiling to SQLite, PostgreSQL, and MSSQL.
use crate::{tenant_table, Command, Dialect, Direction, Error, Model, Result, TenantContext, Value};
use std::collections::BTreeMap;
use std::marker::PhantomData;

/// Decodes a `dx::Value` into a strongly-typed Rust model field.
pub trait FromRowValue: Sized {
    fn from_row_value(v: Option<&Value>, col: &'static str) -> Result<Self>;
}

impl FromRowValue for i64 {
    fn from_row_value(v: Option<&Value>, col: &'static str) -> Result<Self> {
        match v {
            Some(Value::I64(i)) => Ok(*i),
            Some(Value::Bool(b)) => Ok(i64::from(*b)),
            _ => Err(Error::Validation(format!("expected i64 for column {col}"))),
        }
    }
}

impl FromRowValue for i32 {
    fn from_row_value(v: Option<&Value>, col: &'static str) -> Result<Self> {
        let i = i64::from_row_value(v, col)?;
        i32::try_from(i).map_err(|_| Error::Validation(format!("i32 overflow for column {col}")))
    }
}

impl FromRowValue for i16 {
    fn from_row_value(v: Option<&Value>, col: &'static str) -> Result<Self> {
        let i = i64::from_row_value(v, col)?;
        i16::try_from(i).map_err(|_| Error::Validation(format!("i16 overflow for column {col}")))
    }
}

impl FromRowValue for i8 {
    fn from_row_value(v: Option<&Value>, col: &'static str) -> Result<Self> {
        let i = i64::from_row_value(v, col)?;
        i8::try_from(i).map_err(|_| Error::Validation(format!("i8 overflow for column {col}")))
    }
}

impl FromRowValue for bool {
    fn from_row_value(v: Option<&Value>, col: &'static str) -> Result<Self> {
        match v {
            Some(Value::Bool(b)) => Ok(*b),
            Some(Value::I64(i)) => Ok(*i != 0),
            _ => Err(Error::Validation(format!("expected bool for column {col}"))),
        }
    }
}

impl FromRowValue for String {
    fn from_row_value(v: Option<&Value>, col: &'static str) -> Result<Self> {
        match v {
            Some(Value::Text(s)) => Ok(s.clone()),
            Some(Value::Null) | None => Ok(String::new()),
            Some(Value::I64(i)) => Ok(i.to_string()),
            Some(Value::Bool(b)) => Ok(b.to_string()),
            _ => Err(Error::Validation(format!("expected text for column {col}"))),
        }
    }
}

impl FromRowValue for Vec<u8> {
    fn from_row_value(v: Option<&Value>, col: &'static str) -> Result<Self> {
        match v {
            Some(Value::Bytes(b)) => Ok(b.clone()),
            Some(Value::Null) | None => Ok(Vec::new()),
            _ => Err(Error::Validation(format!("expected bytes for column {col}"))),
        }
    }
}

impl<T: FromRowValue> FromRowValue for Option<T> {
    fn from_row_value(v: Option<&Value>, col: &'static str) -> Result<Self> {
        match v {
            None | Some(Value::Null) => Ok(None),
            Some(val) => Ok(Some(T::from_row_value(Some(val), col)?)),
        }
    }
}

/// Implemented automatically by `#[derive(DxModel)]` to hydrate typed structs from query rows.
pub trait FromRow: Model + Sized {
    fn from_row(row: &BTreeMap<String, Value>) -> Result<Self>;
}

/// Converts a typed Rust value compatible with column type `T` into `dx::Value`.
pub trait IntoColValue<T> {
    fn into_col_value(self) -> Value;
}

impl IntoColValue<i64> for i64 {
    fn into_col_value(self) -> Value {
        Value::I64(self)
    }
}
impl IntoColValue<i32> for i32 {
    fn into_col_value(self) -> Value {
        Value::I64(i64::from(self))
    }
}
impl IntoColValue<i16> for i16 {
    fn into_col_value(self) -> Value {
        Value::I64(i64::from(self))
    }
}
impl IntoColValue<i8> for i8 {
    fn into_col_value(self) -> Value {
        Value::I64(i64::from(self))
    }
}
impl IntoColValue<bool> for bool {
    fn into_col_value(self) -> Value {
        Value::Bool(self)
    }
}
impl IntoColValue<String> for String {
    fn into_col_value(self) -> Value {
        Value::Text(self)
    }
}
impl IntoColValue<String> for &str {
    fn into_col_value(self) -> Value {
        Value::Text(self.to_string())
    }
}
impl IntoColValue<String> for &String {
    fn into_col_value(self) -> Value {
        Value::Text(self.clone())
    }
}
impl IntoColValue<Vec<u8>> for Vec<u8> {
    fn into_col_value(self) -> Value {
        Value::Bytes(self)
    }
}
impl IntoColValue<Vec<u8>> for &[u8] {
    fn into_col_value(self) -> Value {
        Value::Bytes(self.to_vec())
    }
}
impl<T, V: IntoColValue<T>> IntoColValue<Option<T>> for Option<V> {
    fn into_col_value(self) -> Value {
        match self {
            Some(v) => v.into_col_value(),
            None => Value::Null,
        }
    }
}

/// Marker trait for text columns (`String` or `Option<String>`).
pub trait TextCol {}
impl TextCol for String {}
impl TextCol for Option<String> {}

/// Compile-time typed column descriptor bound to model `M` and Rust field type `T`.
pub struct Col<M, T> {
    column: &'static str,
    _marker: PhantomData<fn() -> (M, T)>,
}

impl<M, T> std::fmt::Debug for Col<M, T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Col").field("column", &self.column).finish()
    }
}

impl<M, T> Clone for Col<M, T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<M, T> Copy for Col<M, T> {}

impl<M, T> Col<M, T> {
    pub const fn new(column: &'static str) -> Self {
        Self {
            column,
            _marker: PhantomData,
        }
    }

    pub const fn name(self) -> &'static str {
        self.column
    }

    pub fn eq(self, val: impl IntoColValue<T>) -> Expr<M> {
        Expr::cmp(Operand::Col(self.column), CmpOp::Eq, val.into_col_value())
    }

    pub fn ne(self, val: impl IntoColValue<T>) -> Expr<M> {
        Expr::cmp(Operand::Col(self.column), CmpOp::Ne, val.into_col_value())
    }

    pub fn gt(self, val: impl IntoColValue<T>) -> Expr<M> {
        Expr::cmp(Operand::Col(self.column), CmpOp::Gt, val.into_col_value())
    }

    pub fn gte(self, val: impl IntoColValue<T>) -> Expr<M> {
        Expr::cmp(Operand::Col(self.column), CmpOp::Gte, val.into_col_value())
    }

    pub fn lt(self, val: impl IntoColValue<T>) -> Expr<M> {
        Expr::cmp(Operand::Col(self.column), CmpOp::Lt, val.into_col_value())
    }

    pub fn lte(self, val: impl IntoColValue<T>) -> Expr<M> {
        Expr::cmp(Operand::Col(self.column), CmpOp::Lte, val.into_col_value())
    }

    pub fn is_in<V: IntoColValue<T>>(self, vals: impl IntoIterator<Item = V>) -> Expr<M> {
        Expr {
            node: ExprNode::In(
                Operand::Col(self.column),
                vals.into_iter().map(IntoColValue::into_col_value).collect(),
            ),
            _marker: PhantomData,
        }
    }

    pub fn is_null(self) -> Expr<M> {
        Expr {
            node: ExprNode::IsNull(Operand::Col(self.column)),
            _marker: PhantomData,
        }
    }

    pub fn is_not_null(self) -> Expr<M> {
        Expr {
            node: ExprNode::IsNotNull(Operand::Col(self.column)),
            _marker: PhantomData,
        }
    }

    pub fn asc(self) -> OrderBy<M> {
        OrderBy {
            column: Operand::Col(self.column),
            direction: Direction::Asc,
            _marker: PhantomData,
        }
    }

    pub fn desc(self) -> OrderBy<M> {
        OrderBy {
            column: Operand::Col(self.column),
            direction: Direction::Desc,
            _marker: PhantomData,
        }
    }

    pub fn set(self, val: impl IntoColValue<T>) -> Set<M> {
        Set {
            column: self.column,
            value: val.into_col_value(),
            _marker: PhantomData,
        }
    }
}

fn contains_pattern(needle: &str) -> String {
    let escaped = needle
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_");
    format!("%{escaped}%")
}

impl<M, T: TextCol> Col<M, T> {
    pub fn contains(self, needle: &str) -> Expr<M> {
        Expr {
            node: ExprNode::ILike(Operand::Col(self.column), contains_pattern(needle)),
            _marker: PhantomData,
        }
    }

    pub fn like(self, pattern: &str) -> Expr<M> {
        Expr {
            node: ExprNode::Like(Operand::Col(self.column), pattern.to_string()),
            _marker: PhantomData,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Col(&'static str),
    Lit(&'static str),
}

#[doc(hidden)]
#[derive(Clone, Debug)]
pub enum Piece {
    Col(&'static str),
    Cast(&'static str),
    Lit(std::borrow::Cow<'static, str>),
}

pub mod sql_types {
    pub struct Text;
}

pub trait CastsTo<ST> {}

macro_rules! casts_to_text {
    ($($t:ty),*) => {
        $(
            impl CastsTo<sql_types::Text> for $t {}
            impl CastsTo<sql_types::Text> for Option<$t> {}
        )*
    };
}

casts_to_text!(i64, i32, i16, i8, bool, String);

pub trait CastTarget {
    type Output<M>;

    #[doc(hidden)]
    fn cast_column<M>(column: &'static str) -> Self::Output<M>;
}

impl CastTarget for sql_types::Text {
    type Output<M> = TextExpr<M>;

    fn cast_column<M>(column: &'static str) -> TextExpr<M> {
        TextExpr::from_pieces(vec![Piece::Cast(column)])
    }
}

impl<M, T> Col<M, T> {
    pub fn cast<ST: CastTarget>(self) -> ST::Output<M>
    where
        T: CastsTo<ST>,
    {
        ST::cast_column(self.column)
    }

    pub fn to_text(self) -> TextExpr<M>
    where
        T: CastsTo<sql_types::Text>,
    {
        self.cast::<sql_types::Text>()
    }
}

fn push_cast_text(buf: &mut String, d: Dialect, col: &str) {
    buf.push_str("CAST(");
    push_quoted(buf, d, col);
    buf.push_str(match d {
        Dialect::Mssql => " AS NVARCHAR(4000))",
        Dialect::Sqlite | Dialect::Postgres => " AS TEXT)",
    });
}

#[doc(hidden)]
#[derive(Clone, Debug)]
pub enum Operand {
    Col(&'static str),
    Concat(std::sync::Arc<[Piece]>),
}

fn static_pieces(parts: &'static [Part]) -> Vec<Piece> {
    parts
        .iter()
        .map(|part| match part {
            Part::Col(col) => Piece::Col(col),
            Part::Lit(text) => Piece::Lit(std::borrow::Cow::Borrowed(text)),
        })
        .collect()
}

fn push_literal(buf: &mut String, d: Dialect, text: &str) {
    if d == Dialect::Mssql {
        buf.push('N');
    }
    buf.push('\'');
    buf.push_str(&text.replace('\'', "''"));
    buf.push('\'');
}

impl Operand {
    fn write(&self, buf: &mut String, d: Dialect) {
        match self {
            Operand::Col(col) => push_quoted(buf, d, col),
            Operand::Concat(parts) => match d {
                Dialect::Mssql => {
                    buf.push_str("CONCAT(");
                    for (i, part) in parts.iter().enumerate() {
                        if i > 0 {
                            buf.push_str(", ");
                        }
                        match part {
                            Piece::Col(col) => push_quoted(buf, d, col),
                            Piece::Cast(col) => push_cast_text(buf, d, col),
                            Piece::Lit(text) => push_literal(buf, d, text),
                        }
                    }
                    if parts.len() < 2 {
                        buf.push_str(", N''");
                    }
                    buf.push(')');
                }
                Dialect::Sqlite | Dialect::Postgres => {
                    buf.push('(');
                    if parts.is_empty() {
                        buf.push_str("''");
                    }
                    for (i, part) in parts.iter().enumerate() {
                        if i > 0 {
                            buf.push_str(" || ");
                        }
                        match part {
                            Piece::Col(col) => {
                                buf.push_str("COALESCE(");
                                push_quoted(buf, d, col);
                                buf.push_str(", '')");
                            }
                            Piece::Cast(col) => {
                                buf.push_str("COALESCE(");
                                push_cast_text(buf, d, col);
                                buf.push_str(", '')");
                            }
                            Piece::Lit(text) => push_literal(buf, d, text),
                        }
                    }
                    buf.push(')');
                }
            },
        }
    }
}

pub struct Computed<M> {
    parts: &'static [Part],
    _marker: PhantomData<fn() -> M>,
}

impl<M> std::fmt::Debug for Computed<M> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Computed").field("parts", &self.parts).finish()
    }
}

impl<M> Clone for Computed<M> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<M> Copy for Computed<M> {}

impl<M> Computed<M> {
    pub const fn from_parts(parts: &'static [Part]) -> Self {
        Self {
            parts,
            _marker: PhantomData,
        }
    }

    pub const fn parts(self) -> &'static [Part] {
        self.parts
    }

    fn operand(self) -> Operand {
        Operand::Concat(static_pieces(self.parts).into())
    }

    pub fn concat(self, other: impl IntoText<M>) -> TextExpr<M> {
        TextExpr::from_pieces(static_pieces(self.parts)).concat(other)
    }
}

pub struct TextExpr<M> {
    pieces: Vec<Piece>,
    _marker: PhantomData<fn() -> M>,
}

impl<M> std::fmt::Debug for TextExpr<M> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextExpr").field("pieces", &self.pieces).finish()
    }
}

impl<M> Clone for TextExpr<M> {
    fn clone(&self) -> Self {
        Self {
            pieces: self.pieces.clone(),
            _marker: PhantomData,
        }
    }
}

impl<M> TextExpr<M> {
    fn from_pieces(pieces: Vec<Piece>) -> Self {
        Self {
            pieces,
            _marker: PhantomData,
        }
    }

    fn operand(self) -> Operand {
        Operand::Concat(self.pieces.into())
    }

    pub fn concat(mut self, other: impl IntoText<M>) -> TextExpr<M> {
        other.push_pieces(&mut self.pieces);
        self
    }
}

pub trait IntoText<M> {
    #[doc(hidden)]
    fn push_pieces(self, out: &mut Vec<Piece>);
}

impl<M> IntoText<M> for &str {
    fn push_pieces(self, out: &mut Vec<Piece>) {
        out.push(Piece::Lit(std::borrow::Cow::Owned(self.to_owned())));
    }
}

impl<M> IntoText<M> for String {
    fn push_pieces(self, out: &mut Vec<Piece>) {
        out.push(Piece::Lit(std::borrow::Cow::Owned(self)));
    }
}

impl<M> IntoText<M> for &String {
    fn push_pieces(self, out: &mut Vec<Piece>) {
        out.push(Piece::Lit(std::borrow::Cow::Owned(self.clone())));
    }
}

impl<M, T: TextCol> IntoText<M> for Col<M, T> {
    fn push_pieces(self, out: &mut Vec<Piece>) {
        out.push(Piece::Col(self.column));
    }
}

impl<M> IntoText<M> for Computed<M> {
    fn push_pieces(self, out: &mut Vec<Piece>) {
        out.extend(static_pieces(self.parts));
    }
}

impl<M> IntoText<M> for TextExpr<M> {
    fn push_pieces(self, out: &mut Vec<Piece>) {
        out.extend(self.pieces);
    }
}

impl<M, T: TextCol> Col<M, T> {
    pub fn concat(self, other: impl IntoText<M>) -> TextExpr<M> {
        TextExpr::from_pieces(vec![Piece::Col(self.column)]).concat(other)
    }
}

macro_rules! text_methods {
    ($ty:ident) => {
        impl<M> $ty<M> {
            pub fn eq(self, val: impl IntoColValue<String>) -> Expr<M> {
                Expr::cmp(self.operand(), CmpOp::Eq, val.into_col_value())
            }

            pub fn ne(self, val: impl IntoColValue<String>) -> Expr<M> {
                Expr::cmp(self.operand(), CmpOp::Ne, val.into_col_value())
            }

            pub fn is_in<V: IntoColValue<String>>(self, vals: impl IntoIterator<Item = V>) -> Expr<M> {
                Expr {
                    node: ExprNode::In(
                        self.operand(),
                        vals.into_iter().map(IntoColValue::into_col_value).collect(),
                    ),
                    _marker: PhantomData,
                }
            }

            pub fn contains(self, needle: &str) -> Expr<M> {
                Expr {
                    node: ExprNode::ILike(self.operand(), contains_pattern(needle)),
                    _marker: PhantomData,
                }
            }

            pub fn starts_with(self, prefix: &str) -> Expr<M> {
                let pattern = contains_pattern(prefix);
                Expr {
                    node: ExprNode::ILike(self.operand(), pattern[1..].to_string()),
                    _marker: PhantomData,
                }
            }

            pub fn like(self, pattern: &str) -> Expr<M> {
                Expr {
                    node: ExprNode::Like(self.operand(), pattern.to_string()),
                    _marker: PhantomData,
                }
            }

            pub fn ilike(self, pattern: &str) -> Expr<M> {
                Expr {
                    node: ExprNode::ILike(self.operand(), pattern.to_string()),
                    _marker: PhantomData,
                }
            }

            pub fn asc(self) -> OrderBy<M> {
                OrderBy {
                    column: self.operand(),
                    direction: Direction::Asc,
                    _marker: PhantomData,
                }
            }

            pub fn desc(self) -> OrderBy<M> {
                OrderBy {
                    column: self.operand(),
                    direction: Direction::Desc,
                    _marker: PhantomData,
                }
            }
        }

        impl<M> Project<M> for $ty<M> {
            type Output = String;

            fn operands(&self, out: &mut Vec<Operand>) {
                out.push(self.clone().operand());
            }

            fn decode(row: &BTreeMap<String, Value>, at: &mut usize) -> Result<String> {
                String::from_row_value(projected(row, at), "projection")
            }
        }
    };
}

text_methods!(Computed);
text_methods!(TextExpr);

pub trait Project<M> {
    type Output;

    #[doc(hidden)]
    fn operands(&self, out: &mut Vec<Operand>);

    #[doc(hidden)]
    fn decode(row: &BTreeMap<String, Value>, at: &mut usize) -> Result<Self::Output>;
}

fn projected<'a>(row: &'a BTreeMap<String, Value>, at: &mut usize) -> Option<&'a Value> {
    let value = row.get(&format!("c{at}"));
    *at += 1;
    value
}

impl<M, T: FromRowValue> Project<M> for Col<M, T> {
    type Output = T;

    fn operands(&self, out: &mut Vec<Operand>) {
        out.push(Operand::Col(self.column));
    }

    fn decode(row: &BTreeMap<String, Value>, at: &mut usize) -> Result<T> {
        T::from_row_value(projected(row, at), "projection")
    }
}

macro_rules! project_tuple {
    ($($name:ident),+) => {
        impl<M, $($name: Project<M>),+> Project<M> for ($($name,)+) {
            type Output = ($($name::Output,)+);

            #[allow(non_snake_case)]
            fn operands(&self, out: &mut Vec<Operand>) {
                let ($($name,)+) = self;
                $($name.operands(out);)+
            }

            fn decode(row: &BTreeMap<String, Value>, at: &mut usize) -> Result<Self::Output> {
                Ok(($($name::decode(row, at)?,)+))
            }
        }
    };
}

project_tuple!(A, B);
project_tuple!(A, B, C);
project_tuple!(A, B, C, D);
project_tuple!(A, B, C, D, E);
project_tuple!(A, B, C, D, E, F);

#[derive(Clone, Copy, Debug)]
enum CmpOp {
    Eq,
    Ne,
    Gt,
    Gte,
    Lt,
    Lte,
}

impl CmpOp {
    fn as_sql(self) -> &'static str {
        match self {
            CmpOp::Eq => "=",
            CmpOp::Ne => "<>",
            CmpOp::Gt => ">",
            CmpOp::Gte => ">=",
            CmpOp::Lt => "<",
            CmpOp::Lte => "<=",
        }
    }
}

#[derive(Clone, Debug)]
enum ExprNode {
    Cmp(Operand, CmpOp, Value),
    In(Operand, Vec<Value>),
    IsNull(Operand),
    IsNotNull(Operand),
    Like(Operand, String),
    ILike(Operand, String),
    And(Box<ExprNode>, Box<ExprNode>),
    Or(Box<ExprNode>, Box<ExprNode>),
    Not(Box<ExprNode>),
}

fn push_quoted(buf: &mut String, d: Dialect, ident: &str) {
    match d {
        Dialect::Mssql => {
            buf.push('[');
            buf.push_str(ident);
            buf.push(']');
        }
        Dialect::Sqlite | Dialect::Postgres => {
            buf.push('"');
            buf.push_str(ident);
            buf.push('"');
        }
    }
}

fn push_param(buf: &mut String, d: Dialect, idx: usize) {
    use std::fmt::Write as _;
    match d {
        Dialect::Sqlite => {
            buf.push('?');
            let _ = write!(buf, "{idx}");
        }
        Dialect::Postgres => {
            buf.push('$');
            let _ = write!(buf, "{idx}");
        }
        Dialect::Mssql => {
            buf.push_str("@P");
            let _ = write!(buf, "{idx}");
        }
    }
}

impl ExprNode {
    fn write_sql(&self, buf: &mut String, d: Dialect, binds: &mut Vec<Value>) {
        match self {
            ExprNode::Cmp(col, op, val) => {
                binds.push(val.clone());
                col.write(buf, d);
                buf.push(' ');
                buf.push_str(op.as_sql());
                buf.push(' ');
                push_param(buf, d, binds.len());
            }
            ExprNode::In(col, vals) => {
                if vals.is_empty() {
                    buf.push_str("1 = 0");
                    return;
                }
                col.write(buf, d);
                buf.push_str(" IN (");
                for (i, v) in vals.iter().enumerate() {
                    if i > 0 {
                        buf.push_str(", ");
                    }
                    binds.push(v.clone());
                    push_param(buf, d, binds.len());
                }
                buf.push(')');
            }
            ExprNode::IsNull(col) => {
                col.write(buf, d);
                buf.push_str(" IS NULL");
            }
            ExprNode::IsNotNull(col) => {
                col.write(buf, d);
                buf.push_str(" IS NOT NULL");
            }
            ExprNode::Like(col, pat) => {
                binds.push(Value::Text(pat.clone()));
                col.write(buf, d);
                buf.push_str(" LIKE ");
                push_param(buf, d, binds.len());
            }
            ExprNode::ILike(col, pat) => {
                binds.push(Value::Text(pat.to_lowercase()));
                buf.push_str("LOWER(");
                col.write(buf, d);
                buf.push_str(") LIKE ");
                push_param(buf, d, binds.len());
                buf.push_str(" ESCAPE '\\'");
            }
            ExprNode::And(a, b) => {
                buf.push('(');
                a.write_sql(buf, d, binds);
                buf.push_str(" AND ");
                b.write_sql(buf, d, binds);
                buf.push(')');
            }
            ExprNode::Or(a, b) => {
                buf.push('(');
                a.write_sql(buf, d, binds);
                buf.push_str(" OR ");
                b.write_sql(buf, d, binds);
                buf.push(')');
            }
            ExprNode::Not(a) => {
                buf.push_str("(NOT ");
                a.write_sql(buf, d, binds);
                buf.push(')');
            }
        }
    }
}

/// Type-safe predicate expression bound to model `M`.
pub struct Expr<M> {
    node: ExprNode,
    _marker: PhantomData<fn() -> M>,
}

impl<M> std::fmt::Debug for Expr<M> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Expr").field("node", &self.node).finish()
    }
}

impl<M> Clone for Expr<M> {
    fn clone(&self) -> Self {
        Self {
            node: self.node.clone(),
            _marker: PhantomData,
        }
    }
}

impl<M> Expr<M> {
    fn cmp(col: Operand, op: CmpOp, val: Value) -> Self {
        Self {
            node: ExprNode::Cmp(col, op, val),
            _marker: PhantomData,
        }
    }

    pub fn and(self, other: Expr<M>) -> Expr<M> {
        Expr {
            node: ExprNode::And(Box::new(self.node), Box::new(other.node)),
            _marker: PhantomData,
        }
    }

    pub fn or(self, other: Expr<M>) -> Expr<M> {
        Expr {
            node: ExprNode::Or(Box::new(self.node), Box::new(other.node)),
            _marker: PhantomData,
        }
    }

    pub fn not(self) -> Expr<M> {
        Expr {
            node: ExprNode::Not(Box::new(self.node)),
            _marker: PhantomData,
        }
    }
}

/// Type-safe `ORDER BY` clause bound to model `M`.
pub struct OrderBy<M> {
    column: Operand,
    direction: Direction,
    _marker: PhantomData<fn() -> M>,
}

impl<M> std::fmt::Debug for OrderBy<M> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OrderBy")
            .field("column", &self.column)
            .field("direction", &self.direction)
            .finish()
    }
}

impl<M> Clone for OrderBy<M> {
    fn clone(&self) -> Self {
        Self {
            column: self.column.clone(),
            direction: self.direction.clone(),
            _marker: PhantomData,
        }
    }
}

/// Type-safe `SET col = val` assignment bound to model `M`.
pub struct Set<M> {
    column: &'static str,
    value: Value,
    _marker: PhantomData<fn() -> M>,
}

impl<M> std::fmt::Debug for Set<M> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Set")
            .field("column", &self.column)
            .field("value", &self.value)
            .finish()
    }
}

impl<M> Clone for Set<M> {
    fn clone(&self) -> Self {
        Self {
            column: self.column,
            value: self.value.clone(),
            _marker: PhantomData,
        }
    }
}

fn tenant_predicate<M: Model>(
    d: Dialect,
    tenant: &TenantContext,
    binds: &mut Vec<Value>,
) -> Result<Option<String>> {
    match tenant {
        TenantContext::Field(v) => {
            let c = M::META
                .columns
                .iter()
                .find(|c| c.tenant)
                .ok_or_else(|| Error::Denied("missing model tenant key".into()))?;
            binds.push(v.clone());
            Ok(Some(format!("{} = {}", d.quote(c.name), d.parameter(binds.len()))))
        }
        TenantContext::Schema(_) => Ok(None),
        TenantContext::Database { id } if !id.is_empty() => Ok(None),
        TenantContext::Global if !M::META.columns.iter().any(|c| c.tenant) => Ok(None),
        _ => Err(Error::Denied("tenant context required".into())),
    }
}

/// Fluent, LINQ-style query builder for a `DxModel` `M`.
pub struct QueryBuilder<M: Model> {
    predicates: Vec<Expr<M>>,
    orders: Vec<OrderBy<M>>,
    limit: Option<u64>,
    offset: Option<u64>,
    _marker: PhantomData<fn() -> M>,
}

impl<M: Model> std::fmt::Debug for QueryBuilder<M> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QueryBuilder")
            .field("predicates", &self.predicates)
            .field("orders", &self.orders)
            .field("limit", &self.limit)
            .field("offset", &self.offset)
            .finish()
    }
}

impl<M: Model> Clone for QueryBuilder<M> {
    fn clone(&self) -> Self {
        Self {
            predicates: self.predicates.clone(),
            orders: self.orders.clone(),
            limit: self.limit,
            offset: self.offset,
            _marker: PhantomData,
        }
    }
}

impl<M: Model> Default for QueryBuilder<M> {
    fn default() -> Self {
        Self::new()
    }
}

impl<M: Model> QueryBuilder<M> {
    pub fn new() -> Self {
        Self {
            predicates: Vec::new(),
            orders: Vec::new(),
            limit: None,
            offset: None,
            _marker: PhantomData,
        }
    }

    pub fn filter(mut self, expr: Expr<M>) -> Self {
        self.predicates.push(expr);
        self
    }

    pub fn r#where(self, expr: Expr<M>) -> Self {
        self.filter(expr)
    }

    pub fn order_by(mut self, order: OrderBy<M>) -> Self {
        self.orders.push(order);
        self
    }

    pub fn order_by_asc<T>(self, col: Col<M, T>) -> Self {
        self.order_by(col.asc())
    }

    pub fn order_by_desc<T>(self, col: Col<M, T>) -> Self {
        self.order_by(col.desc())
    }

    pub fn limit(mut self, limit: u64) -> Self {
        self.limit = Some(limit);
        self
    }

    pub fn offset(mut self, offset: u64) -> Self {
        self.offset = Some(offset);
        self
    }

    fn write_where(
        &self,
        buf: &mut String,
        d: Dialect,
        tenant: &TenantContext,
        binds: &mut Vec<Value>,
    ) -> Result<bool> {
        let mut count = 0usize;
        if let Some(tp) = tenant_predicate::<M>(d, tenant, binds)? {
            buf.push_str(" WHERE ");
            buf.push_str(&tp);
            count += 1;
        }
        for p in &self.predicates {
            if count == 0 {
                buf.push_str(" WHERE ");
            } else {
                buf.push_str(" AND ");
            }
            p.node.write_sql(buf, d, binds);
            count += 1;
        }
        Ok(count > 0)
    }

    pub fn build_select(&self, d: Dialect, tenant: &TenantContext) -> Result<Command> {
        let mut sql = String::with_capacity(64 + M::META.columns.len() * 18);
        sql.push_str("SELECT ");
        for (i, c) in M::META.columns.iter().enumerate() {
            if i > 0 {
                sql.push_str(", ");
            }
            push_quoted(&mut sql, d, c.name);
        }
        self.finish_select(sql, d, tenant)
    }

    pub fn build_project<P: Project<M>>(
        &self,
        projection: &P,
        d: Dialect,
        tenant: &TenantContext,
    ) -> Result<Command> {
        let mut operands = Vec::new();
        projection.operands(&mut operands);
        let mut sql = String::with_capacity(64 + operands.len() * 24);
        sql.push_str("SELECT ");
        for (i, operand) in operands.iter().enumerate() {
            if i > 0 {
                sql.push_str(", ");
            }
            operand.write(&mut sql, d);
            sql.push_str(" AS ");
            push_quoted(&mut sql, d, &format!("c{i}"));
        }
        self.finish_select(sql, d, tenant)
    }

    fn finish_select(&self, mut sql: String, d: Dialect, tenant: &TenantContext) -> Result<Command> {
        use std::fmt::Write as _;
        sql.push_str(" FROM ");
        if matches!(tenant, TenantContext::Global | TenantContext::Field(_)) {
            push_quoted(&mut sql, d, M::META.table);
        } else {
            sql.push_str(&tenant_table(d, M::META.table, tenant)?);
        }

        let mut binds = Vec::with_capacity(self.predicates.len() + 2);
        self.write_where(&mut sql, d, tenant, &mut binds)?;

        if !self.orders.is_empty() {
            sql.push_str(" ORDER BY ");
            for (i, o) in self.orders.iter().enumerate() {
                if i > 0 {
                    sql.push_str(", ");
                }
                o.column.write(&mut sql, d);
                sql.push_str(match o.direction {
                    Direction::Asc => " ASC",
                    Direction::Desc => " DESC",
                });
            }
        }

        if self.limit.is_some() || self.offset.is_some() {
            match d {
                Dialect::Mssql => {
                    if self.orders.is_empty() {
                        sql.push_str(" ORDER BY ");
                        if let Some(pk) = M::META.columns.iter().find(|c| c.primary) {
                            push_quoted(&mut sql, d, pk.name);
                        } else {
                            sql.push_str("(SELECT NULL)");
                        }
                    }
                    let off = self.offset.unwrap_or(0);
                    let _ = write!(sql, " OFFSET {off} ROWS");
                    if let Some(lim) = self.limit {
                        let _ = write!(sql, " FETCH NEXT {lim} ROWS ONLY");
                    }
                }
                Dialect::Sqlite | Dialect::Postgres => {
                    if let Some(lim) = self.limit {
                        let _ = write!(sql, " LIMIT {lim}");
                    } else if d == Dialect::Sqlite {
                        sql.push_str(" LIMIT -1");
                    }
                    if let Some(off) = self.offset {
                        let _ = write!(sql, " OFFSET {off}");
                    }
                }
            }
        }
        Ok(Command::scoped(sql, binds, d, tenant))
    }

    /// Compiles a dialect-specific `SELECT COUNT(*) AS cnt` command.
    pub fn build_count(&self, d: Dialect, tenant: &TenantContext) -> Result<Command> {
        let mut sql = String::with_capacity(96);
        sql.push_str("SELECT COUNT(*) AS ");
        push_quoted(&mut sql, d, "cnt");
        sql.push_str(" FROM ");
        if matches!(tenant, TenantContext::Global | TenantContext::Field(_)) {
            push_quoted(&mut sql, d, M::META.table);
        } else {
            sql.push_str(&tenant_table(d, M::META.table, tenant)?);
        }
        let mut binds = Vec::with_capacity(self.predicates.len() + 1);
        self.write_where(&mut sql, d, tenant, &mut binds)?;
        Ok(Command::scoped(sql, binds, d, tenant))
    }

    /// Compiles a dialect-specific `DELETE FROM ... WHERE ...` command.
    pub fn build_delete(&self, d: Dialect, tenant: &TenantContext) -> Result<Command> {
        let mut sql = String::with_capacity(96);
        sql.push_str("DELETE FROM ");
        if matches!(tenant, TenantContext::Global | TenantContext::Field(_)) {
            push_quoted(&mut sql, d, M::META.table);
        } else {
            sql.push_str(&tenant_table(d, M::META.table, tenant)?);
        }
        let mut binds = Vec::with_capacity(self.predicates.len() + 1);
        if !self.write_where(&mut sql, d, tenant, &mut binds)? {
            return Err(Error::Validation(
                "delete_where requires at least one filter predicate".into(),
            ));
        }
        Ok(Command::scoped(sql, binds, d, tenant))
    }
}

/// Fluent, LINQ-style partial `UPDATE` builder for a `DxModel` `M`.
pub struct UpdateBuilder<M: Model> {
    sets: Vec<Set<M>>,
    predicates: Vec<Expr<M>>,
    _marker: PhantomData<fn() -> M>,
}

impl<M: Model> std::fmt::Debug for UpdateBuilder<M> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UpdateBuilder")
            .field("sets", &self.sets)
            .field("predicates", &self.predicates)
            .finish()
    }
}

impl<M: Model> Clone for UpdateBuilder<M> {
    fn clone(&self) -> Self {
        Self {
            sets: self.sets.clone(),
            predicates: self.predicates.clone(),
            _marker: PhantomData,
        }
    }
}

impl<M: Model> Default for UpdateBuilder<M> {
    fn default() -> Self {
        Self::new()
    }
}

impl<M: Model> UpdateBuilder<M> {
    pub fn new() -> Self {
        Self {
            sets: Vec::new(),
            predicates: Vec::new(),
            _marker: PhantomData,
        }
    }

    pub fn set(mut self, assignment: Set<M>) -> Self {
        self.sets.push(assignment);
        self
    }

    pub fn filter(mut self, expr: Expr<M>) -> Self {
        self.predicates.push(expr);
        self
    }

    pub fn r#where(self, expr: Expr<M>) -> Self {
        self.filter(expr)
    }

    pub fn build(&self, d: Dialect, tenant: &TenantContext) -> Result<Command> {
        if self.sets.is_empty() {
            return Err(Error::Validation("update requires at least one SET clause".into()));
        }
        let mut sql = String::with_capacity(96 + self.sets.len() * 24);
        sql.push_str("UPDATE ");
        if matches!(tenant, TenantContext::Global | TenantContext::Field(_)) {
            push_quoted(&mut sql, d, M::META.table);
        } else {
            sql.push_str(&tenant_table(d, M::META.table, tenant)?);
        }
        sql.push_str(" SET ");
        let mut binds = Vec::with_capacity(self.sets.len() + self.predicates.len() + 1);
        for (i, s) in self.sets.iter().enumerate() {
            if i > 0 {
                sql.push_str(", ");
            }
            binds.push(s.value.clone());
            push_quoted(&mut sql, d, s.column);
            sql.push_str(" = ");
            push_param(&mut sql, d, binds.len());
        }
        let mut count = 0usize;
        if let Some(tp) = tenant_predicate::<M>(d, tenant, &mut binds)? {
            sql.push_str(" WHERE ");
            sql.push_str(&tp);
            count += 1;
        }
        for p in &self.predicates {
            if count == 0 {
                sql.push_str(" WHERE ");
            } else {
                sql.push_str(" AND ");
            }
            p.node.write_sql(&mut sql, d, &mut binds);
            count += 1;
        }
        if count == 0 {
            return Err(Error::Validation(
                "update_where requires at least one filter predicate".into(),
            ));
        }
        Ok(Command::scoped(sql, binds, d, tenant))
    }
}
