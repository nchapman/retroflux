use super::*;
use std::sync::Arc;
use tempfile::{TempDir, tempdir};

fn file(path: PathBuf) -> PathBuf {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, b"fixture").unwrap();
    path
}

fn fixture() -> (TempDir, Game) {
    let tmp = tempdir().unwrap();
    let root = tmp.path().join("ROMs/psx");
    let path = file(root.join("RPG/Japan/Game v1.2 (Disc 1).chd"));
    let system = System::new(root, tmp.path().join("ES-DE"));
    let mut game = Game::new(path, Arc::new(system));
    game.name = "Translated title".into();
    (tmp, game)
}

#[test]
fn trusted_data_root_may_include_parent_components() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("ROMs/gb");
    std::fs::create_dir_all(&root).unwrap();
    let system = std::sync::Arc::new(crate::System::new(root.clone(), root.join("../../ES-DE")));
    let game = crate::Game::new(root.join("A.gb"), system);
    let cover = home.path().join("ES-DE/downloaded_media/gb/covers/A.png");
    std::fs::create_dir_all(cover.parent().unwrap()).unwrap();
    std::fs::write(&cover, []).unwrap();
    assert_eq!(
        game.media_path("cover").unwrap().canonicalize().unwrap(),
        cover.canonicalize().unwrap()
    );
}

#[test]
fn detached_media_keys_preserve_identity_after_the_page_is_gone() {
    let (_tmp, mut game) = fixture();
    let path = file(game.system.media.join("covers/RPG/Game.png"));
    game.path = game.system.root.join("RPG/Game.gb");
    let key = game.media_key("cover").unwrap();
    assert!(matches!(key.root, Cow::Borrowed(_)));
    assert!(matches!(key.rom, Cow::Borrowed(_)));
    let owned = key.into_owned();
    assert_eq!(game.media_key("cover").unwrap(), owned);
    assert_ne!(game.media_key("image").unwrap(), owned);
    game.path.set_extension("gb.zst");
    assert_eq!(game.media_key("cover").unwrap(), owned);
    drop(game);
    assert_eq!(owned.resolve(), Some(path));
}

#[test]
fn deferred_lookup_mirrors_rom_tree_and_preserves_stem() {
    let (_tmp, game) = fixture();
    let cover = game.media("cover").unwrap();
    assert_eq!(cover.resolve(), None);
    let root = &game.system.media;
    file(root.join("covers/Game v1.2 (Disc 1).png"));
    file(root.join("covers/RPG/Japan/Translated title.png"));
    file(root.join("covers/RPG/Japan/Game v1.2 (Disc 1).jpeg"));
    assert_eq!(cover.resolve(), None);
    for ext in ["webp", "jpg", "png"] {
        let path = file(root.join(format!("covers/RPG/Japan/Game v1.2 (Disc 1).{ext}")));
        assert_eq!(cover.resolve(), Some(path));
    }
    assert_eq!(game.media_path("cover"), cover.resolve());
    assert_eq!(game.media_path("backcover"), None);
}

#[test]
fn variants_only_include_types_with_supported_files() {
    let (_tmp, mut game) = fixture();
    game.path = file(game.system.root.join("Race.cue"));
    let root = &game.system.media;
    file(root.join("videos/Race.png"));
    file(root.join("covers/Race.mp4"));
    fs::create_dir_all(root.join("3dboxes/Race.jpg")).unwrap();
    assert!(game.system.available_media().is_empty());
    for (key, filename) in [
        ("manual", "manuals/Race.pdf"),
        ("custom", "custom/Race.png"),
        ("fanart", "fanart/Race.webp"),
        ("miximage", "miximages/Race.jpg"),
        ("video", "videos/Race.webm"),
        ("video", "videos/Race.mp4"),
    ] {
        let path = file(root.join(filename));
        assert_eq!(game.media_path(key), Some(path));
    }
    file(root.join("screenshots/RPG/Japan/Game v1.2 (Disc 1).png"));
    assert_eq!(
        game.system.available_media(),
        ["miximage", "screenshot", "fanart", "video"]
    );
}

#[test]
fn rejects_unknown_keys_and_rom_paths_outside_the_system() {
    let (_tmp, mut game) = fixture();
    for key in ["../covers", "covers", "/tmp", "none", ""] {
        assert_eq!(game.media(key), None);
    }
    for relative in [
        "",
        "../Game.cue",
        "RPG/../../Game.cue",
        r"..\Game.cue",
        "RPG/C:Game.cue",
    ] {
        game.path = game.system.root.join(relative);
        assert_eq!(game.media("cover"), None);
    }
    game.path = game.system.root.with_file_name("psx2").join("Game.cue");
    assert_eq!(game.media("cover"), None);
}

#[cfg(unix)]
#[test]
fn neither_lookup_nor_variant_detection_follows_links_at_any_level() {
    use std::os::unix::fs::symlink;

    let (tmp, game) = fixture();
    let path = file(
        game.system
            .media
            .join("covers/RPG/Japan/Game v1.2 (Disc 1).png"),
    );
    let target = tmp.path().join("elsewhere");
    for component in path.ancestors().take(6) {
        assert_eq!(game.media_path("cover").as_ref(), Some(&path));
        fs::rename(component, &target).unwrap();
        symlink(&target, component).unwrap();
        assert_eq!(game.media_path("cover"), None, "{component:?}");
        assert_eq!(game.media_path("image"), None, "{component:?}");
        assert!(game.system.available_media().is_empty(), "{component:?}");
        fs::remove_file(component).unwrap();
        fs::rename(&target, component).unwrap();
    }
}

#[test]
fn derived_image_is_deferred_and_prioritizes_type_before_extension() {
    let (_tmp, game) = fixture();
    let image = game.media("image").unwrap();
    let root = &game.system.media;
    file(root.join("marquees/RPG/Japan/Game v1.2 (Disc 1).png"));
    assert_eq!(image.resolve(), None);
    for (dir, ext) in [
        ("covers", "png"),
        ("titlescreens", "jpg"),
        ("screenshots", "png"),
        ("miximages", "webp"),
    ] {
        let path = file(root.join(format!("{dir}/RPG/Japan/Game v1.2 (Disc 1).{ext}")));
        assert_eq!(image.resolve().as_ref(), Some(&path));
        assert_eq!(game.media_path("image"), Some(path));
    }
    assert_eq!(
        game.system.available_media(),
        ["miximage", "marquee", "screenshot", "titlescreen", "cover"]
    );
}

#[test]
fn folder_art_mirrors_parents_and_uses_the_full_physical_name() {
    let (_tmp, game) = fixture();
    let mut folder = Folder {
        name: "Favorites".into(),
        path: game.system.root.join("RPG/Vol. 2"),
        system: game.system.clone(),
        metadata: Default::default(),
        linked_game: None,
    };
    fs::create_dir_all(&folder.path).unwrap();
    let image = folder.media("image").unwrap();
    let covers = folder.system.media.join("covers");
    for wrong in ["Vol. 2.png", "RPG/Vol.png", "RPG/Favorites.png"] {
        file(covers.join(wrong));
    }
    assert_eq!(image.resolve(), None);
    let cover = file(covers.join("RPG/Vol. 2.png"));
    assert_eq!(image.resolve().as_ref(), Some(&cover));
    assert_eq!(folder.media("cover").unwrap().resolve(), Some(cover));
    for relative in ["", "../RPG", "RPG/../Vol. 2", r"RPG\Vol. 2", "RPG/C:Vol. 2"] {
        folder.path = folder.system.root.join(relative);
        assert_eq!(folder.media("image"), None);
    }
}
