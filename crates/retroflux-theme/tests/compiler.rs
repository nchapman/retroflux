use retroflux_theme::{Animation, Collection, Level, Settings, Theme};
use std::fs;
use tempfile::{TempDir, tempdir};

fn fixture(capabilities: &str, body: &str) -> TempDir {
    let dir = tempdir().unwrap();
    fs::write(
        dir.path().join("capabilities.xml"),
        format!("<themeCapabilities>{capabilities}</themeCapabilities>"),
    )
    .unwrap();
    file(&dir, "theme.xml", body);
    dir
}

fn file(dir: &TempDir, path: &str, body: &str) {
    let path = dir.path().join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, format!("<theme>{body}</theme>")).unwrap();
}

fn error(dir: &TempDir) -> String {
    Theme::open(dir.path())
        .unwrap()
        .compile("gb", "Game Boy", &Settings::default(), 1.)
        .unwrap_err()
        .to_string()
}

#[test]
fn manifest_orders_choices_and_selects_like_the_engine() {
    let root = fixture(
        r#"
        <themeName>Example</themeName>
        <variant name="all"/><variant name="z"><label language="de_DE">Zett</label><label>Z</label><label>Ignored</label></variant>
        <variant name="a"><selectable>yes</selectable></variant><variant name="z"/>
        <colorScheme name="blue"/><colorScheme name="gold"/>
        <fontSize>small</fontSize><fontSize>medium</fontSize><fontSize>huge</fontSize>
        <language>pt_PT</language><language>en_US</language><language>pt_BR</language>
        <aspectRatio>1:1</aspectRatio><aspectRatio>16:9_vertical</aspectRatio><aspectRatio>3:2</aspectRatio><aspectRatio>42:1</aspectRatio>"#,
        " ",
    );
    let mut theme = Theme::open(root.path()).unwrap();
    let caps = theme.capabilities();
    assert_eq!(caps.theme_name, "Example");
    assert_eq!(caps.variants.len(), 2);
    assert!(!caps.variants[0].choice.selectable);
    assert!(caps.variants[1].choice.selectable);
    assert_eq!(
        caps.variants[0].choice.labels,
        [
            ("en_US".into(), "Z".into()),
            ("de_DE".into(), "Zett".into())
        ]
    );
    assert_eq!(caps.font_sizes, ["medium", "small"]);
    assert_eq!(caps.languages, ["automatic", "en_US", "pt_BR", "pt_PT"]);
    assert_eq!(
        caps.aspect_ratios,
        ["automatic", "16:9_vertical", "3:2", "1:1"]
    );
    assert_eq!(caps.diagnostics.len(), 4);
    let settings = Settings {
        language: "pt_AO".into(),
        variant: "bogus".into(),
        color_scheme: "gold".into(),
        ..Default::default()
    };
    let got = theme
        .compile("gb", "GB", &settings, 0.5625)
        .unwrap()
        .selection;
    assert_eq!(got.variant, "z");
    assert_eq!(got.language, "pt_BR");
    assert_eq!(got.font_size, "medium");
    assert_eq!(got.color_scheme, "gold");
    assert_eq!(got.aspect_ratio, "16:9_vertical");
    assert!(got.automatic_aspect_match);
    let got = theme
        .compile("gb", "GB", &Settings::default(), 1.8)
        .unwrap()
        .selection;
    assert_eq!(got.aspect_ratio, "16:9"); // initial candidate, not declared
    assert!(!got.automatic_aspect_match);
    assert_eq!(got.language, "en_US");
}

#[test]
fn fixed_cascade_and_ordered_eager_substitution() {
    let root = fixture(
        r#"<variant name="a"/><variant name="b"/><colorScheme name="dark"/><fontSize>large</fontSize><language>en_US</language><aspectRatio>1:1</aspectRatio>"#,
        r#"
    <aspectRatio name="1:1"><view name="system"><text name="first"><text>${v}-aspect</text></text></view></aspectRatio>
    <variant name="all"><variables><v>${v}-all</v></variables></variant>
    <variant name="b,a">
        <variables><v>${v}-variant</v></variables>
        <aspectRatio name="1:1"><variables><v>${v}-nested</v></variables></aspectRatio>
    </variant>
    <view name="system,gamelist"><text name="second first"><text>${v}</text><color>${rgb}80</color></text><image name="first"/></view>
    <include>./part.xml</include>
    <language name="en_US"><variables><v>${v}-lang</v></variables></language>
    <fontSize name="large"><variables><v>${v}-font</v></variables></fontSize>
    <colorScheme name="dark"><variables><v>${v}-color</v></variables><view name="ignored"/></colorScheme>
    <variables><v>root</v><rgb>ffeEa0</rgb><v>${undefined}</v></variables>"#,
    );
    file(
        &root,
        "part.xml",
        r#"<variables><v>${v}-include</v></variables><view name="system"><text name="first"><pos>0.4 0.5</pos><text>old</text></text></view>"#,
    );
    let mut theme = Theme::open(root.path()).unwrap();
    let compiled = theme
        .compile("gg", "Game Gear", &Settings::default(), 1.)
        .unwrap();
    let system = compiled.view("system");
    assert_eq!(
        system
            .iter()
            .map(|e| (e.kind.as_str(), e.name.as_str()))
            .collect::<Vec<_>>(),
        [("image", "first"), ("text", "first"), ("text", "second")]
    );
    assert_eq!(
        system[1].string("text"),
        Some("root-color-font-lang-include-all-variant-nested-aspect")
    );
    assert_eq!(system[1].pair("pos"), Some([0.4, 0.5]));
    assert_eq!(system[1].color("color"), Some(0xffeea080));
    assert_eq!(
        system[2].string("text"),
        Some("root-color-font-lang-include")
    );
    assert_eq!(compiled.view("gamelist")[1].pair("pos"), None);
    assert!(compiled.view("all").is_empty());
}

#[test]
fn system_entry_replaces_root_and_collection_variables_skip_inapplicable_properties() {
    let root = fixture(
        "",
        r#"<view name="system"><text name="x"><text>${system.name}:${system.theme}</text></text></view>"#,
    );
    file(
        &root,
        "gb/theme.xml",
        r#"<view name="system"><text name="local"><text>${system.name.noCollections}</text><text>${system.fullName.autoCollections}</text><text>${system.theme.customCollections}</text></text></view>"#,
    );
    let mut theme = Theme::open(root.path()).unwrap();
    for (collection, expected) in [
        (Collection::None, "gb"),
        (Collection::Auto, "Game Boy"),
        (Collection::Custom, "gb"),
    ] {
        let compiled = theme
            .compile(
                "gb",
                "Game Boy",
                &Settings {
                    collection,
                    ..Default::default()
                },
                1.,
            )
            .unwrap();
        assert_eq!(compiled.view("system").len(), 1);
        assert_eq!(compiled.view("system")[0].string("text"), Some(expected));
    }
    for system in ["snes", "nes", "snes"] {
        let settings = Settings {
            system_name: Some("${system.theme}".into()),
            ..Default::default()
        };
        let compiled = theme.compile(system, "Nintendo", &settings, 1.).unwrap();
        assert_eq!(
            compiled.view("system")[0].string("text").unwrap(),
            format!("${{system.theme}}:{system}")
        );
    }
}

#[test]
fn typed_values_and_attribute_paths_relative_to_use_site() {
    let root = fixture(
        "",
        r#"<variables><asset>./icon.png</asset></variables><include>./dir/part.xml</include>"#,
    );
    file(
        &root,
        "dir/part.xml",
        r#"<view name="system">
        <carousel name="c"><staticImage>${asset}</staticImage><itemsBeforeCenter>0x11</itemsBeforeCenter><itemsAfterCenter>010</itemsAfterCenter><color>AbCdef</color><itemSize>.25 1</itemSize><maxItemCount>3.2e1px</maxItemCount><reflections>Yes</reflections></carousel>
        <badges name="b"><customBadgeIcon badge="fav">${asset}</customBadgeIcon><customControllerIcon controller="stick">${asset}</customControllerIcon></badges>
        <helpsystem name="h"><customButtonIcon button="a">${asset}</customButtonIcon></helpsystem>
        <systemstatus name="s"><customIcon icon="wifi">${asset}</customIcon></systemstatus>
    </view>"#,
    );
    let icon = root.path().join("dir/icon.png");
    fs::write(&icon, []).unwrap();
    let icon = icon.canonicalize().unwrap();
    let c = Theme::open(root.path())
        .unwrap()
        .compile("gb", "GB", &Settings::default(), 1.)
        .unwrap();
    let view = c.view("system");
    for (i, key) in [
        (0, "badge_fav"),
        (0, "controller_stick"),
        (1, "staticImage"),
        (2, "button_a"),
        (3, "icon_wifi"),
    ] {
        assert_eq!(view[i].path(key), Some(icon.as_path()));
    }
    assert_eq!(view[1].pair("itemSize"), Some([0.25, 1.]));
    assert_eq!(view[1].color("color"), Some(0xabcdefff));
    assert_eq!(view[1].uint("itemsBeforeCenter"), Some(17));
    assert_eq!(view[1].uint("itemsAfterCenter"), Some(8));
    assert_eq!(view[1].float("maxItemCount"), Some(32.));
    assert_eq!(view[1].boolean("reflections"), Some(true));
    assert_eq!(view[1].string("color"), None);
    assert!(c.diagnostics.is_empty());
}

#[test]
fn overrides_recompile_only_the_gamelist_with_no_media_taking_precedence() {
    let root = fixture(
        r#"<variant name="normal">
       <override><trigger>noVideos</trigger><useVariant>still</useVariant></override>
       <override><trigger>noMedia</trigger><mediaType>cover, screenshot</mediaType><useVariant>basic</useVariant></override>
       </variant><variant name="still"/><variant name="basic"/>"#,
        r#"<variant name="normal"><view name="gamelist,system"><text name="normal"/></view></variant>
       <variant name="still"><view name="gamelist,system"><text name="still"/></view></variant>
       <variant name="basic"><view name="gamelist,system"><text name="basic"/></view></variant>"#,
    );
    let mut theme = Theme::open(root.path()).unwrap();
    for (media, expected) in [
        (None, "normal"),
        (Some(vec![]), "basic"),
        (Some(vec!["video"]), "basic"),
        (Some(vec!["screenshot"]), "still"),
        (Some(vec!["cover", "video"]), "normal"),
    ] {
        let settings = Settings {
            available_media: media.map(|kinds| kinds.into_iter().map(String::from).collect()),
            ..Default::default()
        };
        let c = theme.compile("gb", "GB", &settings, 1.).unwrap();
        assert_eq!(c.view("system")[0].name, "normal");
        assert_eq!(c.view("gamelist")[0].name, expected);
        assert_eq!(c.selection.gamelist_variant, expected);
    }
}

#[test]
fn transition_selection_startup_inheritance_and_suppression() {
    let root = fixture(
        r#"<variant name="a"/><variant name="b"/>
    <transitions name="first"><systemToSystem>instant</systemToSystem></transitions>
    <transitions name="second"><systemToSystem>slide</systemToSystem><gamelistToGamelist>fade</gamelistToGamelist><startupToGamelist>instant</startupToGamelist></transitions>
    <suppressTransitionProfiles><entry>builtin-slide</entry></suppressTransitionProfiles>"#,
        r#"<transitions>ignored-on-entry</transitions><include>./t.xml</include><variant name="b"><transitions>first</transitions></variant>"#,
    );
    file(&root, "t.xml", "<transitions>second</transitions>");
    let mut theme = Theme::open(root.path()).unwrap();
    let mut get = |variant: &str, transitions: &str| {
        theme
            .compile(
                "gb",
                "GB",
                &Settings {
                    variant: variant.into(),
                    transitions: transitions.into(),
                    ..Default::default()
                },
                1.,
            )
            .unwrap()
            .transitions
    };
    assert_eq!(get("a", "").animation("startupToSystem"), Animation::Slide);
    assert_eq!(
        get("a", "").animation("startupToGamelist"),
        Animation::Instant
    );
    assert_eq!(get("b", "automatic").choice.name, "first");
    assert_eq!(
        get("b", "second").animation("gamelistToGamelist"),
        Animation::Fade
    );
    assert_eq!(
        get("a", "builtin-slide").animation("systemToSystem"),
        Animation::Instant
    );
    assert_eq!(
        get("b", "builtin-fade").animation("systemToGamelist"),
        Animation::Fade
    );
}

#[test]
fn missing_includes_and_assets_have_distinct_severities_and_file_context() {
    let root = fixture(
        "",
        r#"<include>./${system.theme}.xml</include>
        <view name="system"><image name="i"><path>./missing.png</path><default>./${system.theme}.png</default></image></view>"#,
    );
    let c = Theme::open(root.path())
        .unwrap()
        .compile("gb", "GB", &Settings::default(), 1.)
        .unwrap();
    assert_eq!(
        c.diagnostics.iter().map(|d| d.level).collect::<Vec<_>>(),
        [Level::Debug, Level::Warning, Level::Debug]
    );
    assert_eq!(c.diagnostics[1].line, 2);
    assert!(
        c.view("system")[0]
            .path("default")
            .unwrap()
            .ends_with("gb.png")
    );
    file(&root, "gb.xml", "<include>./missing.xml</include>");
    let e = error(&root);
    assert!(
        e.contains("theme.xml") && e.contains("gb.xml") && e.contains("missing.xml"),
        "{e}"
    );
}

#[test]
fn malformed_legacy_and_unknown_constructs_fail_without_partial_output() {
    for (body, expected) in [
        ("<formatVersion>4</formatVersion>", "formatVersion"),
        ("<feature/>", "feature"),
        (r#"<variant name="a,missing"/>"#, "capabilities.xml"),
        (
            r#"<variant name="a"><transitions>missing</transitions></variant>"#,
            "transitions",
        ),
        (r#"<view name="bogus"/>"#, "unsupported view"),
        ("<view/>", "name"),
        (
            r#"<view name="system"><text name="a" extra="false"/></view>"#,
            "extra",
        ),
        (
            r#"<view name="system"><unknown name="a"/></view>"#,
            "unknown element",
        ),
        (
            r#"<view name="system"><text name="a"><path>x</path></text></view>"#,
            "unknown property",
        ),
        (
            r#"<view name="system"><text name="a"><text>${missing}</text></text></view>"#,
            "blank",
        ),
        (
            r#"<view name="system"><text name="a"><color>123</color></text></view>"#,
            "color",
        ),
        (
            r#"<view name="system"><text name="a"><pos>1</pos></text></view>"#,
            "pair",
        ),
        (
            r#"<view name="system"><badges name="a"><customBadgeIcon>./file</customBadgeIcon></badges></view>"#,
            "attribute",
        ),
    ] {
        let e = error(&fixture(r#"<variant name="a"/>"#, body));
        assert!(e.contains(expected), "{e}");
    }
    let dir = tempdir().unwrap();
    assert!(Theme::open(dir.path()).is_err());
    fs::write(dir.path().join("capabilities.xml"), "<theme/>").unwrap();
    assert!(Theme::open(dir.path()).is_err());
}

#[test]
fn traversal_cycles_and_expansion_have_hard_limits() {
    for body in [
        "<include>../outside.xml</include>",
        "<include>/tmp/abs.xml</include>",
        r#"<view name="system"><image name="a"><path>./../${system.theme}.png</path></image></view>"#,
    ] {
        assert!(error(&fixture("", body)).contains("outside theme root"));
    }
    let dir = fixture("", "<include>./a.xml</include>");
    file(&dir, "a.xml", "<include>./sub/../theme.xml</include>");
    assert!(error(&dir).contains("cycle"));
    let vars = format!(
        "<variables><x>x</x>{}</variables>",
        "<x>${x}${x}</x>".repeat(22)
    );
    assert!(error(&fixture("", &vars)).contains("expansion limit"));
    let body = format!(
        r#"<view name="system"><text name="{}"/></view>"#,
        "x,".repeat(6000)
    );
    assert!(error(&fixture("", &body)).contains("work limit"));
    for i in 0..36 {
        file(
            &dir,
            &format!("{i}.xml"),
            &format!("<include>./{}.xml</include>", i + 1),
        );
    }
    file(&dir, "theme.xml", "<include>./0.xml</include>");
    assert!(error(&dir).contains("depth"));
}

#[cfg(unix)]
#[test]
fn symlinks_cannot_escape_even_for_missing_assets() {
    use std::os::unix::fs::symlink;
    let dir = fixture(
        "",
        r#"<view name="system"><image name="a"><path>./link/missing.png</path></image></view>"#,
    );
    let outside = tempdir().unwrap();
    symlink(outside.path(), dir.path().join("link")).unwrap();
    assert!(error(&dir).contains("outside theme root"));
    file(&dir, "theme.xml", "<include>./link/theme.xml</include>");
    file(&outside, "theme.xml", "");
    assert!(error(&dir).contains("outside theme root"));
    symlink(outside.path(), dir.path().join("gb")).unwrap();
    assert!(error(&dir).contains("outside theme root"));
}

#[test]
fn invalid_language_support_and_trigger_targets_are_disabled_but_bad_media_defaults() {
    let root = fixture(
        r#"
        <language>fr_FR</language>
        <variant name="a">
            <override><trigger>noVideos</trigger><useVariant>absent</useVariant></override>
            <override><trigger>noMedia</trigger><mediaType>bogus</mediaType><useVariant>b</useVariant></override>
        </variant>
        <variant name="b"/>"#,
        r#"<language name="fr_FR"><include>./missing.xml</include></language>"#,
    );
    let mut theme = Theme::open(root.path()).unwrap();
    let caps = theme.capabilities();
    assert!(caps.languages.is_empty());
    assert_eq!(caps.diagnostics.len(), 3);
    assert!(caps.variants[0].no_videos.is_none());
    for (media, expected) in [("miximage", "a"), ("cover", "b")] {
        let settings = Settings {
            available_media: Some(vec![media.into()]),
            ..Default::default()
        };
        let c = theme.compile("gb", "GB", &settings, 1.).unwrap();
        assert_eq!(c.selection.gamelist_variant, expected);
    }
}

#[test]
fn nested_includes_finish_in_place_and_cache_only_the_document_not_its_effects() {
    let dir = fixture(
        "",
        r#"<variables><x>${system.theme}</x></variables>
        <include>./sub/part.xml</include><include>./sub/part.xml</include>
        <view name="system"><text name="a"><text>${x}</text></text></view>"#,
    );
    file(
        &dir,
        "sub/part.xml",
        r#"<include>./../add.xml</include><variables><x>${x}1</x></variables>"#,
    );
    file(&dir, "add.xml", r#"<variables><x>${x}2</x></variables>"#);
    let mut theme = Theme::open(dir.path()).unwrap();
    for system in ["gb", "gg"] {
        let c = theme
            .compile(system, system, &Settings::default(), 1.)
            .unwrap();
        assert_eq!(
            c.view("system")[0].string("text").unwrap(),
            format!("{system}1212")
        );
    }
}
