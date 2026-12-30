//! Instrument the checked rows before choosing a dispatch shape. No second decode.
use super::Row;
use proc_macro2::TokenStream;
use quote::quote;
use syn::parse::{Parse, ParseStream};
use syn::{Error, Ident, LitStr, Meta, Path, Result, Token, parenthesized};

pub(super) struct Profile {
    gate: Meta,
    group: LitStr,
    names: Ident,
    hit: Path,
}

impl Parse for Profile {
    fn parse(input: ParseStream) -> Result<Self> {
        let args;
        parenthesized!(args in input);
        let gate = args.parse()?;
        args.parse::<Token![,]>()?;
        let group: LitStr = args.parse()?;
        super::unsuffixed(group.span(), group.suffix())?;
        if group.value().split('.').any(|part| {
            part.is_empty()
                || !part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
        }) {
            return Err(Error::new(
                group.span(),
                "expected a dotted profile group such as cpu.arm",
            ));
        }
        args.parse::<Token![,]>()?;
        let names = args.parse()?;
        args.parse::<Token![,]>()?;
        let hit = args.parse()?;
        if !args.is_empty() {
            return Err(args.error("expected profile(cfg_predicate, group, NAMES, callback)"));
        }
        Ok(Self {
            gate,
            group,
            names,
            hit,
        })
    }
}

impl Profile {
    pub(super) fn instrument(
        self,
        rows: &mut [Row<'_>],
        fallback: &mut Option<TokenStream>,
    ) -> Result<TokenStream> {
        let Self {
            gate,
            group,
            names,
            hit,
        } = self;
        let prefix = format!("dist.{}.", group.value());
        let mut labels = Vec::new();
        let mut probe = |label: &str| {
            let index = labels.len();
            labels.push(format!("{prefix}{label}"));
            quote!(#[cfg(#gate)] #hit(#index);)
        };
        for row in rows {
            let label = row.label();
            if !label.is_ascii() {
                return Err(Error::new(
                    row.name.span(),
                    "profile row names must be ASCII",
                ));
            }
            let count = probe(&label);
            let bindings = &mut row.encoding.bindings;
            *bindings = quote!(#count #bindings);
        }
        if let Some(body) = fallback {
            let count = probe("_");
            *body = quote!({ #count #body });
        }
        let len = labels.len();
        if len > 768 || labels.iter().any(|name| name.len() > 128) {
            return Err(Error::new(
                group.span(),
                "profile exceeds Lab's 768 counters or 128-byte name limit",
            ));
        }
        Ok(quote! {
            #[cfg(#gate)]
            pub(crate) const #names: [&::core::primitive::str; #len] = [#(#labels),*];
        })
    }
}
