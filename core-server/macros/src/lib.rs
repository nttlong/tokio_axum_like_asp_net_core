#![forbid(unsafe_code)]

use proc_macro::TokenStream;
use proc_macro2::{Span, TokenStream as TokenStream2};
use quote::{format_ident, quote, quote_spanned};
use syn::parse::{Parse, ParseStream};
use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::{
    Attribute, Fields, FnArg, GenericArgument, Ident, ImplItem, ImplItemFn, ItemImpl, ItemStruct,
    LitInt, LitStr, Meta, Pat, Path, PathArguments, ReturnType, Token, Type, bracketed,
};

const SUPPORTED_METHODS: [&str; 5] = ["GET", "POST", "PUT", "PATCH", "DELETE"];

#[derive(Default)]
struct Errors(Option<syn::Error>);

impl Errors {
    fn push(&mut self, error: syn::Error) {
        match &mut self.0 {
            Some(existing) => existing.combine(error),
            None => self.0 = Some(error),
        }
    }

    fn finish(self) -> syn::Result<()> {
        self.0.map_or(Ok(()), Err)
    }
}

fn arc_inner(ty: &Type) -> Option<&Type> {
    let Type::Path(type_path) = ty else {
        return None;
    };
    if type_path.qself.is_some() {
        return None;
    }
    let segment = type_path.path.segments.last()?;
    if segment.ident != "Arc" {
        return None;
    }
    let PathArguments::AngleBracketed(args) = &segment.arguments else {
        return None;
    };
    match args.args.first() {
        Some(GenericArgument::Type(inner)) if args.args.len() == 1 => Some(inner),
        _ => None,
    }
}

struct InjectableArgs {
    krate: Path,
}

impl Parse for InjectableArgs {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let mut krate: Path = syn::parse_quote!(::unvs::di);
        if !input.is_empty() {
            input.parse::<Token![crate]>()?;
            input.parse::<Token![=]>()?;
            krate = input.parse()?;
            if !input.is_empty() {
                input.parse::<Token![,]>()?;
            }
            if !input.is_empty() {
                return Err(input.error("`#[injectable]` accepts only `crate = path`"));
            }
        }
        Ok(Self { krate })
    }
}

#[proc_macro_attribute]
pub fn injectable(attr: TokenStream, item: TokenStream) -> TokenStream {
    let args = syn::parse_macro_input!(attr as InjectableArgs);
    let item = match parse_struct(item, "injectable") {
        Ok(item) => item,
        Err(error) => return error.to_compile_error().into(),
    };
    match expand_injectable(item, &args.krate, "injectable") {
        Ok((item, generated)) => quote! { #item #generated }.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

fn expand_injectable(
    mut item: ItemStruct,
    di: &Path,
    macro_name: &str,
) -> syn::Result<(ItemStruct, TokenStream2)> {
    let mut errors = Errors::default();
    if !item.generics.params.is_empty() || item.generics.where_clause.is_some() {
        errors.push(syn::Error::new(
            item.generics.span(),
            format!(
                "`#[{macro_name}]` structs cannot be generic; register generic services with a factory"
            ),
        ));
    }
    let named = matches!(item.fields, Fields::Named(_));
    let mut params = Vec::new();
    let mut new_values = Vec::new();
    let mut construct_values = Vec::new();
    let mut dependencies = Vec::new();
    for (index, field) in item.fields.iter_mut().enumerate() {
        let before = field.attrs.len();
        field.attrs.retain(|a| !a.path().is_ident("no_inject"));
        let skip = field.attrs.len() != before;
        let label = field
            .ident
            .as_ref()
            .map_or_else(|| index.to_string(), ToString::to_string);
        let (new_value, construct_value) = if skip {
            let value = quote! { ::std::default::Default::default() };
            (value.clone(), value)
        } else if let Some(inner) = arc_inner(&field.ty) {
            let param = field
                .ident
                .clone()
                .unwrap_or_else(|| format_ident!("arg{}", index));
            let ty = &field.ty;
            params.push(quote! { #param: #ty });
            dependencies.push(quote! { #di::Dependency::of::<#inner>() });
            (quote! { #param }, quote! { resolved.get::<#inner>()? })
        } else {
            errors.push(syn::Error::new_spanned(
                &field.ty,
                format!(
                    "field `{label}` cannot be injected: declare it as `Arc<T>` or `Arc<dyn Trait>`, or mark it `#[no_inject]` to initialize it with `Default::default()`; use a factory for other state"
                ),
            ));
            continue;
        };
        new_values.push(match &field.ident {
            Some(ident) if !skip => quote! { #ident },
            Some(ident) => quote! { #ident: #new_value },
            None => new_value,
        });
        construct_values.push(match &field.ident {
            Some(ident) => quote! { #ident: #construct_value },
            None => construct_value,
        });
    }
    errors.finish()?;

    let name = &item.ident;
    let vis = &item.vis;
    let build = |values: &[TokenStream2]| match &item.fields {
        Fields::Unit => quote! { Self },
        _ if named => quote! { Self { #(#values),* } },
        _ => quote! { Self ( #(#values),* ) },
    };
    let new_body = build(&new_values);
    let construct_body = build(&construct_values);
    let generated = quote! {
        impl #name {
            #[allow(clippy::new_without_default, clippy::too_many_arguments)]
            #vis fn new(#(#params),*) -> Self {
                #new_body
            }
        }

        impl #di::Injectable for #name {
            fn dependencies() -> ::std::vec::Vec<#di::Dependency> {
                ::std::vec![#(#dependencies),*]
            }

            fn construct(
                resolved: &#di::Resolved<'_>,
            ) -> ::std::result::Result<Self, #di::BoxError> {
                let _ = resolved;
                ::std::result::Result::Ok(#construct_body)
            }
        }
    };
    Ok((item, generated))
}

struct ControllerArgs {
    prefix: LitStr,
    resource: Option<LitStr>,
}

impl Parse for ControllerArgs {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let prefix: LitStr = input.parse()?;
        let mut resource = None;
        while !input.is_empty() {
            input.parse::<Token![,]>()?;
            if input.is_empty() {
                break;
            }
            let key: Ident = input.parse()?;
            input.parse::<Token![=]>()?;
            if key != "resource" {
                return Err(syn::Error::new(
                    key.span(),
                    format!(
                        "unknown `controller` argument `{key}`; expected `resource = \"name\"`"
                    ),
                ));
            }
            if resource.is_some() {
                return Err(syn::Error::new(key.span(), "duplicate `resource` argument"));
            }
            let lit: LitStr = input.parse()?;
            let value = lit.value();
            let valid = !value.is_empty()
                && value
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
            if !valid {
                return Err(syn::Error::new(
                    lit.span(),
                    "a resource name is non-empty and uses ASCII letters, digits, `_` or `-`",
                ));
            }
            resource = Some(lit);
        }
        Ok(Self { prefix, resource })
    }
}

fn default_resource(name: &Ident) -> String {
    let text = name.to_string();
    let base = match text.strip_suffix("Controller") {
        Some(stripped) if !stripped.is_empty() => stripped,
        _ => text.as_str(),
    };
    let mut out = String::new();
    for (index, c) in base.chars().enumerate() {
        if c.is_ascii_uppercase() {
            if index > 0 {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

#[proc_macro_attribute]
pub fn controller(attr: TokenStream, item: TokenStream) -> TokenStream {
    let args = syn::parse_macro_input!(attr as ControllerArgs);
    let item = match parse_struct(item, "controller") {
        Ok(item) => item,
        Err(error) => return error.to_compile_error().into(),
    };
    match expand_controller(args, item) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

fn expand_controller(args: ControllerArgs, mut item: ItemStruct) -> syn::Result<TokenStream2> {
    let prefix = args.prefix;
    let value = prefix.value();
    if !(value.is_empty() || value.starts_with('/')) {
        return Err(syn::Error::new(
            prefix.span(),
            "controller prefixes must be empty or start with `/`",
        ));
    }
    if value.contains(['{', '}']) {
        return Err(syn::Error::new(
            prefix.span(),
            "controller prefixes cannot contain path parameters; declare them in `#[route(path = ...)]`",
        ));
    }
    let (policies, consumed) = take_policies(&mut item)?;
    let markers = consumed_markers(&consumed);
    let di: Path = syn::parse_quote!(::unvs::di);
    let (item, generated) = expand_injectable(item, &di, "controller")?;
    let name = &item.ident;
    let resource = args
        .resource
        .map_or_else(|| default_resource(name), |lit| lit.value());
    let (security, checks) = policy_tokens(&policies);
    Ok(quote! {
        #item
        #generated

        impl ::unvs::web::Controller for #name {
            const NAME: &'static str = ::core::stringify!(#name);
            const PREFIX: &'static str = #prefix;
            const RESOURCE: &'static str = #resource;
            #security
        }

        #checks
        #markers
    })
}

#[proc_macro_attribute]
pub fn route(attr: TokenStream, item: TokenStream) -> TokenStream {
    if is_consumed_marker(&attr) {
        return item;
    }
    let item = TokenStream2::from(item);
    let error = syn::Error::new(
        Span::call_site(),
        "`#[route]` declares a controller method; put it on a method inside an impl block marked `#[routes]`",
    )
    .to_compile_error();
    quote! { #error #item }.into()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum InputMode {
    Query,
    Json,
}

struct RouteArgs {
    path: LitStr,
    methods: Vec<Ident>,
    input: Option<InputMode>,
    streaming: Option<Ident>,
    status: Option<LitInt>,
    content_type: Option<LitStr>,
}

impl Parse for RouteArgs {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let mut path: Option<LitStr> = None;
        let mut methods: Option<Vec<Ident>> = None;
        let mut input_mode: Option<InputMode> = None;
        let mut streaming: Option<Option<Ident>> = None;
        let mut status: Option<LitInt> = None;
        let mut content_type: Option<LitStr> = None;

        while !input.is_empty() {
            let key: Ident = input.parse()?;
            input.parse::<Token![=]>()?;
            let duplicate = || syn::Error::new(key.span(), format!("duplicate `{key}` argument"));
            match key.to_string().as_str() {
                "path" => {
                    if path.is_some() {
                        return Err(duplicate());
                    }
                    path = Some(input.parse()?);
                }
                "methods" => {
                    if methods.is_some() {
                        return Err(duplicate());
                    }
                    let content;
                    bracketed!(content in input);
                    methods = Some(
                        Punctuated::<Ident, Token![,]>::parse_terminated(&content)?
                            .into_iter()
                            .collect(),
                    );
                }
                "input" => {
                    if input_mode.is_some() {
                        return Err(duplicate());
                    }
                    let mode: Ident = input.parse()?;
                    input_mode = Some(match mode.to_string().as_str() {
                        "query" => InputMode::Query,
                        "json" => InputMode::Json,
                        _ => {
                            return Err(syn::Error::new(
                                mode.span(),
                                "`input` must be `query` or `json`",
                            ));
                        }
                    });
                }
                "body" => {
                    if streaming.is_some() {
                        return Err(duplicate());
                    }
                    let mode: Ident = input.parse()?;
                    streaming = Some(match mode.to_string().as_str() {
                        "stream" => Some(mode),
                        "buffered" => None,
                        _ => {
                            return Err(syn::Error::new(
                                mode.span(),
                                "`body` must be `buffered` or `stream`",
                            ));
                        }
                    });
                }
                "status" => {
                    if status.is_some() {
                        return Err(duplicate());
                    }
                    let lit: LitInt = input.parse()?;
                    let code: u16 = lit.base10_parse()?;
                    if !(200..=299).contains(&code) {
                        return Err(syn::Error::new(
                            lit.span(),
                            "`status` overrides the success status and must be within 200..=299; return `AppError` for errors",
                        ));
                    }
                    status = Some(lit);
                }
                "content_type" => {
                    if content_type.is_some() {
                        return Err(duplicate());
                    }
                    let lit: LitStr = input.parse()?;
                    if !lit.value().contains('/') {
                        return Err(syn::Error::new(
                            lit.span(),
                            "`content_type` must be a media type such as `text/plain`",
                        ));
                    }
                    content_type = Some(lit);
                }
                other => {
                    return Err(syn::Error::new(
                        key.span(),
                        format!(
                            "unknown `route` argument `{other}`; expected `path`, `methods`, `input`, `body`, `status` or `content_type`"
                        ),
                    ));
                }
            }
            if !input.is_empty() {
                input.parse::<Token![,]>()?;
            }
        }

        let path = path.ok_or_else(|| {
            syn::Error::new(Span::call_site(), "missing `path = \"/...\"` argument")
        })?;
        let methods = methods.ok_or_else(|| {
            syn::Error::new(Span::call_site(), "missing `methods = [GET, ...]` argument")
        })?;
        Ok(Self {
            path,
            methods,
            input: input_mode,
            streaming: streaming.flatten(),
            status,
            content_type,
        })
    }
}

fn input_mode_for(args: &RouteArgs, method: &str) -> InputMode {
    match args.input {
        Some(mode) => mode,
        None if method == "GET" || method == "DELETE" => InputMode::Query,
        None => InputMode::Json,
    }
}

fn path_parameters(lit: &LitStr, errors: &mut Errors) -> Vec<String> {
    let path = lit.value();
    let mut names: Vec<String> = Vec::new();
    if !path.starts_with('/') {
        errors.push(syn::Error::new(
            lit.span(),
            "route paths must start with `/`",
        ));
        return names;
    }
    let segments: Vec<&str> = path.split('/').skip(1).collect();
    for (index, segment) in segments.iter().enumerate() {
        if segment.starts_with(':') || segment.starts_with('*') {
            errors.push(syn::Error::new(
                lit.span(),
                format!(
                    "`{segment}`: write path parameters as `{{name}}` (or `{{*name}}` for a wildcard)"
                ),
            ));
            continue;
        }
        if !segment.contains(['{', '}']) {
            continue;
        }
        let Some(inner) = segment.strip_prefix('{').and_then(|s| s.strip_suffix('}')) else {
            errors.push(syn::Error::new(
                lit.span(),
                format!("`{segment}`: a path parameter must be a whole segment such as `{{id}}`"),
            ));
            continue;
        };
        let (wildcard, name) = match inner.strip_prefix('*') {
            Some(name) => (true, name),
            None => (false, inner),
        };
        if syn::parse_str::<Ident>(name).is_err() {
            errors.push(syn::Error::new(
                lit.span(),
                format!("`{segment}`: `{name}` is not a valid parameter name"),
            ));
            continue;
        }
        if wildcard && index + 1 != segments.len() {
            errors.push(syn::Error::new(
                lit.span(),
                format!("`{segment}`: a wildcard must be the last segment"),
            ));
        }
        if names.iter().any(|n| n == name) {
            errors.push(syn::Error::new(
                lit.span(),
                format!("path parameter `{name}` appears more than once"),
            ));
            continue;
        }
        names.push(name.to_owned());
    }
    names
}

enum Return {
    Unit,
    Value,
    Result { unit_ok: bool },
}

fn classify_return(output: &ReturnType) -> Return {
    let ReturnType::Type(_, ty) = output else {
        return Return::Unit;
    };
    match ty.as_ref() {
        Type::Tuple(tuple) if tuple.elems.is_empty() => Return::Unit,
        Type::Path(type_path) => {
            let Some(last) = type_path.path.segments.last() else {
                return Return::Value;
            };
            if last.ident != "Result" {
                return Return::Value;
            }
            let unit_ok = matches!(
                &last.arguments,
                PathArguments::AngleBracketed(args)
                    if matches!(args.args.first(), Some(GenericArgument::Type(Type::Tuple(t))) if t.elems.is_empty())
            );
            Return::Result { unit_ok }
        }
        _ => Return::Value,
    }
}

#[proc_macro_attribute]
pub fn routes(attr: TokenStream, item: TokenStream) -> TokenStream {
    let attr = TokenStream2::from(attr);
    let item = syn::parse_macro_input!(item as ItemImpl);
    match expand_routes(attr, item) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

struct RouteEntry {
    block: TokenStream2,
    endpoint: TokenStream2,
    check: TokenStream2,
}

fn expand_routes(attr: TokenStream2, mut item: ItemImpl) -> syn::Result<TokenStream2> {
    if !attr.is_empty() {
        return Err(syn::Error::new_spanned(
            attr,
            "`#[routes]` takes no arguments",
        ));
    }
    if let Some((_, trait_path, _)) = &item.trait_ {
        return Err(syn::Error::new_spanned(
            trait_path,
            "`#[routes]` goes on an inherent `impl Controller { ... }` block, not a trait impl",
        ));
    }
    if !item.generics.params.is_empty() {
        return Err(syn::Error::new(
            item.generics.span(),
            "`#[routes]` impl blocks cannot be generic",
        ));
    }
    let mut errors = Errors::default();
    item.attrs.retain(|a| {
        if attr_is(a, "authorize") || attr_is(a, "privileges") || attr_is(a, "upload") {
            errors.push(syn::Error::new_spanned(
                a,
                "put `#[authorize(...)]` on the `#[controller]` struct or on route methods, and `#[privileges(...)]` / `#[upload(...)]` on route methods, not on the `#[routes]` impl block",
            ));
            false
        } else {
            true
        }
    });
    let self_ty = item.self_ty.clone();
    let mut entries: Vec<RouteEntry> = Vec::new();
    let mut seen: Vec<(String, String)> = Vec::new();
    let mut consumed: Vec<Attribute> = Vec::new();
    let mut data_types: Vec<(String, Type)> = Vec::new();
    for impl_item in &mut item.items {
        let ImplItem::Fn(method) = impl_item else {
            continue;
        };
        let mut found = Vec::new();
        let mut privilege_attrs = Vec::new();
        let mut upload_attrs = Vec::new();
        let mut policy_attrs = Vec::new();
        let mut consumed_here = Vec::new();
        method.attrs.retain(|a| {
            if a.path().is_ident("route") {
                found.push(a.clone());
                consumed_here.push(a.clone());
                false
            } else if attr_is(a, "privileges") {
                privilege_attrs.push(a.clone());
                consumed_here.push(a.clone());
                false
            } else if attr_is(a, "upload") {
                upload_attrs.push(a.clone());
                consumed_here.push(a.clone());
                false
            } else if attr_is(a, "permission") {
                errors.push(syn::Error::new_spanned(
                    a,
                    "`#[permission]` was replaced by `#[privileges(...)]`, e.g. `#[privileges(READ)]` or `#[privileges(\"users.export\")]`",
                ));
                false
            } else if attr_is(a, "authorize") {
                policy_attrs.push(a.clone());
                consumed_here.push(a.clone());
                false
            } else {
                true
            }
        });
        consumed.extend(consumed_here);
        if found.is_empty() {
            for attr in privilege_attrs
                .iter()
                .chain(upload_attrs.iter())
                .chain(policy_attrs.iter())
                .take(1)
            {
                errors.push(syn::Error::new_spanned(
                    attr,
                    "`#[privileges]`, `#[upload]` and route-level `#[authorize]` need a `#[route(...)]` on the same method",
                ));
            }
            continue;
        }
        if found.len() > 1 {
            errors.push(syn::Error::new_spanned(
                &found[1],
                "a method may carry only one `#[route]`; list several methods in `methods = [...]`",
            ));
            continue;
        }
        if privilege_attrs.len() > 1 {
            errors.push(syn::Error::new_spanned(
                &privilege_attrs[1],
                "a route may carry only one `#[privileges(...)]`; combine flags with `|` and list custom privileges in the same attribute",
            ));
            continue;
        }
        if upload_attrs.len() > 1 {
            errors.push(syn::Error::new_spanned(
                &upload_attrs[1],
                "a route may carry only one `#[upload(...)]`",
            ));
            continue;
        }
        let args = match found[0].parse_args::<RouteArgs>() {
            Ok(args) => args,
            Err(error) => {
                errors.push(error);
                continue;
            }
        };
        let policies = match parse_policy_attrs(&policy_attrs, "route") {
            Ok(policies) => policies,
            Err(error) => {
                errors.push(error);
                continue;
            }
        };
        let privileges = match privilege_attrs.first() {
            Some(attr) => match parse_privileges(attr, &method.sig.ident) {
                Ok(privileges) => Some(privileges),
                Err(error) => {
                    errors.push(error);
                    continue;
                }
            },
            None => None,
        };
        let upload = match upload_attrs.first() {
            Some(attr) => match attr.parse_args::<UploadArgs>() {
                Ok(upload) => Some((attr.clone(), upload)),
                Err(error) => {
                    errors.push(error);
                    continue;
                }
            },
            None => None,
        };
        for m in &args.methods {
            let key = (m.to_string(), args.path.value());
            if seen.contains(&key) {
                errors.push(syn::Error::new(
                    m.span(),
                    format!(
                        "`{} {}` is declared by more than one method of this controller",
                        key.0, key.1
                    ),
                ));
            } else {
                seen.push(key);
            }
        }
        let index = entries.len();
        match expand_method(method, &args, upload.as_ref(), &policies, index) {
            Ok((block, data_ty)) => {
                if let Some(ty) = data_ty {
                    data_types.push((quote!(#ty).to_string(), ty));
                }
                let fn_name = &method.sig.ident;
                let path = &args.path;
                let methods = args.methods.iter().map(ToString::to_string);
                let privilege_tokens = match &privileges {
                    Some(p) => {
                        let tokens = p.tokens();
                        quote! { ::core::option::Option::Some(#tokens) }
                    }
                    None => quote! { ::core::option::Option::None },
                };
                let endpoint = quote! {
                    ::unvs::web::EndpointMetadata {
                        controller: <#self_ty as ::unvs::web::Controller>::NAME,
                        resource: <#self_ty as ::unvs::web::Controller>::RESOURCE,
                        handler: ::core::stringify!(#fn_name),
                        prefix: <#self_ty as ::unvs::web::Controller>::PREFIX,
                        path: #path,
                        methods: &[#(#methods),*],
                        privileges: #privilege_tokens,
                    }
                };
                let check = if policies.is_empty() && privileges.is_none() {
                    quote! {}
                } else {
                    let requires = privileges.is_some();
                    let flags = policies.iter().map(|ty| {
                        quote_spanned! { ty.span()=> (
                            <#ty as ::unvs::web::security::SecurityPolicy>::AUTHENTICATES,
                            <#ty as ::unvs::web::security::SecurityPolicy>::REQUIRES_IDENTITY,
                        ) }
                    });
                    quote_spanned! { fn_name.span()=>
                        const _: () = ::unvs::web::security::__private::check_route_policies(
                            <#self_ty as ::unvs::web::Controller>::AUTHENTICATES,
                            &[#(#flags),*],
                            #requires,
                        );
                    }
                };
                entries.push(RouteEntry {
                    block,
                    endpoint,
                    check,
                });
            }
            Err(error) => errors.push(error),
        }
    }
    let mut data_ty: Option<Type> = None;
    for (key, ty) in &data_types {
        match &data_ty {
            None => data_ty = Some(ty.clone()),
            Some(existing) if quote!(#existing).to_string() == *key => {}
            Some(existing) => errors.push(syn::Error::new_spanned(
                ty,
                format!(
                    "all handlers of a controller must use the same request context data type; this one uses `{}` but another uses `{}`",
                    key,
                    quote!(#existing)
                ),
            )),
        }
    }
    errors.finish()?;
    let checks: Vec<&TokenStream2> = entries.iter().map(|e| &e.check).collect();
    let check = quote! { #(#checks)* };
    let markers = consumed_markers(&consumed);
    let count = entries.len();
    let endpoints = entries.iter().map(|e| &e.endpoint);
    let blocks = entries.iter().map(|e| &e.block);
    let routes_impl = match data_ty {
        Some(ty) => quote! { impl ::unvs::web::Routes<#ty> for #self_ty },
        None => quote! {
            impl<__FwData: ::core::marker::Send + ::core::marker::Sync + 'static>
                ::unvs::web::Routes<__FwData> for #self_ty
        },
    };
    Ok(quote! {
        #item

        #check
        #markers

        impl #self_ty {
            #[doc(hidden)]
            pub fn __fw_endpoints() -> &'static [::unvs::web::EndpointMetadata] {
                static __FW_ENDPOINTS: [::unvs::web::EndpointMetadata; #count] = [#(#endpoints),*];
                &__FW_ENDPOINTS
            }
        }

        #routes_impl {
            fn routes(
                self: ::std::sync::Arc<Self>,
            ) -> ::std::vec::Vec<::unvs::web::RouteHandler> {
                let __fw_endpoints = <#self_ty>::__fw_endpoints();
                let mut __fw_handlers = ::std::vec::Vec::new();
                #(#blocks)*
                __fw_handlers
            }

            fn endpoints() -> &'static [::unvs::web::EndpointMetadata] {
                <#self_ty>::__fw_endpoints()
            }
        }
    })
}

fn last_segment<'a>(ty: &'a Type, name: &str) -> Option<&'a syn::PathSegment> {
    let Type::Path(type_path) = ty else {
        return None;
    };
    if type_path.qself.is_some() {
        return None;
    }
    let segment = type_path.path.segments.last()?;
    (segment.ident == name).then_some(segment)
}

fn single_type_argument(segment: &syn::PathSegment) -> syn::Result<Option<Type>> {
    match &segment.arguments {
        PathArguments::None => Ok(None),
        PathArguments::AngleBracketed(args) => {
            let mut types = args.args.iter().filter_map(|a| match a {
                GenericArgument::Type(ty) => Some(ty.clone()),
                _ => None,
            });
            match (types.next(), types.next(), args.args.len()) {
                (Some(ty), None, 1) => Ok(Some(ty)),
                _ => Err(syn::Error::new_spanned(
                    args,
                    format!("`{}` takes exactly one type argument", segment.ident),
                )),
            }
        }
        PathArguments::Parenthesized(args) => Err(syn::Error::new_spanned(
            args,
            format!(
                "`{}` takes a type argument in angle brackets",
                segment.ident
            ),
        )),
    }
}

fn is_unit(ty: &Type) -> bool {
    matches!(ty, Type::Tuple(t) if t.elems.is_empty())
}

fn expand_method(
    method: &ImplItemFn,
    args: &RouteArgs,
    upload: Option<&(Attribute, UploadArgs)>,
    policies: &[Type],
    index: usize,
) -> syn::Result<(TokenStream2, Option<Type>)> {
    let mut errors = Errors::default();
    let sig = &method.sig;
    if sig.asyncness.is_none() {
        errors.push(syn::Error::new(
            sig.fn_token.span(),
            "`#[route]` methods must be `async fn`",
        ));
    }
    if !sig.generics.params.is_empty() || sig.generics.where_clause.is_some() {
        errors.push(syn::Error::new(
            sig.generics.span(),
            "`#[route]` methods cannot be generic",
        ));
    }
    match sig.inputs.first() {
        Some(FnArg::Receiver(receiver))
            if receiver.reference.is_some() && receiver.mutability.is_none() => {}
        _ => errors.push(syn::Error::new(
            sig.ident.span(),
            "`#[route]` methods must take `&self`: one controller instance serves all requests",
        )),
    }

    let mut methods: Vec<Ident> = Vec::new();
    if args.methods.is_empty() {
        errors.push(syn::Error::new(
            args.path.span(),
            "`methods` must list at least one HTTP method",
        ));
    }
    for m in &args.methods {
        let name = m.to_string();
        if !SUPPORTED_METHODS.contains(&name.as_str()) {
            errors.push(syn::Error::new(
                m.span(),
                format!(
                    "unsupported HTTP method `{name}`; supported: {}",
                    SUPPORTED_METHODS.join(", ")
                ),
            ));
        } else if methods.iter().any(|x| *x == name) {
            errors.push(syn::Error::new(
                m.span(),
                format!("method `{name}` is listed more than once"),
            ));
        } else {
            methods.push(m.clone());
        }
    }

    let path_names = path_parameters(&args.path, &mut errors);
    let mut call_args: Vec<Ident> = Vec::new();
    let mut path_params: Vec<(Ident, Type)> = Vec::new();
    let mut input_param: Option<(Ident, Type)> = None;
    let mut context_param: Option<(Ident, Type, Option<Type>)> = None;
    let mut upload_param: Option<(Ident, Type)> = None;
    for arg in sig.inputs.iter().skip(1) {
        let FnArg::Typed(typed) = arg else {
            continue;
        };
        let Pat::Ident(pat) = typed.pat.as_ref() else {
            errors.push(syn::Error::new(
                typed.pat.span(),
                "use a plain identifier for route method parameters",
            ));
            continue;
        };
        if pat.by_ref.is_some() || pat.subpat.is_some() {
            errors.push(syn::Error::new(
                typed.pat.span(),
                "use a plain identifier for route method parameters",
            ));
            continue;
        }
        if let Some(attr) = typed.attrs.first() {
            errors.push(syn::Error::new_spanned(
                attr,
                "route method parameters take no attributes; declare dependencies as controller fields",
            ));
        }
        let name = pat.ident.clone();
        call_args.push(name.clone());
        let ty = typed.ty.as_ref();
        if let Some(segment) = last_segment(ty, "RequestContext") {
            match single_type_argument(segment) {
                Ok(data) => {
                    let data = data.filter(|t| !is_unit(t));
                    if context_param.is_some() {
                        errors.push(syn::Error::new_spanned(
                            &typed.pat,
                            "a route method takes at most one `RequestContext` parameter",
                        ));
                    } else {
                        context_param = Some((name, ty.clone(), data));
                    }
                }
                Err(error) => errors.push(error),
            }
            continue;
        }
        if let Some(segment) = last_segment(ty, "UploadRequest") {
            match single_type_argument(segment) {
                Ok(data) => {
                    let data = data.unwrap_or_else(|| syn::parse_quote!(()));
                    if let Some((first, _)) = &input_param {
                        errors.push(syn::Error::new_spanned(
                            &typed.pat,
                            format!(
                                "`{first}` is already the input; an upload route reads its JSON data from the `data` part of `UploadRequest<T>`"
                            ),
                        ));
                    } else if upload_param.is_some() {
                        errors.push(syn::Error::new_spanned(
                            &typed.pat,
                            "a route method takes at most one `UploadRequest` parameter",
                        ));
                    } else {
                        upload_param = Some((name, data));
                    }
                }
                Err(error) => errors.push(error),
            }
            continue;
        }
        if arc_inner(ty).is_some() {
            errors.push(syn::Error::new_spanned(
                ty,
                format!(
                    "parameter `{name}` looks like a dependency; declare it as a field of the controller instead"
                ),
            ));
        } else if path_names.iter().any(|p| name == p) {
            path_params.push((name, ty.clone()));
        } else if let Some((first, _)) = &upload_param {
            errors.push(syn::Error::new_spanned(
                &typed.pat,
                format!(
                    "parameter `{name}` is not a path parameter, and `{first}` is already the upload input"
                ),
            ));
        } else if let Some((first, _)) = &input_param {
            errors.push(syn::Error::new_spanned(
                &typed.pat,
                format!(
                    "parameter `{name}` is not a path parameter, and `{first}` is already the input DTO; a route method takes at most one input DTO"
                ),
            ));
        } else {
            input_param = Some((name, ty.clone()));
        }
    }
    for name in &path_names {
        if !path_params.iter().any(|(n, _)| n == name) {
            errors.push(syn::Error::new(
                args.path.span(),
                format!(
                    "path parameter `{{{name}}}` has no matching method parameter named `{name}`"
                ),
            ));
        }
    }
    if let Some(stream) = &args.streaming
        && let Some((name, _)) = &input_param
        && methods
            .iter()
            .any(|m| input_mode_for(args, &m.to_string()) == InputMode::Json)
    {
        errors.push(syn::Error::new(
            stream.span(),
            format!(
                "`body = stream` routes cannot read the JSON input DTO `{name}`; use `input = query` or read the body through the request context"
            ),
        ));
    }
    match (&upload_param, upload) {
        (Some((name, _)), None) => errors.push(syn::Error::new_spanned(
            name,
            "an `UploadRequest` parameter needs `#[upload(...)]` on the method to declare its file groups, e.g. `#[upload(avatar(required = true, max_size = \"5MB\"))]`",
        )),
        (None, Some((attr, _))) => errors.push(syn::Error::new_spanned(
            attr,
            "`#[upload(...)]` needs an `UploadRequest<T>` parameter on the method",
        )),
        (Some(_), Some((attr, _))) => {
            for m in &methods {
                if !matches!(m.to_string().as_str(), "POST" | "PUT" | "PATCH") {
                    errors.push(syn::Error::new_spanned(
                        attr,
                        format!("uploads need a method with a request body (POST, PUT or PATCH), not {m}"),
                    ));
                }
            }
        }
        (None, None) => {}
    }
    errors.finish()?;

    path_params.sort_by_key(|(n, _)| path_names.iter().position(|p| n == p));
    let fn_name = &sig.ident;
    let path_lit = &args.path;
    let names_ty = format_ident!("__FwPathNames");
    let names_item = if path_params.is_empty() {
        quote! {}
    } else {
        quote! {
            struct #names_ty;
            impl ::unvs::web::extract::PathNames for #names_ty {
                const NAMES: &'static [&'static str] = &[#(#path_names),*];
            }
        }
    };
    let path_extractor = match path_params.as_slice() {
        [] => quote! {},
        [(name, ty)] => quote! {
            ::unvs::web::extract::NamedPathParams(#name, _):
                ::unvs::web::extract::NamedPathParams<#ty, #names_ty>,
        },
        many => {
            let names = many.iter().map(|(n, _)| n);
            let types = many.iter().map(|(_, t)| t);
            quote! {
                ::unvs::web::extract::NamedPathParams((#(#names),*), _):
                    ::unvs::web::extract::NamedPathParams<(#(#types),*), #names_ty>,
            }
        }
    };
    let context_extractor = match &context_param {
        Some((name, ty, _)) => quote! { #name: #ty, },
        None => quote! {},
    };
    let upload_ty = format_ident!("__FwUploadSpec");
    let (upload_item, upload_extractor) = match (&upload_param, upload) {
        (Some((name, data)), Some((_, rules))) => {
            let rules = rules.tokens();
            (
                quote! {
                    struct #upload_ty;
                    impl ::unvs::web::upload::UploadSpec for #upload_ty {
                        const RULES: ::unvs::web::upload::UploadRules = #rules;
                    }
                },
                quote! {
                    ::unvs::web::upload::UploadInput(#name, _):
                        ::unvs::web::upload::UploadInput<#data, #upload_ty>,
                },
            )
        }
        _ => (quote! {}, quote! {}),
    };

    let respond = match (&args.content_type, classify_return(&sig.output)) {
        (_, Return::Unit) => quote! {
            let () = __fw_output;
            ::unvs::web::__private::no_content()
        },
        (Some(ct), Return::Value) => quote! { ::unvs::web::__private::raw(__fw_output, #ct) },
        (Some(ct), Return::Result { .. }) => {
            quote! { ::unvs::web::__private::raw_result(__fw_output, #ct) }
        }
        (None, Return::Value) => {
            quote! { ::unvs::web::__private::IntoApiResponse::into_api_response(__fw_output) }
        }
        (None, Return::Result { unit_ok: true }) => {
            quote! { ::unvs::web::__private::respond_unit_result(__fw_output) }
        }
        (None, Return::Result { unit_ok: false }) => {
            quote! { ::unvs::web::__private::respond_result(__fw_output) }
        }
    };
    let respond = match &args.status {
        Some(code) => quote! {
            ::unvs::web::__private::with_success_status({ #respond }, #code)
        },
        None => respond,
    };

    let mut endpoints = Vec::new();
    for m in &methods {
        let upper = m.to_string();
        let lower = format_ident!("{}", upper.to_lowercase());
        let input_extractor = match (&input_param, input_mode_for(args, &upper)) {
            (None, _) => quote! {},
            (Some((name, ty)), InputMode::Query) => quote! {
                ::unvs::web::extract::QueryParams(#name): ::unvs::web::extract::QueryParams<#ty>,
            },
            (Some((name, ty)), InputMode::Json) => quote! {
                ::unvs::web::extract::JsonBody(#name): ::unvs::web::extract::JsonBody<#ty>,
            },
        };
        endpoints.push(quote! {
            .endpoint(
                ::unvs::web::__private::Method::#m,
                ::unvs::web::__private::routing::#lower({
                    let __fw_this = ::std::sync::Arc::clone(&__fw_this);
                    move | #path_extractor #context_extractor #upload_extractor #input_extractor | async move {
                        let __fw_output = __fw_this.#fn_name(#(#call_args),*).await;
                        #respond
                    }
                }),
            )
        });
    }
    let body_mode = if upload_param.is_some() {
        quote! { .with_upload() }
    } else if args.streaming.is_some() {
        quote! { .with_body_mode(::unvs::web::BodyMode::Streaming) }
    } else {
        quote! {}
    };
    let policy_tokens = if policies.is_empty() {
        quote! {}
    } else {
        let bindings = policies.iter().map(|ty| {
            quote_spanned! { ty.span()=> ::unvs::web::security::PolicyBinding::of::<#ty>() }
        });
        quote! { .with_policies(::std::vec![#(#bindings),*]) }
    };
    let block = quote! {
        {
            #names_item
            #upload_item
            let __fw_this = ::std::sync::Arc::clone(&self);
            __fw_handlers.push(
                ::unvs::web::RouteHandler::new(::core::stringify!(#fn_name), #path_lit)
                    #(#endpoints)*
                    #body_mode
                    .with_endpoint(&__fw_endpoints[#index])
                    #policy_tokens
            );
        }
    };
    let data_ty = context_param.and_then(|(_, _, data)| data);
    Ok((block, data_ty))
}

fn parse_struct(item: TokenStream, macro_name: &str) -> syn::Result<ItemStruct> {
    match syn::parse::<syn::Item>(item)? {
        syn::Item::Struct(item) => Ok(item),
        other => Err(syn::Error::new_spanned(
            other,
            format!(
                "`#[{macro_name}]` applies to structs; register other types with a factory or an instance"
            ),
        )),
    }
}

fn attr_is(attr: &Attribute, name: &str) -> bool {
    attr.path().segments.last().is_some_and(|s| s.ident == name)
}

fn take_policies(item: &mut ItemStruct) -> syn::Result<(Vec<Type>, Vec<Attribute>)> {
    let mut errors = Errors::default();
    let mut found = Vec::new();
    item.attrs.retain(|attr| {
        if attr_is(attr, "authorize") {
            found.push(attr.clone());
            false
        } else if attr_is(attr, "privileges") || attr_is(attr, "upload") {
            errors.push(syn::Error::new_spanned(
                attr,
                "`#[privileges]` and `#[upload]` belong on route methods inside the `#[routes]` impl; protect the whole controller with `#[authorize(...)]` here, or single routes with `#[authorize(...)]` on the method",
            ));
            false
        } else if attr_is(attr, "auth_policy") {
            errors.push(syn::Error::new_spanned(
                attr,
                "a struct cannot be both an `#[auth_policy]` and a `#[controller]`; declare the policy as its own struct",
            ));
            false
        } else {
            true
        }
    });
    match parse_policy_attrs(&found, "controller") {
        Ok(policies) => {
            errors.finish()?;
            Ok((policies, found))
        }
        Err(error) => {
            errors.push(error);
            errors.finish()?;
            Ok((Vec::new(), found))
        }
    }
}

fn parse_policy_attrs(attrs: &[Attribute], scope: &str) -> syn::Result<Vec<Type>> {
    let mut errors = Errors::default();
    let mut policies: Vec<Type> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for attr in attrs {
        let Meta::List(list) = &attr.meta else {
            errors.push(syn::Error::new_spanned(
                attr,
                "`#[authorize]` needs a policy type, e.g. `#[authorize(BaseAuthController)]`",
            ));
            continue;
        };
        let types = match list.parse_args_with(Punctuated::<Type, Token![,]>::parse_terminated) {
            Ok(types) => types,
            Err(error) => {
                errors.push(error);
                continue;
            }
        };
        if types.len() != 1 {
            errors.push(syn::Error::new_spanned(
                attr,
                "list exactly one policy per `#[authorize(...)]`; repeat the attribute to add policies (they run top to bottom and all must pass)",
            ));
            continue;
        }
        let ty = types.into_iter().next().expect("one policy type");
        let key = quote!(#ty).to_string();
        if seen.contains(&key) {
            errors.push(syn::Error::new_spanned(
                &ty,
                format!("policy `{key}` is already declared on this {scope}"),
            ));
            continue;
        }
        seen.push(key);
        policies.push(ty);
    }
    errors.finish()?;
    Ok(policies)
}

fn policy_tokens(policies: &[Type]) -> (TokenStream2, TokenStream2) {
    if policies.is_empty() {
        return (quote! {}, quote! {});
    }
    let policy = |ty: &Type| {
        quote_spanned! { ty.span()=> <#ty as ::unvs::web::security::SecurityPolicy> }
    };
    let as_policy: Vec<TokenStream2> = policies.iter().map(policy).collect();
    let bindings = policies.iter().map(|ty| {
        quote_spanned! { ty.span()=> ::unvs::web::security::PolicyBinding::of::<#ty>() }
    });
    let items = quote! {
        const AUTHENTICATES: bool = false #(|| #as_policy::AUTHENTICATES)*;

        fn policies() -> ::std::vec::Vec<::unvs::web::security::PolicyBinding> {
            ::std::vec![#(#bindings),*]
        }
    };
    let checks = quote! {
        const _: () = ::unvs::web::security::__private::check_policies(&[
            #((#as_policy::AUTHENTICATES, #as_policy::REQUIRES_IDENTITY)),*
        ]);
    };
    (items, checks)
}

#[proc_macro_attribute]
pub fn authorize(attr: TokenStream, item: TokenStream) -> TokenStream {
    if is_consumed_marker(&attr) {
        return item;
    }
    let attr = TokenStream2::from(attr);
    let original = TokenStream2::from(item.clone());
    let message = "`#[authorize(...)]` protects either a whole `#[controller]` struct or a single route method inside its `#[routes]` impl";
    match syn::parse::<syn::Item>(item) {
        Ok(syn::Item::Struct(mut item)) => {
            let Some(position) = item.attrs.iter().position(|a| attr_is(a, "controller")) else {
                let error = syn::Error::new(Span::call_site(), message).to_compile_error();
                return quote! { #error #original }.into();
            };
            item.attrs
                .insert(position + 1, syn::parse_quote!(#[authorize(#attr)]));
            quote! { #item }.into()
        }
        Ok(_) | Err(_) => {
            let error = syn::Error::new(Span::call_site(), message).to_compile_error();
            quote! { #error #original }.into()
        }
    }
}

#[proc_macro_attribute]
pub fn auth_policy(attr: TokenStream, item: TokenStream) -> TokenStream {
    let attr = TokenStream2::from(attr);
    if !attr.is_empty() {
        return syn::Error::new_spanned(attr, "`#[auth_policy]` takes no arguments")
            .to_compile_error()
            .into();
    }
    let mut item = match parse_struct(item, "auth_policy") {
        Ok(item) => item,
        Err(error) => return error.to_compile_error().into(),
    };
    if let Some(attr) = item
        .attrs
        .iter()
        .find(|a| attr_is(a, "controller") || attr_is(a, "authorize") || attr_is(a, "injectable"))
    {
        return syn::Error::new_spanned(
            attr,
            "`#[auth_policy]` already makes the struct injectable and cannot be combined with `#[controller]`, `#[authorize]` or `#[injectable]`",
        )
        .to_compile_error()
        .into();
    }
    item.attrs.retain(|a| !attr_is(a, "auth_policy"));
    let di: Path = syn::parse_quote!(::unvs::di);
    let (item, generated) = match expand_injectable(item, &di, "auth_policy") {
        Ok(expanded) => expanded,
        Err(error) => return error.to_compile_error().into(),
    };
    let name = &item.ident;
    let call = quote_spanned! { name.span()=>
        #name::authenticate(self, request.context())
    };
    quote! {
        #item
        #generated

        impl ::unvs::web::security::SecurityPolicy for #name {
            const AUTHENTICATES: bool = true;
            const REQUIRES_IDENTITY: bool = false;

            fn evaluate<'a>(
                &'a self,
                request: ::unvs::web::security::PolicyRequest<'a>,
            ) -> ::unvs::di::BoxFuture<'a, ::std::result::Result<(), ::unvs::web::AppError>> {
                ::std::boxed::Box::pin(async move {
                    let identity: ::std::result::Result<
                        ::unvs::web::security::AuthenticatedIdentity,
                        ::unvs::web::AppError,
                    > = #call.await;
                    request.install_identity(identity?)
                })
            }
        }
    }
    .into()
}

#[proc_macro_attribute]
pub fn privileges(attr: TokenStream, item: TokenStream) -> TokenStream {
    if is_consumed_marker(&attr) {
        return item;
    }
    let item = TokenStream2::from(item);
    let error = syn::Error::new(
        Span::call_site(),
        "`#[privileges]` declares what a route method requires; put it next to `#[route]` inside a `#[routes]` impl, on a route protected by `#[authorize(...)]` (on the controller or the method)",
    )
    .to_compile_error();
    quote! { #error #item }.into()
}

#[proc_macro_attribute]
pub fn upload(attr: TokenStream, item: TokenStream) -> TokenStream {
    if is_consumed_marker(&attr) {
        return item;
    }
    let item = TokenStream2::from(item);
    let error = syn::Error::new(
        Span::call_site(),
        "`#[upload]` declares the file groups of an upload route; put it next to `#[route]` on a method inside a `#[routes]` impl that takes an `UploadRequest<T>` parameter",
    )
    .to_compile_error();
    quote! { #error #item }.into()
}

const BUILT_IN_PRIVILEGES: [&str; 11] = [
    "READ", "CREATE", "UPDATE", "DELETE", "EXECUTE", "APPROVE", "REJECT", "IMPORT", "EXPORT",
    "PRINT", "WRITE",
];

const WRITE_PARTS: [&str; 3] = ["CREATE", "UPDATE", "DELETE"];

const INFERENCE: [(&[&str], &str); 11] = [
    (&["get", "list", "search", "find", "count"], "READ"),
    (&["create", "add", "insert"], "CREATE"),
    (&["update", "edit", "modify", "patch"], "UPDATE"),
    (&["delete", "remove"], "DELETE"),
    (&["write"], "WRITE"),
    (&["execute", "run"], "EXECUTE"),
    (&["approve"], "APPROVE"),
    (&["reject"], "REJECT"),
    (&["import"], "IMPORT"),
    (&["export"], "EXPORT"),
    (&["print"], "PRINT"),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum PrivilegeMode {
    All,
    Any,
}

struct Privileges {
    flags: Vec<String>,
    custom: Vec<LitStr>,
    mode: PrivilegeMode,
    inferred: bool,
}

impl Privileges {
    fn tokens(&self) -> TokenStream2 {
        let flags = self.flags.iter().map(|f| format_ident!("{}", f));
        let custom = &self.custom;
        let mode = match self.mode {
            PrivilegeMode::All => quote! { All },
            PrivilegeMode::Any => quote! { Any },
        };
        let inferred = self.inferred;
        quote! {
            ::unvs::web::PrivilegeRequirement {
                flags: ::unvs::web::PrivilegeFlags::NONE
                    #(.union(::unvs::web::PrivilegeFlags::#flags))*,
                custom: &[#(#custom),*],
                mode: ::unvs::web::PrivilegeMatch::#mode,
                inferred: #inferred,
            }
        }
    }
}

fn infer_privileges(name: &Ident) -> syn::Result<Privileges> {
    let text = name.to_string();
    let text = text.trim_start_matches("r#");
    let segments: Vec<&str> = text.split('_').filter(|s| !s.is_empty()).collect();
    let rule_of = |segment: &str| {
        INFERENCE
            .iter()
            .position(|(verbs, _)| verbs.contains(&segment))
    };
    let Some(first) = segments.first().and_then(|s| rule_of(s)) else {
        return Err(syn::Error::new(
            name.span(),
            format!(
                "cannot infer privileges from the handler name `{text}`: it does not start with a known verb (get, list, search, find, count, create, add, insert, update, edit, modify, patch, delete, remove, write, execute, run, approve, reject, import, export, print); declare them explicitly, e.g. `#[privileges(READ)]`"
            ),
        ));
    };
    if let Some(other) = segments[1..]
        .iter()
        .filter_map(|s| rule_of(s).map(|r| (s, r)))
        .find(|(_, r)| *r != first)
    {
        return Err(syn::Error::new(
            name.span(),
            format!(
                "the handler name `{text}` is ambiguous: `{}` implies {} but `{}` implies {}; declare the privileges explicitly",
                segments[0], INFERENCE[first].1, other.0, INFERENCE[other.1].1
            ),
        ));
    }
    Ok(Privileges {
        flags: vec![INFERENCE[first].1.to_owned()],
        custom: Vec::new(),
        mode: PrivilegeMode::All,
        inferred: true,
    })
}

fn valid_privilege_name(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|b| b == b'!' || (b'#'..=b'[').contains(&b) || (b']'..=b'~').contains(&b))
}

fn parse_privileges(attr: &Attribute, handler: &Ident) -> syn::Result<Privileges> {
    let tokens = match &attr.meta {
        Meta::Path(_) => return infer_privileges(handler),
        Meta::List(list) => list.tokens.clone(),
        Meta::NameValue(nv) => {
            return Err(syn::Error::new_spanned(
                nv,
                "write `#[privileges(READ | UPDATE)]`, `#[privileges(\"custom\")]` or `#[privileges()]` to infer from the handler name",
            ));
        }
    };
    if tokens.is_empty() {
        return infer_privileges(handler);
    }
    syn::parse::Parser::parse2(parse_privilege_body, tokens)
}

fn parse_privilege_body(input: ParseStream) -> syn::Result<Privileges> {
    let mut mode = PrivilegeMode::All;
    let explicit_mode = if (input.peek(Ident) && input.peek2(Token![=])) && !input.peek2(Token![==])
    {
        let key: Ident = input.parse()?;
        input.parse::<Token![=]>()?;
        mode = match key.to_string().as_str() {
            "all" => PrivilegeMode::All,
            "any" => PrivilegeMode::Any,
            other => {
                return Err(syn::Error::new(
                    key.span(),
                    format!("unknown matching mode `{other}`; use `all = ...` or `any = ...`"),
                ));
            }
        };
        Some(key)
    } else {
        None
    };
    let mut flags: Vec<String> = Vec::new();
    let mut custom: Vec<LitStr> = Vec::new();
    let mut saw_flags = false;
    loop {
        if input.is_empty() {
            break;
        }
        if input.peek(LitStr) {
            let lit: LitStr = input.parse()?;
            let value = lit.value();
            if !valid_privilege_name(&value) {
                return Err(syn::Error::new(
                    lit.span(),
                    "custom privilege names are non-empty and use visible ASCII without spaces, quotes or backslashes",
                ));
            }
            if custom.iter().any(|c| c.value() == value) {
                return Err(syn::Error::new(
                    lit.span(),
                    format!("privilege \"{value}\" is listed more than once"),
                ));
            }
            custom.push(lit);
        } else if input.peek(Ident) {
            if saw_flags {
                return Err(input.error(
                    "combine built-in privileges with `|` in one expression, e.g. `CREATE | UPDATE`",
                ));
            }
            saw_flags = true;
            loop {
                let ident: Ident = input.parse()?;
                let name = ident.to_string();
                if !BUILT_IN_PRIVILEGES.contains(&name.as_str()) {
                    return Err(syn::Error::new(
                        ident.span(),
                        format!(
                            "unknown built-in privilege `{name}`; expected one of {}, or a custom privilege as a string literal",
                            BUILT_IN_PRIVILEGES.join(", ")
                        ),
                    ));
                }
                if flags.contains(&name) {
                    return Err(syn::Error::new(
                        ident.span(),
                        format!("`{name}` is listed more than once"),
                    ));
                }
                let overlaps_write = (flags.iter().any(|f| f == "WRITE")
                    && WRITE_PARTS.contains(&name.as_str()))
                    || (name == "WRITE" && flags.iter().any(|f| WRITE_PARTS.contains(&f.as_str())));
                if overlaps_write {
                    return Err(syn::Error::new(
                        ident.span(),
                        format!(
                            "`{name}` overlaps with `WRITE`, which already means CREATE | UPDATE | DELETE"
                        ),
                    ));
                }
                flags.push(name);
                if input.peek(Token![|]) && !input.peek(Token![||]) {
                    input.parse::<Token![|]>()?;
                } else {
                    break;
                }
            }
        } else {
            return Err(input.error(
                "expected a built-in privilege such as `READ` or a custom privilege string",
            ));
        }
        if input.is_empty() {
            break;
        }
        input.parse::<Token![,]>()?;
    }
    if flags.is_empty() && custom.is_empty() {
        let message = "an explicit privilege requirement cannot be empty";
        return Err(match explicit_mode {
            Some(key) => syn::Error::new(key.span(), message),
            None => input.error(message),
        });
    }
    Ok(Privileges {
        flags,
        custom,
        mode,
        inferred: false,
    })
}

struct UploadGroupArgs {
    name: Ident,
    min_count: u32,
    max_count: u32,
    max_size: Option<u64>,
    extensions: Vec<String>,
    media_types: Vec<String>,
}

struct UploadArgs {
    data: Option<LitStr>,
    groups: Vec<UploadGroupArgs>,
}

impl UploadArgs {
    fn tokens(&self) -> TokenStream2 {
        let data = self
            .data
            .as_ref()
            .map_or_else(|| "data".to_owned(), LitStr::value);
        let groups = self.groups.iter().map(|g| {
            let name = g.name.to_string();
            let name = name.trim_start_matches("r#");
            let min = g.min_count;
            let max = g.max_count;
            let size = match g.max_size {
                Some(size) => quote! { ::core::option::Option::Some(#size) },
                None => quote! { ::core::option::Option::None },
            };
            let extensions = &g.extensions;
            let media = &g.media_types;
            quote! {
                ::unvs::web::upload::UploadGroup {
                    name: #name,
                    min_count: #min,
                    max_count: #max,
                    max_size: #size,
                    extensions: &[#(#extensions),*],
                    media_types: &[#(#media),*],
                }
            }
        });
        quote! {
            ::unvs::web::upload::UploadRules {
                data_field: #data,
                groups: &[#(#groups),*],
            }
        }
    }
}

fn parse_size(lit: &syn::Lit) -> syn::Result<u64> {
    let invalid = |span: Span| {
        syn::Error::new(
            span,
            "sizes are a byte count or a string such as \"512KB\", \"5MB\" or \"1GB\" (KB = 1024 bytes; KiB, MiB and GiB are accepted too)",
        )
    };
    let value = match lit {
        syn::Lit::Int(int) => int.base10_parse::<u64>()?,
        syn::Lit::Str(text) => {
            let raw = text.value();
            let trimmed = raw.trim();
            let split = trimmed
                .find(|c: char| !c.is_ascii_digit())
                .unwrap_or(trimmed.len());
            let (number, unit) = trimmed.split_at(split);
            let number: u64 = number.parse().map_err(|_| invalid(text.span()))?;
            let factor: u64 = match unit.trim().to_ascii_uppercase().as_str() {
                "" | "B" => 1,
                "KB" | "KIB" | "K" => 1024,
                "MB" | "MIB" | "M" => 1024 * 1024,
                "GB" | "GIB" | "G" => 1024 * 1024 * 1024,
                _ => return Err(invalid(text.span())),
            };
            number
                .checked_mul(factor)
                .ok_or_else(|| invalid(text.span()))?
        }
        other => return Err(invalid(other.span())),
    };
    if value == 0 {
        return Err(syn::Error::new(
            lit.span(),
            "a size limit must be greater than zero",
        ));
    }
    Ok(value)
}

fn parse_string_list(input: ParseStream) -> syn::Result<Vec<LitStr>> {
    let content;
    bracketed!(content in input);
    Ok(Punctuated::<LitStr, Token![,]>::parse_terminated(&content)?
        .into_iter()
        .collect())
}

fn parse_upload_group(name: Ident, input: ParseStream) -> syn::Result<UploadGroupArgs> {
    let content;
    syn::parenthesized!(content in input);
    let mut required: Option<(bool, Span)> = None;
    let mut min_count: Option<(u32, Span)> = None;
    let mut max_count: Option<(u32, Span)> = None;
    let mut max_size: Option<u64> = None;
    let mut extensions: Option<Vec<String>> = None;
    let mut media_types: Option<Vec<String>> = None;
    while !content.is_empty() {
        let key: Ident = content.parse()?;
        content.parse::<Token![=]>()?;
        let duplicate = || syn::Error::new(key.span(), format!("duplicate `{key}` argument"));
        match key.to_string().as_str() {
            "required" => {
                if required.is_some() {
                    return Err(duplicate());
                }
                let lit: syn::LitBool = content.parse()?;
                required = Some((lit.value, lit.span()));
            }
            "min_count" | "max_count" => {
                let lit: LitInt = content.parse()?;
                let value: u32 = lit.base10_parse()?;
                let slot = if key == "min_count" {
                    &mut min_count
                } else {
                    &mut max_count
                };
                if slot.is_some() {
                    return Err(duplicate());
                }
                *slot = Some((value, lit.span()));
            }
            "max_size" => {
                if max_size.is_some() {
                    return Err(duplicate());
                }
                let lit: syn::Lit = content.parse()?;
                max_size = Some(parse_size(&lit)?);
            }
            "extensions" => {
                if extensions.is_some() {
                    return Err(duplicate());
                }
                let list = parse_string_list(&content)?;
                if list.is_empty() {
                    return Err(syn::Error::new(
                        key.span(),
                        "`extensions` cannot be empty; omit it to accept any extension",
                    ));
                }
                let mut values: Vec<String> = Vec::new();
                for lit in list {
                    let value = lit.value().trim_start_matches('.').to_ascii_lowercase();
                    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_alphanumeric()) {
                        return Err(syn::Error::new(
                            lit.span(),
                            "extensions are ASCII letters and digits, such as \"png\"",
                        ));
                    }
                    if values.contains(&value) {
                        return Err(syn::Error::new(
                            lit.span(),
                            format!("extension `{value}` is listed more than once"),
                        ));
                    }
                    values.push(value);
                }
                extensions = Some(values);
            }
            "media_types" => {
                if media_types.is_some() {
                    return Err(duplicate());
                }
                let list = parse_string_list(&content)?;
                if list.is_empty() {
                    return Err(syn::Error::new(
                        key.span(),
                        "`media_types` cannot be empty; omit it to accept any media type",
                    ));
                }
                let mut values: Vec<String> = Vec::new();
                for lit in list {
                    let value = lit.value().to_ascii_lowercase();
                    let valid = value.split_once('/').is_some_and(|(a, b)| {
                        !a.is_empty()
                            && !b.is_empty()
                            && value
                                .bytes()
                                .all(|c| c.is_ascii_alphanumeric() || b"/.+-*".contains(&c))
                    });
                    if !valid {
                        return Err(syn::Error::new(
                            lit.span(),
                            "media types look like \"image/png\" (`image/*` matches a whole family)",
                        ));
                    }
                    values.push(value);
                }
                media_types = Some(values);
            }
            other => {
                return Err(syn::Error::new(
                    key.span(),
                    format!(
                        "unknown upload group argument `{other}`; expected `required`, `min_count`, `max_count`, `max_size`, `extensions` or `media_types`"
                    ),
                ));
            }
        }
        if !content.is_empty() {
            content.parse::<Token![,]>()?;
        }
    }
    let (required, required_span) = match required {
        Some((value, span)) => (Some(value), span),
        None => (None, name.span()),
    };
    let min = match (required, min_count) {
        (Some(false), Some((min, span))) if min > 0 => {
            return Err(syn::Error::new(
                span,
                format!("`required = false` contradicts `min_count = {min}`"),
            ));
        }
        (Some(true), Some((0, span))) => {
            return Err(syn::Error::new(
                span,
                "`required = true` contradicts `min_count = 0`",
            ));
        }
        (_, Some((min, _))) => min,
        (Some(true), None) => 1,
        _ => 0,
    };
    let max = match max_count {
        Some((0, span)) => {
            return Err(syn::Error::new(span, "`max_count` must be at least 1"));
        }
        Some((max, span)) if max < min => {
            return Err(syn::Error::new(
                span,
                format!("`max_count = {max}` is smaller than the minimum of {min}"),
            ));
        }
        Some((max, _)) => max,
        None => min.max(1),
    };
    let _ = required_span;
    Ok(UploadGroupArgs {
        name,
        min_count: min,
        max_count: max,
        max_size,
        extensions: extensions.unwrap_or_default(),
        media_types: media_types.unwrap_or_default(),
    })
}

impl Parse for UploadArgs {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let mut data: Option<LitStr> = None;
        let mut groups: Vec<UploadGroupArgs> = Vec::new();
        while !input.is_empty() {
            let key: Ident = input.parse()?;
            if input.peek(Token![=]) {
                input.parse::<Token![=]>()?;
                if key != "data" {
                    return Err(syn::Error::new(
                        key.span(),
                        format!(
                            "unknown `upload` argument `{key}`; expected `data = \"part\"` or a file group such as `avatar(max_count = 1)`"
                        ),
                    ));
                }
                if data.is_some() {
                    return Err(syn::Error::new(key.span(), "duplicate `data` argument"));
                }
                let lit: LitStr = input.parse()?;
                if lit.value().is_empty() {
                    return Err(syn::Error::new(
                        lit.span(),
                        "the data part name cannot be empty",
                    ));
                }
                data = Some(lit);
            } else if input.peek(syn::token::Paren) {
                let group = parse_upload_group(key, input)?;
                let name = group.name.to_string();
                if groups.iter().any(|g| g.name == name) {
                    return Err(syn::Error::new(
                        group.name.span(),
                        format!("file group `{name}` is declared more than once"),
                    ));
                }
                groups.push(group);
            } else {
                return Err(syn::Error::new(
                    key.span(),
                    format!("declare the file group as `{key}(...)`, e.g. `{key}(max_count = 1)`"),
                ));
            }
            if !input.is_empty() {
                input.parse::<Token![,]>()?;
            }
        }
        let data_name = data
            .as_ref()
            .map_or_else(|| "data".to_owned(), LitStr::value);
        if let Some(group) = groups.iter().find(|g| g.name == data_name.as_str()) {
            return Err(syn::Error::new(
                group.name.span(),
                format!(
                    "file group `{data_name}` has the same name as the JSON data part; rename it or set `data = \"...\"`"
                ),
            ));
        }
        if groups.is_empty() {
            return Err(syn::Error::new(
                Span::call_site(),
                "`#[upload]` needs at least one file group, e.g. `#[upload(avatar(max_count = 1))]`",
            ));
        }
        Ok(Self { data, groups })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DtoDirection {
    Both,
    Input,
    Output,
}

#[proc_macro_attribute]
pub fn dto(attr: TokenStream, item: TokenStream) -> TokenStream {
    let attr = TokenStream2::from(attr);
    match expand_dto(attr, item) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

fn expand_dto(attr: TokenStream2, item: TokenStream) -> syn::Result<TokenStream2> {
    let direction = if attr.is_empty() {
        DtoDirection::Both
    } else {
        let ident: Ident = syn::parse2(attr.clone()).map_err(|_| {
            syn::Error::new_spanned(&attr, "use `#[dto]`, `#[dto(input)]` or `#[dto(output)]`")
        })?;
        match ident.to_string().as_str() {
            "input" => DtoDirection::Input,
            "output" => DtoDirection::Output,
            _ => {
                return Err(syn::Error::new(
                    ident.span(),
                    "use `#[dto]`, `#[dto(input)]` or `#[dto(output)]`",
                ));
            }
        }
    };
    let item: syn::Item = syn::parse(item)?;
    let attrs = match &item {
        syn::Item::Struct(s) => &s.attrs,
        syn::Item::Enum(e) => &e.attrs,
        other => {
            return Err(syn::Error::new_spanned(
                other,
                "`#[dto]` applies to structs and enums",
            ));
        }
    };
    for attr in attrs {
        if attr_is(attr, "dto") {
            return Err(syn::Error::new_spanned(
                attr,
                "`#[dto]` is applied more than once",
            ));
        }
        if attr.path().is_ident("derive") {
            let derived = attr.parse_args_with(Punctuated::<Path, Token![,]>::parse_terminated)?;
            for path in derived {
                let Some(last) = path.segments.last() else {
                    continue;
                };
                if last.ident == "Serialize" || last.ident == "Deserialize" {
                    return Err(syn::Error::new_spanned(
                        &path,
                        format!(
                            "remove `{}` from `#[derive(...)]`: `#[dto]` already generates the Serde implementations",
                            last.ident
                        ),
                    ));
                }
            }
        }
        if attr.path().is_ident("serde") {
            let mut crate_override = false;
            let _ = attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("crate") {
                    crate_override = true;
                }
                if meta.input.peek(Token![=]) {
                    let _: syn::Expr = meta.value()?.parse()?;
                } else if meta.input.peek(syn::token::Paren) {
                    let _content;
                    syn::parenthesized!(_content in meta.input);
                }
                Ok(())
            });
            if crate_override {
                return Err(syn::Error::new_spanned(
                    attr,
                    "`#[dto]` sets `#[serde(crate = ...)]` itself; remove it",
                ));
            }
        }
    }
    let derives = match direction {
        DtoDirection::Both => quote! {
            ::unvs::web::__private::serde::Serialize,
            ::unvs::web::__private::serde::Deserialize
        },
        DtoDirection::Input => quote! { ::unvs::web::__private::serde::Deserialize },
        DtoDirection::Output => quote! { ::unvs::web::__private::serde::Serialize },
    };
    Ok(quote! {
        #[derive(#derives)]
        #[serde(crate = "::unvs::web::__private::serde")]
        #item
    })
}

const CONSUMED_MARKER: &str = "__framework_consumed";

fn is_consumed_marker(attr: &TokenStream) -> bool {
    let attr = TokenStream2::from(attr.clone());
    let mut tokens = attr.into_iter();
    matches!(
        (tokens.next(), tokens.next()),
        (Some(proc_macro2::TokenTree::Ident(ident)), None) if ident == CONSUMED_MARKER
    )
}

fn consumed_markers(attrs: &[Attribute]) -> TokenStream2 {
    let mut seen: Vec<String> = Vec::new();
    let mut markers = Vec::new();
    let marker = format_ident!("{}", CONSUMED_MARKER);
    for attr in attrs {
        let path = attr.path();
        let key = quote!(#path).to_string();
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        markers.push(quote! {
            #[#path(#marker)]
            const _: () = ();
        });
    }
    quote! { #(#markers)* }
}
