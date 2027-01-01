//! Build with `cargo build --locked --release -p retroflux-library --example library_bench`.
//! For process peak RSS, time `target/release/examples/library_bench` directly
//! (e.g. `/usr/bin/time -v` on Linux), one configuration per process, not Cargo.
//! Wall times exclude setup; process RSS includes streamed fixture generation.
use std::hint::black_box;
use std::io::{self, BufWriter, Write};
use std::path::Path;
use std::time::Instant;
use std::{env, fs};

use retroflux_library::{Catalog, Entry};

const SYSTEMS: &[&str] = &["gb", "gba", "gbc", "nes", "nds"];
const USAGE: &str = "library_bench [--games 10000] [--systems 1] [--compact] [--media]
  --games    games per system (1..=50000; try 1000, 10000, 20000, 50000)
  --systems  number of systems (1..=5)
  --compact  use the original small XML records instead of pretty scraped metadata
  --media    generate empty covers for alternate games and probe hits and misses";

struct Config {
    games: usize,
    systems: usize,
    compact: bool,
    media: bool,
}

impl Config {
    fn parse(mut args: impl Iterator<Item = String>) -> io::Result<Self> {
        let mut config = Self {
            games: 10_000,
            systems: 1,
            compact: false,
            media: false,
        };
        while let Some(arg) = args.next() {
            let mut number = |max| {
                args.next()
                    .and_then(|s| s.parse().ok())
                    .filter(|n| (1..=max).contains(n))
                    .ok_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::InvalidInput,
                            format!("expected {arg} 1..={max}"),
                        )
                    })
            };
            match arg.as_str() {
                "--games" => config.games = number(50_000)?,
                "--systems" => config.systems = number(SYSTEMS.len())?,
                "--compact" => config.compact = true,
                "--media" => config.media = true,
                _ => return Err(io::Error::new(io::ErrorKind::InvalidInput, USAGE)),
            }
        }
        Ok(config)
    }
}

// ES-DE 0b2897d, GamelistFileParser.cpp and MetaData.cpp: relative path
// first, non-default fields in declaration order, pugixml save_file defaults
// (tab indentation). Include scraped fields, user edits and play statistics.
fn pretty(xml: &mut impl Write, i: usize, system: &str) -> io::Result<()> {
    writeln!(
        xml,
        "\t<game>
\t\t<path>./{i}.{system}</path>
\t\t<name>Game {i:05}</name>
\t\t<sortname>Adventure {i:05}</sortname>
\t\t<collectionsortname>Island Quest {i:05}</collectionsortname>
\t\t<desc>Expedition #{i} begins on the shores of a forgotten island. Join the \
        lighthouse keeper and her crew as they follow an old map through the caves beneath the \
        harbor. Each of the eight islands has its own set of puzzles, hidden rooms and curious \
        inhabitants. Collect keys, repair the bridges and find the missing pieces of the ship \
        before the autumn storms arrive.

Play alone or invite a friend to take the second controller. One player can steer the \
        boat while the other signals to the shore. Return to earlier islands with new tools to \
        reach the secret passages and beat the clock in a series of bonus challenges. A password \
        lets you pick up the adventure from the last lighthouse you visited.</desc>
\t\t<rating>0.85</rating>
\t\t<releasedate>19940812T000000</releasedate>
\t\t<developer>Harbor &amp; Hill</developer>
\t\t<publisher>Île Interactive</publisher>
\t\t<genre>Platform / Adventure</genre>
\t\t<players>1-2</players>"
    )?;
    if i.is_multiple_of(100) {
        writeln!(xml, "\t\t<favorite>true</favorite>")?;
    }
    writeln!(
        xml,
        "\t\t<completed>true</completed>
\t\t<kidgame>true</kidgame>
\t\t<playcount>14</playcount>
\t\t<playtime>7320</playtime>
\t\t<controller>gamepad_generic</controller>
\t\t<lastplayed>20250201T133000</lastplayed>
\t</game>"
    )
}

fn generate(home: &Path, system: &str, config: &Config) -> io::Result<u64> {
    let roms = home.join("ROMs").join(system);
    let lists = home.join("ES-DE/gamelists").join(system);
    let covers = home
        .join("ES-DE/downloaded_media")
        .join(system)
        .join("covers");
    fs::create_dir_all(&roms)?;
    fs::create_dir_all(&lists)?;
    if config.media {
        fs::create_dir_all(&covers)?;
    }
    let mut xml = BufWriter::new(fs::File::create(lists.join("gamelist.xml"))?);
    if config.compact {
        write!(xml, "<gameList>")?;
    } else {
        writeln!(xml, "<?xml version=\"1.0\"?>\n<gameList>")?;
    }
    for i in 0..config.games {
        fs::write(roms.join(format!("{i}.{system}")), [])?;
        if config.media && i.is_multiple_of(2) {
            fs::write(covers.join(format!("{i}.jpg")), [])?;
        }
        if config.compact {
            write!(
                xml,
                "<game><path>./{i}.{system}</path><name>Game {i:05}</name><genre>Platform</genre><favorite>{}</favorite><desc>Fixture #{i}</desc></game>",
                i.is_multiple_of(100)
            )?;
        } else {
            pretty(&mut xml, i, system)?;
        }
    }
    write!(xml, "</gameList>")?;
    if !config.compact {
        writeln!(xml)?;
    }
    xml.flush()?;
    Ok(xml.get_ref().metadata()?.len())
}

fn measure<T>(
    label: &str,
    iterations: u32,
    mut run: impl FnMut() -> io::Result<T>,
) -> io::Result<T> {
    let start = Instant::now();
    for _ in 1..iterations {
        black_box(run()?);
    }
    let result = run()?;
    println!(
        "{label:32} {:>12.3} ms ({iterations} runs)",
        start.elapsed().as_secs_f64() * 1e3 / f64::from(iterations)
    );
    Ok(result)
}

fn benchmark(config: Config) -> io::Result<()> {
    let home = tempfile::tempdir()?;
    println!(
        "{} XML, {} systems x {} games = {}, media={}; mean wall time, warm OS cache",
        if config.compact { "compact" } else { "pretty" },
        config.systems,
        config.games,
        config.systems * config.games,
        config.media
    );
    let extensions = &SYSTEMS[..config.systems];
    for system in extensions {
        let bytes = generate(home.path(), system, &config)?;
        println!("{system}: {bytes} XML bytes");
    }
    let root = home.path().join("ROMs");
    let state = tempfile::tempdir_in(home.path())?;
    let catalog = measure("Open SQLite working catalog", 1, || {
        Catalog::open_working(root.clone(), Default::default(), state.path())
    })?;
    let systems = measure("Root listing", 10, || catalog.read_root(extensions))?;
    assert_eq!(systems.len(), config.systems);
    let folder = |index: usize| {
        let Entry::Folder(folder) = &systems[index] else {
            panic!("expected system")
        };
        folder
    };
    let first = || catalog.read_folder(folder(0), extensions);
    println!("First system: {}", folder(0).system.id);
    assert_eq!(
        measure("First listing + import", 1, first)?.len(),
        config.games
    );
    let entries = measure("Repeat folder listing", 5, first)?;
    assert_eq!(entries.len(), config.games);
    let matches = measure("Filter visible listing", 100, || {
        Ok(entries
            .iter()
            .filter(|e| matches!(e, Entry::Game(g) if g.is_favorite() && g.name.contains("Game")))
            .count())
    })?;
    assert_eq!(matches, config.games.div_ceil(100));
    if config.media {
        let hits = measure("Cover lookup (first system)", 1, || {
            Ok(entries
                .iter()
                .filter(|e| matches!(e, Entry::Game(g) if g.media_path("cover").is_some()))
                .count())
        })?;
        assert_eq!(hits, config.games.div_ceil(2));
    }
    drop(entries);
    if config.systems > 1 {
        for index in 1..systems.len() {
            let next = folder(index);
            let label = format!("Switch to {}", next.system.id);
            assert_eq!(
                measure(&label, 1, || catalog.read_folder(next, extensions))?.len(),
                config.games
            );
        }
        assert_eq!(
            measure("Return to first after switch", 1, first)?.len(),
            config.games
        );
    }
    let favorites = measure(
        "Resolve favorites (all systems)",
        if config.systems == 1 { 5 } else { 1 },
        || catalog.favorites(extensions),
    )?;
    assert_eq!(favorites.len(), matches * config.systems);
    assert_eq!(favorites[0].name, "Game 00000");
    if !config.compact {
        let metadata = &favorites[0].metadata;
        assert_eq!(metadata.get("developer"), Some("Harbor & Hill"));
        assert_eq!(metadata.get("lastplayed"), Some("20250201T133000"));
        assert!(metadata.get("desc").unwrap().contains("\n\nPlay alone"));
    }
    let games = measure("Iterate games (all systems)", 1, || {
        catalog
            .games(extensions)
            .try_fold(0, |count, game| game.map(|_| count + 1))
    })?;
    assert_eq!(games, config.games * config.systems);
    let all = measure("All Games (global sort)", 1, || {
        catalog.all_games_report(extensions)
    })?;
    assert_eq!(all.skipped_systems, 0);
    assert_eq!(all.games.len(), games);
    drop(all);
    let game = &favorites[0];
    let updated = measure("Unfavorite + commit", 1, || {
        catalog.set_favorite(game, false)
    })?;
    assert!(!updated.is_favorite());
    let played = measure("Record play + commit", 1, || {
        catalog.record_play(game, std::time::SystemTime::now())
    })?;
    assert_eq!(played.play_count(), game.play_count() + 1);
    assert!(!played.is_favorite());
    let recent = measure("Recent (all systems)", 1, || {
        catalog.recent_report(extensions, 50)
    })?;
    assert_eq!(recent.games.first(), Some(&played));
    let start = Instant::now();
    catalog.flush_working()?;
    drop(catalog);
    println!("Publish XML + close: {:.3?}", start.elapsed());
    let portable = Catalog::new(root, Default::default());
    let recent = portable.recent_report(extensions, 1)?;
    assert_eq!(recent.games.first(), Some(&played));
    Ok(())
}

fn main() -> io::Result<()> {
    let mut args = env::args().skip(1).peekable();
    if args.peek().is_some_and(|arg| arg == "--help") {
        println!("{USAGE}");
        return Ok(());
    }
    benchmark(Config::parse(args)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_invalid_fixture_sizes() {
        for args in [
            ["--games", "0"],
            ["--games", "50001"],
            ["--systems", "6"],
            ["--systems", "abc"],
        ] {
            assert!(Config::parse(args.into_iter().map(String::from)).is_err());
        }
    }

    #[test]
    fn small_workloads_check_odd_counts_and_system_switches() -> io::Result<()> {
        for compact in [false, true] {
            benchmark(Config {
                games: 3,
                systems: 2,
                compact,
                media: true,
            })?;
        }
        Ok(())
    }
}
