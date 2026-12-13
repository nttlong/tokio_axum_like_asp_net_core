//! Procedural model and query macros (build-time only).
use dx_compiler::{Expr, Field};
use proc_macro::TokenStream;
use quote::{format_ident, quote};
use syn::{
    DeriveInput, Fields, Ident, LitStr, Token, Type, parse_macro_input, punctuated::Punctuated,
};

#[derive(Default)]
struct FkOption {
    table: Option<String>,
    column: Option<String>,
    on_delete: Option<String>,
    on_update: Option<String>,
}

fn validate_fk_action(val: &str, span: proc_macro2::Span) -> syn::Result<String> {
    let norm = val.trim().to_ascii_uppercase();
    match norm.as_str() {
        "CASCADE" | "RESTRICT" | "SET NULL" | "SET DEFAULT" | "NO ACTION" => Ok(norm),
        _ => Err(syn::Error::new(
            span,
            "invalid FK action; expected CASCADE, RESTRICT, SET NULL, SET DEFAULT, or NO ACTION",
        )),
    }
}

struct IndexOption {
    name: Option<LitStr>,
    columns: Vec<Ident>,
    unique: bool,
    span: proc_macro2::Span,
}

fn parse_index(m: &syn::meta::ParseNestedMeta, unique: bool) -> syn::Result<IndexOption> {
    let mut index = IndexOption {
        name: None,
        columns: Vec::new(),
        unique,
        span: m.path.get_ident().map_or_else(proc_macro2::Span::call_site, Ident::span),
    };
    m.parse_nested_meta(|im| {
        if im.path.is_ident("columns") {
            im.parse_nested_meta(|cm| {
                let ident = cm
                    .path
                    .get_ident()
                    .ok_or_else(|| cm.error("expected a field name"))?;
                index.columns.push(ident.clone());
                Ok(())
            })
        } else if im.path.is_ident("name") {
            index.name = Some(im.value()?.parse::<LitStr>()?);
            Ok(())
        } else if im.path.is_ident("unique") {
            index.unique = true;
            Ok(())
        } else {
            Err(im.error("expected columns(...), name = \"...\" or unique"))
        }
    })?;
    if index.columns.is_empty() {
        return Err(m.error("index requires columns(field, ...)"));
    }
    Ok(index)
}

fn index_name(prefix: &str, table: &str, columns: &[String]) -> String {
    let full = format!("{prefix}_{}_{}", table.trim_start_matches('#'), columns.join("_"));
    if full.len() <= 63 {
        return full;
    }
    let mut hash: u32 = 0x811c_9dc5;
    for b in full.bytes() {
        hash ^= u32::from(b);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    let mut cut = 54;
    while !full.is_char_boundary(cut) {
        cut -= 1;
    }
    format!("{}_{hash:08x}", &full[..cut])
}

enum ComputedPart {
    Field(Ident),
    Lit(LitStr),
}

struct ComputedOption {
    name: Ident,
    parts: Vec<ComputedPart>,
}

fn parse_computed(name: Ident, expr: syn::Expr) -> syn::Result<ComputedOption> {
    let syn::Expr::Call(call) = &expr else {
        return Err(syn::Error::new_spanned(&expr, "expected concat(field, \" \", other_field)"));
    };
    let is_concat = matches!(&*call.func, syn::Expr::Path(p) if p.path.is_ident("concat"));
    if !is_concat {
        return Err(syn::Error::new_spanned(&call.func, "only concat(...) is supported in computed(...)"));
    }
    let mut parts = Vec::new();
    for arg in &call.args {
        match arg {
            syn::Expr::Path(p) if p.path.get_ident().is_some() => {
                parts.push(ComputedPart::Field(p.path.get_ident().unwrap().clone()));
            }
            syn::Expr::Lit(syn::ExprLit { lit: syn::Lit::Str(lit), .. }) => {
                parts.push(ComputedPart::Lit(lit.clone()));
            }
            other => {
                return Err(syn::Error::new_spanned(other, "concat(...) takes field names and string literals"));
            }
        }
    }
    if parts.is_empty() {
        return Err(syn::Error::new_spanned(call, "concat(...) needs at least one part"));
    }
    Ok(ComputedOption { name, parts })
}

#[derive(Default)]
struct Options {
    computed: Vec<ComputedOption>,
    indexes: Vec<IndexOption>,
    column: Option<String>,
    table: Option<String>,
    primary: bool,
    generated: bool,
    tenant: bool,
    version: bool,
    length: Option<usize>,
    unique: bool,
    index: bool,
    fk: Option<FkOption>,
}
fn options(attrs: &[syn::Attribute]) -> syn::Result<Options> {
    let mut o = Options::default();
    for a in attrs.iter().filter(|a| a.path().is_ident("dx")) {
        a.parse_nested_meta(|m| {
            if m.path.is_ident("table") {
                o.table = Some(m.value()?.parse::<LitStr>()?.value());
            } else if m.path.is_ident("column") {
                o.column = Some(m.value()?.parse::<LitStr>()?.value());
            } else if m.path.is_ident("primary_key") {
                o.primary = true;
            } else if m.path.is_ident("generated") {
                o.generated = true;
            } else if m.path.is_ident("tenant_key") {
                o.tenant = true;
            } else if m.path.is_ident("version") {
                o.version = true;
            } else if m.path.is_ident("length") {
                o.length = Some(m.value()?.parse::<syn::LitInt>()?.base10_parse()?);
            } else if m.path.is_ident("unique") {
                if m.input.peek(syn::token::Paren) {
                    o.indexes.push(parse_index(&m, true)?);
                } else {
                    o.unique = true;
                }
            } else if m.path.is_ident("index") {
                if m.input.peek(syn::token::Paren) {
                    o.indexes.push(parse_index(&m, false)?);
                } else {
                    o.index = true;
                }
            } else if m.path.is_ident("computed") {
                m.parse_nested_meta(|cm| {
                    let name = cm
                        .path
                        .get_ident()
                        .cloned()
                        .ok_or_else(|| cm.error("expected computed(name = concat(...))"))?;
                    let expr: syn::Expr = cm.value()?.parse()?;
                    o.computed.push(parse_computed(name, expr)?);
                    Ok(())
                })?;
            } else if m.path.is_ident("fk") {
                let mut fk = FkOption::default();
                m.parse_nested_meta(|fm| {
                    if fm.path.is_ident("table") {
                        fk.table = Some(fm.value()?.parse::<LitStr>()?.value());
                    } else if fm.path.is_ident("column") {
                        fk.column = Some(fm.value()?.parse::<LitStr>()?.value());
                    } else if fm.path.is_ident("on_delete") {
                        let lit = fm.value()?.parse::<LitStr>()?;
                        fk.on_delete = Some(validate_fk_action(&lit.value(), lit.span())?);
                    } else if fm.path.is_ident("on_update") {
                        let lit = fm.value()?.parse::<LitStr>()?;
                        fk.on_update = Some(validate_fk_action(&lit.value(), lit.span())?);
                    } else {
                        return Err(fm.error("expected table, column, on_delete, or on_update inside fk(...)"));
                    }
                    Ok(())
                })?;
                if fk.table.as_deref().unwrap_or("").is_empty()
                    || fk.column.as_deref().unwrap_or("").is_empty()
                {
                    return Err(m.error("fk(...) requires both table = \"...\" and column = \"...\""));
                }
                o.fk = Some(fk);
            } else {
                return Err(m.error("unsupported DX attribute in this release"));
            }
            Ok(())
        })?;
    }
    Ok(o)
}
fn type_info(t: &Type) -> syn::Result<(proc_macro2::TokenStream, bool)> {
    if let Type::Path(p) = t {
        let seg = p.path.segments.last().unwrap();
        let name = seg.ident.to_string();
        if name == "Option"
            && let syn::PathArguments::AngleBracketed(a) = &seg.arguments
            && let Some(syn::GenericArgument::Type(inner)) = a.args.first()
        {
            let (ty, nullable) = type_info(inner)?;
            if nullable {
                return Err(syn::Error::new_spanned(t, "nested Option is unsupported"));
            }
            return Ok((ty, true));
        }
        let ty = match name.as_str() {
            "i8" | "i16" | "i32" | "i64" => quote!(::dx::DataType::I64),
            "String" => quote!(::dx::DataType::Text),
            "bool" => quote!(::dx::DataType::Bool),
            "Vec" => {
                if quote!(#t).to_string().replace(' ', "") != "Vec<u8>" {
                    return Err(syn::Error::new_spanned(t, "only Vec<u8> supported"));
                }
                quote!(::dx::DataType::Bytes)
            }
            _ => {
                return Err(syn::Error::new_spanned(
                    t,
                    "unsupported portable field type; this release supports signed integers, String, bool, Vec<u8> and Option",
                ));
            }
        };
        return Ok((ty, false));
    }
    Err(syn::Error::new_spanned(t, "unsupported model field type"))
}
#[proc_macro_derive(DxRepo)]
pub fn repo(input: TokenStream) -> TokenStream {
    let d = parse_macro_input!(input as DeriveInput);
    derive_repo(d)
        .unwrap_or_else(|e| e.to_compile_error())
        .into()
}

fn table_model(ty: &Type) -> Option<&Type> {
    let Type::Path(path) = ty else {
        return None;
    };
    let segment = path.path.segments.last()?;
    if segment.ident != "Records" {
        return None;
    }
    let syn::PathArguments::AngleBracketed(args) = &segment.arguments else {
        return None;
    };
    match args.args.first() {
        Some(syn::GenericArgument::Type(model)) if args.args.len() == 1 => Some(model),
        _ => None,
    }
}

fn derive_repo(d: DeriveInput) -> syn::Result<proc_macro2::TokenStream> {
    if !d.generics.params.is_empty() {
        return Err(syn::Error::new_spanned(&d.generics, "a DxRepo cannot be generic"));
    }
    let syn::Data::Struct(data) = &d.data else {
        return Err(syn::Error::new_spanned(&d.ident, "DxRepo goes on a struct"));
    };
    let Fields::Named(fields) = &data.fields else {
        return Err(syn::Error::new_spanned(
            &d.ident,
            "DxRepo needs named fields, e.g. `user: Records<User>`",
        ));
    };
    let mut names = Vec::new();
    let mut models = Vec::new();
    for field in &fields.named {
        let Some(model) = table_model(&field.ty) else {
            return Err(syn::Error::new_spanned(
                &field.ty,
                "every DxRepo field must be `Records<Model>`",
            ));
        };
        names.push(field.ident.clone().expect("named field"));
        models.push(model.clone());
    }
    let name = &d.ident;
    Ok(quote! {
        impl ::dx::Repo for #name {
            fn open(db: &::dx::Db, tenant: &::dx::TenantContext) -> Self {
                Self {
                    #(#names: ::dx::Records::<#models>::new(db.clone(), tenant.clone()),)*
                }
            }

            fn sync(
                db: &::dx::Db,
                tenant: &::dx::TenantContext,
            ) -> impl ::std::future::Future<Output = ::dx::Result<()>> + Send {
                let db = db.clone();
                let tenant = tenant.clone();
                async move {
                    #(db.sync_in::<#models>(&tenant).await?;)*
                    Ok(())
                }
            }
        }
    })
}

#[proc_macro_derive(DxModel, attributes(dx))]
pub fn model(input: TokenStream) -> TokenStream {
    let d = parse_macro_input!(input as DeriveInput);
    derive_model(d)
        .unwrap_or_else(|e| e.to_compile_error())
        .into()
}
fn derive_model(d: DeriveInput) -> syn::Result<proc_macro2::TokenStream> {
    if !d.generics.params.is_empty() {
        return Err(syn::Error::new_spanned(
            &d.generics,
            "generic table models unsupported",
        ));
    }
    let o = options(&d.attrs)?;
    let name = &d.ident;
    let table = o
        .table
        .ok_or_else(|| syn::Error::new_spanned(name, "#[dx(table = ...)] is required"))?;
    let fields = match d.data {
        syn::Data::Struct(s) => match s.fields {
            Fields::Named(f) => f.named,
            _ => return Err(syn::Error::new_spanned(name, "named fields required")),
        },
        _ => {
            return Err(syn::Error::new_spanned(
                name,
                "DxModel applies to struct only",
            ));
        }
    };
    let mut cols = Vec::new();
    let mut names = std::collections::BTreeSet::new();
    let mut primary = 0;
    let mut tenant = 0;
    let mut version = 0;
    let mut enc = Vec::new();
    let mut dec = Vec::new();
    let mut row_dec = Vec::new();
    let mut col_fields = Vec::new();
    let mut col_inits = Vec::new();
    let mut field_columns = std::collections::BTreeMap::new();
    let mut text_fields = std::collections::BTreeSet::new();
    for (i, f) in fields.iter().enumerate() {
        let id = f.ident.as_ref().unwrap();
        let field = id.to_string();
        let o = options(&f.attrs)?;
        if let Some(index) = o.indexes.first() {
            return Err(syn::Error::new(
                index.span,
                "multi-column index(...)/unique(...) belongs on the struct; on a field use plain `index` or `unique`",
            ));
        }
        let col = o.column.clone().unwrap_or_else(|| field.clone());
        if col.is_empty() || col.starts_with("__dx_") || !names.insert(col.clone()) {
            return Err(syn::Error::new_spanned(f, "empty or duplicate column"));
        }
        let (ty, nullable) = type_info(&f.ty)?;
        field_columns.insert(field.clone(), col.clone());
        if !o.computed.is_empty() {
            return Err(syn::Error::new_spanned(f, "computed(...) belongs on the struct, not on a field"));
        }
        if ty.to_string() == quote!(::dx::DataType::Text).to_string() {
            text_fields.insert(field.clone());
        }
        if o.primary {
            primary += 1;
            if nullable {
                return Err(syn::Error::new_spanned(f, "primary key cannot be nullable"));
            }
        }
        if o.tenant {
            tenant += 1;
            if nullable {
                return Err(syn::Error::new_spanned(f, "tenant key cannot be nullable"));
            }
        }
        if o.version {
            version += 1;
            if nullable {
                return Err(syn::Error::new_spanned(f, "version cannot be nullable"));
            }
        }
        if o.generated && (!o.primary || ty.to_string() != quote!(::dx::DataType::I64).to_string())
        {
            return Err(syn::Error::new_spanned(
                f,
                "generated requires an integer primary key",
            ));
        }
        if o.length == Some(0) {
            return Err(syn::Error::new_spanned(f, "length must be positive"));
        }
        let primary = o.primary;
        let generated = o.generated;
        let tenant = o.tenant;
        let version = o.version;
        let unique = o.unique;
        let index = o.index;
        let length = match o.length {
            Some(n) => quote!(Some(#n)),
            None => quote!(None),
        };
        let fk = match o.fk {
            Some(ref f) => {
                let ft = f.table.as_deref().unwrap();
                let fc = f.column.as_deref().unwrap();
                let on_del = match &f.on_delete {
                    Some(a) => quote!(Some(#a)),
                    None => quote!(None),
                };
                let on_upd = match &f.on_update {
                    Some(a) => quote!(Some(#a)),
                    None => quote!(None),
                };
                quote!(Some(::dx::ForeignKey{table:#ft,column:#fc,on_delete:#on_del,on_update:#on_upd}))
            }
            None => quote!(None),
        };
        cols.push(quote!(::dx::Column{field:#field,name:#col,ty:#ty,nullable:#nullable,primary:#primary,generated:#generated,tenant:#tenant,version:#version,length:#length,unique:#unique,index:#index,fk:#fk}));
        enc.push(quote!(::dx::ToValue::to_value(&self.#id)));
        let t = &f.ty;
        dec.push(quote!(#id: <#t as ::dx::FromValue>::from_value(&values[#i])?));
        row_dec.push(quote!(#id: <#t as ::dx::FromRowValue>::from_row_value(row.get(#col), #col)?));
        col_fields.push(quote!(pub #id: ::dx::Col<#name, #t>));
        col_inits.push(quote!(#id: ::dx::Col::new(#col)));
    }
    if primary == 0 {
        return Err(syn::Error::new_spanned(name, "model requires primary_key"));
    }
    if tenant > 1 || version > 1 {
        return Err(syn::Error::new_spanned(
            name,
            "duplicate tenant/version field",
        ));
    }
    let mut index_names = std::collections::BTreeSet::new();
    let mut index_shapes = std::collections::BTreeSet::new();
    let mut index_defs = Vec::new();
    for index in &o.indexes {
        let mut columns = Vec::new();
        for ident in &index.columns {
            let column = field_columns.get(&ident.to_string()).ok_or_else(|| {
                syn::Error::new(ident.span(), format!("`{ident}` is not a field of this model"))
            })?;
            if columns.contains(column) {
                return Err(syn::Error::new(ident.span(), format!("`{ident}` is listed twice in this index")));
            }
            columns.push(column.clone());
        }
        let name = match &index.name {
            Some(lit) => {
                let name = lit.value();
                if name.is_empty()
                    || name.len() > 63
                    || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                {
                    return Err(syn::Error::new(
                        lit.span(),
                        "index name must be 1..=63 ASCII letters, digits or `_`",
                    ));
                }
                name
            }
            None => index_name(if index.unique { "ux" } else { "ix" }, &table, &columns),
        };
        if !index_names.insert(name.to_ascii_lowercase()) {
            return Err(syn::Error::new(index.span, format!("duplicate index name `{name}`")));
        }
        if !index_shapes.insert((columns.clone(), index.unique)) {
            return Err(syn::Error::new(index.span, "another index already covers exactly these columns"));
        }
        let unique = index.unique;
        index_defs.push(quote!(::dx::IndexDef{name:#name,columns:&[#(#columns),*],unique:#unique}));
    }
    for computed in &o.computed {
        let field = computed.name.to_string();
        if field_columns.contains_key(&field) || !names.insert(format!("computed:{field}")) {
            return Err(syn::Error::new(computed.name.span(), format!("`{field}` is already a field or computed column")));
        }
        let mut parts = Vec::new();
        for part in &computed.parts {
            match part {
                ComputedPart::Field(ident) => {
                    let key = ident.to_string();
                    let column = field_columns.get(&key).ok_or_else(|| {
                        syn::Error::new(ident.span(), format!("`{ident}` is not a field of this model"))
                    })?;
                    if !text_fields.contains(&key) {
                        return Err(syn::Error::new(ident.span(), format!("`{ident}` must be a String field to be used in concat(...)")));
                    }
                    parts.push(quote!(::dx::Part::Col(#column)));
                }
                ComputedPart::Lit(lit) => parts.push(quote!(::dx::Part::Lit(#lit))),
            }
        }
        let id = &computed.name;
        col_fields.push(quote!(pub #id: ::dx::Computed<#name>));
        col_inits.push(quote!(#id: ::dx::Computed::from_parts(&[#(#parts),*])));
    }
    let count = fields.len();
    let vis = &d.vis;
    let cols_ident = syn::Ident::new(&format!("{}Cols", name), name.span());
    Ok(quote! {
        impl ::dx::Model for #name{const META: ::dx::ModelMeta=::dx::ModelMeta{name:stringify!(#name),table:#table,columns:&[#(#cols),*],indexes:&[#(#index_defs),*]};}
        impl ::dx::Record for #name{
            fn values(&self)->Vec<::dx::Value>{vec![#(#enc),*]}
            fn from_values(values:&[::dx::Value])->::dx::Result<Self>{if values.len()!=#count{return Err(::dx::Error::Validation("row shape does not match model".into()));}Ok(Self{#(#dec),*})}
        }
        impl ::dx::FromRow for #name{
            fn from_row(row:&::std::collections::BTreeMap<String, ::dx::Value>)->::dx::Result<Self>{
                Ok(Self{#(#row_dec),*})
            }
        }
        #[allow(dead_code, non_camel_case_types)]
        #[derive(Clone, Copy, Debug)]
        #vis struct #cols_ident {
            #(#col_fields,)*
        }
        #[allow(dead_code)]
        impl #name {
            #vis const COL: #cols_ident = #cols_ident {
                #(#col_inits,)*
            };
            #vis fn query() -> ::dx::QueryBuilder<Self> {
                ::dx::QueryBuilder::new()
            }
            #vis fn update() -> ::dx::UpdateBuilder<Self> {
                ::dx::UpdateBuilder::new()
            }
        }
        impl ::dx::Columns for #name {
            type Columns = #cols_ident;
            const COLUMNS: #cols_ident = Self::COL;
        }
    })
}

struct Input {
    name: Ident,
    models: Vec<syn::Path>,
    sql: LitStr,
    quotes: String,
    tenant: Option<String>,
    normalized: Vec<String>,
}
impl syn::parse::Parse for Input {
    fn parse(i: syn::parse::ParseStream) -> syn::Result<Self> {
        let name = i.parse()?;
        i.parse::<Token![,]>()?;
        let list;
        syn::bracketed!(list in i);
        let models = Punctuated::<syn::Path, Token![,]>::parse_terminated(&list)?
            .into_iter()
            .collect();
        i.parse::<Token![,]>()?;
        let sql = i.parse()?;
        let mut quotes = String::new();
        let mut tenant = None;
        let mut normalized = Vec::new();
        while !i.is_empty() {
            i.parse::<Token![,]>()?;
            if i.is_empty() {
                break;
            }
            let key: Ident = i.parse()?;
            i.parse::<Token![=]>()?;
            let value: LitStr = i.parse()?;
            match key.to_string().as_str() {
                "quotes" => quotes = value.value(),
                "tenant" => tenant = Some(value.value()),
                "normalize" => {
                    normalized = value
                        .value()
                        .split(',')
                        .map(|s| s.trim().to_string())
                        .collect()
                }
                _ => {
                    return Err(syn::Error::new_spanned(
                        key,
                        "expected quotes, tenant or normalize",
                    ));
                }
            }
        }
        Ok(Self {
            name,
            models,
            sql,
            quotes,
            tenant,
            normalized,
        })
    }
}

fn source(f: &Field) -> proc_macro2::TokenStream {
    let t = &f.table;
    let a = &f.occurrence;
    let c = &f.column;
    quote!(::dx::SourceField{table:#t,occurrence:#a,field:#c})
}
fn ty(e: &Expr) -> proc_macro2::TokenStream {
    match e {
        Expr::Field(f) => {
            let t = &f.table;
            let c = &f.column;
            quote!(::dx::column(__DX_MODELS,#t,#c).ty)
        }
        Expr::Number(_) => quote!(::dx::DataType::I64),
        Expr::Text(_) => quote!(::dx::DataType::Text),
        Expr::Bool(_) => quote!(::dx::DataType::Bool),
        Expr::Binary(a, op, b) => {
            let a = ty(a);
            let b = ty(b);
            if ["AND", "OR"].contains(&op.as_str()) {
                quote!({::dx::require_bool(#a);::dx::require_bool(#b);::dx::DataType::Bool})
            } else if ["=", "<>", "!=", ">", "<", ">=", "<="].contains(&op.as_str()) {
                quote!({::dx::require_same(#a,#b);::dx::DataType::Bool})
            } else {
                quote!(::dx::numeric(#a,#b))
            }
        }
        Expr::Case(arms, other) => {
            let base = ty(other);
            let guards = arms.iter().map(|(c, v)| {
                let c = ty(c);
                let v = ty(v);
                quote!(::dx::require_bool(#c);::dx::require_same(#base,#v);)
            });
            quote!({#(#guards)* #base})
        }
        Expr::Unary(op, e) => {
            let t = ty(e);
            if op == "NOT" {
                quote!({::dx::require_bool(#t);::dx::DataType::Bool})
            } else {
                quote!(::dx::numeric(#t,::dx::DataType::I64))
            }
        }
        Expr::Function(n, args) => {
            if n == "COUNT" {
                quote!(::dx::DataType::I64)
            } else if n == "SUM" {
                let t = ty(&args[0]);
                quote!(::dx::numeric(#t,::dx::DataType::I64))
            } else {
                let first = ty(&args[0]);
                let rest = args.iter().skip(1).map(|a| {
                    let t = ty(a);
                    quote!(::dx::require_same(#first,#t);)
                });
                quote!({#(#rest)* #first})
            }
        }
        _ => quote!(::dx::DataType::I64),
    }
}
fn nullable(e: &Expr) -> proc_macro2::TokenStream {
    match e {
        Expr::Case(arms, other) => {
            let values = arms.iter().map(|(_, v)| nullable(v));
            let other = nullable(other);
            quote!(#other #(|| #values)*)
        }
        Expr::Field(f) => {
            let t = &f.table;
            let c = &f.column;
            let outer = f.nullable;
            quote!(#outer||::dx::column(__DX_MODELS,#t,#c).nullable)
        }
        Expr::Binary(a, _, b) => {
            let a = nullable(a);
            let b = nullable(b);
            quote!(#a||#b)
        }
        Expr::Unary(_, e) => nullable(e),
        Expr::Function(n, args) => {
            if n == "COUNT" {
                quote!(false)
            } else if n == "COALESCE" {
                let ns = args.iter().map(nullable);
                quote!(true #(&& #ns)*)
            } else {
                quote!(true)
            }
        }
        _ => quote!(false),
    }
}
fn checks(e: &Expr, out: &mut Vec<proc_macro2::TokenStream>) {
    match e {
        Expr::Binary(a, _, b) => {
            let t = ty(e);
            out.push(quote!(let _=#t;));
            checks(a, out);
            checks(b, out)
        }
        Expr::Case(arms, other) => {
            let t = ty(e);
            out.push(quote!(let _=#t;));
            for (a, b) in arms {
                checks(a, out);
                checks(b, out);
            }
            checks(other, out)
        }
        Expr::Function(_, args) => {
            let t = ty(e);
            out.push(quote!(let _=#t;));
            for a in args {
                checks(a, out)
            }
        }
        Expr::Unary(_, inner) => {
            let t = ty(e);
            out.push(quote!(let _=#t;));
            checks(inner, out);
        }
        _ => (),
    }
}

#[proc_macro]
pub fn dx_query(input: TokenStream) -> TokenStream {
    let i = parse_macro_input!(input as Input);
    query(i).unwrap_or_else(|e| e.to_compile_error()).into()
}
fn query(i: Input) -> syn::Result<proc_macro2::TokenStream> {
    let a = dx_compiler::compile_normalized(
        &i.sql.value(),
        &i.quotes,
        i.tenant.as_deref(),
        &i.normalized,
    )
    .map_err(|e| syn::Error::new(i.sql.span(), e))?;
    let name = &i.name;
    let model_refs = i.models.iter().map(|m| quote!(&<#m as ::dx::Model>::META));
    let id = name.to_string();
    let hash = a.fingerprint;
    let [mssql, postgres, sqlite] = &a.sql;
    let [sm, sp, ss] = &a.schema_sql;
    let schema_sql =
        quote!(::dx::SchemaSqlSet{mssql:&[#(#sm),*],postgres:&[#(#sp),*],sqlite:&[#(#ss),*]});
    let tables = a
        .tables
        .iter()
        .map(|(t, s)| quote!(::dx::Table{name:#t,occurrence:#s}));
    let access = a.access.iter().map(|(f, p)| {
        let s = source(f);
        let p = format_ident!("{}", format!("{p:?}"));
        quote!(::dx::AccessField{source:#s,purpose: ::dx::Purpose::#p})
    });
    let mut validate = Vec::new();
    for (f, _) in &a.access {
        let t = &f.table;
        let c = &f.column;
        validate.push(quote!(let _=::dx::column(__DX_MODELS,#t,#c);));
    }
    for (table, _) in &a.tables {
        validate.push(quote!(::dx::require_table(__DX_MODELS,#table);));
    }
    fn replace_parameters(e: &Expr, params: &[(String, Expr)], depth: usize) -> syn::Result<Expr> {
        if depth > 16 {
            return Err(syn::Error::new(
                proc_macro2::Span::call_site(),
                "parameter type cannot be inferred",
            ));
        }
        Ok(match e {
            Expr::Param(n) => replace_parameters(
                &params
                    .iter()
                    .find(|(name, _)| name == n)
                    .ok_or_else(|| {
                        syn::Error::new(proc_macro2::Span::call_site(), "untyped parameter")
                    })?
                    .1,
                params,
                depth + 1,
            )?,
            Expr::Binary(a, o, b) => Expr::Binary(
                Box::new(replace_parameters(a, params, depth + 1)?),
                o.clone(),
                Box::new(replace_parameters(b, params, depth + 1)?),
            ),
            Expr::Unary(o, e) => Expr::Unary(
                o.clone(),
                Box::new(replace_parameters(e, params, depth + 1)?),
            ),
            Expr::Function(n, args) => Expr::Function(
                n.clone(),
                args.iter()
                    .map(|a| replace_parameters(a, params, depth + 1))
                    .collect::<syn::Result<_>>()?,
            ),
            Expr::Case(arms, other) => Expr::Case(
                arms.iter()
                    .map(|(a, b)| {
                        Ok((
                            replace_parameters(a, params, depth + 1)?,
                            replace_parameters(b, params, depth + 1)?,
                        ))
                    })
                    .collect::<syn::Result<_>>()?,
                Box::new(replace_parameters(other, params, depth + 1)?),
            ),
            _ => e.clone(),
        })
    }
    fn validate_query(
        q: &dx_compiler::Query,
        params: &[(String, Expr)],
        out: &mut Vec<proc_macro2::TokenStream>,
    ) -> syn::Result<()> {
        let mut validate = |e: &Expr, boolean: bool| -> syn::Result<()> {
            let e = replace_parameters(&dx_compiler::expanded(e, q), params, 0)?;
            checks(&e, out);
            if boolean {
                let t = ty(&e);
                out.push(quote!(::dx::require_bool(#t);));
            }
            Ok(())
        };
        for j in &q.joins {
            validate(&j.on, true)?;
        }
        if let Some(p) = &q.predicate {
            validate(p, true)?;
        }
        if let Some(h) = &q.having {
            validate(h, true)?;
        }
        for p in &q.outputs {
            validate(&p.expr, false)?;
        }
        for s in std::iter::once(&q.source).chain(q.joins.iter().map(|j| &j.source)) {
            if let Some(inner) = &s.derived {
                validate_query(inner, params, out)?;
            }
        }
        Ok(())
    }
    validate_query(&a.query, &a.parameters, &mut validate)?;
    if let Some(key) = &a.tenant {
        for (t, _) in &a.tables {
            validate.push(quote!(if !::dx::column(__DX_MODELS,#t,#key).tenant{panic!("tenant slot must bind a model tenant_key");}));
        }
    }
    let mut outputs = Vec::new();
    for p in &a.query.outputs {
        let expr = replace_parameters(&dx_compiler::expanded(&p.expr, &a.query), &a.parameters, 0)?;
        checks(&expr, &mut validate);
        let alias = &p.alias;
        let t = ty(&expr);
        let null = nullable_scoped(&p.expr, &a.query);
        let norm = if let Some(n) = a.normalized.get(alias) {
            validate.push(quote!(if !matches!(#t,::dx::DataType::Text) {
                panic!("normalize output requires text");
            }));
            quote!(Some(#n))
        } else {
            quote!(None)
        };
        let refs = dx_compiler::fields(&expr)
            .iter()
            .map(source)
            .collect::<Vec<_>>();
        let unique = if a.query.joins.is_empty() && a.query.groups.is_empty() {
            if let Expr::Field(f) = &p.expr {
                if !f.table.starts_with("@derived:") {
                    let table = &f.table;
                    let col = &f.column;
                    quote!(::dx::column(__DX_MODELS,#table,#col).primary && ::dx::single_primary(__DX_MODELS,#table))
                } else {
                    quote!(false)
                }
            } else {
                quote!(false)
            }
        } else {
            quote!(false)
        };
        outputs.push(quote!(::dx::OutputField{unique:#unique,alias:#alias,ty:#t,nullable:#null,sources:&[#(#refs),*],filterable:true,sortable:true,normalized_alias:#norm}));
    }
    let parameters = a.parameters.iter().map(|(n, e)| {
        let t = ty(e);
        quote!(::dx::Parameter{name:#n,ty:#t,nullable:false})
    });
    let auto = a.query.auto_group;
    let groups = a.query.groups.iter().map(|e| format!("{e:?}"));
    let field_tenant = a.tenant.is_some();
    Ok(quote! {pub static #name: ::dx::CompiledQuery={
        const __DX_MODELS:&[&::dx::ModelMeta]=&[#(#model_refs),*];
        const _:()={#(#validate)*};
        ::dx::CompiledQuery{artifact_version:2,schema_sql:#schema_sql,id:#id,fingerprint: ::dx::model_fingerprint(#hash,__DX_MODELS),sql: ::dx::SqlSet{mssql:#mssql,postgres:#postgres,sqlite:#sqlite},tables:&[#(#tables),*],access:&[#(#access),*],outputs:&[#(#outputs),*],parameters:&[#(#parameters),*],auto_group:#auto,group_expressions:&[#(#groups),*],field_tenant:#field_tenant}
    };})
}

fn nullable_scoped(e: &Expr, q: &dx_compiler::Query) -> proc_macro2::TokenStream {
    match e {
        Expr::Field(f) if f.table.starts_with("@derived:") => {
            let source = std::iter::once(&q.source)
                .chain(q.joins.iter().map(|j| &j.source))
                .find(|s| s.alias == f.occurrence)
                .expect("resolved derived source");
            let inner = source.derived.as_ref().expect("derived query");
            let p = inner
                .outputs
                .iter()
                .find(|p| p.alias == f.column)
                .expect("derived projection");
            let n = nullable_scoped(&p.expr, inner);
            let outer = f.nullable;
            quote!(#outer || #n)
        }
        Expr::Binary(a, _, b) => {
            let a = nullable_scoped(a, q);
            let b = nullable_scoped(b, q);
            quote!(#a || #b)
        }
        Expr::Unary(_, e) => nullable_scoped(e, q),
        Expr::Case(arms, other) => {
            let values = arms.iter().map(|(_, e)| nullable_scoped(e, q));
            let other = nullable_scoped(other, q);
            quote!(#other #(|| #values)*)
        }
        Expr::Function(name, args) if name == "COALESCE" => {
            let values = args.iter().map(|e| nullable_scoped(e, q));
            quote!(true #(&& #values)*)
        }
        _ => nullable(&dx_compiler::expanded(e, q)),
    }
}
