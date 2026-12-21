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
    pub fn fixed(value: &syn::LitInt, width: u32) -> Result<Self> {
        if !value.suffix().is_empty() {
            return Err(Error::new(value.span(), "use an unsuffixed opcode literal"));
        }
        let bits = value.base10_parse::<u32>()?;
        let mask = u32::MAX >> (32 - width);
        if bits > mask {
            return Err(Error::new(
                value.span(),
                format!("opcode exceeds {width} bits"),
            ));
        }
        Ok(Self {
            mask,
            bits,
            bindings: TokenStream::new(),
        })
    }

    pub fn parse(pattern: &LitStr, width: u32, reserved: &[Ident], word: &Ident) -> Result<Self> {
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
            if reserved.contains(&id.unraw()) || names.contains(&id.unraw()) {
                return Err(error(&format!(
                    "field `{id}` shadows a decoder binding or another field"
                )));
            }
            let (kind, digits) = if spec == "bool" {
                ("bool", "1")
            } else {
                spec.split_at_checked(1)
                    .ok_or_else(|| error("invalid field type"))?
            };
            let size = digits
                .parse::<u32>()
                .ok()
                .filter(|n| (1..=remaining).contains(n))
                .ok_or_else(|| error(&format!("`{part}` must use 1 to {remaining} bits")))?;
            remaining -= size;
            let field_mask = u32::MAX >> (32 - size);
            let value = quote!(((#word >> #remaining) & #field_mask));
            let binding = match kind {
                "bool" => quote!(#value != 0),
                "b" if size <= 8 => quote!(#value as ::core::primitive::u8),
                "b" => return Err(error("a byte field must use at most 8 bits")),
                "r" => quote!(#value as ::core::primitive::usize),
                "u" => value,
                "s" => {
                    let shift = 32 - size;
                    quote!((((#value << #shift) as ::core::primitive::i32) >> #shift) as ::core::primitive::u32)
                }
                _ => {
                    return Err(error(
                        "expected r (index), u (unsigned), s (sign extended), b (byte) or bool",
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
