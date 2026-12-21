//! Generated, empty files only. Wall times include the filesystem cache, not fixture setup.
use std::fmt::Write;
use std::hint::black_box;
use std::time::Instant;
use std::{fs, io};

use retroflux_library::{Catalog, Entry};

const GAMES: usize = 10_000;
const EXTENSIONS: &[&str] = &["gb"];

fn measure<T>(label: &str, iterations: u32, mut run: impl FnMut() -> T) -> T {
    let start = Instant::now();
    for _ in 1..iterations {
        black_box(run());
    }
    let result = run();
    println!(
        "{label:32} {:>12.3} ms ({iterations} runs)",
        start.elapsed().as_secs_f64() * 1e3 / f64::from(iterations)
    );
    result
}

fn main() -> io::Result<()> {
    let home = tempfile::tempdir()?;
    let root = home.path().join("ROMs");
    let system = root.join("gb");
    let lists = home.path().join("ES-DE/gamelists/gb");
    fs::create_dir_all(&system)?;
    fs::create_dir_all(&lists)?;
    let mut xml = String::from("<gameList>");
    for i in 0..GAMES {
        fs::write(system.join(format!("{i}.gb")), [])?;
        write!(xml, "<game><path>./{i}.gb</path><name>Game {i:05}</name><genre>Platform</genre><favorite>{}</favorite><desc>Fixture #{i}</desc></game>", i % 100 == 0).unwrap();
    }
    xml.push_str("</gameList>");
    fs::write(lists.join("gamelist.xml"), &xml)?;
    println!(
        "{GAMES} games, {} XML bytes; mean wall time, warm OS cache",
        xml.len()
    );
    drop(xml);
    let catalog = Catalog::new(root, Default::default());
    let systems = measure("Root (no XML)", 10, || {
        catalog.read_root(EXTENSIONS).unwrap()
    });
    let [Entry::Folder(folder)] = &systems[..] else {
        panic!("expected gb")
    };
    let read = || catalog.read_folder(folder, EXTENSIONS).unwrap();
    assert_eq!(measure("Open + parse + sort", 1, read).len(), GAMES);
    let entries = measure("Reopen (cached XML)", 5, read);
    assert_eq!(entries.len(), GAMES);
    let matches = measure("Filter visible listing", 100, || {
        entries.iter().filter(|e| matches!(e, Entry::Game(g) if g.metadata.flag("favorite") && g.name.contains("Game"))).count()
    });
    assert_eq!(matches, GAMES / 100);
    let favorites = measure("Resolve favorites", 5, || {
        catalog.favorites(&Default::default(), EXTENSIONS).unwrap()
    });
    assert_eq!(favorites.len(), matches);
    assert_eq!(favorites[1].name, "Game 00100");
    Ok(())
}
