//! Derive macro `#[derive(Reflect)]` para `omega_reflect`.
//!
//! Se usa a través del re-export `omega_reflect::Reflect`. Genera `Typed`, `Reflect` y
//! `Struct` para structs con campos con nombre y unit structs. El tipo debe implementar
//! `Clone` (lo usa `clone_value`) y cada campo expuesto debe implementar `Reflect`.
//!
//! Atributos de campo (`#[reflect(...)]`, varios por lista o en varias listas):
//! - `range = a..b` o `a..=b` (literales enteros o flotantes, admiten signo `-`).
//! - `step = s` (literal positivo).
//! - `tooltip = "texto"`.
//! - `read_only`, `hidden`, `skip` (no se expone ni lo toca `apply`).
//!
//! No se admiten genéricos: el `TypeInfo` vive en un `static`, que no puede depender de
//! parámetros de tipo.

use proc_macro::TokenStream;
use proc_macro2::{Literal, TokenStream as TokenStream2};
use quote::{quote, quote_spanned};
use syn::spanned::Spanned;
use syn::{
    Data, DeriveInput, Expr, ExprLit, ExprRange, ExprUnary, Fields, Lit, LitStr, UnOp,
    parse_macro_input,
};

/// Deriva `Typed`, `Reflect` y `Struct` de `omega_reflect`.
#[proc_macro_derive(Reflect, attributes(reflect))]
pub fn derive_reflect(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    expand(&input)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Metadatos de un campo leídos de `#[reflect(...)]`.
#[derive(Default)]
struct FieldAttrs {
    range: Option<(f64, f64)>,
    step: Option<f64>,
    tooltip: Option<LitStr>,
    read_only: bool,
    hidden: bool,
    skip: bool,
}

struct ReflectField {
    ident: syn::Ident,
    ty: syn::Type,
    attrs: FieldAttrs,
}

fn expand(input: &DeriveInput) -> syn::Result<TokenStream2> {
    let name = &input.ident;
    let parsed = collect_fields(input)?;

    let exposed: Vec<&ReflectField> = parsed.iter().filter(|f| !f.attrs.skip).collect();
    let count = exposed.len();
    let short_name = LitStr::new(&name.to_string(), name.span());

    let field_infos = exposed.iter().map(|f| field_info(f));
    let field_refs = exposed.iter().enumerate().map(|(i, f)| {
        let ident = &f.ident;
        quote_spanned! {f.ty.span()=>
            #i => ::core::option::Option::Some(::omega_reflect::Reflect::as_reflect(&self.#ident)),
        }
    });
    let field_muts = exposed.iter().enumerate().map(|(i, f)| {
        let ident = &f.ident;
        quote_spanned! {f.ty.span()=>
            #i => ::core::option::Option::Some(
                ::omega_reflect::Reflect::as_reflect_mut(&mut self.#ident)
            ),
        }
    });

    Ok(quote! {
        #[automatically_derived]
        impl ::omega_reflect::Typed for #name {
            fn static_info() -> &'static ::omega_reflect::TypeInfo {
                static FIELDS: [::omega_reflect::FieldInfo; #count] = [#(#field_infos),*];
                static INFO: ::omega_reflect::TypeInfo = ::omega_reflect::TypeInfo {
                    type_name: ::core::concat!(::core::module_path!(), "::", #short_name),
                    short_name: #short_name,
                    kind: ::omega_reflect::TypeKind::Struct(::omega_reflect::StructInfo {
                        fields: &FIELDS,
                    }),
                };
                &INFO
            }
        }

        #[automatically_derived]
        impl ::omega_reflect::Reflect for #name {
            fn type_info(&self) -> &'static ::omega_reflect::TypeInfo {
                <Self as ::omega_reflect::Typed>::static_info()
            }
            fn as_any(&self) -> &dyn ::core::any::Any {
                self
            }
            fn as_any_mut(&mut self) -> &mut dyn ::core::any::Any {
                self
            }
            fn as_reflect(&self) -> &dyn ::omega_reflect::Reflect {
                self
            }
            fn as_reflect_mut(&mut self) -> &mut dyn ::omega_reflect::Reflect {
                self
            }
            fn reflect_ref(&self) -> ::omega_reflect::ReflectRef<'_> {
                ::omega_reflect::ReflectRef::Struct(self)
            }
            fn reflect_mut(&mut self) -> ::omega_reflect::ReflectMut<'_> {
                ::omega_reflect::ReflectMut::Struct(self)
            }
            fn clone_value(&self) -> ::std::boxed::Box<dyn ::omega_reflect::Reflect> {
                ::std::boxed::Box::new(::core::clone::Clone::clone(self))
            }
            fn apply(
                &mut self,
                value: &dyn ::omega_reflect::Reflect,
            ) -> ::core::result::Result<(), ::omega_reflect::ReflectError> {
                ::omega_reflect::apply_struct(self, value)
            }
        }

        #[automatically_derived]
        impl ::omega_reflect::Struct for #name {
            fn field_count(&self) -> usize {
                #count
            }
            #[allow(clippy::match_single_binding)]
            fn field_at(&self, index: usize) -> ::core::option::Option<&dyn ::omega_reflect::Reflect> {
                match index {
                    #(#field_refs)*
                    _ => ::core::option::Option::None,
                }
            }
            #[allow(clippy::match_single_binding)]
            fn field_at_mut(
                &mut self,
                index: usize,
            ) -> ::core::option::Option<&mut dyn ::omega_reflect::Reflect> {
                match index {
                    #(#field_muts)*
                    _ => ::core::option::Option::None,
                }
            }
        }
    })
}

fn collect_fields(input: &DeriveInput) -> syn::Result<Vec<ReflectField>> {
    if !input.generics.params.is_empty() || input.generics.where_clause.is_some() {
        return Err(syn::Error::new(
            input.generics.span(),
            "#[derive(Reflect)] no admite genéricos ni lifetimes: el `TypeInfo` es un `static` \
             que no puede depender de parámetros de tipo; implementa `Reflect` a mano",
        ));
    }

    for attr in &input.attrs {
        if attr.path().is_ident("reflect") {
            return Err(syn::Error::new(
                attr.span(),
                "#[reflect(...)] solo se admite en campos, no en el tipo",
            ));
        }
    }

    let fields = match &input.data {
        Data::Struct(data) => match &data.fields {
            Fields::Named(named) => named.named.iter().collect::<Vec<_>>(),
            Fields::Unit => Vec::new(),
            Fields::Unnamed(unnamed) => {
                return Err(syn::Error::new(
                    unnamed.span(),
                    "#[derive(Reflect)] solo admite structs con campos con nombre o unit structs; \
                     las tuple structs no están soportadas",
                ));
            }
        },
        Data::Enum(data) => {
            return Err(syn::Error::new(
                data.enum_token.span(),
                "#[derive(Reflect)] no admite enums (todavía); solo structs con campos con nombre",
            ));
        }
        Data::Union(data) => {
            return Err(syn::Error::new(
                data.union_token.span(),
                "#[derive(Reflect)] no admite unions",
            ));
        }
    };

    let mut parsed = Vec::new();
    let mut errors: Option<syn::Error> = None;
    for field in fields {
        let Some(ident) = field.ident.clone() else {
            continue;
        };
        match parse_field_attrs(&field.attrs) {
            Ok(attrs) => parsed.push(ReflectField {
                ident,
                ty: field.ty.clone(),
                attrs,
            }),
            Err(e) => match &mut errors {
                Some(acc) => acc.combine(e),
                None => errors = Some(e),
            },
        }
    }
    if let Some(e) = errors {
        return Err(e);
    }
    Ok(parsed)
}

/// `Some(tokens)` / `None` como expresión `Option`.
fn option(value: Option<TokenStream2>) -> TokenStream2 {
    value.map_or_else(
        || quote!(::core::option::Option::None),
        |v| quote!(::core::option::Option::Some(#v)),
    )
}

fn field_info(f: &ReflectField) -> TokenStream2 {
    let name = LitStr::new(&f.ident.to_string(), f.ident.span());
    let ty = &f.ty;
    let a = &f.attrs;
    let range = option(a.range.map(|(min, max)| {
        let (min, max) = (Literal::f64_suffixed(min), Literal::f64_suffixed(max));
        quote!(::omega_reflect::RangeMeta { min: #min, max: #max })
    }));
    let step = option(a.step.map(|s| {
        let s = Literal::f64_suffixed(s);
        quote!(#s)
    }));
    let tooltip = option(a.tooltip.as_ref().map(|t| quote!(#t)));
    let (read_only, hidden) = (a.read_only, a.hidden);
    quote! {
        ::omega_reflect::FieldInfo {
            name: #name,
            type_name: ::core::stringify!(#ty),
            meta: ::omega_reflect::FieldMeta {
                range: #range,
                step: #step,
                tooltip: #tooltip,
                read_only: #read_only,
                hidden: #hidden,
            },
        }
    }
}

fn parse_field_attrs(attrs: &[syn::Attribute]) -> syn::Result<FieldAttrs> {
    let mut out = FieldAttrs::default();
    for attr in attrs {
        if !attr.path().is_ident("reflect") {
            continue;
        }
        attr.parse_nested_meta(|meta| {
            let path = &meta.path;
            let dup = |what: &str| {
                syn::Error::new(path.span(), format!("`{what}` repetido en #[reflect(...)]"))
            };
            if path.is_ident("range") {
                if out.range.is_some() {
                    return Err(dup("range"));
                }
                let expr: Expr = meta.value()?.parse()?;
                out.range = Some(parse_range(&expr)?);
            } else if path.is_ident("step") {
                if out.step.is_some() {
                    return Err(dup("step"));
                }
                let expr: Expr = meta.value()?.parse()?;
                let step = parse_number(&expr)?;
                if step <= 0.0 {
                    return Err(syn::Error::new(expr.span(), "`step` debe ser positivo"));
                }
                out.step = Some(step);
            } else if path.is_ident("tooltip") {
                if out.tooltip.is_some() {
                    return Err(dup("tooltip"));
                }
                out.tooltip = Some(meta.value()?.parse()?);
            } else if path.is_ident("read_only") {
                set_flag(&mut out.read_only, "read_only", &meta)?;
            } else if path.is_ident("hidden") {
                set_flag(&mut out.hidden, "hidden", &meta)?;
            } else if path.is_ident("skip") {
                set_flag(&mut out.skip, "skip", &meta)?;
            } else {
                return Err(meta.error(
                    "atributo desconocido; se admiten: range, step, tooltip, read_only, hidden, skip",
                ));
            }
            Ok(())
        })?;
    }
    Ok(out)
}

fn set_flag(flag: &mut bool, name: &str, meta: &syn::meta::ParseNestedMeta<'_>) -> syn::Result<()> {
    if meta.input.peek(syn::Token![=]) || meta.input.peek(syn::token::Paren) {
        return Err(meta.error(format!("`{name}` es un indicador sin valor")));
    }
    if *flag {
        return Err(meta.error(format!("`{name}` repetido en #[reflect(...)]")));
    }
    *flag = true;
    Ok(())
}

fn parse_range(expr: &Expr) -> syn::Result<(f64, f64)> {
    // `a..b` y `a..=b` se tratan igual: `RangeMeta` solo guarda los extremos.
    let Expr::Range(ExprRange { start, end, .. }) = expr else {
        return Err(syn::Error::new(
            expr.span(),
            "`range` espera un rango de literales: `range = 0.0..1.0` o `range = -5..=5`",
        ));
    };
    let (Some(start), Some(end)) = (start, end) else {
        return Err(syn::Error::new(
            expr.span(),
            "`range` necesita ambos extremos (`min..max`)",
        ));
    };
    let min = parse_number(start)?;
    let max = parse_number(end)?;
    if min > max {
        return Err(syn::Error::new(
            expr.span(),
            "`range`: el mínimo es mayor que el máximo",
        ));
    }
    Ok((min, max))
}

fn parse_number(expr: &Expr) -> syn::Result<f64> {
    let value = match expr {
        Expr::Lit(ExprLit {
            lit: Lit::Float(f), ..
        }) => f.base10_parse::<f64>()?,
        Expr::Lit(ExprLit {
            lit: Lit::Int(i), ..
        }) => i.base10_parse::<f64>()?,
        Expr::Unary(ExprUnary {
            op: UnOp::Neg(_),
            expr: inner,
            ..
        }) => -parse_number(inner)?,
        Expr::Group(g) => parse_number(&g.expr)?,
        Expr::Paren(p) => parse_number(&p.expr)?,
        _ => {
            return Err(syn::Error::new(
                expr.span(),
                "se esperaba un literal numérico (entero o flotante)",
            ));
        }
    };
    if value.is_finite() {
        Ok(value)
    } else {
        Err(syn::Error::new(expr.span(), "el número no es finito"))
    }
}
