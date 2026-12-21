use super::*;
use syn::parse_quote;

fn rejection(arms: Tokens) -> String {
    let function = parse_quote! {
        fn decode(word: u8) {
            match word { #arms }
        }
    };
    expand(parse_quote!(8), function).unwrap_err().to_string()
}

#[test]
fn plan_options_reject_typos_and_duplicates() {
    for options in [
        quote!(32, plans = Plan),
        quote!(32, plan = A, plan = B),
        quote!(8, identify = a, identify = b),
    ] {
        assert!(syn::parse2::<Options>(options).is_err());
    }
}

#[test]
fn specialization_is_only_for_direct_byte_dispatch() {
    for options in [
        quote!(16, specialize),
        quote!(32, specialize),
        quote!(8, specialize, specialize),
        quote!(8, specialize, plan = Plan),
        quote!(8, plan = Plan, specialize),
    ] {
        assert!(syn::parse2::<Options>(options).is_err());
    }
}

#[test]
fn overlap_reports_both_names_and_a_witness_word() {
    let message = rejection(quote! {
        First("11......") => (),
        Second("...1..10") => (),
        _ => (),
    });
    assert_eq!(message, "Second overlaps First at 0xd2");
}

#[test]
fn rejects_incomplete_and_ambiguous_maps() {
    assert!(rejection(quote! { A(0x100) => (), _ => () }).contains("exceeds 8 bits"));
    assert!(rejection(quote! { A(0xffu8) => (), _ => () }).contains("unsuffixed"));
    assert_eq!(
        rejection(quote! { A("1.......") => (), B(0xf0) => () }),
        "B overlaps A at 0xf0"
    );
    assert!(rejection(quote! { A("..0.....") => (), B(0xff) => () }).contains("127 uncovered"));
}

#[test]
fn requires_distinct_names_and_a_fallback_for_holes() {
    assert_eq!(
        rejection(quote! { A("0.......") => (), A("1.......") => (), _ => () }),
        "duplicate instruction name"
    );
    assert!(rejection(quote! { A("0.......") => () }).contains("fallback"));
    assert!(rejection(quote! { _ => () }).contains("at least one"));
    assert!(rejection(quote! { A("0.......") if true => (), _ => () }).contains("conditions"));
}

#[test]
fn byte_fields_cannot_silently_truncate_wider_words() {
    let function = parse_quote! {
        fn decode(word: u16) {
            match word { Bad("selector:b9 .......") => (), _ => () }
        }
    };
    let error = expand(parse_quote!(16), function).unwrap_err();
    assert!(error.to_string().contains("at most 8 bits"));
}

#[test]
fn rejects_malformed_fields_before_generating_rust() {
    for (pattern, expected) in [
        ("0 x:u3", "missing 4"),
        (".........", "too many"),
        ("x:u9", "1 to 8"),
        ("x:b0", "1 to 8"),
        ("x:bool2", "1 to 8"),
        ("00000000 x:bool", "bits"),
        ("x:s0", "1 to 8"),
        ("x:t8", "unsigned"),
        ("self:r8", "invalid field"),
        ("word:r8", "shadows"),
        ("r#word:r8", "shadows"),
        ("x:r3 r#x:u5", "shadows"),
        ("x:r3 x:u5", "shadows"),
        ("1010xx00", "expected 0"),
    ] {
        let error = rejection(quote! { A(#pattern) => (), _ => () });
        assert!(error.contains(expected), "{pattern}: {error}");
    }
}
