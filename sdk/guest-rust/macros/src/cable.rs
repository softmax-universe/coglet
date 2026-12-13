mod expand;
pub use expand::expand;
use std::collections::BTreeSet;
use syn::{
    Ident, Lit, LitBool, LitInt, LitStr, Token, Type, Visibility, braced, bracketed, parenthesized,
    parse::{Parse, ParseStream},
};

pub struct CableModule {
    vis: Visibility,
    mod_name: Ident,
    hub: Option<HubDecl>,
    routes: Vec<RouteDecl>,
    outs: Vec<OutDecl>,
}

struct HubDecl {
    address: LitStr,
    subscribes: Vec<LitStr>,
    needs: Vec<LitStr>,
    owns: Vec<LitStr>,
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum TargetDecl {
    Supervisor,
    Worker(String),
}

enum LitGuardDecl {
    Text(LitStr),
    Uint(u64),
    Int(i64),
    Bool(bool),
}

enum FieldDecl {
    Ignore {
        key: String,
    },
    Literal {
        key: String,
        guard: LitGuardDecl,
    },
    Bind {
        key: String,
        var: Ident,
        ty: Box<Type>,
    },
}

struct PathBindDecl {
    var: Ident,
    ty: Type,
}

struct RouteDecl {
    target: TargetDecl,
    path: LitStr,
    path_binds: Vec<PathBindDecl>,
    fields: Vec<FieldDecl>,
    handler: Ident,
}

struct OutDecl {
    fn_name: Ident,
    path: LitStr,
    path_binds: Vec<PathBindDecl>,
    fields: Vec<FieldDecl>,
}

impl Parse for CableModule {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let vis: Visibility = input.parse()?;
        input.parse::<Token![mod]>()?;
        let mod_name: Ident = input.parse()?;
        let body;
        braced!(body in input);

        let mut hub = None;
        let mut routes = Vec::new();
        let mut outs = Vec::new();

        while !body.is_empty() {
            if body.peek(Token![in]) {
                let kw = body.parse::<Token![in]>()?;
                if !routes.is_empty() {
                    return Err(syn::Error::new(kw.span, "duplicate routes/in section"));
                }
                routes = parse_routes_block(&body)?;
                continue;
            }
            let section: Ident = body.parse()?;
            if section == "hub" {
                if hub.is_some() {
                    return Err(syn::Error::new(section.span(), "duplicate hub section"));
                }
                hub = Some(parse_hub_block(&body)?);
            } else if section == "routes" {
                if !routes.is_empty() {
                    return Err(syn::Error::new(section.span(), "duplicate routes section"));
                }
                routes = parse_routes_block(&body)?;
            } else if section == "out" {
                if !outs.is_empty() {
                    return Err(syn::Error::new(section.span(), "duplicate out section"));
                }
                outs = parse_outs_block(&body)?;
            } else {
                return Err(syn::Error::new(
                    section.span(),
                    "expected `hub`, `routes` (or `in`), or `out` section inside cable! module",
                ));
            }
        }

        if routes.is_empty() {
            return Err(syn::Error::new(
                mod_name.span(),
                "cable! module requires at least one clause in `routes { ... }`",
            ));
        }

        Ok(Self {
            vis,
            mod_name,
            hub,
            routes,
            outs,
        })
    }
}

fn parse_string_list(input: ParseStream<'_>) -> syn::Result<Vec<LitStr>> {
    let content;
    bracketed!(content in input);
    let mut items = Vec::new();
    while !content.is_empty() {
        items.push(content.parse::<LitStr>()?);
        if content.peek(Token![,]) {
            content.parse::<Token![,]>()?;
        } else {
            break;
        }
    }
    Ok(items)
}

fn parse_hub_block(input: ParseStream<'_>) -> syn::Result<HubDecl> {
    let content;
    braced!(content in input);
    let mut address: Option<LitStr> = None;
    let mut subscribes = Vec::new();
    let mut needs = Vec::new();
    let mut owns = Vec::new();

    while !content.is_empty() {
        let key: Ident = content.parse()?;
        content.parse::<Token![:]>()?;
        if key == "address" {
            address = Some(content.parse::<LitStr>()?);
        } else if key == "subscribes" {
            subscribes = parse_string_list(&content)?;
        } else if key == "needs" {
            needs = parse_string_list(&content)?;
        } else if key == "owns" {
            owns = parse_string_list(&content)?;
        } else {
            return Err(syn::Error::new(
                key.span(),
                "unknown hub field; expected `address`, `subscribes`, `needs`, or `owns`",
            ));
        }
        if content.peek(Token![,]) {
            content.parse::<Token![,]>()?;
        }
    }

    let address = address.ok_or_else(|| {
        syn::Error::new(
            proc_macro::Span::call_site().into(),
            "hub block requires `address: \"...\"`",
        )
    })?;
    Ok(HubDecl {
        address,
        subscribes,
        needs,
        owns,
    })
}

fn parse_routes_block(input: ParseStream<'_>) -> syn::Result<Vec<RouteDecl>> {
    let content;
    braced!(content in input);
    let mut routes = Vec::new();
    while !content.is_empty() {
        let target_kw: Ident = content.parse()?;
        let target = if target_kw == "supervisor" {
            TargetDecl::Supervisor
        } else if target_kw == "worker" {
            let inner;
            parenthesized!(inner in content);
            let worker_id = if inner.peek(LitStr) {
                inner.parse::<LitStr>()?.value()
            } else {
                inner.parse::<Ident>()?.to_string()
            };
            if worker_id.is_empty()
                || worker_id.len() > 64
                || !worker_id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            {
                return Err(syn::Error::new(
                    target_kw.span(),
                    "invalid worker identifier",
                ));
            }
            TargetDecl::Worker(worker_id)
        } else {
            return Err(syn::Error::new(
                target_kw.span(),
                "expected `supervisor` or `worker(\"id\")`",
            ));
        };

        content.parse::<Token![::]>()?;
        let path: LitStr = content.parse()?;
        let path_binds = parse_path_binds(&path, true)?;

        let fields = if content.peek(syn::token::Brace) {
            parse_fields_block(&content, true)?
        } else {
            Vec::new()
        };

        check_no_duplicate_binds(&path, &path_binds, &fields)?;

        content.parse::<Token![=>]>()?;
        let handler: Ident = content.parse()?;
        if content.peek(Token![,]) {
            content.parse::<Token![,]>()?;
        }
        routes.push(RouteDecl {
            target,
            path,
            path_binds,
            fields,
            handler,
        });
    }
    Ok(routes)
}

fn parse_outs_block(input: ParseStream<'_>) -> syn::Result<Vec<OutDecl>> {
    let content;
    braced!(content in input);
    let mut outs = Vec::new();
    while !content.is_empty() {
        content.parse::<Token![fn]>()?;
        let fn_name: Ident = content.parse()?;
        let args;
        parenthesized!(args in content);
        let path: LitStr = args.parse()?;
        let path_binds = parse_path_binds(&path, false)?;
        let fields = if args.peek(Token![,]) {
            args.parse::<Token![,]>()?;
            if args.is_empty() {
                Vec::new()
            } else {
                parse_fields_block(&args, false)?
            }
        } else {
            Vec::new()
        };
        check_no_duplicate_binds(&path, &path_binds, &fields)?;
        content.parse::<Token![;]>()?;
        outs.push(OutDecl {
            fn_name,
            path,
            path_binds,
            fields,
        });
    }
    Ok(outs)
}

fn parse_fields_block(input: ParseStream<'_>, allow_ignore: bool) -> syn::Result<Vec<FieldDecl>> {
    let content;
    braced!(content in input);
    let mut fields = Vec::new();
    let mut seen_keys = BTreeSet::new();
    while !content.is_empty() {
        let key_ident: Ident = content.parse()?;
        let key = key_ident.to_string();
        if !seen_keys.insert(key.clone()) {
            return Err(syn::Error::new(
                key_ident.span(),
                format!("duplicate payload key `{key}`"),
            ));
        }
        content.parse::<Token![:]>()?;

        if content.peek(Token![_]) {
            let us = content.parse::<Token![_]>()?;
            if !allow_ignore {
                return Err(syn::Error::new(
                    us.span,
                    "`_` wildcard is only valid in inbound destructuring clauses",
                ));
            }
            fields.push(FieldDecl::Ignore { key });
        } else if content.peek(Token![-]) {
            content.parse::<Token![-]>()?;
            let lit: LitInt = content.parse()?;
            let mag: u64 = lit.base10_parse()?;
            let val = -(i128::from(mag));
            let val_i64 = i64::try_from(val)
                .map_err(|_| syn::Error::new(lit.span(), "signed i64 literal out of range"))?;
            fields.push(FieldDecl::Literal {
                key,
                guard: LitGuardDecl::Int(val_i64),
            });
        } else if content.peek(LitStr) || content.peek(LitInt) || content.peek(LitBool) {
            let lit: Lit = content.parse()?;
            let guard = match lit {
                Lit::Str(s) => LitGuardDecl::Text(s),
                Lit::Bool(b) => LitGuardDecl::Bool(b.value),
                Lit::Int(i) => {
                    let n: u64 = i.base10_parse()?;
                    LitGuardDecl::Uint(n)
                }
                other => {
                    return Err(syn::Error::new_spanned(
                        other,
                        "unsupported literal guard; use string, integer, or bool",
                    ));
                }
            };
            fields.push(FieldDecl::Literal { key, guard });
        } else {
            let ty: Type = content.parse()?;
            fields.push(FieldDecl::Bind {
                key,
                var: key_ident,
                ty: Box::new(ty),
            });
        }

        if content.peek(Token![,]) {
            content.parse::<Token![,]>()?;
        } else {
            break;
        }
    }
    Ok(fields)
}

fn parse_path_binds(path: &LitStr, allow_wildcards: bool) -> syn::Result<Vec<PathBindDecl>> {
    let raw = path.value();
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(syn::Error::new(
            path.span(),
            "path template must not be empty",
        ));
    }
    if trimmed == "*" {
        if !allow_wildcards {
            return Err(syn::Error::new(
                path.span(),
                "outbound structuring path cannot be `*`",
            ));
        }
        return Ok(Vec::new());
    }
    let segs: Vec<&str> = trimmed
        .trim_matches('/')
        .split(['/', '.'])
        .filter(|s| !s.is_empty())
        .collect();
    if segs.is_empty() {
        return Err(syn::Error::new(path.span(), "invalid empty path segments"));
    }

    let mut binds = Vec::new();
    let mut seen = BTreeSet::new();
    for (idx, seg) in segs.iter().enumerate() {
        let is_last = idx + 1 == segs.len();
        if *seg == "*" {
            if !allow_wildcards || !is_last {
                return Err(syn::Error::new(
                    path.span(),
                    "`*` wildcard is only allowed as the trailing segment of an inbound route",
                ));
            }
            continue;
        }
        if *seg == "_" {
            if !allow_wildcards {
                return Err(syn::Error::new(
                    path.span(),
                    "`_` wildcard is only allowed in inbound route templates",
                ));
            }
            continue;
        }
        if let Some(inner) = seg.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
            let inner = inner.trim();
            if let Some(rest_var) = inner.strip_prefix('*') {
                if !allow_wildcards || !is_last {
                    return Err(syn::Error::new(
                        path.span(),
                        "`{*var}` tail capture is only allowed at the end of an inbound route",
                    ));
                }
                let var_name = rest_var.trim();
                let var = syn::parse_str::<Ident>(var_name).map_err(|_| {
                    syn::Error::new(path.span(), format!("invalid tail variable `{var_name}`"))
                })?;
                if !seen.insert(var_name.to_owned()) {
                    return Err(syn::Error::new(
                        path.span(),
                        format!("duplicate path variable `{var_name}`"),
                    ));
                }
                let ty: Type = syn::parse_str("::std::string::String").unwrap();
                binds.push(PathBindDecl { var, ty });
                continue;
            }
            let (var_name, ty_src) = match inner.split_once(':') {
                Some((n, t)) => {
                    let t = t.trim();
                    let mapped = match t {
                        "String" => "::std::string::String",
                        "u64" => "u64",
                        "u32" => "u32",
                        "i64" => "i64",
                        "i32" => "i32",
                        "bool" => "bool",
                        other => {
                            return Err(syn::Error::new(
                                path.span(),
                                format!(
                                    "unsupported path capture type `{other}`; use String, u64, u32, i64, i32, or bool"
                                ),
                            ));
                        }
                    };
                    (n.trim(), mapped)
                }
                None => (inner, "::std::string::String"),
            };
            let var = syn::parse_str::<Ident>(var_name).map_err(|_| {
                syn::Error::new(path.span(), format!("invalid path variable `{var_name}`"))
            })?;
            if !seen.insert(var_name.to_owned()) {
                return Err(syn::Error::new(
                    path.span(),
                    format!("duplicate path variable `{var_name}`"),
                ));
            }
            let ty: Type = syn::parse_str(ty_src).unwrap();
            binds.push(PathBindDecl { var, ty });
        } else if seg.contains(['{', '}']) {
            return Err(syn::Error::new(
                path.span(),
                format!("malformed segment placeholder `{seg}`"),
            ));
        }
    }
    Ok(binds)
}

fn check_no_duplicate_binds(
    path: &LitStr,
    path_binds: &[PathBindDecl],
    fields: &[FieldDecl],
) -> syn::Result<()> {
    let mut names = BTreeSet::new();
    for b in path_binds {
        names.insert(b.var.to_string());
    }
    for f in fields {
        if let FieldDecl::Bind { var, .. } = f
            && !names.insert(var.to_string())
        {
            return Err(syn::Error::new(
                var.span(),
                format!(
                    "variable `{var}` is bound in both path and payload of {}",
                    path.value()
                ),
            ));
        }
    }
    Ok(())
}
