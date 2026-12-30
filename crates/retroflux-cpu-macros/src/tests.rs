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
fn decoder_options_reject_typos_and_duplicates() {
    for options in [
        quote!(32, plans = Plan),
        quote!(8, profile(test, "", N, hit)),
        quote!(8, profile(test, "cpu..op", N, hit)),
        quote!(8, profile(test, "cpu/arm", N, hit)),
        quote!(8, profile(test, "cpu", N, hit, extra)),
        quote!(
            8,
            profile(test, "cpu", N, hit),
            profile(test, "cpu", N, hit)
        ),
        quote!(32, group = 4, group = 2),
        quote!(8, identify = a, identify = b),
    ] {
        assert!(syn::parse2::<Options>(options).is_err());
    }
}

#[test]
fn decoder_literals_cannot_discard_suffixes() {
    for options in [
        quote!(8typo),
        quote!(16, group = 4typo),
        quote!(8, profile(test, "cpu"typo, N, hit)),
    ] {
        assert!(
            syn::parse2::<Options>(options.clone()).is_err(),
            "{options}"
        );
    }
}

#[test]
fn specialization_is_only_for_direct_byte_dispatch() {
    for options in [
        quote!(16, specialize),
        quote!(32, specialize),
        quote!(8, specialize, specialize),
        quote!(8, specialize, group = 1),
        quote!(8, group = 1, specialize),
    ] {
        assert!(syn::parse2::<Options>(options).is_err());
    }
}

#[test]
fn incomplete_maps_report_the_lowest_missing_word() {
    let message = rejection(quote! {
        Evens(".......0") => (),
        LowOdds("0......1") => (),
        FirstHighOdd(0x81) => (),
    });
    assert!(
        message.contains("63 uncovered words; first: 0x83"),
        "{message}"
    );

    let sparse = parse_quote! {
        fn decode(op: u16) {
            match op { First(0) => (), Next(1) => () }
        }
    };
    let message = expand(parse_quote!(16), sparse).unwrap_err().to_string();
    assert!(
        message.contains("65534 uncovered words; first: 0x0002"),
        "{message}"
    );

    // Cover every word except u32::MAX with 32 disjoint rows.
    let rows = (0..32).map(|i| {
        let name = Ident::new(&format!("Row{i}"), Span::call_site());
        let pattern = format!("{}0{}", "1".repeat(i), ".".repeat(31 - i));
        quote!(#name(#pattern) => (),)
    });
    let wide = parse_quote! {
        fn decode(op: u32) { match op { #(#rows)* } }
    };
    let message = expand(parse_quote!(32), wide).unwrap_err().to_string();
    assert!(
        message.contains("1 uncovered word; first: 0xffffffff"),
        "{message}"
    );
}

#[test]
fn fields_cannot_hide_parameters_or_predecoded_locals() {
    for field in ["cpu:r8", "r#source:b8"] {
        let function = parse_quote! {
            fn decode(op: u8, cpu: &mut Cpu) {
                let source: usize = cpu.index();
                match op { Load(#field) => () }
            }
        };
        let message = expand(parse_quote!(8), function).unwrap_err().to_string();
        assert!(message.contains("shadows"), "{message}");
    }
}

#[test]
fn shadowing_checks_destructuring_but_not_locals_in_finished_scopes() {
    for field in [
        "index:b8",
        "value:r8",
        "address:b8",
        "offset:b8",
        "temporary:b8",
    ] {
        let function = parse_quote! {
            fn decode(op: u8, (index, _): (u8, u8)) {
                let [value, _] = [1, 2];
                let &address: &u8 = &value;
                let (Some((offset, 0)) | Some((offset, 1))) = Some((1, 0)) else { return };
                { let temporary = 1; }
                match op { Load(#field) => () }
            }
        };
        let result = expand(parse_quote!(8), function);
        if field == "temporary:b8" {
            result.unwrap();
        } else {
            assert!(result.unwrap_err().to_string().contains("shadows"));
        }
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
    assert!(rejection(quote! { A("00000000"typo) => (), _ => () }).contains("unsuffixed"));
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
