//! Host-side expansion for `retroflux-cpu`. No guest runtime or dispatch table.

mod encoding;
mod profile;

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
    profile: Option<profile::Profile>,
    specialize: bool,
    group: Option<u32>,
}

fn unsuffixed(span: Span, suffix: &str) -> Result<()> {
    if suffix.is_empty() {
        Ok(())
    } else {
        Err(Error::new(span, "use an unsuffixed decoder literal"))
    }
}

impl Parse for Options {
    fn parse(input: ParseStream) -> Result<Self> {
        let size: LitInt = input.parse()?;
        unsuffixed(size.span(), size.suffix())?;
        let width = size.base10_parse()?;
        if !matches!(width, 8 | 16 | 32) {
            return Err(Error::new(size.span(), "expected word width 8, 16 or 32"));
        }
        let ty = Ident::new(&format!("u{width}"), size.span());
        let mut identify = None;
        let mut profile = None;
        let mut specialize = false;
        let mut group = None;
        while !input.is_empty() {
            input.parse::<Token![,]>()?;
            let key: Ident = input.parse()?;
            match key.to_string().as_str() {
                "identify" => {
                    input.parse::<Token![=]>()?;
                    if identify.replace(input.parse()?).is_some() {
                        return Err(Error::new(key.span(), "duplicate decoder option"));
                    }
                }
                "profile" => {
                    if profile.replace(input.parse()?).is_some() {
                        return Err(Error::new(key.span(), "duplicate decoder option"));
                    }
                }
                "group" => {
                    input.parse::<Token![=]>()?;
                    let bits: LitInt = input.parse()?;
                    unsuffixed(bits.span(), bits.suffix())?;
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
                }
                "specialize" => {
                    if specialize {
                        return Err(Error::new(key.span(), "duplicate decoder option"));
                    }
                    specialize = true;
                }
                _ => {
                    return Err(Error::new(
                        key.span(),
                        "expected identify = function_name, group = bits, specialize or profile(...)",
                    ));
                }
            };
        }
        if specialize && width != 8 {
            return Err(Error::new(
                size.span(),
                "specialize requires an 8-bit decoder",
            ));
        }
        if group.is_some() && specialize {
            return Err(Error::new(size.span(), "choose either group or specialize"));
        }
        Ok(Self {
            group,
            specialize,
            width,
            ty,
            identify,
            profile,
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
    let reserved = binding_names(&function, opcode);
    let (mut rows, fallback) = rows(&decoder.arms, options.width, opcode, &word, &reserved)?;
    let mut fallback = fallback.map(|body| quote!(#body));
    let counters = options
        .profile
        .map(|profile| profile.instrument(&mut rows, &mut fallback))
        .transpose()?;
    let direct = Selector::new(rows.iter(), options.width);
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
    } else if options.specialize {
        (quote!(#word), specialized_arms(&rows, &word))
    } else {
        (direct.expression(&word), direct.arms(rows.iter(), &word))
    };
    let identify = options.identify.map(|name| {
        let visibility = &function.vis;
        let selector = direct.expression(&word);
        let arms = rows.iter().map(|row| {
            let pattern = direct.pattern(row, &word);
            let label = row.label();
            quote!(#pattern => ::core::option::Option::Some(#label),)
        });
        quote! {
            #[doc = "Identify a fetched word without executing the instruction."]
            #visibility const fn #name(#opcode: ::core::primitive::#ty)
                -> ::core::option::Option<&'static ::core::primitive::str>
            {
                let #word = #opcode as ::core::primitive::u32;
                match #selector { #(#arms)* _ => ::core::option::Option::None }
            }
        }
    });
    let fallback = match fallback {
        Some(body) => quote!(#body),
        None => quote!(::core::unreachable!()),
    };
    function.block.stmts.push(Stmt::Expr(
        Expr::Verbatim(quote!({
            let #word: ::core::primitive::#ty = #opcode;
            let #word = #word as ::core::primitive::u32;
            match #selector { #execute _ => #fallback }
        })),
        semi,
    ));
    Ok(quote!(#function #identify #counters))
}

// Split on a fixed prefix without duplicating bodies or changing the word
// used for field bindings. Only the inner selector may discard operand bits.
fn grouped_arms(rows: &[Row<'_>], word: &Ident, width: u32, shift: u32) -> Result<Tokens> {
    let prefix = (u32::MAX >> (32 - width)) & (u32::MAX << shift);
    let mut groups = std::collections::BTreeMap::<u32, Vec<_>>::new();
    for row in rows {
        if row.encoding.mask & prefix != prefix {
            return Err(Error::new(row.name.span(), "row must fix every group bit"));
        }
        groups
            .entry(row.encoding.bits >> shift)
            .or_default()
            .push(row);
    }
    Ok(groups
        .into_iter()
        .map(|(key, group)| {
            let selector = Selector::new(group.iter().copied(), shift);
            let value = selector.expression(word);
            let arms = selector.arms(group, word);
            quote! {
                #key => match #value { #arms _ => ::core::unreachable!() },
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
    fn label(&self) -> String {
        self.name.unraw().to_string()
    }
}

// Only bits tested by at least one row can influence selection. Inside a
// group the outer match already checked the prefix. Never narrow the word
// used by bindings, guest code or the fallback.
struct Selector {
    mask: u32,
    shift: u32,
}

impl Selector {
    fn new<'a>(rows: impl Iterator<Item = &'a Row<'a>>, width: u32) -> Self {
        let mask = rows.fold(0, |mask, row| mask | row.encoding.mask) & (u32::MAX >> (32 - width));
        let shift = if mask == 0 { 0 } else { mask.trailing_zeros() };
        Self { mask, shift }
    }

    fn expression(&self, word: &Ident) -> Tokens {
        let Self { mask, shift } = *self;
        if mask == 0 {
            quote!(0u32)
        } else {
            quote!((#word & #mask) >> #shift)
        }
    }

    fn arms<'a>(&self, rows: impl IntoIterator<Item = &'a Row<'a>>, word: &Ident) -> Tokens {
        rows.into_iter()
            .map(|row| {
                let pattern = self.pattern(row, word);
                let bindings = &row.encoding.bindings;
                let body = row.body;
                quote!(#pattern => { #bindings #body },)
            })
            .collect()
    }

    fn pattern(&self, row: &Row<'_>, word: &Ident) -> Tokens {
        let Encoding { mask, bits, .. } = row.encoding;
        let variable = (!mask & self.mask) >> self.shift;
        let start = (bits & self.mask) >> self.shift;
        if variable == 0 {
            quote!(#start)
        } else if variable & variable.wrapping_add(1) == 0 {
            let end = start | variable;
            quote!(#start..=#end)
        } else {
            quote!(_ if #word & #mask == #bits)
        }
    }
}

// Only patterns whose bindings are in scope at the final match count.
// Visiting entire statements would also reserve names inside closed blocks.
fn binding_names(function: &ItemFn, opcode: &Ident) -> Vec<Ident> {
    use syn::visit::{self, Visit};

    struct Bindings(Vec<Ident>);

    impl<'ast> Visit<'ast> for Bindings {
        fn visit_pat_ident(&mut self, pat: &'ast syn::PatIdent) {
            self.0.push(pat.ident.unraw());
            visit::visit_pat_ident(self, pat);
        }
    }

    let mut names = Bindings(vec![opcode.unraw()]);
    for arg in &function.sig.inputs {
        if let syn::FnArg::Typed(typed) = arg {
            names.visit_pat(&typed.pat);
        }
    }
    for stmt in &function.block.stmts {
        if let Stmt::Local(local) = stmt {
            names.visit_pat(&local.pat);
        }
    }
    names.0
}

fn rows<'a>(
    arms: &'a [Arm],
    width: u32,
    opcode: &Ident,
    word: &Ident,
    reserved: &[Ident],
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
            Lit::Str(text) => Encoding::parse(text, width, reserved, word)?,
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
            let first = first_gap(&rows, width);
            let digits = (width / 4) as usize;
            let plural = if missing == 1 { "" } else { "s" };
            return Err(Error::new(
                opcode.span(),
                format!(
                    "incomplete decoder: {missing} uncovered word{plural}; first: 0x{first:0digits$x}; add rows or a `_` fallback arm"
                ),
            ));
        }
    }
    Ok((rows, fallback))
}

// Called only for incomplete maps. Descend one bit at a time into a prefix
// known to contain a hole, preferring its lower half. Overlap checks make
// the row counts additive, so even the last hole in a 32-bit map is cheap.
fn first_gap(rows: &[Row<'_>], width: u32) -> u32 {
    let mut first = 0;
    for bit in (0..width).rev() {
        let prefix = u32::MAX << bit;
        let covered: u64 = rows
            .iter()
            .map(|row| {
                let Encoding { bits, mask, .. } = row.encoding;
                if (first ^ bits) & mask & prefix != 0 {
                    return 0;
                }
                1u64 << (!(mask | prefix)).count_ones()
            })
            .sum();
        if covered == 1u64 << bit {
            first |= 1 << bit;
        }
    }
    first
}

#[cfg(test)]
mod tests;
