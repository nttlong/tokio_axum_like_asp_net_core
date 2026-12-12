//! Shared SQL/DSL frontend and neutral AST used by macros and optional runtime syntax.
pub mod dsl;
use dx_core::{Dialect, Purpose};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Field {
    pub table: String,
    pub occurrence: String,
    pub column: String,
    pub nullable: bool,
}
#[derive(Clone, Debug)]
pub enum Expr {
    Field(Field),
    Number(i64),
    Text(String),
    Bool(bool),
    Param(String),
    Binary(Box<Expr>, String, Box<Expr>),
    Unary(String, Box<Expr>),
    Function(String, Vec<Expr>),
    Case(Vec<(Expr, Expr)>, Box<Expr>),
    Star,
}
#[derive(Clone, Debug)]
pub struct Projection {
    pub alias: String,
    pub expr: Expr,
}
#[derive(Clone, Debug)]
pub struct Source {
    pub table: String,
    pub alias: String,
    pub derived: Option<Box<Query>>,
    pub nullable: bool,
}
#[derive(Clone, Debug)]
pub struct Join {
    pub source: Source,
    pub left: bool,
    pub right: bool,
    pub on: Expr,
}
#[derive(Clone, Debug)]
pub struct Query {
    pub outputs: Vec<Projection>,
    pub source: Source,
    pub joins: Vec<Join>,
    pub predicate: Option<Expr>,
    pub groups: Vec<Expr>,
    pub having: Option<Expr>,
    pub auto_group: bool,
    pub distinct: bool,
}
#[derive(Clone, Debug)]
pub struct Artifact {
    pub query: Query,
    pub sql: [String; 3],
    pub schema_sql: [Vec<String>; 3],
    pub tables: Vec<(String, String)>,
    pub access: Vec<(Field, Purpose)>,
    pub parameters: Vec<(String, Expr)>,
    pub tenant: Option<String>,
    pub fingerprint: u64,
    pub normalized: BTreeMap<String, String>,
}

#[derive(Clone, Debug, PartialEq)]
enum Token {
    Ident(String),
    Quoted(String),
    Param(String),
    Number(i64),
    Text(String),
    Sym(String),
}
#[derive(Clone, Copy, Debug)]
pub struct Quote {
    pub open: char,
    pub close: char,
}
impl Quote {
    pub fn new(s: &str) -> Result<Self, String> {
        let chars = s.chars().collect::<Vec<_>>();
        let (open, close) = match chars.as_slice() {
            [] => ('`', '`'),
            [c] => (*c, if *c == '[' { ']' } else { *c }),
            [a, b] => (*a, *b),
            _ => return Err("quote must contain one or two ASCII delimiters".into()),
        };
        if !open.is_ascii()
            || !close.is_ascii()
            || open.is_alphanumeric()
            || close.is_alphanumeric()
            || "' ;():+-*/=<>!".contains(open)
            || "' ;():+-*/=<>!".contains(close)
        {
            return Err("invalid identifier delimiters".into());
        }
        Ok(Self { open, close })
    }
}
fn lex(sql: &str, quote: Quote) -> Result<Vec<Token>, String> {
    if sql.len() > 65536 {
        return Err("query exceeds 64 KiB".into());
    }
    let c = sql.chars().collect::<Vec<_>>();
    let mut i = 0;
    let mut out = Vec::new();
    while i < c.len() {
        let ch = c[i];
        if ch.is_whitespace() {
            i += 1;
            continue;
        }
        if (ch == '-' && c.get(i + 1) == Some(&'-')) || (ch == '/' && c.get(i + 1) == Some(&'/')) {
            i += 2;
            while i < c.len() && c[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if ch == '/' && c.get(i + 1) == Some(&'*') {
            i += 2;
            let start = i;
            while i + 1 < c.len() && !(c[i] == '*' && c[i + 1] == '/') {
                i += 1;
            }
            if i + 1 >= c.len() {
                return Err(format!("unterminated comment at {start}"));
            }
            i += 2;
            continue;
        }
        if ch == '{' && c.get(i + 1) == Some(&'{') {
            i += 2;
            let start = i;
            while i < c.len() && (c[i].is_ascii_alphanumeric() || c[i] == '_') {
                i += 1;
            }
            if i == start || c.get(i) != Some(&'}') || c.get(i + 1) != Some(&'}') {
                return Err("invalid {{parameter}}".into());
            }
            out.push(Token::Param(c[start..i].iter().collect()));
            i += 2;
        } else if ch == quote.open || ch == '`' || ch == '[' || ch == '"' {
            let end = if ch == quote.open {
                quote.close
            } else if ch == '[' {
                ']'
            } else {
                ch
            };
            i += 1;
            let mut value = String::new();
            let start = i;
            let mut closed = false;
            while i < c.len() {
                if c[i] == end {
                    if c.get(i + 1) == Some(&end) {
                        value.push(end);
                        i += 2;
                    } else {
                        i += 1;
                        closed = true;
                        break;
                    }
                } else {
                    value.push(c[i]);
                    i += 1;
                }
            }
            if !closed || value.is_empty() {
                return Err(format!("empty or unterminated identifier at {start}"));
            }
            out.push(Token::Quoted(value));
        } else if ch == '\'' {
            i += 1;
            let mut s = String::new();
            let mut closed = false;
            while i < c.len() {
                if c[i] == '\'' {
                    if c.get(i + 1) == Some(&'\'') {
                        s.push('\'');
                        i += 2;
                    } else {
                        i += 1;
                        closed = true;
                        break;
                    }
                } else {
                    s.push(c[i]);
                    i += 1;
                }
            }
            if !closed {
                return Err("unterminated string".into());
            }
            out.push(Token::Text(s));
        } else if ch == ':' || ch == '@' {
            i += 1;
            let start = i;
            while i < c.len() && (c[i].is_alphanumeric() || c[i] == '_') {
                i += 1;
            }
            if i == start {
                return Err("empty parameter".into());
            }
            out.push(Token::Param(c[start..i].iter().collect()));
        } else if ch.is_ascii_digit() {
            let start = i;
            while i < c.len() && c[i].is_ascii_digit() {
                i += 1;
            }
            out.push(Token::Number(
                c[start..i]
                    .iter()
                    .collect::<String>()
                    .parse()
                    .map_err(|_| "integer literal overflow")?,
            ));
        } else if ch.is_alphabetic() || ch == '_' {
            let start = i;
            i += 1;
            while i < c.len() && (c[i].is_alphanumeric() || c[i] == '_') {
                i += 1;
            }
            out.push(Token::Ident(c[start..i].iter().collect()));
        } else if "(),.*+-/=<>!;".contains(ch) {
            let mut s = ch.to_string();
            i += 1;
            if i < c.len() && matches!(s.as_str(), "<" | ">" | "!") && matches!(c[i], '=' | '>') {
                s.push(c[i]);
                i += 1;
            }
            out.push(Token::Sym(s));
        } else {
            return Err(format!("unexpected character {ch:?} at character {i}"));
        }
        if out.len() > 16384 {
            return Err("token limit exceeded".into());
        }
    }
    Ok(out)
}
struct Parser {
    tokens: Vec<Token>,
    pos: usize,
    depth: usize,
}
impl Parser {
    fn is(&self, s: &str) -> bool {
        matches!(self.tokens.get(self.pos),Some(Token::Ident(v)) if v.eq_ignore_ascii_case(s))
            || matches!(self.tokens.get(self.pos),Some(Token::Sym(v)) if v==s)
    }
    fn eat(&mut self, s: &str) -> bool {
        if self.is(s) {
            self.pos += 1;
            true
        } else {
            false
        }
    }
    fn expect(&mut self, s: &str) -> Result<(), String> {
        if self.eat(s) {
            Ok(())
        } else {
            Err(format!("expected {s} at token {}", self.pos))
        }
    }
    fn ident(&mut self) -> Result<String, String> {
        match self.tokens.get(self.pos).cloned() {
            Some(Token::Ident(s) | Token::Quoted(s)) => {
                self.pos += 1;
                Ok(s)
            }
            _ => Err(format!("expected identifier at token {}", self.pos)),
        }
    }
    fn query(&mut self) -> Result<Query, String> {
        self.depth += 1;
        if self.depth > 32 {
            return Err("query nesting exceeds 32".into());
        }
        self.expect("SELECT")?;
        let distinct = self.eat("DISTINCT");
        let mut outputs = Vec::new();
        loop {
            let expr = self.expr(0, 0)?;
            let alias = if self.eat("AS") {
                self.ident()?
            } else if let Expr::Field(f) = &expr {
                f.column.clone()
            } else {
                return Err(
                    "computed projections require AS alias; wildcard projection unsupported".into(),
                );
            };
            if outputs.iter().any(|p: &Projection| p.alias == alias) {
                return Err("duplicate output alias".into());
            }
            outputs.push(Projection { alias, expr });
            if !self.eat(",") {
                break;
            }
        }
        self.expect("FROM")?;
        let mut source = self.source(false)?;
        let mut joins: Vec<Join> = Vec::new();
        while self.is("LEFT")
            || self.is("RIGHT")
            || self.is("FULL")
            || self.is("INNER")
            || self.is("JOIN")
        {
            let (left, right) = if self.eat("LEFT") {
                (true, false)
            } else if self.eat("RIGHT") {
                (false, true)
            } else if self.eat("FULL") {
                (true, true)
            } else {
                self.eat("INNER");
                (false, false)
            };
            if left || right {
                self.eat("OUTER");
            }
            self.expect("JOIN")?;
            let joined = self.source(left)?;
            self.expect("ON")?;
            let on = self.expr(0, 0)?;
            if right {
                source.nullable = true;
                for j in &mut joins {
                    j.source.nullable = true;
                }
            }
            joins.push(Join {
                source: joined,
                left,
                right,
                on,
            });
        }
        let predicate = if self.eat("WHERE") {
            Some(self.expr(0, 0)?)
        } else {
            None
        };
        let mut groups = Vec::new();
        let explicit = self.eat("GROUP");
        if explicit {
            self.expect("BY")?;
            loop {
                groups.push(self.expr(0, 0)?);
                if !self.eat(",") {
                    break;
                }
            }
        }
        let having = if self.eat("HAVING") {
            Some(self.expr(0, 0)?)
        } else {
            None
        };
        let mut q = Query {
            outputs,
            source,
            joins,
            predicate,
            groups,
            having,
            auto_group: false,
            distinct,
        };
        normalize_query(&mut q, explicit)?;
        self.depth -= 1;
        Ok(q)
    }
    fn source(&mut self, nullable: bool) -> Result<Source, String> {
        if self.eat("(") {
            let query = self.query()?;
            self.expect(")")?;
            self.eat("AS");
            let alias = self.ident()?;
            Ok(Source {
                table: String::new(),
                alias,
                derived: Some(Box::new(query)),
                nullable,
            })
        } else {
            let table = self.ident()?;
            if self.is(".") {
                return Err(
                    "physical schema-qualified input unsupported; use tenant routing".into(),
                );
            }
            let alias = if self.eat("AS")
                || matches!(self.tokens.get(self.pos), Some(Token::Quoted(_)))
                || matches!(self.tokens.get(self.pos), Some(Token::Ident(n)) if !["WHERE","GROUP","HAVING","LEFT","RIGHT","FULL","INNER","JOIN","ON","ORDER","LIMIT"].contains(&n.to_uppercase().as_str()))
            {
                self.ident()?
            } else {
                table.clone()
            };
            Ok(Source {
                table,
                alias,
                derived: None,
                nullable,
            })
        }
    }
    fn expr(&mut self, min: u8, depth: usize) -> Result<Expr, String> {
        if depth > 64 {
            return Err("expression depth exceeds 64".into());
        }
        let mut lhs = if self.eat("CASE") {
            let mut arms = Vec::new();
            while self.eat("WHEN") {
                let condition = self.expr(0, depth + 1)?;
                self.expect("THEN")?;
                let value = self.expr(0, depth + 1)?;
                arms.push((condition, value));
            }
            if arms.is_empty() {
                return Err("CASE requires WHEN".into());
            }
            self.expect("ELSE")?;
            let otherwise = self.expr(0, depth + 1)?;
            self.expect("END")?;
            Expr::Case(arms, Box::new(otherwise))
        } else if self.eat("(") {
            let e = self.expr(0, depth + 1)?;
            self.expect(")")?;
            e
        } else if self.eat("NOT") {
            Expr::Unary("NOT".into(), Box::new(self.expr(7, depth + 1)?))
        } else if self.eat("-") {
            Expr::Unary("-".into(), Box::new(self.expr(7, depth + 1)?))
        } else {
            let token = self
                .tokens
                .get(self.pos)
                .cloned()
                .ok_or("unexpected end of expression")?;
            self.pos += 1;
            let quoted = matches!(token, Token::Quoted(_));
            match token {
                Token::Number(v) => Expr::Number(v),
                Token::Text(s) => Expr::Text(s),
                Token::Param(p) => Expr::Param(p),
                Token::Sym(s) if s == "*" => Expr::Star,
                Token::Ident(name) | Token::Quoted(name) => {
                    if !quoted
                        && (name.eq_ignore_ascii_case("true") || name.eq_ignore_ascii_case("false"))
                    {
                        Expr::Bool(name.eq_ignore_ascii_case("true"))
                    } else if self.eat("(") {
                        let mut name = name.to_uppercase();
                        if ![
                            "SUM", "COUNT", "MIN", "MAX", "AVG", "COALESCE", "ISNULL", "IF",
                        ]
                        .contains(&name.as_str())
                        {
                            return Err(format!("unsupported function {name}"));
                        }
                        let mut args = Vec::new();
                        if !self.eat(")") {
                            loop {
                                args.push(self.expr(0, depth + 1)?);
                                if self.eat(")") {
                                    break;
                                }
                                self.expect(",")?;
                            }
                        }
                        if name == "ISNULL" {
                            if args.len() != 2 {
                                return Err("ISNULL expects two arguments".into());
                            }
                            name = "COALESCE".into();
                        }
                        if name == "IF" {
                            if args.len() != 3 {
                                return Err("IF expects three arguments".into());
                            }
                            let other = args.pop().unwrap();
                            let value = args.pop().unwrap();
                            let guard = args.pop().unwrap();
                            Expr::Case(vec![(guard, value)], Box::new(other))
                        } else {
                            if (name == "COALESCE" && args.len() < 2)
                                || (name != "COALESCE" && args.len() != 1)
                            {
                                return Err("invalid function arity".into());
                            }
                            Expr::Function(name, args)
                        }
                    } else {
                        let (occurrence, column) = if self.eat(".") {
                            (name, self.ident()?)
                        } else {
                            (String::new(), name)
                        };
                        Expr::Field(Field {
                            table: String::new(),
                            occurrence,
                            column,
                            nullable: false,
                        })
                    }
                }
                _ => return Err(format!("unexpected expression token {}", self.pos - 1)),
            }
        };
        loop {
            let op = match self.tokens.get(self.pos) {
                Some(Token::Ident(s))
                    if s.eq_ignore_ascii_case("AND") || s.eq_ignore_ascii_case("OR") =>
                {
                    s.to_uppercase()
                }
                Some(Token::Sym(s))
                    if ["=", "<>", "!=", ">", "<", ">=", "<=", "+", "-", "*", "/"]
                        .contains(&s.as_str()) =>
                {
                    s.clone()
                }
                _ => break,
            };
            let prec = match op.as_str() {
                "OR" => 1,
                "AND" => 2,
                "=" | "<>" | "!=" | ">" | "<" | ">=" | "<=" => 3,
                "+" | "-" => 4,
                _ => 5,
            };
            if prec < min {
                break;
            }
            self.pos += 1;
            let rhs = self.expr(prec + 1, depth + 1)?;
            lhs = Expr::Binary(Box::new(lhs), op, Box::new(rhs));
        }
        Ok(lhs)
    }
}
fn sources(q: &Query) -> Vec<&Source> {
    std::iter::once(&q.source)
        .chain(q.joins.iter().map(|j| &j.source))
        .collect()
}
fn resolve_expr(expr: &mut Expr, ss: &[&Source]) -> Result<(), String> {
    match expr {
        Expr::Field(f) => {
            let s = if f.occurrence.is_empty() {
                if ss.len() != 1 {
                    return Err("unqualified column in multi-source query".into());
                }
                ss[0]
            } else {
                *ss.iter()
                    .find(|s| s.alias == f.occurrence)
                    .ok_or_else(|| format!("unknown source alias {}", f.occurrence))?
            };
            f.occurrence = s.alias.clone();
            f.nullable = s.nullable;
            if let Some(q) = &s.derived {
                let p = q
                    .outputs
                    .iter()
                    .find(|p| p.alias == f.column)
                    .ok_or("unknown derived output alias")?;
                // Preserve derived output expression for metadata via lookup, keep SQL scope reference.
                f.table = format!("@derived:{}", s.alias);
                let _ = p;
            } else {
                f.table = s.table.clone();
            }
        }
        Expr::Binary(a, _, b) => {
            resolve_expr(a, ss)?;
            resolve_expr(b, ss)?;
        }
        Expr::Unary(_, e) => resolve_expr(e, ss)?,
        Expr::Function(_, args) => {
            for a in args {
                resolve_expr(a, ss)?;
            }
        }
        Expr::Case(arms, other) => {
            for (a, b) in arms {
                resolve_expr(a, ss)?;
                resolve_expr(b, ss)?;
            }
            resolve_expr(other, ss)?;
        }
        _ => (),
    };
    Ok(())
}
fn resolve(q: &mut Query) -> Result<(), String> {
    let source = q.source.clone();
    let joins = q.joins.clone();
    let ss = std::iter::once(&source)
        .chain(joins.iter().map(|j| &j.source))
        .collect::<Vec<_>>();
    let mut names = BTreeSet::new();
    for s in &ss {
        if !names.insert(&s.alias) {
            return Err("duplicate source alias".into());
        }
    }
    for p in &mut q.outputs {
        resolve_expr(&mut p.expr, &ss)?;
    }
    for j in &mut q.joins {
        resolve_expr(&mut j.on, &ss)?;
    }
    if let Some(e) = &mut q.predicate {
        resolve_expr(e, &ss)?;
    }
    for e in &mut q.groups {
        resolve_expr(e, &ss)?;
    }
    if let Some(e) = &mut q.having {
        resolve_expr(e, &ss)?;
    }
    Ok(())
}
pub fn expanded(expr: &Expr, q: &Query) -> Expr {
    match expr {
        Expr::Field(f) if f.table.starts_with("@derived:") => {
            let s = sources(q)
                .into_iter()
                .find(|s| s.alias == f.occurrence)
                .expect("resolved source");
            let inner = s.derived.as_ref().expect("derived");
            let e = &inner
                .outputs
                .iter()
                .find(|p| p.alias == f.column)
                .expect("derived output")
                .expr;
            expanded(e, inner)
        }
        Expr::Binary(a, o, b) => Expr::Binary(
            Box::new(expanded(a, q)),
            o.clone(),
            Box::new(expanded(b, q)),
        ),
        Expr::Unary(o, e) => Expr::Unary(o.clone(), Box::new(expanded(e, q))),
        Expr::Function(n, args) => {
            Expr::Function(n.clone(), args.iter().map(|a| expanded(a, q)).collect())
        }
        Expr::Case(arms, other) => Expr::Case(
            arms.iter()
                .map(|(a, b)| (expanded(a, q), expanded(b, q)))
                .collect(),
            Box::new(expanded(other, q)),
        ),
        _ => expr.clone(),
    }
}
pub fn fields(e: &Expr) -> Vec<Field> {
    let mut out = Vec::new();
    collect_fields(e, &mut out);
    out.sort();
    out.dedup();
    out
}
fn collect_fields(e: &Expr, out: &mut Vec<Field>) {
    match e {
        Expr::Field(f) => out.push(f.clone()),
        Expr::Binary(a, _, b) => {
            collect_fields(a, out);
            collect_fields(b, out)
        }
        Expr::Unary(_, e) => collect_fields(e, out),
        Expr::Function(_, args) => {
            for a in args {
                collect_fields(a, out)
            }
        }
        Expr::Case(arms, other) => {
            for (a, b) in arms {
                collect_fields(a, out);
                collect_fields(b, out);
            }
            collect_fields(other, out)
        }
        _ => (),
    }
}
fn is_aggregate(n: &str) -> bool {
    ["SUM", "COUNT", "MIN", "MAX", "AVG"].contains(&n)
}
fn has_aggregate(e: &Expr) -> bool {
    match e {
        Expr::Function(n, args) => is_aggregate(n) || args.iter().any(has_aggregate),
        Expr::Binary(a, _, b) => has_aggregate(a) || has_aggregate(b),
        Expr::Unary(_, e) => has_aggregate(e),
        Expr::Case(arms, other) => {
            arms.iter()
                .any(|(a, b)| has_aggregate(a) || has_aggregate(b))
                || has_aggregate(other)
        }
        _ => false,
    }
}
fn group_keys(e: &Expr, out: &mut Vec<Expr>) {
    if let Expr::Binary(a, op, b) = e
        && ["AND", "OR", "=", "<>", "!=", ">", "<", ">=", "<="].contains(&op.as_str())
    {
        group_keys(a, out);
        group_keys(b, out);
        return;
    }
    if let Expr::Unary(op, e) = e
        && op == "NOT"
    {
        group_keys(e, out);
        return;
    }
    if !has_aggregate(e) {
        if !fields(e).is_empty() {
            out.push(e.clone());
        }
        return;
    }
    match e {
        Expr::Binary(a, _, b) => {
            group_keys(a, out);
            group_keys(b, out)
        }
        Expr::Unary(_, e) => group_keys(e, out),
        Expr::Function(n, args) if !is_aggregate(n) => {
            for a in args {
                group_keys(a, out)
            }
        }
        Expr::Case(arms, other) => {
            for (a, b) in arms {
                group_keys(a, out);
                group_keys(b, out);
            }
            group_keys(other, out)
        }
        _ => (),
    }
}

fn render_expr(e: &Expr, d: Dialect, params: &[(String, Expr)]) -> Result<String, String> {
    Ok(match e {
        Expr::Field(f) => format!("{}.{}", d.quote(&f.occurrence), d.quote(&f.column)),
        Expr::Number(v) => v.to_string(),
        Expr::Text(s) => format!(
            "{}'{}'",
            if d == Dialect::Mssql { "N" } else { "" },
            s.replace('\'', "''")
        ),
        Expr::Bool(b) if d == Dialect::Postgres => b.to_string().to_uppercase(),
        Expr::Bool(b) => {
            if *b {
                "1".into()
            } else {
                "0".into()
            }
        }
        Expr::Param(name) => {
            let n = params.iter().position(|(p, _)| p == name).ok_or_else(|| {
                format!("parameter {name} requires a field comparison for type inference")
            })?;
            d.parameter(n + 1)
        }
        Expr::Binary(a, op, b) => format!(
            "({} {} {})",
            render_expr(a, d, params)?,
            if op == "!=" { "<>" } else { op },
            render_expr(b, d, params)?
        ),
        Expr::Unary(op, e) => format!("({op} {})", render_expr(e, d, params)?),
        Expr::Case(arms, other) => {
            let mut s = "CASE".to_string();
            for (a, b) in arms {
                s.push_str(&format!(
                    " WHEN {} THEN {}",
                    render_predicate(a, d, params)?,
                    render_expr(b, d, params)?
                ));
            }
            s.push_str(&format!(" ELSE {} END", render_expr(other, d, params)?));
            s
        }
        Expr::Function(n, args) => {
            let args = args
                .iter()
                .map(|a| render_expr(a, d, params))
                .collect::<Result<Vec<_>, _>>()?
                .join(", ");
            if n == "SUM" {
                format!("CAST(SUM(CAST({args} AS BIGINT)) AS BIGINT)")
            } else if n == "COUNT" && d == Dialect::Mssql {
                format!("COUNT_BIG({args})")
            } else if n == "AVG" {
                return Err("AVG portable decimal semantics are not implemented".into());
            } else {
                format!("{n}({args})")
            }
        }
        Expr::Star => "*".into(),
    })
}
const SCHEMA_SLOT: &str = "\u{1e}DX_SCHEMA\u{1f}";
fn render_source(
    s: &Source,
    d: Dialect,
    params: &[(String, Expr)],
    tenant: Option<&str>,
    schema: bool,
) -> Result<String, String> {
    let base = if let Some(q) = &s.derived {
        format!("({})", render_query(q, d, params, tenant, schema)?)
    } else if let Some(key) = tenant {
        let p = params
            .iter()
            .position(|(n, _)| n == "__dx_tenant")
            .ok_or("tenant slot missing")?;
        format!(
            "(SELECT * FROM {} WHERE {} = {})",
            format_args!(
                "{}{}",
                if schema { SCHEMA_SLOT } else { "" },
                d.quote(&s.table)
            ),
            d.quote(key),
            d.parameter(p + 1)
        )
    } else {
        format!(
            "{}{}",
            if schema { SCHEMA_SLOT } else { "" },
            d.quote(&s.table)
        )
    };
    Ok(format!("{base} AS {}", d.quote(&s.alias)))
}
fn render_query(
    q: &Query,
    d: Dialect,
    params: &[(String, Expr)],
    tenant: Option<&str>,
    schema: bool,
) -> Result<String, String> {
    render_with_hidden(q, d, params, tenant, &[], schema)
}
fn render_with_hidden(
    q: &Query,
    d: Dialect,
    params: &[(String, Expr)],
    tenant: Option<&str>,
    hidden: &[(String, Field)],
    schema: bool,
) -> Result<String, String> {
    let mut outputs = q
        .outputs
        .iter()
        .map(|p| {
            Ok(format!(
                "{} AS {}",
                render_expr(&p.expr, d, params)?,
                d.quote(&p.alias)
            ))
        })
        .collect::<Result<Vec<_>, String>>()?;
    for (alias, f) in hidden {
        outputs.push(format!(
            "{}.{} AS {}",
            d.quote(&f.occurrence),
            d.quote(&format!("__dx_norm_{}", f.column)),
            d.quote(alias)
        ));
    }
    let mut sql = format!(
        "SELECT {}{} FROM {}",
        if q.distinct { "DISTINCT " } else { "" },
        outputs.join(", "),
        render_source(&q.source, d, params, tenant, schema)?
    );
    for j in &q.joins {
        sql.push_str(&format!(
            " {} JOIN {} ON {}",
            if j.left && j.right {
                "FULL"
            } else if j.right {
                "RIGHT"
            } else if j.left {
                "LEFT"
            } else {
                "INNER"
            },
            render_source(&j.source, d, params, tenant, schema)?,
            render_predicate(&j.on, d, params)?
        ));
    }
    if let Some(e) = &q.predicate {
        sql.push_str(&format!(" WHERE {}", render_predicate(e, d, params)?));
    }
    if !q.groups.is_empty() {
        sql.push_str(" GROUP BY ");
        sql.push_str(
            &q.groups
                .iter()
                .map(|e| render_expr(e, d, params))
                .collect::<Result<Vec<_>, _>>()?
                .join(", "),
        );
    }
    if let Some(e) = &q.having {
        sql.push_str(&format!(" HAVING {}", render_predicate(e, d, params)?));
    }
    Ok(sql)
}
fn gather_params(e: &Expr, q: &Query, out: &mut BTreeMap<String, Expr>) -> Result<(), String> {
    match e {
        Expr::Binary(a, _, b) => {
            if let Expr::Param(n) = a.as_ref() {
                out.entry(n.clone()).or_insert_with(|| expanded(b, q));
            }
            if let Expr::Param(n) = b.as_ref() {
                out.entry(n.clone()).or_insert_with(|| expanded(a, q));
            }
            gather_params(a, q, out)?;
            gather_params(b, q, out)?
        }
        Expr::Unary(_, e) => gather_params(e, q, out)?,
        Expr::Function(_, args) => {
            for a in args {
                gather_params(a, q, out)?
            }
        }
        Expr::Case(arms, other) => {
            for (a, b) in arms {
                gather_params(a, q, out)?;
                gather_params(b, q, out)?;
            }
            gather_params(other, q, out)?;
        }
        _ => (),
    };
    Ok(())
}
fn metadata(
    q: &Query,
    tables: &mut Vec<(String, String)>,
    access: &mut Vec<(Field, Purpose)>,
    params: &mut BTreeMap<String, Expr>,
) -> Result<(), String> {
    for s in sources(q) {
        if let Some(inner) = &s.derived {
            metadata(inner, tables, access, params)?;
        } else {
            tables.push((s.table.clone(), s.alias.clone()));
        }
    }
    let mut add = |e: &Expr, purpose| -> Result<(), String> {
        for f in fields(&expanded(e, q)) {
            access.push((f, purpose));
        }
        gather_params(e, q, params)
    };
    for p in &q.outputs {
        add(&p.expr, Purpose::Project)?;
        if has_aggregate(&p.expr) {
            add(&p.expr, Purpose::Aggregate)?;
        }
    }
    for j in &q.joins {
        add(&j.on, Purpose::Join)?;
    }
    if let Some(e) = &q.predicate {
        add(e, Purpose::Filter)?;
    }
    for e in &q.groups {
        add(e, Purpose::Group)?;
    }
    if let Some(e) = &q.having {
        add(e, Purpose::Filter)?;
    }
    Ok(())
}
pub fn compile(sql: &str, quote: &str, tenant: Option<&str>) -> Result<Artifact, String> {
    compile_normalized(sql, quote, tenant, &[])
}
pub fn compile_normalized(
    sql: &str,
    quote: &str,
    tenant: Option<&str>,
    normalized: &[String],
) -> Result<Artifact, String> {
    let tokens = lex(sql, Quote::new(quote)?)?;
    let mut parser = Parser {
        tokens,
        pos: 0,
        depth: 0,
    };
    let query = parser.query()?;
    parser.eat(";");
    if parser.pos != parser.tokens.len() {
        return Err(format!(
            "unsupported or trailing SQL at token {}",
            parser.pos
        ));
    }
    compile_query_normalized(query, tenant, normalized)
}

/// Render an analyzed AST through the same backend as proc-macro compilation.
pub fn compile_query_normalized(
    query: Query,
    tenant: Option<&str>,
    normalized: &[String],
) -> Result<Artifact, String> {
    let mut tables = Vec::new();
    let mut access = Vec::new();
    let mut params = BTreeMap::new();
    metadata(&query, &mut tables, &mut access, &mut params)?;
    if let Some(key) = tenant {
        if params.contains_key("__dx_tenant") {
            return Err("reserved tenant parameter in input".into());
        }
        let first = tables.first().ok_or("no table source")?;
        params.insert(
            "__dx_tenant".into(),
            Expr::Field(Field {
                table: first.0.clone(),
                occurrence: first.1.clone(),
                column: key.into(),
                nullable: false,
            }),
        );
        for (t, a) in &tables {
            access.push((
                Field {
                    table: t.clone(),
                    occurrence: a.clone(),
                    column: key.into(),
                    nullable: false,
                },
                Purpose::Filter,
            ));
        }
    }
    let mut hidden = Vec::new();
    let mut normalize_map = BTreeMap::new();
    for alias in normalized {
        if query.distinct || !query.groups.is_empty() {
            return Err(
                "normalized projection currently requires a non-grouped, non-distinct source field"
                    .into(),
            );
        }
        let out = query
            .outputs
            .iter()
            .find(|p| p.alias == *alias)
            .ok_or("unknown normalize output alias")?;
        if let Expr::Field(f) = &out.expr {
            if f.table.starts_with("@derived:") {
                return Err("normalized derived projection is not implemented".into());
            }
            let slot = format!("__dx_norm_{alias}");
            if query.outputs.iter().any(|o| o.alias == slot)
                || normalize_map.insert(alias.clone(), slot.clone()).is_some()
            {
                return Err("duplicate normalized alias".into());
            }
            hidden.push((slot, f.clone()));
        } else {
            return Err("normalize output must be a source column".into());
        }
    }
    let parameters = params.into_iter().collect::<Vec<_>>();
    let dialects = [Dialect::Mssql, Dialect::Postgres, Dialect::Sqlite];
    if format!("{query:?}").contains(SCHEMA_SLOT) {
        return Err("reserved schema compiler marker".into());
    }
    let mut schema_sql: [Vec<String>; 3] = std::array::from_fn(|_| Vec::new());
    let mut result = [String::new(), String::new(), String::new()];
    for (i, d) in dialects.into_iter().enumerate() {
        result[i] = render_with_hidden(&query, d, &parameters, tenant, &hidden, false)?;
        schema_sql[i] = render_with_hidden(&query, d, &parameters, tenant, &hidden, true)?
            .split(SCHEMA_SLOT)
            .map(str::to_owned)
            .collect();
    }
    let mut fingerprint = 0xcbf29ce484222325u64;
    for b in result.iter().flat_map(|s| s.bytes()) {
        fingerprint ^= b as u64;
        fingerprint = fingerprint.wrapping_mul(0x100000001b3);
    }
    // Fingerprints include the schema fragment format and each boundary, not only global SQL.
    fingerprint = (fingerprint ^ 2).wrapping_mul(0x100000001b3);
    for part in schema_sql.iter().flatten() {
        for b in (part.len() as u64)
            .to_le_bytes()
            .into_iter()
            .chain(part.bytes())
        {
            fingerprint = (fingerprint ^ b as u64).wrapping_mul(0x100000001b3);
        }
    }
    Ok(Artifact {
        query,
        sql: result,
        schema_sql,
        tables,
        access,
        parameters,
        tenant: tenant.map(str::to_string),
        fingerprint,
        normalized: normalize_map,
    })
}

fn conjuncts(e: Expr, out: &mut Vec<Expr>) {
    match e {
        Expr::Binary(a, op, b) if op == "AND" => {
            conjuncts(*a, out);
            conjuncts(*b, out);
        }
        _ => out.push(e),
    }
}
fn conjunction(items: Vec<Expr>) -> Option<Expr> {
    items
        .into_iter()
        .reduce(|a, b| Expr::Binary(Box::new(a), "AND".into(), Box::new(b)))
}
pub fn normalize_query(q: &mut Query, explicit: bool) -> Result<(), String> {
    check_query_budget(q, 0, &mut 0)?;
    // Expand earlier output aliases before resolving physical source fields.
    let mut prior = BTreeMap::new();
    for projection in &mut q.outputs {
        alias_expr(&mut projection.expr, &prior, 0)?;
        if prior
            .insert(projection.alias.clone(), projection.expr.clone())
            .is_some()
        {
            return Err("duplicate output alias".into());
        }
    }
    if let Some(e) = &mut q.predicate {
        alias_expr(e, &prior, 0)?;
    }
    if let Some(e) = &mut q.having {
        alias_expr(e, &prior, 0)?;
    }
    for e in &mut q.groups {
        alias_expr(e, &prior, 0)?;
    }
    check_query_budget(q, 0, &mut 0)?;
    resolve(q)?;
    let mut before = Vec::new();
    let mut after = Vec::new();
    if let Some(e) = q.predicate.take() {
        let mut all = Vec::new();
        conjuncts(e, &mut all);
        for e in all {
            if has_aggregate(&e) {
                after.push(e)
            } else {
                before.push(e)
            }
        }
    }
    if let Some(e) = q.having.take() {
        after.push(e);
    }
    q.predicate = conjunction(before);
    q.having = conjunction(after);
    let aggregate = q.outputs.iter().any(|p| has_aggregate(&p.expr))
        || q.having.as_ref().is_some_and(has_aggregate);
    if !explicit {
        q.groups.clear();
    }
    let mut required = Vec::new();
    if aggregate {
        for p in &q.outputs {
            group_keys(&p.expr, &mut required);
        }
        if let Some(e) = &q.having {
            group_keys(e, &mut required);
        }
    }
    let mut keys = q
        .groups
        .iter()
        .map(|e| format!("{e:?}"))
        .collect::<BTreeSet<_>>();
    for e in required {
        let key = format!("{e:?}");
        if explicit && !keys.contains(&key) {
            return Err("explicit GROUP BY does not cover projection/HAVING".into());
        }
        if !explicit && keys.insert(key) {
            q.groups.push(e);
        }
    }
    q.auto_group = !explicit && !q.groups.is_empty();
    Ok(())
}
fn alias_expr(e: &mut Expr, prior: &BTreeMap<String, Expr>, depth: usize) -> Result<(), String> {
    if depth > 64 {
        return Err("alias expression depth exceeded".into());
    }
    match e {
        Expr::Field(f) if f.occurrence.is_empty() && prior.contains_key(&f.column) => {
            check_expr_budget(&prior[&f.column], 0, &mut 0)?;
            *e = prior[&f.column].clone();
        }
        Expr::Binary(a, _, b) => {
            alias_expr(a, prior, depth + 1)?;
            alias_expr(b, prior, depth + 1)?;
        }
        Expr::Unary(_, e) => alias_expr(e, prior, depth + 1)?,
        Expr::Function(_, args) => {
            for e in args {
                alias_expr(e, prior, depth + 1)?;
            }
        }
        Expr::Case(arms, other) => {
            for (a, b) in arms {
                alias_expr(a, prior, depth + 1)?;
                alias_expr(b, prior, depth + 1)?;
            }
            alias_expr(other, prior, depth + 1)?;
        }
        _ => (),
    }
    Ok(())
}

fn check_expr_budget(e: &Expr, depth: usize, count: &mut usize) -> Result<(), String> {
    *count += 1;
    if depth > 64 || *count > 8192 {
        return Err("AST expression budget exceeded".into());
    }
    match e {
        Expr::Binary(a, _, b) => {
            check_expr_budget(a, depth + 1, count)?;
            check_expr_budget(b, depth + 1, count)?;
        }
        Expr::Unary(_, e) => check_expr_budget(e, depth + 1, count)?,
        Expr::Function(_, args) => {
            for e in args {
                check_expr_budget(e, depth + 1, count)?;
            }
        }
        Expr::Case(arms, other) => {
            for (a, b) in arms {
                check_expr_budget(a, depth + 1, count)?;
                check_expr_budget(b, depth + 1, count)?;
            }
            check_expr_budget(other, depth + 1, count)?;
        }
        _ => (),
    }
    Ok(())
}
fn check_query_budget(q: &Query, depth: usize, count: &mut usize) -> Result<(), String> {
    if depth > 16 || q.outputs.len() > 256 || q.joins.len() > 32 {
        return Err("AST query budget exceeded".into());
    }
    for p in &q.outputs {
        check_expr_budget(&p.expr, 0, count)?;
    }
    for j in &q.joins {
        check_expr_budget(&j.on, 0, count)?;
    }
    if let Some(e) = &q.predicate {
        check_expr_budget(e, 0, count)?;
    }
    if let Some(e) = &q.having {
        check_expr_budget(e, 0, count)?;
    }
    for e in &q.groups {
        check_expr_budget(e, 0, count)?;
    }
    for s in sources(q) {
        if let Some(inner) = &s.derived {
            check_query_budget(inner, depth + 1, count)?;
        }
    }
    Ok(())
}

fn render_predicate(e: &Expr, d: Dialect, params: &[(String, Expr)]) -> Result<String, String> {
    if d != Dialect::Mssql {
        return render_expr(e, d, params);
    }
    match e {
        Expr::Field(_) | Expr::Bool(_) | Expr::Param(_) => {
            Ok(format!("({} = 1)", render_expr(e, d, params)?))
        }
        Expr::Binary(a, op, b) if op == "AND" || op == "OR" => Ok(format!(
            "({} {op} {})",
            render_predicate(a, d, params)?,
            render_predicate(b, d, params)?
        )),
        Expr::Unary(op, e) if op == "NOT" => {
            Ok(format!("(NOT {})", render_predicate(e, d, params)?))
        }
        _ => render_expr(e, d, params),
    }
}

/// Bounded SQL entry point used by runtime syntax, separate from macro input limits.
pub fn analyze_runtime_sql(sql: &str, quotes: &str) -> Result<Query, String> {
    let tokens = lex(sql, Quote::new(quotes)?)?;
    if tokens.len() > 4096 {
        return Err("runtime SQL token limit exceeded".into());
    }
    let mut p = Parser {
        tokens,
        pos: 0,
        depth: 0,
    };
    let q = p.query()?;
    p.eat(";");
    if p.pos != p.tokens.len() {
        return Err("unsupported trailing SQL".into());
    }
    Ok(q)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn quote_profiles_and_lineage() {
        let a=compile("SELECT [e].[salary] + [b].[amount] AS [Total pay] FROM [employees] AS [e] LEFT JOIN [bonus] AS [b] ON [e].[id] = [b].[employee_id]","[]",Some("tenant_id")).unwrap();
        assert_eq!(fields(&a.query.outputs[0].expr).len(), 2);
        assert!(a.sql[0].contains("[Total pay]"));
        assert!(a.sql[1].contains("\"Total pay\""));
        assert!(a.sql[0].contains("[bonus] WHERE [tenant_id]"));
    }
    #[test]
    fn auto_group() {
        let a = compile(
            "SELECT e.department AS department, SUM(e.salary) AS total FROM employees AS e",
            "",
            None,
        )
        .unwrap();
        assert!(a.query.auto_group);
        assert!(a.sql[2].contains("GROUP BY \"e\".\"department\""));
    }
    #[test]
    fn reject_partial_and_unknown() {
        assert!(
            compile(
                "SELECT e.id FROM employees AS e; DROP TABLE employees",
                "",
                None
            )
            .is_err()
        );
        assert!(compile("SELECT x.id FROM employees AS e", "", None).is_err());
        assert!(
            compile(
                "SELECT e.id, SUM(e.salary) AS total FROM employees AS e GROUP BY e.salary",
                "",
                None
            )
            .is_err()
        );
    }
    #[test]
    fn custom_pair_escape() {
        let a = compile(
            "SELECT {e}.{weird}}name} AS {quoted;alias} FROM {employees} AS {e}",
            "{}",
            None,
        )
        .unwrap();
        assert_eq!(a.query.outputs[0].alias, "quoted;alias");
        assert!(a.sql[1].contains("weird}name"));
    }
    #[test]
    fn derived_lineage() {
        let a=compile("SELECT q.total AS result FROM (SELECT e.salary + e.bonus AS total FROM employees AS e) AS q","",None).unwrap();
        assert_eq!(
            fields(&expanded(&a.query.outputs[0].expr, &a.query)).len(),
            2
        );
    }
}
