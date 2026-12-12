//! Go-compatible source()/fields()/filter() frontend over the shared SQL AST.
use super::*;

fn parser(tokens: Vec<Token>) -> Parser {
    Parser {
        tokens,
        pos: 0,
        depth: 0,
    }
}
fn expression(tokens: Vec<Token>) -> Result<Expr, String> {
    let mut p = parser(tokens);
    let e = p.expr(0, 0)?;
    if p.pos != p.tokens.len() {
        return Err(format!("trailing expression at token {}", p.pos));
    }
    Ok(e)
}
fn split(tokens: &[Token]) -> Result<Vec<Vec<Token>>, String> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut level = 0;
    for (i, t) in tokens.iter().enumerate() {
        match t {
            Token::Sym(s) if s == "(" => level += 1,
            Token::Sym(s) if s == ")" => {
                if level == 0 {
                    return Err("unbalanced parenthesis".into());
                }
                level -= 1;
            }
            Token::Sym(s) if s == "," && level == 0 => {
                if i == start {
                    return Err("empty DSL argument".into());
                }
                out.push(tokens[start..i].to_vec());
                start = i + 1;
            }
            _ => (),
        }
    }
    if level != 0 {
        return Err("unbalanced parenthesis".into());
    }
    if start < tokens.len() {
        out.push(tokens[start..].to_vec());
    }
    Ok(out)
}
fn call(p: &mut Parser) -> Result<(String, Vec<Token>), String> {
    let name = p.ident()?.to_lowercase();
    p.expect("(")?;
    let start = p.pos;
    let mut depth = 1;
    while p.pos < p.tokens.len() {
        match &p.tokens[p.pos] {
            Token::Sym(s) if s == "(" => {
                depth += 1;
                if depth > 64 {
                    return Err("DSL nesting limit".into());
                }
            }
            Token::Sym(s) if s == ")" => {
                depth -= 1;
                if depth == 0 {
                    let body = p.tokens[start..p.pos].to_vec();
                    p.pos += 1;
                    return Ok((name, body));
                }
            }
            _ => (),
        };
        p.pos += 1;
    }
    Err("unterminated DSL clause".into())
}
fn source(tokens: Vec<Token>, subsets: &BTreeMap<String, Query>) -> Result<Source, String> {
    let mut p = parser(tokens);
    let mut s = p.source(false)?;
    if p.pos != p.tokens.len() {
        return Err("invalid source/table alias".into());
    }
    if let Some(q) = subsets.get(&s.table) {
        s.table = String::new();
        s.derived = Some(Box::new(q.clone()));
    }
    Ok(s)
}
fn join_sources(
    tokens: Vec<Token>,
    subsets: &BTreeMap<String, Query>,
) -> Result<(Source, Vec<Join>), String> {
    let mut declared = Vec::new();
    let mut conditions = Vec::new();
    for part in split(&tokens)? {
        let name = match part.first() {
            Some(Token::Ident(s)) => s.to_lowercase(),
            _ => String::new(),
        };
        if matches!(name.as_str(), "left" | "inner" | "right" | "full")
            && matches!(part.get(1),Some(Token::Sym(s))if s=="(")
        {
            let mut p = parser(part);
            let (_, body) = call(&mut p)?;
            if p.pos != p.tokens.len() {
                return Err("trailing JOIN input".into());
            }
            let mut args = split(&body)?;
            let on = match args.len() {
                1 => expression(args.remove(0))?,
                2 => {
                    declared.push(source(args.remove(0), subsets)?);
                    expression(args.remove(0))?
                }
                _ => return Err("JOIN expects condition or (new source,condition)".into()),
            };
            conditions.push((
                name == "left" || name == "full",
                name == "right" || name == "full",
                on,
            ));
        } else if part.iter().any(|t| matches!(t,Token::Sym(s)if s=="=")) {
            // Compact source(a.id += b.a_id), *= and = join notation.
            let mut tokens = part;
            let mut left = false;
            let mut right = false;
            let eq = tokens
                .iter()
                .position(|t| matches!(t,Token::Sym(s)if s=="="))
                .ok_or("missing join comparison")?;
            if matches!(tokens.get(eq+1),Some(Token::Sym(s))if s=="+"||s=="*") {
                tokens.remove(eq + 1);
                right = true;
            }
            if eq > 0 && matches!(&tokens[eq-1],Token::Sym(s)if s=="+"||s=="*") {
                tokens.remove(eq - 1);
                left = true;
            }
            let on = expression(tokens)?;
            let mut fs = Vec::new();
            collect_fields(&on, &mut fs);
            if fs.len() < 2 || fs.iter().any(|f| f.occurrence.is_empty()) {
                return Err("join requires qualified source fields".into());
            }
            for f in fs {
                if !declared.iter().any(|s: &Source| s.alias == f.occurrence) {
                    declared.push(Source {
                        table: f.occurrence.clone(),
                        alias: f.occurrence,
                        derived: None,
                        nullable: false,
                    });
                }
            }
            conditions.push((left, right, on));
        } else {
            declared.push(source(part, subsets)?);
        }
    }
    if declared.is_empty() {
        return Err("source is required".into());
    }
    let mut names = BTreeSet::new();
    for s in &declared {
        if !names.insert(s.alias.clone()) {
            return Err("duplicate source alias".into());
        }
    }
    let mut primary = declared.remove(0);
    let mut joined = BTreeSet::from([primary.alias.clone()]);
    let mut joins: Vec<Join> = Vec::new();
    for (left, right, on) in conditions {
        let refs = fields(&on)
            .into_iter()
            .map(|f| f.occurrence)
            .collect::<BTreeSet<_>>();
        let new = refs.difference(&joined).collect::<Vec<_>>();
        if new.len() != 1 || refs.intersection(&joined).next().is_none() {
            return Err("JOIN must connect exactly one new table to the existing graph".into());
        }
        let index = declared
            .iter()
            .position(|s| s.alias == *new[0])
            .ok_or("undeclared join source")?;
        let mut source = declared.remove(index);
        source.nullable = left;
        joined.insert(source.alias.clone());
        if right {
            primary.nullable = true;
            for j in &mut joins {
                j.source.nullable = true;
            }
        }
        joins.push(Join {
            source,
            left,
            right,
            on,
        });
    }
    if !declared.is_empty() {
        return Err("disconnected source table: explicit JOIN required".into());
    }
    Ok((primary, joins))
}
fn analyze_tokens(
    tokens: Vec<Token>,
    inherited: &BTreeMap<String, Query>,
    depth: usize,
) -> Result<Query, String> {
    if depth > 16 {
        return Err("subset nesting limit".into());
    }
    let mut subsets = inherited.clone();
    let mut p = parser(tokens);
    let mut from = None;
    let mut outputs = None;
    let mut predicate = None;
    let mut having = None;
    let mut groups = Vec::new();
    let mut explicit = false;
    let mut distinct = false;
    while p.pos < p.tokens.len() {
        let (name, body) = call(&mut p)?;
        match name.as_str() {
            "subsets" => {
                if subsets.len() >= 32 {
                    return Err("subset count limit exceeded".into());
                }
                for item in split(&body)? {
                    if subsets.len() >= 32 {
                        return Err("subset count limit exceeded".into());
                    }
                    let mut part = parser(item);
                    let (n, inner) = call(&mut part)?;
                    if n != "subsets" {
                        return Err("named subset must use subsets(...) AS name".into());
                    }
                    part.expect("AS")?;
                    let alias = part.ident()?;
                    if part.pos != part.tokens.len() || subsets.contains_key(&alias) {
                        return Err("duplicate or invalid subset alias".into());
                    }
                    let query = analyze_tokens(inner, &subsets, depth + 1)?;
                    subsets.insert(alias, query);
                }
            }
            "source" => {
                if from.is_some() {
                    return Err("duplicate source clause".into());
                }
                from = Some(join_sources(body, &subsets)?);
            }
            "fields" | "fields_distinct" => {
                if outputs.is_some() {
                    return Err("duplicate fields clause".into());
                }
                distinct = name == "fields_distinct";
                let mut list = Vec::new();
                for part in split(&body)? {
                    let mut p = parser(part);
                    let expr = p.expr(0, 0)?;
                    let alias = if p.eat("AS") || p.pos < p.tokens.len() {
                        p.ident()?
                    } else if let Expr::Field(f) = &expr {
                        f.column.clone()
                    } else {
                        return Err("computed fields require AS alias".into());
                    };
                    if p.pos != p.tokens.len() {
                        return Err("invalid field alias".into());
                    }
                    list.push(Projection { alias, expr });
                }
                if list.is_empty() {
                    return Err("fields cannot be empty".into());
                }
                outputs = Some(list);
            }
            "filter" | "having" => {
                let expr = expression(body)?;
                let slot = if name == "filter" {
                    &mut predicate
                } else {
                    &mut having
                };
                *slot = match slot.take() {
                    None => Some(expr),
                    Some(old) => Some(Expr::Binary(Box::new(old), "AND".into(), Box::new(expr))),
                };
            }
            "group_by" | "groupby" => {
                if explicit {
                    return Err("duplicate GROUP BY".into());
                }
                explicit = true;
                groups = split(&body)?
                    .into_iter()
                    .map(expression)
                    .collect::<Result<_, _>>()?;
            }
            _ => return Err(format!("unsupported DSL clause {name}")),
        }
        p.eat(",");
    }
    let (source, joins) = from.ok_or("source clause is required")?;
    let mut query = Query {
        outputs: outputs.ok_or("fields clause is required")?,
        source,
        joins,
        predicate,
        having,
        groups,
        auto_group: false,
        distinct,
    };
    normalize_query(&mut query, explicit)?;
    Ok(query)
}
pub fn analyze(dsl: &str, quotes: &str) -> Result<Query, String> {
    let tokens = lex(dsl, Quote::new(quotes)?)?;
    if tokens.len() > 4096 {
        return Err("runtime DSL token limit exceeded".into());
    }
    analyze_tokens(tokens, &BTreeMap::new(), 0)
}
/// Parse an expression and resolve it against an already analyzed query scope.
pub fn add_filter(query: &Query, filter: &str, quotes: &str) -> Result<Query, String> {
    let mut q = query.clone();
    let tokens = lex(filter, Quote::new(quotes)?)?;
    if tokens.len() > 4096 {
        return Err("runtime filter token limit exceeded".into());
    }
    let expr = expression(tokens)?;
    q.predicate = Some(if let Some(old) = q.predicate.take() {
        Expr::Binary(Box::new(old), "AND".into(), Box::new(expr))
    } else {
        expr
    });
    let explicit = !q.groups.is_empty() && !q.auto_group;
    normalize_query(&mut q, explicit)?;
    Ok(q)
}
