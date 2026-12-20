//! Host-side expansion for `retroflux-cpu`. No guest runtime or dispatch table.

mod encoding;

use encoding::Encoding;
use proc_macro::TokenStream;
use proc_macro2::{Span, TokenStream as Tokens};
use quote::quote;
use syn::ext::IdentExt;
use syn::parse::{Parse, ParseStream};
use syn::{
    Arm, Error, Expr, Ident, ItemFn, Lit, LitInt, Pat, Result, Stmt, Token, parse_macro_input,
};

struct Options {
    width: u32,
    ty: Ident,
    identify: Option<Ident>,
}

impl Parse for Options {
    fn parse(input: ParseStream) -> Result<Self> {
        let size: LitInt = input.parse()?;
        let width = size.base10_parse()?;
        if !matches!(width, 8 | 16 | 32) {
            return Err(Error::new(size.span(), "expected word width 8, 16 or 32"));
        }
        let ty = Ident::new(&format!("u{width}"), size.span());
        let identify = if input.is_empty() {
            None
        } else {
            input.parse::<Token![,]>()?;
            let key: Ident = input.parse()?;
            if key != "identify" {
                return Err(Error::new(key.span(), "expected identify = function_name"));
            }
            input.parse::<Token![=]>()?;
            Some(input.parse()?)
        };
        Ok(Self {
            width,
            ty,
            identify,
        })
    }
}

/// Expand the final `match` of a function into checked instruction dispatch.
/// See `retroflux_cpu` for the encoding language and examples.
#[proc_macro_attribute]
pub fn decoder(args: TokenStream, item: TokenStream) -> TokenStream {
    let options = parse_macro_input!(args as Options);
    let function = parse_macro_input!(item as ItemFn);
    expand(options, function)
        .unwrap_or_else(Error::into_compile_error)
        .into()
}

fn expand(options: Options, mut function: ItemFn) -> Result<Tokens> {
    let Some(Stmt::Expr(Expr::Match(decoder), semi)) = function.block.stmts.pop() else {
        return Err(Error::new_spanned(
            &function.sig,
            "end the decoder with `match opcode { ... }`",
        ));
    };
    let Expr::Path(path) = &*decoder.expr else {
        return Err(Error::new_spanned(
            &decoder.expr,
            "match a fetched word stored in a local",
        ));
    };
    if path.qself.is_some() || !decoder.attrs.is_empty() {
        return Err(Error::new_spanned(
            decoder,
            "expected a plain `match opcode`",
        ));
    }
    let opcode = path.path.require_ident()?;
    let word = Ident::new("__retroflux_word", Span::mixed_site());
    let ty = options.ty;
    let (rows, fallback) = rows(&decoder.arms, options.width, opcode, &word)?;
    let execute = rows.iter().map(|row| {
        let Row { encoding, body, .. } = row;
        let bindings = &encoding.bindings;
        let pattern = row.pattern(&word, options.width);
        quote!(#pattern => { #bindings #body },)
    });
    let identify = options.identify.map(|name| {
        let visibility = &function.vis;
        let arms = rows.iter().map(|row| {
            let pattern = row.pattern(&word, options.width);
            let label = row.name.to_string();
            quote!(#pattern => ::core::option::Option::Some(#label),)
        });
        quote! {
            #[doc = "Identify a fetched word without executing the instruction."]
            #visibility const fn #name(#opcode: #ty) -> ::core::option::Option<&'static str> {
                let #word = #opcode as u32;
                match #word { #(#arms)* _ => ::core::option::Option::None }
            }
        }
    });
    function.block.stmts.push(Stmt::Expr(
        Expr::Verbatim(quote!({
            let #word: #ty = #opcode;
            let #word = #word as u32;
            match #word { #(#execute)* _ => #fallback }
        })),
        semi,
    ));
    Ok(quote!(#function #identify))
}

struct Row<'a> {
    name: &'a Ident,
    encoding: Encoding,
    body: &'a Expr,
}

impl Row<'_> {
    fn pattern(&self, word: &Ident, width: u32) -> Tokens {
        let Encoding { mask, bits, .. } = self.encoding;
        let variable = !mask & (u32::MAX >> (32 - width));
        let end = bits | variable;
        if variable == 0 {
            quote!(#bits)
        } else if variable & variable.wrapping_add(1) == 0 {
            // A fixed prefix and variable suffix form one contiguous range.
            quote!(#bits..=#end)
        } else {
            quote!(_ if #word & #mask == #bits)
        }
    }
}

fn rows<'a>(
    arms: &'a [Arm],
    width: u32,
    opcode: &Ident,
    word: &Ident,
) -> Result<(Vec<Row<'a>>, &'a Expr)> {
    for arm in arms {
        if !arm.attrs.is_empty() || arm.guard.is_some() {
            return Err(Error::new_spanned(
                arm,
                "put conditions inside the instruction body",
            ));
        }
    }
    let Some((
        Arm {
            pat: Pat::Wild(_),
            body: fallback,
            ..
        },
        instructions,
    )) = arms.split_last()
    else {
        return Err(Error::new(
            opcode.span(),
            "end the decoder with a `_` fallback arm",
        ));
    };
    if instructions.is_empty() {
        return Err(Error::new(
            opcode.span(),
            "expected at least one instruction",
        ));
    }
    let mut rows: Vec<Row> = Vec::new();
    for arm in instructions {
        let invalid = || Error::new_spanned(&arm.pat, "expected Name(\"encoding\")");
        let Pat::TupleStruct(pattern) = &arm.pat else {
            return Err(invalid());
        };
        let name = pattern.path.require_ident()?;
        let Some(Pat::Lit(literal)) = pattern.elems.first() else {
            return Err(invalid());
        };
        let Lit::Str(text) = &literal.lit else {
            return Err(invalid());
        };
        if pattern.elems.len() != 1 {
            return Err(invalid());
        }
        let encoding = Encoding::parse(text, width, opcode, word)?;
        for earlier in &rows {
            if earlier.name.unraw() == name.unraw() {
                return Err(Error::new(name.span(), "duplicate instruction name"));
            }
            if encoding.overlaps(&earlier.encoding) {
                let example = encoding.bits | earlier.encoding.bits;
                let message = format!("{name} overlaps {} at {example:#x}", earlier.name);
                let mut error = Error::new(text.span(), message);
                error.combine(Error::new(earlier.name.span(), "first encoding here"));
                return Err(error);
            }
        }
        rows.push(Row {
            name,
            encoding,
            body: &arm.body,
        });
    }
    Ok((rows, fallback))
}

#[cfg(test)]
mod tests;
