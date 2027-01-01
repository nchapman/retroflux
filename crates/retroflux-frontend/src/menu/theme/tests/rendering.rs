use super::*;
use retroflux_ui::TextStyle;

fn library(base: &Path, games: &[&str], entries: &str) -> Menu {
    let root = base.join("roms");
    for game in games {
        let path = root.join("gb").join(game);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, []).unwrap();
    }
    let lists = base.join("ES-DE/gamelists/gb");
    fs::create_dir_all(&lists).unwrap();
    fs::write(
        lists.join("gamelist.xml"),
        format!("<gameList>{entries}</gameList>"),
    )
    .unwrap();
    let mut menu = Menu::with_storage(
        Library {
            root,
            options: Default::default(),
        },
        base.into(),
        true,
        EXTENSIONS,
    );
    menu.set_theme(base, Settings::default()).unwrap();
    menu
}

fn draw(ui: &mut Ui, frame: &Frame<Message>) -> Vec<u16> {
    let mut pixels = vec![0; 640 * 480];
    SoftwareRenderer::default()
        .draw(ui, frame, &mut pixels, 640)
        .unwrap();
    pixels
}

// Compare the bound labels to literal text in the same font, not a platform-specific glyph hash.
fn assert_labels(ui: &mut Ui, pixels: &[u16], labels: &[&str]) {
    let mut canvas = ui.canvas(viewport());
    for (row, label) in labels.iter().enumerate() {
        canvas.text(
            Rect {
                x: 0.,
                y: (row * 60) as f32,
                width: 320.,
                height: 60.,
            },
            label,
            TextStyle {
                size: 24.,
                line_spacing: 1.5,
                ..Default::default()
            },
        );
    }
    let frame = canvas.finish();
    let expected = draw(ui, &frame);
    for y in 0..labels.len() * 60 {
        let start = y * 640;
        assert!(
            pixels[start..start + 320] == expected[start..start + 320],
            "expected {:?} in row {}, mismatch at y={y}",
            labels[y / 60],
            y / 60
        );
    }
}

#[test]
fn system_counts_distinguish_favorites_from_a_source_system() {
    // ES-DE 0b2897d, SystemView::updateGameCount: no redundant favorite count on Favorites.
    let dir = fixture(
        r#"<view name="system">
        <textlist name="systems"><pos>0.5 0</pos><size>0.5 1</size></textlist>
        <text name="name"><systemdata>name</systemdata><letterCase>uppercase</letterCase>
            <size>0.5 0.125</size><fontSize>0.05</fontSize></text>
        <text name="total"><systemdata>gamecount</systemdata><pos>0 0.125</pos>
            <size>0.5 0.125</size><fontSize>0.05</fontSize></text>
        <text name="games"><systemdata>gamecountGamesNoText</systemdata><pos>0 0.25</pos>
            <size>0.5 0.125</size><fontSize>0.05</fontSize></text>
        <text name="favorites"><systemdata>gamecountFavorites</systemdata><pos>0 0.375</pos>
            <size>0.5 0.125</size><fontSize>0.05</fontSize></text>
        <text name="stars"><systemdata>gamecountFavoritesNoText</systemdata><pos>0 0.5</pos>
            <size>0.5 0.125</size><fontSize>0.05</fontSize></text>
        </view>"#,
    );
    let mut menu = library(
        dir.path(),
        &["A.gb", "B.gb"],
        "<game><path>./A.gb</path><favorite>true</favorite></game>",
    );
    let mut ui = crate::ui::new();
    settle(&mut menu, &mut ui);
    for labels in [
        ["GB", "2 games (1 favorite)", "2", "1 favorite", "1"],
        ["FAVORITES", "1 game", "1", "", ""],
    ] {
        assert!(menu.navigate(Movement::List(Navigation::Down), false));
        let frame = settle(&mut menu, &mut ui);
        let pixels = draw(&mut ui, &frame);
        assert_labels(&mut ui, &pixels, &labels);
    }
}

#[test]
fn hidden_metadata_clears_game_details_but_keeps_system_and_selection() {
    // ES-DE 0b2897d, GamelistView::updateView exempts system labels from hidemetadata.
    let dir = fixture(
        r#"<view name="system"><textlist name="systems"/></view>
        <view name="gamelist">
        <textlist name="games"><pos>0.5 0</pos><size>0.5 1</size>
            <horizontalAlignment>right</horizontalAlignment><fontSize>0.05</fontSize>
            <selectorColor>000000</selectorColor><selectedBackgroundColor>0000ff</selectedBackgroundColor>
            <selectedBackgroundMargins>0.025 0</selectedBackgroundMargins></textlist>
        <text name="system"><metadata>sourceSystemName</metadata><letterCase>uppercase</letterCase>
            <size>0.5 0.125</size><fontSize>0.05</fontSize></text>
        <text name="title"><metadata>name</metadata><letterCase>capitalize</letterCase>
            <pos>0 0.125</pos><size>0.5 0.125</size><fontSize>0.05</fontSize></text>
        <text name="studio"><metadata>developer</metadata><defaultValue>Not Set</defaultValue>
            <pos>0 0.25</pos><size>0.5 0.125</size><fontSize>0.05</fontSize></text>
        <datetime name="date"><metadata>releasedate</metadata><format>%Y / %m</format>
            <pos>0 0.375</pos><size>0.5 0.125</size><fontSize>0.05</fontSize></datetime>
        <datetime name="played"><metadata>lastplayed</metadata><defaultValue>Never</defaultValue>
            <pos>0 0.5</pos><size>0.5 0.125</size><fontSize>0.05</fontSize></datetime>
        <text name="manual"><metadata>manual</metadata><letterCase>uppercase</letterCase>
            <pos>0 0.625</pos><size>0.5 0.125</size><fontSize>0.05</fontSize></text>
        <text name="caption"><metadataElement>true</metadataElement><text>RATING</text>
            <letterCase>lowercase</letterCase><pos>0 0.75</pos><size>0.5 0.125</size><fontSize>0.05</fontSize></text>
        <rating name="stars"><pos>0 0.875</pos><size>0 0.1</size><overlay>false</overlay><hideIfZero>true</hideIfZero></rating>
        <badges name="flags"><pos>0.4 0.875</pos><size>0.1 0.1</size><itemsPerLine>1</itemsPerLine>
            <slots>completed,all</slots><customBadgeIcon badge="completed">./banner.svg</customBadgeIcon>
        </badges>
        </view>"#,
    );
    split_art(dir.path());
    let manuals = dir.path().join("ES-DE/downloaded_media/gb/manuals");
    fs::create_dir_all(&manuals).unwrap();
    fs::write(manuals.join("C.pdf"), b"%PDF").unwrap();
    let mut menu = library(dir.path(), &["A.gb", "B.gb", "C.gb"],
        "<game><path>./A.gb</path><name>blue sky</name><releasedate>19960229T000000</releasedate>
        <completed>true</completed><rating>0.5</rating></game><game><path>./B.gb</path><name>clouds</name>
        <hidemetadata>true</hidemetadata><completed>true</completed><rating>1</rating></game>
        <game><path>./C.gb</path><name>rain</name><developer>Studio</developer></game>");
    let mut ui = crate::ui::new();
    settle(&mut menu, &mut ui);
    menu.apply(Message::Browse(1));
    let frame = settle(&mut menu, &mut ui);
    let pixels = draw(&mut ui, &frame);
    assert_labels(
        &mut ui,
        &pixels,
        &[
            "GB",
            "Blue Sky",
            "Not Set",
            "1996 / 02",
            "Never",
            "NO",
            "rating",
        ],
    );
    assert!(
        pixels.as_chunks::<640>().0[420..]
            .iter()
            .any(|row| row[..240].iter().any(|&p| p != 0))
    );
    assert_eq!(pixels[444 * 640 + 268], 0xf800);
    assert!(menu.navigate(Movement::List(Navigation::Down), false));
    let frame = settle(&mut menu, &mut ui);
    let pixels = draw(&mut ui, &frame);
    assert_labels(&mut ui, &pixels, &["GB", "", "", "", "", "", "", ""]);
    assert_eq!(frame.confirm(), Some(&Message::Browse(1)));
    assert_eq!(pixels[38 * 640 + 635], 0x001f);
    assert_eq!(pixels[38 * 640 + 350], 0);

    // Leaving a hidden entry restores the bindings, including the newly selected manual.
    assert!(menu.navigate(Movement::List(Navigation::Down), false));
    let frame = settle(&mut menu, &mut ui);
    let pixels = draw(&mut ui, &frame);
    assert_labels(
        &mut ui,
        &pixels,
        &["GB", "Rain", "Studio", "unknown", "Never", "YES", "rating"],
    );
    assert!(
        pixels.as_chunks::<640>().0[420..]
            .iter()
            .all(|row| row[..240].iter().all(|&p| p == 0))
    );
}

fn split_art(base: &Path) {
    fs::write(
        base.join("banner.svg"),
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="80" height="40">
        <rect width="40" height="40" fill="red"/><rect x="40" width="40" height="40" fill="lime"/>
        </svg>"#,
    )
    .unwrap();
}

#[test]
fn artwork_variants_keep_independent_crop_tile_and_shader_settings() {
    let dir = fixture(
        r#"<view name="system">
        <textlist name="systems"><pos>0.75 0</pos><size>0.25 1</size></textlist>
        <image name="cover"><pos>0.25 0</pos><path>./banner.svg</path>
            <cropSize>0.1875 0.25</cropSize><cropPos>1 0.5</cropPos></image>
        <image name="trim"><pos>0 0.25</pos><size>0.5 0.125</size><path>./banner.svg</path>
            <tile>true</tile><tileSize>0.25 0</tileSize><flipHorizontal>true</flipHorizontal></image>
        <image name="label"><pos>0 0.5</pos><size>0 0.25</size><path>./banner.svg</path>
            <saturation>0</saturation><brightness>1</brightness><cornerRadius>0.05</cornerRadius>
            <color>ff0000</color><colorEnd>0000ff</colorEnd><gradientType>vertical</gradientType></image>
        <image name="original"><pos>0 0.75</pos><path>./banner.svg</path></image>
        </view>"#,
    );
    split_art(dir.path());
    let mut menu = Menu::default();
    menu.set_theme(dir.path(), Settings::default()).unwrap();
    let mut ui = crate::ui::new();
    let frame = settle(&mut menu, &mut ui);
    let pixels = draw(&mut ui, &frame);
    let at = |x: usize, y: usize| pixels[640 * y + x];
    // The right half of the banner covers the square. Nothing bleeds outside the crop.
    assert_eq!(
        [159, 180, 260, 280].map(|x| at(x, 60)),
        [0, 0x07e0, 0x07e0, 0]
    );
    assert_eq!(
        [40, 120, 200, 280].map(|x| at(x, 150)),
        [0x07e0, 0xf800, 0x07e0, 0xf800]
    );
    // ES-DE 0b2897d core.glsl: adjust luminance before tint. Green contributes more than red.
    assert_eq!(at(1, 241), 0);
    assert_eq!(at(240, 300), 0);
    assert!(at(180, 245) >> 11 > at(60, 245) >> 11);
    assert!(at(60, 245) >> 11 > 16);
    assert!(at(60, 354) & 31 > 16);
    assert_eq!([20, 60, 80].map(|x| at(x, 380)), [0xf800, 0x07e0, 0]);
}

#[test]
fn inward_grid_zoom_preserves_cell_targets_and_clips_folder_art() {
    let dir = fixture(
        r#"<view name="system"><textlist name="systems"/></view>
        <view name="gamelist"><grid name="games">
        <pos>0 0</pos><size>0.5 0.5</size><itemSize>0.1875 0.25</itemSize><itemSpacing>-1 0.05</itemSpacing>
        <itemScale>1.5</itemScale><scaleInwards>true</scaleInwards><fractionalRows>true</fractionalRows>
        <backgroundColor>0000ff</backgroundColor><selectorColor>ffffff</selectorColor>
        <selectorRelativeScale>0.8</selectorRelativeScale><imageRelativeScale>0.6</imageRelativeScale>
        <defaultFolderImage>./banner.svg</defaultFolderImage><imageFit>cover</imageFit>
        <imageCropPos>1 0.5</imageCropPos><textBackgroundColor>ff0000</textBackgroundColor>
        <textRelativeScale>0.5</textRelativeScale></grid></view>"#,
    );
    split_art(dir.path());
    let mut menu = library(dir.path(), &["Box/A.gb", "C.gb", "D.gb"], "");
    let mut ui = crate::ui::new();
    settle(&mut menu, &mut ui);
    menu.apply(Message::Browse(1));
    let frame = settle(&mut menu, &mut ui);
    let pixels = draw(&mut ui, &frame);
    // The zoomed 180px tile grows inward, with a white selector around the cropped green art.
    assert_eq!(
        [5, 25, 45, 135, 155, 175].map(|x| pixels[90 * 640 + x]),
        [0x001f, 0xffff, 0x07e0, 0x07e0, 0xffff, 0x001f]
    );
    // 120px cells, 24px gaps on both axes. The partial second row stops at the viewport.
    assert_eq!(frame.hit_test(130., 90.), None);
    assert_eq!(frame.hit_test(150., 90.), Some(&Message::Browse(1)));
    assert_eq!(frame.hit_test(90., 130.), None);
    assert_eq!(frame.hit_test(90., 235.), Some(&Message::Browse(2)));
    assert_eq!(frame.hit_test(90., 245.), None);
    assert_eq!(pixels[239 * 640 + 10], 0x001f);
    assert_eq!(pixels[240 * 640 + 10], 0);
    assert!(menu.navigate(Movement::Right, false));
    let frame = settle(&mut menu, &mut ui);
    assert_eq!(frame.confirm(), Some(&Message::Browse(1)));
    let pixels = draw(&mut ui, &frame);
    assert_eq!(pixels[60 * 640 + 30], 0x07e0);
    assert_eq!(pixels[20 * 640 + 204], 0xffff);
    assert_eq!(pixels[60 * 640 + 175], 0xf800);
}

#[test]
fn vertical_wheel_raises_the_selected_card_above_overlapping_neighbors() {
    let dir = fixture(
        r#"<view name="system"><carousel name="wheel">
        <type>verticalWheel</type><pos>0 0</pos><size>1 1</size>
        <itemsBeforeCenter>1</itemsBeforeCenter><itemsAfterCenter>1</itemsAfterCenter>
        <itemSize>0.25 0.25</itemSize><itemScale>1</itemScale><itemRotation>30</itemRotation>
        <itemRotationOrigin>-0.5 0.5</itemRotationOrigin><itemAxisHorizontal>true</itemAxisHorizontal>
        <itemStacking>ascendingRaised</itemStacking><staticImage>./banner.svg</staticImage>
        <imageColor>00ff00</imageColor><imageSelectedColor>ff0000</imageSelectedColor>
        <unfocusedItemOpacity>1</unfocusedItemOpacity>
        </carousel></view>"#,
    );
    split_art(dir.path());
    let mut menu = Menu::default();
    menu.set_theme(dir.path(), Settings::default()).unwrap();
    let mut ui = crate::ui::new();
    let frame = settle(&mut menu, &mut ui);
    let pixels = draw(&mut ui, &frame);
    // Neighbors orbit 160px left of center, so their centers move 80px up/down and 21px left.
    for (y, index) in [(160, crate::menu::SYSTEMS.len() - 1), (320, 1)] {
        assert_eq!(frame.hit_test(310., y as f32), Some(&Message::Open(index)));
        assert_eq!(pixels[y * 640 + 310], 0x07e0);
        assert_eq!(frame.hit_test(390., y as f32), None);
    }
    assert_eq!(frame.hit_test(310., 270.), Some(&Message::Open(0)));
    assert_eq!(pixels[270 * 640 + 310], 0xf800);
}
