//! Procedural macros for `framework-core`. Use them through `framework_core::route`.

#![forbid(unsafe_code)]

use proc_macro::TokenStream;
use proc_macro2::{Span, TokenStream as TokenStream2};
use quote::{ToTokens, format_ident, quote};
use syn::parse::{Parse, ParseStream};
use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::{
    FnArg, GenericArgument, Ident, ItemFn, LitStr, Pat, PathArguments, ReturnType, Token, Type,
    bracketed,
};

const SUPPORTED_METHODS: [&str; 5] = ["GET", "POST", "PUT", "PATCH", "DELETE"];

/// Declares an HTTP endpoint on an `async fn`.
///
/// ```ignore
/// #[route(path = "/search", methods = [GET, POST], inject = [UserService, RoleService])]
/// pub async fn search(
///     input: SearchUserInput,
///     user_service: Arc<UserService>,
///     role_service: Arc<RoleService>,
/// ) -> SearchUserOutput { /* ... */ }
/// ```
///
/// The function is kept unchanged (call it directly in unit tests). The macro adds
/// `search_route() -> framework_core::RouteHandler`, which carries one generated Axum adapter
/// per method; every adapter calls the same function.
///
/// Arguments:
/// - `path` (required): starts with `/`; parameters are whole segments, `{id}` or `{*rest}`.
///   Each parameter binds the function argument with the same name.
/// - `methods` (required): any of `GET`, `POST`, `PUT`, `PATCH`, `DELETE`, each at most once.
/// - `inject` (optional): types resolved from the request scope; each needs exactly one
///   argument of type `Arc<T>` (`Arc<dyn T>` for trait objects), and vice versa.
/// - `input` (optional): `query` or `json`. Default: `query` for GET and DELETE, `json` for
///   POST, PUT and PATCH. At most one argument may be the input DTO.
///
/// Return `T: Serialize` (200 JSON), `Created<T>` (201), `NoContent` or `()` (204), or a
/// `Result<_, E: IntoResponse>` of these (normally `Result<_, AppError>`).
#[proc_macro_attribute]
pub fn route(attr: TokenStream, item: TokenStream) -> TokenStream {
    let args = syn::parse_macro_input!(attr as RouteArgs);
    let func = syn::parse_macro_input!(item as ItemFn);
    match expand(args, func) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum InputMode {
    Query,
    Json,
}

struct RouteArgs {
    path: LitStr,
    methods: Vec<Ident>,
    inject: Vec<Type>,
    input: Option<(Ident, InputMode)>,
}

impl Parse for RouteArgs {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let mut path: Option<LitStr> = None;
        let mut methods: Option<Vec<Ident>> = None;
        let mut inject: Option<Vec<Type>> = None;
        let mut input_mode: Option<(Ident, InputMode)> = None;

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
                "inject" => {
                    if inject.is_some() {
                        return Err(duplicate());
                    }
                    let content;
                    bracketed!(content in input);
                    inject = Some(
                        Punctuated::<Type, Token![,]>::parse_terminated(&content)?
                            .into_iter()
                            .collect(),
                    );
                }
                "input" => {
                    if input_mode.is_some() {
                        return Err(duplicate());
                    }
                    let mode: Ident = input.parse()?;
                    let parsed = match mode.to_string().as_str() {
                        "query" => InputMode::Query,
                        "json" => InputMode::Json,
                        _ => {
                            return Err(syn::Error::new(
                                mode.span(),
                                "`input` must be `query` or `json`",
                            ));
                        }
                    };
                    input_mode = Some((mode, parsed));
                }
                other => {
                    return Err(syn::Error::new(
                        key.span(),
                        format!(
                            "unknown `route` argument `{other}`; expected `path`, `methods`, `inject` or `input`"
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
            inject: inject.unwrap_or_default(),
            input: input_mode,
        })
    }
}

/// Collects several errors and reports them together.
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

/// Validates the path template and returns its parameter names in order.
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
                format!("`{segment}`: write path parameters as `{{name}}` (or `{{*name}}` for a wildcard)"),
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

/// `Arc<T>` → `T`.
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

/// Comparable spelling of an injected type: `dyn IUserService` and `IUserService` are equal.
fn type_key(ty: &Type) -> String {
    let text = ty.to_token_stream().to_string();
    text.strip_prefix("dyn ").unwrap_or(&text).replace(' ', "")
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

struct Injected {
    name: Ident,
    ty: Type,
}

fn expand(args: RouteArgs, func: ItemFn) -> syn::Result<TokenStream2> {
    let mut errors = Errors::default();
    let sig = &func.sig;

    if sig.asyncness.is_none() {
        errors.push(syn::Error::new(
            sig.fn_token.span(),
            "`#[route]` handlers must be `async fn`",
        ));
    }
    if !sig.generics.params.is_empty() || sig.generics.where_clause.is_some() {
        errors.push(syn::Error::new(
            sig.generics.span(),
            "`#[route]` handlers cannot be generic",
        ));
    }

    // Methods: supported, unique, non-empty.
    let mut methods: Vec<Ident> = Vec::new();
    if args.methods.is_empty() {
        errors.push(syn::Error::new(
            args.path.span(),
            "`methods` must list at least one HTTP method",
        ));
    }
    for method in &args.methods {
        let name = method.to_string();
        if !SUPPORTED_METHODS.contains(&name.as_str()) {
            errors.push(syn::Error::new(
                method.span(),
                format!(
                    "unsupported HTTP method `{name}`; supported: {}",
                    SUPPORTED_METHODS.join(", ")
                ),
            ));
        } else if methods.iter().any(|m| *m == name) {
            errors.push(syn::Error::new(
                method.span(),
                format!("method `{name}` is listed more than once"),
            ));
        } else {
            methods.push(method.clone());
        }
    }

    // Duplicate inject entries.
    let mut inject_keys: Vec<String> = Vec::new();
    for ty in &args.inject {
        let key = type_key(ty);
        if inject_keys.contains(&key) {
            errors.push(syn::Error::new_spanned(
                ty,
                format!("`{key}` is listed more than once in `inject`"),
            ));
        }
        inject_keys.push(key);
    }

    let path_names = path_parameters(&args.path, &mut errors);

    // Classify parameters.
    let mut call_args: Vec<Ident> = Vec::new();
    let mut injected: Vec<Injected> = Vec::new();
    let mut path_params: Vec<(Ident, Type)> = Vec::new();
    let mut input_param: Option<(Ident, Type)> = None;
    for arg in &sig.inputs {
        let FnArg::Typed(typed) = arg else {
            errors.push(syn::Error::new(
                arg.span(),
                "`#[route]` handlers cannot take `self`",
            ));
            continue;
        };
        let Pat::Ident(pat) = typed.pat.as_ref() else {
            errors.push(syn::Error::new(
                typed.pat.span(),
                "use a plain identifier for handler parameters",
            ));
            continue;
        };
        if pat.by_ref.is_some() || pat.subpat.is_some() {
            errors.push(syn::Error::new(
                typed.pat.span(),
                "use a plain identifier for handler parameters",
            ));
            continue;
        }
        let name = pat.ident.clone();
        call_args.push(name.clone());
        let ty = typed.ty.as_ref();

        if let Some(inner) = arc_inner(ty) {
            if inject_keys.contains(&type_key(inner)) {
                injected.push(Injected {
                    name,
                    ty: inner.clone(),
                });
            } else {
                errors.push(syn::Error::new_spanned(
                    ty,
                    format!(
                        "parameter `{name}` has type `Arc<{}>`, but `{}` is not listed in `inject = [...]`",
                        type_key(inner),
                        type_key(inner)
                    ),
                ));
            }
        } else if path_names.iter().any(|p| name == p) {
            path_params.push((name, ty.clone()));
        } else if let Some((first, _)) = &input_param {
            errors.push(syn::Error::new_spanned(
                &typed.pat,
                format!(
                    "parameter `{name}` is neither injected nor a path parameter, and `{first}` is already the \
                     input DTO; a handler takes at most one input DTO"
                ),
            ));
        } else {
            input_param = Some((name, ty.clone()));
        }
    }

    // Every inject entry needs its Arc parameter.
    for ty in &args.inject {
        let key = type_key(ty);
        if !injected.iter().any(|i| type_key(&i.ty) == key) {
            errors.push(syn::Error::new_spanned(
                ty,
                format!("`{key}` is listed in `inject` but no parameter has type `Arc<{key}>`"),
            ));
        }
    }
    // Every path segment needs its parameter.
    for name in &path_names {
        if !path_params.iter().any(|(n, _)| n == name) {
            errors.push(syn::Error::new(
                args.path.span(),
                format!(
                    "path parameter `{{{name}}}` has no matching function parameter named `{name}`"
                ),
            ));
        }
    }
    errors.finish()?;

    // Order path parameters as they appear in the path.
    path_params.sort_by_key(|(n, _)| path_names.iter().position(|p| n == p));

    let fn_name = &sig.ident;
    let vis = &func.vis;
    let route_fn = format_ident!("{}_route", fn_name);
    let path_lit = &args.path;

    // Path parameter names travel with the extractor type so errors can name the parameter.
    let path_names_ty = format_ident!("__FwPathNames");
    let path_names_item = if path_params.is_empty() {
        quote! {}
    } else {
        quote! {
            struct #path_names_ty;
            impl ::framework_core::extract::PathNames for #path_names_ty {
                const NAMES: &'static [&'static str] = &[#(#path_names),*];
            }
        }
    };
    let path_extractor = match path_params.as_slice() {
        [] => quote! {},
        [(name, ty)] => quote! {
            ::framework_core::extract::NamedPathParams(#name, _):
                ::framework_core::extract::NamedPathParams<#ty, #path_names_ty>,
        },
        many => {
            let names = many.iter().map(|(n, _)| n);
            let types = many.iter().map(|(_, t)| t);
            quote! {
                ::framework_core::extract::NamedPathParams((#(#names),*), _):
                    ::framework_core::extract::NamedPathParams<(#(#types),*), #path_names_ty>,
            }
        }
    };

    let scope_param = if injected.is_empty() {
        quote! {}
    } else {
        quote! { __fw_scope: ::framework_core::RequestScope, }
    };
    let resolutions = injected.iter().map(|Injected { name, ty }| {
        quote! {
            let #name: ::std::sync::Arc<#ty> = match __fw_scope.resolve::<#ty>() {
                ::std::result::Result::Ok(service) => service,
                ::std::result::Result::Err(error) => return ::framework_core::__private::di_failure(error),
            };
        }
    });
    let resolutions = quote! { #(#resolutions)* };

    let respond = match classify_return(&sig.output) {
        Return::Unit => quote! {
            let () = __fw_output;
            ::framework_core::__private::no_content()
        },
        Return::Value => {
            quote! { ::framework_core::__private::IntoApiResponse::into_api_response(__fw_output) }
        }
        Return::Result { unit_ok: true } => {
            quote! { ::framework_core::__private::respond_unit_result(__fw_output) }
        }
        Return::Result { unit_ok: false } => {
            quote! { ::framework_core::__private::respond_result(__fw_output) }
        }
    };

    let mut adapters = Vec::new();
    let mut endpoints = Vec::new();
    for method in &methods {
        let upper = method.to_string();
        let lower = format_ident!("{}", upper.to_lowercase());
        let adapter = format_ident!("__fw_{}_{}", fn_name, upper.to_lowercase());
        let mode = match &args.input {
            Some((_, mode)) => *mode,
            None if upper == "GET" || upper == "DELETE" => InputMode::Query,
            None => InputMode::Json,
        };
        let input_extractor = match (&input_param, mode) {
            (None, _) => quote! {},
            (Some((name, ty)), InputMode::Query) => {
                quote! { ::framework_core::extract::QueryParams(#name): ::framework_core::extract::QueryParams<#ty>, }
            }
            (Some((name, ty)), InputMode::Json) => {
                quote! { ::framework_core::extract::JsonBody(#name): ::framework_core::extract::JsonBody<#ty>, }
            }
        };
        adapters.push(quote! {
            async fn #adapter(
                #scope_param
                #path_extractor
                #input_extractor
            ) -> ::framework_core::__private::Response {
                #resolutions
                let __fw_output = #fn_name(#(#call_args),*).await;
                #respond
            }
        });
        endpoints.push(quote! {
            .endpoint(
                ::framework_core::__private::Method::#method,
                ::framework_core::__private::routing::#lower(#adapter),
            )
        });
    }

    let doc = format!(
        "Route registration for [`{fn_name}`]: {} {}.",
        methods_text(&methods),
        args.path.value()
    );
    Ok(quote! {
        #func

        #[doc = #doc]
        #vis fn #route_fn() -> ::framework_core::RouteHandler {
            #path_names_item
            #(#adapters)*
            ::framework_core::RouteHandler::new(::core::stringify!(#fn_name), #path_lit)
                #(#endpoints)*
        }
    })
}

fn methods_text(methods: &[Ident]) -> String {
    methods
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}
