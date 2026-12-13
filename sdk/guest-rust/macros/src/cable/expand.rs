use super::*;
use proc_macro::TokenStream;
use quote::{format_ident, quote};
use std::collections::BTreeMap;

fn to_pascal_case(s: &str) -> String {
    let mut out = String::new();
    for part in s.split(['_', '-']).filter(|p| !p.is_empty()) {
        let mut chars = part.chars();
        if let Some(first) = chars.next() {
            out.extend(first.to_uppercase());
            out.push_str(chars.as_str());
        }
    }
    if out.is_empty() { "Clause".into() } else { out }
}

fn to_snake_case(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c == '-' {
                '_'
            } else {
                c.to_ascii_lowercase()
            }
        })
        .collect()
}

pub fn expand(module: CableModule) -> syn::Result<TokenStream> {
    let vis = &module.vis;
    let mod_name = &module.mod_name;

    let mut rule_builders = Vec::new();
    let mut pattern_fns = Vec::new();
    let mut inbound_variants = Vec::new();
    let mut destructure_arms = Vec::new();

    // Group routes by target to generate SupervisorHandler and per-worker traits + dispatchers.
    let mut target_groups: BTreeMap<TargetDecl, Vec<(usize, &RouteDecl)>> = BTreeMap::new();

    for (idx, route) in module.routes.iter().enumerate() {
        target_groups
            .entry(route.target.clone())
            .or_default()
            .push((idx, route));

        let pat_fn = format_ident!("__pattern_{idx}");
        let path_lit = &route.path;

        let mut field_ops = Vec::new();
        for f in &route.fields {
            match f {
                FieldDecl::Ignore { key } => {
                    field_ops.push(quote! {
                        pat = pat.with_field_ignore(#key).expect("valid cable ignore clause");
                    });
                }
                FieldDecl::Literal { key, guard } => {
                    let g = match guard {
                        LitGuardDecl::Text(s) => {
                            quote! { ::coglet_guest_rust::cable::LiteralGuard::Text(::std::string::String::from(#s)) }
                        }
                        LitGuardDecl::Uint(n) => {
                            quote! { ::coglet_guest_rust::cable::LiteralGuard::Uint(#n) }
                        }
                        LitGuardDecl::Int(n) => {
                            quote! { ::coglet_guest_rust::cable::LiteralGuard::Int(#n) }
                        }
                        LitGuardDecl::Bool(b) => {
                            quote! { ::coglet_guest_rust::cable::LiteralGuard::Bool(#b) }
                        }
                    };
                    field_ops.push(quote! {
                        pat = pat.with_field_literal(#key, #g).expect("valid cable literal guard");
                    });
                }
                FieldDecl::Bind { key, var, ty } => {
                    let var_str = var.to_string();
                    field_ops.push(quote! {
                        pat = pat.with_field_bind(
                            #key,
                            #var_str,
                            <#ty as ::coglet_guest_rust::cable::CableValue>::wire_type(),
                        ).expect("valid cable field bind");
                    });
                }
            }
        }

        pattern_fns.push(quote! {
            fn #pat_fn() -> ::coglet_guest_rust::cable::MailPattern {
                let mut pat = ::coglet_guest_rust::cable::MailPattern::parse_path(#path_lit)
                    .expect("compile-checked cable path pattern");
                #(#field_ops)*
                pat
            }
        });

        let target_expr = match &route.target {
            TargetDecl::Supervisor => quote! { ::coglet_guest_rust::cable::MailTarget::Supervisor },
            TargetDecl::Worker(id) => {
                quote! { ::coglet_guest_rust::cable::MailTarget::worker(#id).expect("valid worker id") }
            }
        };

        rule_builders.push(quote! {
            ::coglet_guest_rust::cable::RouteRule::new(#pat_fn(), #target_expr)
                .expect("valid cable route rule")
        });

        let variant_ident = format_ident!(
            "Clause{}_{}",
            idx,
            to_pascal_case(&route.handler.to_string())
        );
        let mut all_vars = Vec::new();
        let mut all_tys = Vec::new();
        let mut extract_stmts = Vec::new();
        for pb in &route.path_binds {
            let v = &pb.var;
            let t = &pb.ty;
            let vs = v.to_string();
            all_vars.push(v.clone());
            all_tys.push(t.clone());
            extract_stmts.push(quote! {
                let Ok(#v) = bindings.extract::<#t>(#vs) else { return ::core::option::Option::None; };
            });
        }
        for f in &route.fields {
            if let FieldDecl::Bind { var, ty, .. } = f {
                let vs = var.to_string();
                all_vars.push(var.clone());
                all_tys.push((**ty).clone());
                extract_stmts.push(quote! {
                    let Ok(#var) = bindings.extract::<#ty>(#vs) else { return ::core::option::Option::None; };
                });
            }
        }

        let decode_fn = format_ident!("__decode_{idx}");
        if all_vars.is_empty() {
            inbound_variants.push(quote! { #variant_ident });
            pattern_fns.push(quote! {
                fn #decode_fn(event: &::coglet_guest_rust::Event) -> ::core::option::Option<Inbound> {
                    let _bindings = #pat_fn().destructure_event(event)?;
                    ::core::option::Option::Some(Inbound::#variant_ident)
                }
            });
        } else {
            inbound_variants.push(quote! {
                #variant_ident { #( #all_vars: #all_tys ),* }
            });
            pattern_fns.push(quote! {
                fn #decode_fn(event: &::coglet_guest_rust::Event) -> ::core::option::Option<Inbound> {
                    let bindings = #pat_fn().destructure_event(event)?;
                    #(#extract_stmts)*
                    ::core::option::Option::Some(Inbound::#variant_ident { #( #all_vars ),* })
                }
            });
        }

        let handler_name_str = route.handler.to_string();
        destructure_arms.push(quote! {
            if let ::core::option::Option::Some(msg) = #decode_fn(event) {
                return ::core::option::Option::Some((#handler_name_str, #target_expr, msg));
            }
        });
    }

    let mut handler_traits_and_dispatchers = Vec::new();
    for (target, entries) in &target_groups {
        let (trait_ident, dispatch_ident) = match target {
            TargetDecl::Supervisor => (
                format_ident!("SupervisorHandler"),
                format_ident!("dispatch_supervisor"),
            ),
            TargetDecl::Worker(id) => (
                format_ident!("{}WorkerHandler", to_pascal_case(id)),
                format_ident!("dispatch_{}_worker", to_snake_case(id)),
            ),
        };

        let mut methods = Vec::new();
        let mut seen_methods: BTreeMap<String, String> = BTreeMap::new();
        let mut dispatch_clauses = Vec::new();

        for (idx, route) in entries {
            let method = &route.handler;
            let mut vars = Vec::new();
            let mut tys = Vec::new();
            for pb in &route.path_binds {
                vars.push(pb.var.clone());
                tys.push(pb.ty.clone());
            }
            for f in &route.fields {
                if let FieldDecl::Bind { var, ty, .. } = f {
                    vars.push(var.clone());
                    tys.push((**ty).clone());
                }
            }
            let sig_fingerprint = tys
                .iter()
                .map(|t| quote!(#t).to_string())
                .collect::<Vec<_>>()
                .join(",");
            let m_key = method.to_string();
            if let Some(prev) = seen_methods.get(&m_key) {
                if prev != &sig_fingerprint {
                    return Err(syn::Error::new(
                        method.span(),
                        format!(
                            "conflicting parameter types across clauses sharing handler `{m_key}`"
                        ),
                    ));
                }
            } else {
                seen_methods.insert(m_key, sig_fingerprint);
                methods.push(quote! {
                    fn #method<H: ::coglet_guest_rust::Host>(
                        &mut self,
                        ctx: &mut ::coglet_guest_rust::Context<'_, H>,
                        event: &::coglet_guest_rust::Event,
                        #( #vars: #tys ),*
                    ) -> ::core::result::Result<(), ::coglet_guest_rust::HostError>;
                });
            }

            let decode_fn = format_ident!("__decode_{idx}");
            let variant_ident = format_ident!(
                "Clause{}_{}",
                idx,
                to_pascal_case(&route.handler.to_string())
            );
            if vars.is_empty() {
                dispatch_clauses.push(quote! {
                    if let ::core::option::Option::Some(Inbound::#variant_ident) = #decode_fn(event) {
                        handler.#method(ctx, event)?;
                        handled += 1;
                        continue;
                    }
                });
            } else {
                dispatch_clauses.push(quote! {
                    if let ::core::option::Option::Some(Inbound::#variant_ident { #( #vars ),* }) = #decode_fn(event) {
                        handler.#method(ctx, event, #( #vars ),*)?;
                        handled += 1;
                        continue;
                    }
                });
            }
        }

        handler_traits_and_dispatchers.push(quote! {
            pub trait #trait_ident {
                #(#methods)*
            }

            pub fn #dispatch_ident<T: #trait_ident, H: ::coglet_guest_rust::Host>(
                handler: &mut T,
                ctx: &mut ::coglet_guest_rust::Context<'_, H>,
                events: &[::coglet_guest_rust::Event],
            ) -> ::core::result::Result<usize, ::coglet_guest_rust::HostError> {
                let mut handled = 0usize;
                for event in events {
                    #(#dispatch_clauses)*
                }
                ::core::result::Result::Ok(handled)
            }
        });
    }

    let hub_items = if let Some(h) = &module.hub {
        let addr = &h.address;
        let subs = &h.subscribes;
        let needs = &h.needs;
        let owns = &h.owns;
        quote! {
            pub const HUB_ADDRESS: &'static str = #addr;

            pub fn hub_registration(
                coglet_id: impl ::std::convert::Into<::std::string::String>,
            ) -> ::coglet_guest_rust::cable::HubRegistration {
                ::coglet_guest_rust::cable::HubRegistration {
                    coglet_id: coglet_id.into(),
                    hub_address: ::std::string::String::from(#addr),
                    subscribes: ::std::vec![ #( ::std::string::String::from(#subs) ),* ],
                    needs: ::std::vec![ #( ::std::string::String::from(#needs) ),* ],
                    owns: ::std::vec![ #( ::std::string::String::from(#owns) ),* ],
                }
            }

            pub fn stage_hub_registration<H: ::coglet_guest_rust::Host>(
                ctx: &mut ::coglet_guest_rust::Context<'_, H>,
                coglet_id: impl ::std::convert::Into<::std::string::String>,
            ) -> ::core::result::Result<(), ::coglet_guest_rust::HostError> {
                let reg = hub_registration(coglet_id);
                ::coglet_guest_rust::cable::stage_hub_registration(ctx, &reg)
            }
        }
    } else {
        quote! {}
    };

    let mut out_items = Vec::new();
    for out in &module.outs {
        let frame_fn = format_ident!("frame_{}", out.fn_name);
        let event_fn = format_ident!("event_{}", out.fn_name);
        let emit_fn = format_ident!("emit_{}", out.fn_name);
        let path_lit = &out.path;

        let mut params = Vec::new();
        let mut call_args = Vec::new();
        let mut path_pairs = Vec::new();
        let mut map_inserts = Vec::new();

        for pb in &out.path_binds {
            let v = &pb.var;
            let t = &pb.ty;
            let vs = v.to_string();
            params.push(quote! { #v: #t });
            call_args.push(quote! { #v });
            path_pairs.push(quote! { (#vs, ::std::string::ToString::to_string(&#v)) });
        }

        for f in &out.fields {
            match f {
                FieldDecl::Ignore { .. } => {}
                FieldDecl::Literal { key, guard } => {
                    let val_expr = match guard {
                        LitGuardDecl::Text(s) => {
                            quote! { ::coglet_types::Value::Text(::std::string::String::from(#s)) }
                        }
                        LitGuardDecl::Uint(n) => {
                            quote! { ::coglet_types::Value::Integer((#n).into()) }
                        }
                        LitGuardDecl::Int(n) => {
                            quote! { ::coglet_types::Value::Integer((#n).into()) }
                        }
                        LitGuardDecl::Bool(b) => quote! { ::coglet_types::Value::Bool(#b) },
                    };
                    map_inserts.push(quote! {
                        payload.insert(::std::string::String::from(#key), #val_expr);
                    });
                }
                FieldDecl::Bind { key, var, ty } => {
                    params.push(quote! { #var: #ty });
                    call_args.push(quote! { #var });
                    map_inserts.push(quote! {
                        let encoded = <#ty as ::coglet_guest_rust::cable::CableValue>::to_profile_value(&#var)
                            .map_err(::coglet_guest_rust::HostError::Encoding)?;
                        payload.insert(::std::string::String::from(#key), encoded);
                    });
                }
            }
        }

        out_items.push(quote! {
            pub fn #frame_fn(
                #( #params ),*
            ) -> ::core::result::Result<(::std::string::String, ::coglet_types::ProfileMap), ::coglet_guest_rust::HostError> {
                let formatted_path = ::coglet_guest_rust::cable::format_structured_path(
                    #path_lit,
                    &[ #( #path_pairs ),* ],
                ).map_err(::coglet_guest_rust::HostError::Encoding)?;
                #[allow(unused_mut)]
                let mut payload = ::coglet_types::ProfileMap::new();
                #(#map_inserts)*
                ::core::result::Result::Ok((formatted_path, payload))
            }

            pub fn #event_fn(
                source: &str,
                seq: u64,
                logical_time: u64,
                correlation_id: &str,
                #( #params ),*
            ) -> ::core::result::Result<::coglet_guest_rust::Event, ::coglet_guest_rust::HostError> {
                let (kind, payload) = #frame_fn(#( #call_args ),*)?;
                ::core::result::Result::Ok(::coglet_guest_rust::Event {
                    source: ::std::string::String::from(source),
                    kind,
                    seq,
                    logical_time,
                    payload,
                    correlation_id: ::std::string::String::from(correlation_id),
                })
            }

            pub fn #emit_fn<H: ::coglet_guest_rust::Host>(
                ctx: &mut ::coglet_guest_rust::Context<'_, H>,
                coglet: &str,
                deadline: u64,
                correlation_id: &str,
                #( #params ),*
            ) -> ::core::result::Result<::std::string::String, ::coglet_guest_rust::HostError> {
                let (capability, args) = #frame_fn(#( #call_args ),*)?;
                let id = ctx.next_id()?;
                let action = ::coglet_guest_rust::Action {
                    id: id.clone(),
                    coglet: ::std::string::String::from(coglet),
                    capability,
                    args,
                    deadline,
                    correlation_id: ::std::string::String::from(correlation_id),
                };
                ctx.emit(&action)?;
                ::core::result::Result::Ok(id)
            }
        });
    }

    Ok(quote! {
        #[allow(non_snake_case, non_camel_case_types)]
        #vis mod #mod_name {
            use super::*;

            #[derive(Debug, Clone, PartialEq)]
            pub enum Inbound {
                #(#inbound_variants),*
            }

            #(#pattern_fns)*

            pub fn routing_table() -> ::coglet_guest_rust::cable::CableRouteTable {
                ::coglet_guest_rust::cable::CableRouteTable::new(::std::vec![
                    #(#rule_builders),*
                ]).expect("compile-checked cable routing table")
            }

            pub fn stage_routing_table<H: ::coglet_guest_rust::Host>(
                ctx: &mut ::coglet_guest_rust::Context<'_, H>,
            ) -> ::core::result::Result<(), ::coglet_guest_rust::HostError> {
                let table = routing_table();
                ::coglet_guest_rust::cable::stage_routing_table(ctx, &table)
            }

            pub fn destructure(
                event: &::coglet_guest_rust::Event,
            ) -> ::core::option::Option<(&'static str, ::coglet_guest_rust::cable::MailTarget, Inbound)> {
                #(#destructure_arms)*
                ::core::option::Option::None
            }

            #hub_items
            #(#handler_traits_and_dispatchers)*
            #(#out_items)*
        }
    }
    .into())
}
