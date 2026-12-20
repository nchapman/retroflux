use proc_macro2::TokenStream;
use quote::quote;
use syn::ext::IdentExt;
use syn::{Error, Ident, LitStr, Result};

pub struct Encoding {
    pub mask: u32,
    pub bits: u32,
    pub bindings: TokenStream,
}

impl Encoding {
    pub fn parse(pattern: &LitStr, width: u32, opcode: &Ident, word: &Ident) -> Result<Self> {
        let error = |message: &str| Error::new(pattern.span(), message);
        let mut remaining = width;
        let mut mask = 0;
        let mut bits = 0;
        let mut bindings = TokenStream::new();
        let mut names = Vec::new();

        for part in pattern.value().split_whitespace() {
            let Some((name, spec)) = part.split_once(':') else {
                for bit in part.chars() {
                    remaining = remaining
                        .checked_sub(1)
                        .ok_or_else(|| error("too many bits"))?;
                    match bit {
                        '0' => mask |= 1 << remaining,
                        '1' => {
                            mask |= 1 << remaining;
                            bits |= 1 << remaining;
                        }
                        '.' => (),
                        _ => return Err(error("expected 0, 1, . or a field like dst:r3")),
                    }
                }
                continue;
            };

            let mut id = syn::parse_str::<Ident>(name).map_err(|_| error("invalid field name"))?;
            id.set_span(pattern.span());
            if id.unraw() == opcode.unraw() || names.contains(&id.unraw()) {
                return Err(error(&format!(
                    "field `{id}` shadows the opcode or another field"
                )));
            }
            let mut chars = spec.chars();
            let kind = chars.next();
            let size = chars
                .as_str()
                .parse::<u32>()
                .ok()
                .filter(|n| (1..=remaining).contains(n))
                .ok_or_else(|| error(&format!("`{part}` must use 1 to {remaining} bits")))?;
            remaining -= size;
            let field_mask = u32::MAX >> (32 - size);
            let value = quote!(((#word >> #remaining) & #field_mask));
            let binding = match kind {
                Some('r') => quote!(#value as usize),
                Some('u') => value,
                Some('s') => {
                    let shift = 32 - size;
                    quote!((((#value << #shift) as i32) >> #shift) as u32)
                }
                _ => {
                    return Err(error(
                        "expected r (index), u (unsigned) or s (sign extended)",
                    ));
                }
            };
            bindings.extend(quote!(let #id = #binding;));
            names.push(id.unraw());
        }
        if remaining != 0 {
            return Err(error(&format!(
                "expected {width} bits, missing {remaining}"
            )));
        }
        Ok(Self {
            mask,
            bits,
            bindings,
        })
    }

    pub fn overlaps(&self, other: &Self) -> bool {
        // Disjoint patterns must disagree on at least one bit that both fix.
        (self.bits ^ other.bits) & self.mask & other.mask == 0
    }
}
