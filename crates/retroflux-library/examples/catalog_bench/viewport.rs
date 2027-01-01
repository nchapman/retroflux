//! Exercise the public working-catalog APIs, not a benchmark-only index.
use super::*;
use retroflux_library::AllGamesView;

const SCREEN: usize = 16;

fn verify(view: &mut AllGamesView, expected: &[Game]) -> io::Result<()> {
    assert_eq!(expected.len(), view.len());
    for first in (0..view.len()).step_by(SCREEN) {
        let cards = view.show(first)?;
        assert_eq!(cards.len(), SCREEN.min(expected.len() - first));
        for (i, card) in cards.iter().enumerate() {
            let game = &expected[first + i];
            assert_eq!(game.system.id, card.system);
            assert_eq!(game.path, game.system.root.join(&card.path));
            assert_eq!(game.name, card.title);
            assert_eq!(game.is_favorite(), card.favorite);
            assert_eq!(game.play_count(), card.plays);
            assert_eq!(game.metadata.rating(), card.rating);
        }
    }
    Ok(())
}

pub(super) fn benchmark(count: usize) -> io::Result<()> {
    let home = tempfile::tempdir()?;
    generate(home.path(), count)?;
    let state = tempfile::tempdir_in(home.path())?;
    let root = home.path().join("ROMs");
    let open = || Catalog::open_working(root.clone(), Default::default(), state.path());
    measure("Import + index + close", || {
        let catalog = open()?;
        assert_eq!(catalog.index_all_games(SYSTEMS)?, count * 2);
        catalog.flush_working()
    })?;
    println!(
        "Database: {} bytes",
        state.path().join("catalog.sqlite").metadata()?.len()
    );
    let catalog = measure("Reopen working catalog", open)?;
    let mut view = measure("Length + first viewport", || {
        let mut view = catalog.all_games_view(SYSTEMS, SCREEN)?;
        view.show(0)?;
        Ok(view)
    })?;
    let last = view.len().saturating_sub(SCREEN);
    let steps = last.min(256);
    measure("Scroll one row at a time", || {
        for first in 1..=steps {
            std::hint::black_box(view.show(first)?);
        }
        Ok(())
    })?;
    let (reads, decoded) = view.window_stats();
    println!("{steps} moves + first view: {reads} reads, {decoded} cards decoded");
    let card = measure("Jump to final screen", || {
        Ok(view.show(last)?.last().unwrap().clone())
    })?;
    measure("Restore last game by identity", || {
        assert_eq!(
            view.position(&card.system, &card.path)?,
            Some(view.len() - 1)
        );
        Ok(())
    })?;
    let selected = measure("Read selected details", || view.game(&card))?;
    if last >= 12 * SCREEN {
        let mut samples = [Duration::ZERO; 100];
        for (i, elapsed) in samples.iter_mut().enumerate() {
            let offset = (i * 7919) % (last / 3);
            let first = if i % 2 == 0 { offset } else { last - offset };
            let before = view.window_stats().0;
            let now = Instant::now();
            std::hint::black_box(view.show(first)?);
            *elapsed = now.elapsed();
            assert_eq!(view.window_stats().0, before + 1);
        }
        samples.sort_unstable();
        println!(
            "100 uncached windows: p50={:.3?}, p95={:.3?}, max={:.3?}",
            samples[49], samples[94], samples[99]
        );
    }
    drop(view);
    let full = measure("Working catalog: full All Games", || {
        catalog.all_games_report(SYSTEMS)
    })?;
    assert_eq!(full.skipped_systems, 0);
    assert_eq!(full.games.len(), count * 2);
    drop(full);
    drop(catalog);
    // Independent XML reimport is a correctness check, not a timing baseline.
    let expected = Catalog::new(root.clone(), Default::default()).all_games_report(SYSTEMS)?;
    assert_eq!(expected.skipped_systems, 0);
    let catalog = open()?;
    let mut view = catalog.all_games_view(SYSTEMS, SCREEN)?;
    verify(&mut view, &expected.games)?;
    println!("Verified {} cards against reimported XML", view.len());
    drop(expected);
    measure("Favorite local commit", || {
        catalog.set_favorite(&selected, true)
    })?;
    assert_eq!(view.show(0).unwrap_err().kind(), io::ErrorKind::WouldBlock);
    catalog.flush_working()?;
    let mut updated = catalog.all_games_view(SYSTEMS, SCREEN)?;
    assert!(updated.show(last)?.last().unwrap().favorite);
    let new_file = root.join("gba/Shelf/!First.gba");
    fs::write(&new_file, [])?;
    let changed = measure("Add one ROM: reconcile GBA", || {
        catalog.index_game_system("gba", SYSTEMS)
    })?;
    assert_eq!(changed, 1);
    let mut next = catalog.all_games_view(SYSTEMS, SCREEN)?;
    assert_eq!(next.len(), 2 * count + 1);
    assert_eq!(next.show(0)?[0].title, "!First");
    assert_eq!(
        next.position(&card.system, &card.path)?,
        Some(next.len() - 1)
    );
    assert_eq!(
        measure("Unchanged GBA reconciliation", || catalog
            .index_game_system("gba", SYSTEMS))?,
        0
    );
    assert_eq!(next.show(0)?[0].title, "!First");
    catalog.flush_working()
}

#[cfg(all(test, unix))]
mod tests {
    #[test]
    fn mixed_system_cards_match_xml() -> std::io::Result<()> {
        super::benchmark(67)
    }
}
