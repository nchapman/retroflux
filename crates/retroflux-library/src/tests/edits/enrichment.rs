use super::*;
use crate::edits::SavePoint;

fn matched() -> Enrichment {
    Enrichment {
        name: "New & <better>".into(),
        description: Some("A tiny\n</desc><favorite>false</favorite> game".into()),
        developer: Some("Team".into()),
        publisher: Some("Press".into()),
        genre: Some("Puzzle".into()),
        players: Some("1-2".into()),
        rating: Some(0.8),
        release_date: Some("20000229T000000".into()),
        artwork: Some(b"validated by caller".to_vec()),
    }
}

#[test]
fn unchanged_title_still_installs_the_requested_artwork() {
    let home = tempfile::tempdir().unwrap();
    let catalog = library(home.path(), &["gb/A.gb"]);
    gamelist(
        home.path(),
        "<game><path>./A.gb</path><name>A</name></game>",
    );
    let game = first(&catalog);
    let data = Enrichment {
        name: "A".into(),
        artwork: Some(b"image".to_vec()),
        ..Default::default()
    };
    assert!(catalog.enrich(&game, &data).unwrap().is_some());
    assert_eq!(
        fs::read(game.system.media.join("miximages/A.webp")).unwrap(),
        b"image"
    );
}

#[test]
fn fresh_match_writes_one_name_and_uses_the_original_compressed_stem() {
    let home = tempfile::tempdir().unwrap();
    let catalog = library(home.path(), &["gb/Set.v1/Sub/A & B.2.gb.zst"]);
    let game = first(&catalog);
    assert!(catalog.needs_metadata(&game).unwrap());
    assert!(!catalog.data.exists());
    let data = matched();
    let saved = catalog.enrich(&game, &data).unwrap().unwrap();
    assert!(saved.parent.is_none());
    let fresh = first(&catalog);
    assert_eq!(fresh, saved.game);
    assert_eq!(fresh.name, data.name);
    assert_eq!(fresh.metadata.description(), data.description.as_deref());
    assert_eq!(fresh.metadata.developer(), Some("Team"));
    assert_eq!(fresh.metadata.publisher(), Some("Press"));
    assert_eq!(fresh.metadata.genre(), Some("Puzzle"));
    assert_eq!(fresh.metadata.players(), Some("1-2"));
    assert_eq!(fresh.metadata.rating(), 0.8);
    assert_eq!(
        fresh.metadata.get("releasedate"),
        data.release_date.as_deref()
    );
    let art = fresh.media_path("image").unwrap();
    assert_eq!(
        art,
        game.system.media.join("miximages/Set.v1/Sub/A & B.2.webp")
    );
    assert_eq!(fs::read(art).unwrap(), data.artwork.unwrap());
    let xml = fs::read_to_string(catalog.data.join("gamelists/gb/gamelist.xml")).unwrap();
    assert_eq!(xml.matches("<name>").count(), 1);
    assert!(xml.contains("<path>./Set.v1/Sub/A &amp; B.2.gb.zst</path>"));
    assert!(!catalog.needs_metadata(&game).unwrap());
    assert!(catalog.enrich(&game, &matched()).unwrap().is_none());
}

#[test]
fn stale_match_keeps_disk_history_favorites_and_unrelated_xml_verbatim() {
    let home = tempfile::tempdir().unwrap();
    let catalog = library(home.path(), &["gb/A.gb"]);
    let game = first(&catalog);
    assert!(catalog.needs_metadata(&game).unwrap());
    const OTHER: &str = "<!-- keep --><game><path>./B.gb</path><hidden>true</hidden></game>";
    const HISTORY: &str = "<playcount>0007</playcount><playtime>12</playtime><lastplayed>20250101T120000</lastplayed><extra attr='x'/><favorite>true</favorite>";
    gamelist(
        home.path(),
        &format!(
            "{OTHER}<game custom='1'><name lang='en'>A</name>{HISTORY}<developer>unknown</developer><path>./A.gb</path></game>"
        ),
    );
    let reader = catalog.clone();
    assert_eq!(first(&reader).name, "A");
    let saved = catalog
        .enrich(
            &game,
            &Enrichment {
                artwork: None,
                ..matched()
            },
        )
        .unwrap()
        .unwrap();
    assert_eq!(first(&reader), saved.game);
    assert!(saved.game.is_favorite());
    assert_eq!(saved.game.play_count(), 7);
    assert_eq!(saved.game.play_time().as_secs(), 12);
    assert_eq!(saved.game.name, matched().name);
    let xml = fs::read_to_string(catalog.data.join("gamelists/gb/gamelist.xml")).unwrap();
    assert!(xml.contains(HISTORY) && xml.contains(OTHER));
    assert!(xml.contains("<game custom='1'><name lang='en'>New &amp; &lt;better&gt;</name>"));
    assert!(!game.system.media.exists());
    assert!(!catalog.needs_metadata(&game).unwrap());
    assert_eq!(
        catalog.set_favorite(&game, false).unwrap().name,
        saved.game.name
    );
}

#[test]
fn disk_descriptions_or_exclusions_prevent_both_lookup_and_commit() {
    let home = tempfile::tempdir().unwrap();
    let catalog = library(home.path(), &["gb/Set/Sub/A.gb"]);
    let game = first(&catalog);
    assert!(catalog.needs_metadata(&game).unwrap());
    let list = catalog.data.join("gamelists/gb/gamelist.xml");
    for field in [
        "name",
        "desc",
        "sortname",
        "collectionsortname",
        "developer",
        "publisher",
        "genre",
        "players",
        "rating",
        "releasedate",
        "image",
        "video",
        "nomultiscrape",
        "hidemetadata",
        "hidden",
    ] {
        let value = match field {
            "rating" => "0.6",
            "releasedate" => "20000101T000000",
            _ => "true",
        };
        for (tag, path) in [
            ("game", "Set/Sub/A.gb"),
            ("folder", "Set"),
            ("folder", "Set/Sub"),
        ] {
            if tag == "folder" && !matches!(field, "nomultiscrape" | "hidemetadata" | "hidden") {
                continue;
            }
            gamelist(
                home.path(),
                &format!("<{tag}><{field}>{value}</{field}><path>./{path}</path></{tag}>"),
            );
            let before = fs::read(&list).unwrap();
            assert!(!catalog.needs_metadata(&game).unwrap(), "{field} {path}");
            assert!(catalog.enrich(&game, &matched()).unwrap().is_none());
            assert_eq!(fs::read(&list).unwrap(), before);
        }
    }
    gamelist(
        home.path(),
        "<folder><path>./Set</path><name>Custom folder</name></folder><folder><path>./Set/Sub2</path><hidden>true</hidden></folder>",
    );
    assert!(catalog.needs_metadata(&game).unwrap());
    files(&catalog.root, &["gb/Set/noload.txt"]);
    assert!(!catalog.needs_metadata(&game).unwrap());
    assert!(!game.system.media.exists());
}

#[test]
fn every_artwork_type_blocks_even_if_not_displayed_or_decodable() {
    let home = tempfile::tempdir().unwrap();
    let catalog = library(home.path(), &["gb/Set/A.gb.zst"]);
    let game = first(&catalog);
    for kind in [
        "miximages",
        "covers",
        "3dboxes",
        "backcovers",
        "physicalmedia",
        "titlescreens",
        "screenshots",
        "marquees",
        "fanart",
        "custom",
        "videos",
    ] {
        assert!(catalog.needs_metadata(&game).unwrap());
        let ext = if kind == "videos" { "webm" } else { "jpg" };
        let path = game.system.media.join(format!("{kind}/Set/A.{ext}"));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, b"custom").unwrap();
        assert!(!catalog.needs_metadata(&game).unwrap(), "{kind}");
        assert!(catalog.enrich(&game, &matched()).unwrap().is_none());
        assert_eq!(fs::read(&path).unwrap(), b"custom");
        fs::remove_file(path).unwrap();
    }
    assert!(!catalog.has_activity());
}

#[test]
fn invalid_matches_and_broken_lists_publish_nothing() {
    let home = tempfile::tempdir().unwrap();
    let catalog = library(home.path(), &["gb/A.gb"]);
    let game = first(&catalog);
    for data in [
        Enrichment::default(),
        Enrichment {
            rating: Some(f32::NAN),
            ..matched()
        },
        Enrichment {
            release_date: Some("20010229T000000".into()),
            ..matched()
        },
        Enrichment {
            description: Some("bad\0text".into()),
            ..matched()
        },
    ] {
        assert!(catalog.enrich(&game, &data).is_err());
    }
    assert!(!catalog.data.join("gamelists/gb/gamelist.xml").exists());
    gamelist(home.path(), "<game>");
    assert!(catalog.needs_metadata(&game).is_err());
    assert!(catalog.enrich(&game, &matched()).is_err());
    assert!(!game.system.media.exists());
}

#[test]
fn failed_list_publication_rolls_back_only_our_artwork() {
    let home = tempfile::tempdir().unwrap();
    let mut catalog = library(home.path(), &["gb/A.gb"]);
    let game = first(&catalog);
    catalog.on_save = |point| {
        if let SavePoint::Verified(temp) = point {
            fs::remove_file(temp).unwrap()
        }
    };
    assert!(catalog.enrich(&game, &matched()).is_err());
    let dir = game.system.media.join("miximages");
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
    catalog.on_save = |point| {
        if let SavePoint::Verified(temp) = point {
            let data = temp.ancestors().nth(3).unwrap();
            fs::write(data.join("downloaded_media/gb/miximages/A.webp"), b"mine").unwrap();
        }
    };
    assert!(catalog.enrich(&game, &matched()).unwrap().is_none());
    assert_eq!(fs::read(dir.join("A.webp")).unwrap(), b"mine");
    assert_eq!(fs::read_dir(dir).unwrap().count(), 1);
    assert!(!catalog.data.join("gamelists/gb/gamelist.xml").exists());
}

#[cfg(unix)]
#[test]
fn symlinked_artwork_and_lists_never_authorize_downloads_or_writes() {
    use std::os::unix::fs::symlink;
    for link in [
        "gamelists",
        "gamelists/gb/gamelist.xml",
        "downloaded_media",
        "downloaded_media/gb/miximages/Set",
        "downloaded_media/gb/videos",
    ] {
        let home = tempfile::tempdir().unwrap();
        let catalog = library(home.path(), &["gb/Set/A.gb"]);
        let game = first(&catalog);
        let path = catalog.data.join(link);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        symlink(&catalog.root, &path).unwrap();
        assert!(catalog.needs_metadata(&game).is_err());
        assert!(catalog.enrich(&game, &matched()).is_err());
        assert_eq!(fs::read_dir(&catalog.root).unwrap().count(), 1);
    }
}

#[test]
fn preflight_and_commit_bypass_even_a_matching_cached_stamp() {
    let home = tempfile::tempdir().unwrap();
    let catalog = library(home.path(), &["gb/A.gb"]);
    gamelist(
        home.path(),
        "<game><path>./A.gb</path><name>A</name></game>",
    );
    let game = first(&catalog);
    assert!(catalog.needs_metadata(&game).unwrap());
    let list = catalog.data.join("gamelists/gb/gamelist.xml");
    let stamp = list.metadata().unwrap().modified().unwrap();
    gamelist(
        home.path(),
        "<game><path>./A.gb</path><name>B</name></game>",
    );
    fs::File::options()
        .write(true)
        .open(&list)
        .unwrap()
        .set_modified(stamp)
        .unwrap();
    assert!(!catalog.needs_metadata(&game).unwrap());
    assert!(catalog.enrich(&game, &matched()).unwrap().is_none());
    assert!(fs::read_to_string(list).unwrap().contains("<name>B</name>"));
    assert!(!game.system.media.exists());
}

#[test]
fn competing_matches_and_activity_share_the_catalog_writer() {
    let home = tempfile::tempdir().unwrap();
    let catalog = library(home.path(), &["gb/A.gb"]);
    let game = first(&catalog);
    let start = std::sync::Barrier::new(3);
    std::thread::scope(|scope| {
        let run = || {
            let writer = catalog.clone();
            start.wait();
            writer.enrich(&game, &matched()).unwrap().is_some()
        };
        let first = scope.spawn(run);
        let second = scope.spawn(run);
        start.wait();
        catalog.set_favorite(&game, true).unwrap();
        assert_ne!(first.join().unwrap(), second.join().unwrap());
    });
    let saved = first(&catalog);
    assert_eq!(saved.name, matched().name);
    assert!(saved.is_favorite());
    assert!(saved.media_path("image").is_some());
}
