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
    plan: Option<Ident>,
    specialize: bool,
    group: Option<u32>,
}

impl Parse for Options {
    fn parse(input: ParseStream) -> Result<Self> {
        let size: LitInt = input.parse()?;
        let width = size.base10_parse()?;
        if !matches!(width, 8 | 16 | 32) {
            return Err(Error::new(size.span(), "expected word width 8, 16 or 32"));
        }
        let ty = Ident::new(&format!("u{width}"), size.span());
        let mut identify = None;
        let mut plan = None;
        let mut specialize = false;
        let mut group = None;
        while !input.is_empty() {
            input.parse::<Token![,]>()?;
            let key: Ident = input.parse()?;
            let slot = match key.to_string().as_str() {
                "identify" => &mut identify,
                "plan" => &mut plan,
                "group" => {
                    input.parse::<Token![=]>()?;
                    let bits: LitInt = input.parse()?;
                    let count = bits.base10_parse::<u32>()?;
                    if count == 0 || count >= width {
                        return Err(Error::new(
                            bits.span(),
                            "group needs fewer bits than the word, and at least one",
                        ));
                    }
                    if group.replace(count).is_some() {
                        return Err(Error::new(key.span(), "duplicate decoder option"));
                    }
                    continue;
                }
                "specialize" => {
                    if specialize {
                        return Err(Error::new(key.span(), "duplicate decoder option"));
                    }
                    specialize = true;
                    continue;
                }
                _ => {
                    return Err(Error::new(
                        key.span(),
                        "expected identify = function_name, plan = TypeName, group = bits or specialize",
                    ));
                }
            };
            input.parse::<Token![=]>()?;
            if slot.replace(input.parse()?).is_some() {
                return Err(Error::new(key.span(), "duplicate decoder option"));
            }
        }
        if specialize && (width != 8 || plan.is_some()) {
            return Err(Error::new(
                size.span(),
                "specialize requires a direct 8-bit decoder",
            ));
        }
        if group.is_some() && (specialize || plan.is_some()) {
            return Err(Error::new(
                size.span(),
                "group requires direct, unspecialized dispatch",
            ));
        }
        Ok(Self {
            group,
            specialize,
            width,
            ty,
            identify,
            plan,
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
    let (plan, setup, selector) = if let Some(name) = &options.plan {
        let vis = &function.vis;
        let tags = rows.iter().zip(1u32..).map(|(row, tag)| {
            let pattern = row.pattern(&word, options.width, 0);
            quote!(#pattern => #tag,)
        });
        let definition = quote! {
            #[doc = "A decoded word and its row, without any live operand values."]
            #[derive(Clone, Copy)]
            #vis struct #name { word: #ty, tag: u32 }
            impl #name {
                #[doc = "Classify a word without executing it, including fallback."]
                #[inline(always)]
                #vis const fn decode(input: #ty) -> Self {
                    let #word = input as u32;
                    let tag = match #word { #(#tags)* _ => 0 };
                    Self { word: input, tag }
                }
                #[doc = "Compare with the actual fetched word before reusing this plan."]
                #vis const fn word(self) -> #ty { self.word }
            }
        };
        (
            definition,
            quote!(let #word = #name::word(#opcode) as u32;),
            quote!(#opcode.tag),
        )
    } else {
        (
            quote!(),
            quote!(let #word: #ty = #opcode; let #word = #word as u32;),
            quote!(#word),
        )
    };
    let (selector, execute) = if let Some(count) = options.group {
        if fallback.is_some() {
            return Err(Error::new_spanned(
                decoder,
                "group requires an exhaustive map without a fallback",
            ));
        }
        let shift = options.width - count;
        (
            quote!(#word >> #shift),
            grouped_arms(&rows, &word, options.width, shift)?,
        )
    } else {
        let execute = if options.specialize {
            specialized_arms(&rows, &word)
        } else {
            rows.iter()
                .zip(1u32..)
                .map(|(row, tag)| {
                    let Row { encoding, body, .. } = row;
                    let bindings = &encoding.bindings;
                    let pattern = if options.plan.is_some() {
                        quote!(#tag)
                    } else {
                        row.pattern(&word, options.width, 0)
                    };
                    quote!(#pattern => { #bindings #body },)
                })
                .collect::<Tokens>()
        };
        (selector, execute)
    };
    let identify = options.identify.map(|name| {
        let visibility = &function.vis;
        let arms = rows.iter().map(|row| {
            let pattern = row.pattern(&word, options.width, 0);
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
    let fallback = match fallback {
        Some(body) => quote!(#body),
        None => quote!(::core::unreachable!()),
    };
    function.block.stmts.push(Stmt::Expr(
        Expr::Verbatim(quote!({
            #setup
            match #selector { #execute _ => #fallback }
        })),
        semi,
    ));
    Ok(quote!(#plan #function #identify))
}

// Split on a fixed prefix without duplicating bodies or changing the word
// used for field bindings. Only the inner selector may discard operand bits.
fn grouped_arms(rows: &[Row<'_>], word: &Ident, width: u32, shift: u32) -> Result<Tokens> {
    let prefix = (u32::MAX >> (32 - width)) & (u32::MAX << shift);
    let mut groups = std::collections::BTreeMap::<u32, Tokens>::new();
    let low = rows
        .iter()
        .map(|row| row.encoding.mask.trailing_zeros())
        .min()
        .unwrap_or(0);
    for row in rows {
        let Row {
            name,
            encoding,
            body,
        } = row;
        if encoding.mask & prefix != prefix {
            return Err(Error::new(name.span(), "row must fix every group bit"));
        }
        let bindings = &encoding.bindings;
        let pattern = row.pattern(word, width, low);
        groups
            .entry(encoding.bits >> shift)
            .or_default()
            .extend(quote!(#pattern => { #bindings #body },));
    }
    Ok(groups
        .into_iter()
        .map(|(key, arms)| {
            quote! {
                #key => match #word >> #low { #arms _ => ::core::unreachable!() },
            }
        })
        .collect())
}

// Overlap checking already guarantees one owner per byte. Emit literal
// operands before optimization, even for fields in non-contiguous families.
// Leave holes to the one original fallback arm.
fn specialized_arms(rows: &[Row<'_>], word: &Ident) -> Tokens {
    (0..=255u32)
        .filter_map(|byte| {
            let row = rows
                .iter()
                .find(|row| byte & row.encoding.mask == row.encoding.bits)?;
            let bindings = &row.encoding.bindings;
            let body = &row.body;
            Some(quote!(#byte => { let #word = #byte; #bindings #body },))
        })
        .collect()
}

struct Row<'a> {
    name: &'a Ident,
    encoding: Encoding,
    body: &'a Expr,
}

impl Row<'_> {
    fn pattern(&self, word: &Ident, width: u32, shift: u32) -> Tokens {
        let Encoding { mask, bits, .. } = self.encoding;
        let variable = (!mask & (u32::MAX >> (32 - width))) >> shift;
        let bits = bits >> shift;
        let end = bits | variable;
        if variable == 0 {
            quote!(#bits)
        } else if variable & variable.wrapping_add(1) == 0 {
            // A fixed prefix and variable suffix form one contiguous range.
            quote!(#bits..=#end)
        } else {
            quote!(_ if (#word & #mask) >> #shift == #bits)
        }
    }
}

fn rows<'a>(
    arms: &'a [Arm],
    width: u32,
    opcode: &Ident,
    word: &Ident,
) -> Result<(Vec<Row<'a>>, Option<&'a Expr>)> {
    for arm in arms {
        if !arm.attrs.is_empty() || arm.guard.is_some() {
            return Err(Error::new_spanned(
                arm,
                "put conditions inside the instruction body",
            ));
        }
    }
    let (instructions, fallback) = match arms.split_last() {
        Some((
            Arm {
                pat: Pat::Wild(_),
                body,
                ..
            },
            instructions,
        )) => (instructions, Some(body.as_ref())),
        _ => (arms, None),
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
        if pattern.elems.len() != 1 {
            return Err(invalid());
        }
        let encoding = match &literal.lit {
            Lit::Str(text) => Encoding::parse(text, width, opcode, word)?,
            Lit::Int(value) => Encoding::fixed(value, width)?,
            _ => return Err(invalid()),
        };
        for earlier in &rows {
            if earlier.name.unraw() == name.unraw() {
                return Err(Error::new(name.span(), "duplicate instruction name"));
            }
            if encoding.overlaps(&earlier.encoding) {
                let example = encoding.bits | earlier.encoding.bits;
                let message = format!("{name} overlaps {} at {example:#x}", earlier.name);
                let mut error = Error::new(literal.lit.span(), message);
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
    if fallback.is_none() {
        // Disjoint cubes can be counted exactly, even for 32-bit instructions.
        let covered: u64 = rows
            .iter()
            .map(|row| 1u64 << (width - row.encoding.mask.count_ones()))
            .sum();
        let missing = (1u64 << width) - covered;
        if missing != 0 {
            return Err(Error::new(
                opcode.span(),
                format!(
                    "incomplete decoder: {missing} uncovered words; add rows or a `_` fallback arm"
                ),
            ));
        }
    }
    Ok((rows, fallback))
}

#[cfg(test)]
mod tests;
