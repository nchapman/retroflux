use super::*;

type Spec<'a> = (&'a Path, bool, &'a [(&'static str, &'a str)]);

fn edits<'a>(specs: &[Spec<'a>]) -> Vec<Edit<'a>> {
    specs
        .iter()
        .map(|&(path, folder, fields)| Edit {
            path,
            folder,
            fields: fields
                .iter()
                .map(|&(key, value)| (key, value.to_owned()))
                .collect(),
            increment: None,
        })
        .collect()
}

fn run(xml: &str, specs: &[Spec<'_>]) -> io::Result<String> {
    let mut source = tempfile::tempfile()?;
    source.write_all(xml.as_bytes())?;
    let mut output = Vec::new();
    rewrite(
        Some(source),
        &mut output,
        Path::new("/roms"),
        &mut edits(specs),
    )?;
    Ok(String::from_utf8(output).unwrap())
}

#[test]
fn only_edited_ranges_change_even_with_late_paths_and_a_bom() {
    let xml = "\u{feff}<?xml version='1.0'?>\r\n<gameList test='1'>\r\n\
        <game><path>stale</path><favorite/><favorite/></game>\
        <folder><path>./sub/</path><name>Sub</name></folder>\
        <game data='a'>\n<!-- keep -->\n<ext><playcount>7</playcount></ext>\
        <playcount x='y' /><desc><![CDATA[<tag>]]></desc><lastplayed>0</lastplayed>\
        <path>.\\sub\\A&amp;B.gb</path></game>\r\n</gameList>\
        <alternativeEmulator><label>Custom</label></alternativeEmulator>";
    let when = ("lastplayed", "20260101T000000");
    let result = run(
        xml,
        &[
            (Path::new("sub/A&B.gb"), false, &[when, ("playcount", "2")]),
            (Path::new("sub"), true, &[when]),
        ],
    )
    .unwrap();
    assert_eq!(
        result,
        xml.replace("x='y' />", "x='y' >2</playcount>")
            .replace("<lastplayed>0", "<lastplayed>20260101T000000")
            .replace(
                "</folder>",
                "<lastplayed>20260101T000000</lastplayed></folder>"
            )
    );
}

#[test]
fn sparse_new_entries_round_trip_and_disappear_when_reset() {
    let path = Path::new("a.b/É<&>.gb");
    let edit = (path, false, &[("favorite", "true"), ("playtime", "0")][..]);
    let mut output = Vec::new();
    rewrite(None, &mut output, Path::new("/roms"), &mut edits(&[edit])).unwrap();
    assert_eq!(run("", &[edit]).unwrap().as_bytes(), output);
    let xml = run("<alternativeEmulator/><gameList key='value'/>", &[edit]).unwrap();
    let list = Gamelist::parse(xml.as_bytes(), Path::new("/roms")).unwrap();
    assert!(list.get(path, false).unwrap().flag("favorite"));
    assert!(xml.contains("<game><path>./a.b/É&lt;&amp;&gt;.gb</path><name>É&lt;&amp;&gt;</name><favorite>true</favorite></game>"));
    let reset = (path, false, &[("favorite", "false")][..]);
    assert_eq!(
        run(&xml, &[reset]).unwrap(),
        "<alternativeEmulator/><gameList key='value'></gameList>"
    );
    assert_eq!(run("<gameList/>", &[reset]).unwrap(), "<gameList/>");
}

#[test]
fn splice_is_byte_exact_across_split_utf8_entities_and_tag_boundaries() {
    let xml = "\u{feff}<gameList>\r\n<game><desc><![CDATA[<favorite/>]]></desc>\
        <favorite/><path>./É &amp; 漢.gb</path><source key='α'/></game>\r\n\
        <game><path>B.gb</path><favorite>true</favorite></game>\r\n</gameList>";
    let expected = xml
        .replacen("<favorite/><path>", "<favorite>true</favorite><path>", 1)
        .replace(
            "<game><path>B.gb</path><favorite>true</favorite></game>",
            "",
        );
    // Reversal of edit order must not affect byte offsets in the source.
    let specs = [
        (Path::new("B.gb"), false, &[("favorite", "false")][..]),
        (Path::new("É & 漢.gb"), false, &[("favorite", "true")][..]),
    ];
    for capacity in 4..=32 {
        let input = BufReader::with_capacity(capacity, io::Cursor::new(xml.as_bytes()));
        let mut output = Vec::new();
        splice(input, &mut output, Path::new("/roms"), &mut edits(&specs)).unwrap();
        assert_eq!(output, expected.as_bytes(), "buffer size {capacity}");
    }
}

#[test]
fn short_output_cannot_silently_drop_a_patch_or_the_unedited_tail() {
    let xml = "<gameList><game><path>A.gb</path><favorite/></game></gameList><!--tail-->";
    let expected = xml.replace("<favorite/>", "<favorite>true</favorite>");
    let update = (Path::new("A.gb"), false, &[("favorite", "true")][..]);
    for limit in 0..=expected.len() {
        let mut output = vec![0; limit];
        let result = splice(
            io::Cursor::new(xml.as_bytes()),
            &mut output.as_mut_slice(),
            Path::new("/roms"),
            &mut edits(&[update]),
        );
        assert_eq!(
            result.is_ok(),
            limit == expected.len(),
            "output limit {limit}"
        );
        assert_eq!(output, &expected.as_bytes()[..limit]);
    }
}

#[test]
fn removal_preserves_unrelated_data_and_the_other_entry_type() {
    let path = Path::new("x");
    for extra in [
        "<!--x-->",
        "<name>Custom</name>",
        "<broken>true</broken>",
        "<extension/>",
        "<name id='x'>x</name>",
    ] {
        let xml = format!(
            "<gameList><folder><path>x</path></folder><game><path>/roms/x</path>{extra}<favorite>true</favorite></game></gameList>"
        );
        assert_eq!(
            run(&xml, &[(path, false, &[("favorite", "false")])]).unwrap(),
            xml.replace("<favorite>true</favorite>", "")
        );
    }
}

#[test]
fn malformed_or_ambiguous_edits_fail_closed() {
    let edit = (Path::new("x"), false, &[("favorite", "true")][..]);
    for body in [
        "<game>",
        "<game><path>x</path><favorite>&bogus;</favorite></game>",
        "<game><path>x</path><favorite/><favorite/></game>",
        "<game><path>x</path><favorite><extension/></favorite></game>",
        "<game><path>x</path><favorite>true<!--keep--></favorite></game>",
        "<game><path>./x</path></game><game><path>/roms/&#120;</path></game>",
        "<game><path>x</path></game><game><path>y</path><name>&bad;</name></game>",
        "<game><path>y</path><path>x</path></game>",
        "<game><path>x</path></game><game><path>./x</path></game>",
    ] {
        let xml = format!("<gameList>{body}</gameList>");
        assert_eq!(
            run(&xml, &[edit]).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }
}

#[test]
fn rejects_oversized_input_and_excess_entries_on_output() {
    let file = tempfile::tempfile().unwrap();
    file.set_len(MAX_BYTES + 1).unwrap();
    assert!(rewrite(Some(file), &mut io::sink(), Path::new("/roms"), &mut []).is_err());
    let xml = format!(
        "<gameList>{}</gameList>",
        "<game/>".repeat(stream::MAX_ENTRIES)
    );
    let edit = (Path::new("x"), false, &[("favorite", "true")][..]);
    assert!(run(&xml, &[edit]).is_err());
}

#[test]
fn deletion_cannot_join_text_into_invalid_or_oversized_tokens() {
    let edit = (Path::new("x"), false, &[("favorite", "false")][..]);
    let spaces = " ".repeat(stream::MAX_TOKEN as usize / 2);
    for (left, right) in [(" ]]", "> "), (spaces.as_str(), spaces.as_str())] {
        let xml = format!(
            "<gameList>{left}<game><path>x</path><favorite>true</favorite></game>{right}</gameList>"
        );
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(xml.as_bytes()).unwrap();
        assert!(
            rewrite(
                Some(file),
                &mut io::sink(),
                Path::new("/roms"),
                &mut edits(&[edit])
            )
            .is_err()
        );
    }
}

#[test]
fn new_folder_and_game_are_distinct_even_with_a_stale_name_collision() {
    let path = Path::new("dir.v1");
    let xml = run(
        "<gameList><game><path>dir.v1</path><name>Stale</name></game></gameList>",
        &[(path, true, &[("lastplayed", "20260101T000000")])],
    )
    .unwrap();
    let list = Gamelist::parse(xml.as_bytes(), Path::new("/roms")).unwrap();
    let folder = list.get(path, true).unwrap();
    assert_eq!(folder.get("name"), Some("dir.v1"));
    assert_eq!(folder.get("lastplayed"), Some("20260101T000000"));
    assert_eq!(list.get(path, false).unwrap().get("name"), Some("Stale"));
}
