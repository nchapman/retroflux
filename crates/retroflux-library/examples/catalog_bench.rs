//! `cargo run --offline --locked --release -p retroflux-library --features sqlite-catalog --example catalog_bench -- [games-per-system]`
//! Single-run wall times, warm OS cache. Fixture generation, external changes
//! and independent XML verification are outside the timed phases.
use std::io::{self, BufWriter, Write};
use std::path::Path;
use std::time::{Duration, Instant, UNIX_EPOCH};
use std::{env, fs};

use retroflux_library::{Catalog, Entry, Game};

const SYSTEMS: &[&str] = &["gb", "gba"];
const GAMELIST: &str = "ES-DE/gamelists/gb/gamelist.xml";
const USAGE: &str = "catalog_bench [games-per-system: 1..=50000, default 1000]";

fn generate(home: &Path, count: usize) -> io::Result<()> {
    let gb = home.join("ROMs/gb");
    let gba = home.join("ROMs/gba");
    fs::create_dir_all(gb.join("Shelf"))?;
    fs::create_dir_all(gba.join("Shelf"))?;
    fs::create_dir_all(gb.join("Hidden"))?;
    fs::write(gb.join("Hidden/secret.gb"), [])?;
    fs::create_dir_all(home.join("ES-DE/gamelists/gb"))?;
    let mut xml = BufWriter::new(fs::File::create(home.join(GAMELIST))?);
    writeln!(
        xml,
        "<gameList>
        <folder><path>./Hidden</path><hidden>true</hidden></folder>
        <game><path>./Hidden/secret.gb</path><favorite>true</favorite></game>
        <game><path>./Shelf/missing.gb</path><name>Reattached</name><favorite>true</favorite></game>"
    )?;
    for i in 0..count {
        fs::write(gb.join(format!("Shelf/{i}.gb")), [])?;
        fs::write(gba.join(format!("Shelf/{i}.gba")), [])?;
        // Leave some GB games unlisted and the entire GBA system without XML.
        if i % 4 != 3 {
            writeln!(
                xml,
                "<game><path>./Shelf/{i}.gb</path><name>Curated {i}</name>
                <desc>Expedition #{i}</desc><developer>Harbor &amp; Hill</developer>
                <genre>Adventure</genre><rating>0.85</rating></game>"
            )?;
        }
    }
    writeln!(xml, "</gameList>")?;
    xml.flush()
}

fn measure<T>(label: &str, run: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    let start = Instant::now();
    let result = run()?;
    println!(
        "{label:34} {:>10.3} ms",
        start.elapsed().as_secs_f64() * 1e3
    );
    Ok(result)
}

fn listing(catalog: &Catalog, systems: &[&str]) -> io::Result<Vec<Game>> {
    let mut games = Vec::new();
    for entry in catalog.read_root(SYSTEMS)? {
        if let Entry::Folder(root) = entry
            && systems.contains(&root.system.id.as_str())
        {
            catalog.visit_tree(&root, SYSTEMS, |entry| {
                if let Entry::Game(game) = entry {
                    games.push(game);
                }
                true
            })?;
        }
    }
    Ok(games)
}

fn target<'a>(games: &'a [Game], system: &str) -> &'a Game {
    let path = format!("{system}/Shelf/0.{system}");
    games.iter().find(|g| g.path.ends_with(&path)).unwrap()
}

fn check_activity(game: &Game) {
    assert!(game.is_favorite());
    assert_eq!(game.play_count(), 2);
    assert_eq!(game.play_time(), Duration::from_secs(90));
    assert!(game.last_played().is_some());
}

fn check_endpoints(catalog: &Catalog) -> io::Result<()> {
    let favorites = catalog.favorites_report(SYSTEMS)?;
    let recent = catalog.recent_report(SYSTEMS, 10)?;
    for report in [favorites, recent] {
        assert_eq!(report.skipped_systems, 0);
        assert_eq!(report.games.len(), 2);
        for system in SYSTEMS {
            check_activity(target(&report.games, system));
        }
    }
    Ok(())
}

fn benchmark(count: usize, working: bool) -> io::Result<()> {
    let home = tempfile::tempdir()?;
    let home = home.path();
    generate(home, count)?;
    let state = tempfile::tempdir_in(home)?;
    let root = home.join("ROMs");
    let open = || {
        if working {
            Catalog::open_working(root.clone(), Default::default(), state.path())
        } else {
            Ok(Catalog::new(root.clone(), Default::default()))
        }
    };
    println!(
        "\n{}",
        if working {
            "SQLite working catalog"
        } else {
            "XML (edits include publication)"
        }
    );
    let open_and_list = |systems: &[&str]| {
        let catalog = open()?;
        let games = listing(&catalog, systems)?;
        Ok((catalog, games))
    };
    let (catalog, games) = measure("First open + listing/import", || open_and_list(SYSTEMS))?;
    assert_eq!(games.len(), count * 2);
    assert!(
        games
            .iter()
            .all(|g| g.path.parent().unwrap().ends_with("Shelf") && !g.is_favorite())
    );
    assert!(!home.join("ES-DE/gamelists/gba/gamelist.xml").try_exists()?);
    let curated = games
        .iter()
        .filter(|g| g.name.starts_with("Curated "))
        .count();
    assert_eq!(curated, count - count / 4);
    println!(
        "{} visible: {curated} curated, {} fallback",
        games.len(),
        games.len() - curated
    );
    let targets = [target(&games, "gb"), target(&games, "gba")];
    assert_eq!(targets[0].name, "Curated 0");
    assert_eq!(targets[1].name, "0");
    measure("10 edits: favorite + 2 plays each", || {
        let elapsed = Duration::from_secs(45);
        for game in targets {
            let mut updated = catalog.set_favorite(game, true)?;
            for offset in [0, 60] {
                let start = UNIX_EPOCH + Duration::from_secs(1_750_000_000 + offset);
                updated = catalog.record_play(&updated, start)?;
                updated = catalog.finish_play(&updated, start + elapsed, elapsed)?;
            }
            check_activity(&updated);
        }
        Ok(())
    })?;
    drop(games);
    measure("Flush + close", || {
        if working {
            catalog.flush_working()?;
        }
        drop(catalog);
        Ok(())
    })?;

    // No working catalog may participate in verifying the portable handoff.
    check_endpoints(&Catalog::new(root.clone(), Default::default()))?;
    let (catalog, games) = measure("Warm reopen + listing", || open_and_list(SYSTEMS))?;
    assert_eq!(games.len(), count * 2);
    for system in SYSTEMS {
        check_activity(target(&games, system));
    }
    check_endpoints(&catalog)?;
    drop(games);
    drop(catalog);

    // Change both the XML size and physical inventory between sessions.
    let path = home.join(GAMELIST);
    let xml = fs::read_to_string(&path)?;
    fs::write(
        path,
        xml.replace("Curated 0</name>", "External title</name>"),
    )?;
    fs::write(root.join("gb/Shelf/missing.gb"), [])?;
    let (_catalog, games) = measure("Reopen + refresh changed GB", || open_and_list(&["gb"]))?;
    assert_eq!(games.len(), count + 1);
    let edited = target(&games, "gb");
    assert_eq!(edited.name, "External title");
    check_activity(edited);
    assert!(
        games
            .iter()
            .any(|g| g.name == "Reattached" && g.is_favorite())
    );
    println!(
        "{} GB games after refresh; 2 favorites and 2 recent before refresh",
        games.len()
    );
    Ok(())
}

fn main() -> io::Result<()> {
    let mut args = env::args().skip(1);
    let count = match args.next().as_deref() {
        None => 1000,
        Some("--help") => {
            println!("{USAGE}");
            return Ok(());
        }
        Some(value) => value.parse().unwrap_or(0),
    };
    if !(1..=50_000).contains(&count) || args.next().is_some() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, USAGE));
    }
    println!("2 systems x {count} visible games; single-run wall times, warm OS cache");
    benchmark(count, false)?;
    benchmark(count, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixed_inventory_and_portable_handoff() -> io::Result<()> {
        benchmark(5, false)?;
        benchmark(5, true)
    }
}
