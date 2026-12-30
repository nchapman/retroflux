//! Attribute each sampled leaf once. A caller may own several devices and a
//! generic argument may name a different one, so neither establishes ownership.
use super::{BTreeMap, Value, json};

pub(in crate::profile::analysis) fn subsystem(symbol: &str) -> &'static str {
    let path = symbol.trim_start_matches('<');
    let Some((root, rest)) = path.split_once("::") else {
        return "Other";
    };
    let module = if root.starts_with("native_retroflux_") || root.starts_with("retroflux_") {
        rest.strip_prefix("gba::")
            .unwrap_or(rest)
            .split_once("::")
            .map(|(name, _)| name)
    } else {
        Some(root)
    };
    match module.unwrap_or_default() {
        "apu" | "audio" | "sound" | "spu" | "ym2612" => "Audio",
        "ppu" | "video" | "gpu" | "mode4" | "mode5" => "Video",
        "cpu" | "arm" | "m68k" | "z80" => "CPU",
        "bus" | "system" | "clock" | "dma" | "hdma" | "memory" | "timers" | "timer" => "System",
        _ => "Other",
    }
}

#[derive(Default)]
struct Group {
    weighted: f64,
    sum: f64,
    routes: Vec<Value>,
}

#[derive(Default)]
pub(super) struct Subsystems(BTreeMap<&'static str, Group>);

impl Subsystems {
    pub(super) fn route(
        &mut self,
        game: &str,
        twice_ns: u128,
        frames: usize,
        total: u64,
        leaves: &BTreeMap<&String, u64>,
    ) {
        let mut groups = BTreeMap::new();
        for (&symbol, &count) in leaves {
            let (samples, top) = groups.entry(subsystem(symbol)).or_insert((0, Vec::new()));
            *samples += count;
            // The input map already gives deterministic symbol order for ties.
            let rank = top.partition_point(|&(_, n)| n >= count);
            if rank < 3 {
                top.insert(rank, (symbol, count));
                top.truncate(3);
            }
        }
        for (name, (samples, top)) in groups {
            let share = samples as f64 / total as f64;
            let group = self.0.entry(name).or_default();
            group.weighted += share * twice_ns as f64;
            group.sum += share;
            let leads: Vec<_> = top
                .into_iter()
                .map(|(symbol, count)| json!({"symbol":symbol,"samples":count}))
                .collect();
            group.routes.push(json!({
                "game":game, "samples":samples, "total_samples":total,
                "estimated_ns_per_frame":share * twice_ns as f64 / 2. / frames as f64,
                "leaves":leads
            }));
        }
    }

    pub(super) fn summary(&self, sampled_twice_ns: u128, sampled_games: usize) -> Vec<Value> {
        let mut groups: Vec<_> = self.0.iter().collect();
        groups.sort_by(|a, b| b.1.weighted.total_cmp(&a.1.weighted));
        groups
            .into_iter()
            .map(|(name, group)| {
                json!({
                    "name":name, "share_pct":100. * group.weighted / sampled_twice_ns as f64,
                    "mean_pct":100. * group.sum / sampled_games as f64, "routes":group.routes
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::subsystem;

    #[test]
    fn match_module_boundaries_not_generic_arguments_or_substrings() {
        for symbol in [
            "<native_retroflux_genesis::sound::blip::Blip>::add",
            "native_retroflux_genesis::ym2612::step",
            "native_retroflux_gba::gba::audio::mix",
            "retroflux_gb::apu::run",
            "native_retroflux_psx::spu::clock",
        ] {
            assert_eq!(subsystem(symbol), "Audio");
        }
        for symbol in [
            "apu_test::run",
            "<alloc::vec::Vec<native_retroflux_snes::apu::Voice>>::drop",
            "native_retroflux_x::audio",
            "[unknown]",
        ] {
            assert_eq!(subsystem(symbol), "Other");
        }
    }
}
