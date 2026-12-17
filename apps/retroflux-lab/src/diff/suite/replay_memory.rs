//! Optional candidate-only observations, independent of the frozen channels.
use clap::ArgMatches;
use retroflux_libretro::MemoryRegion;

use super::super::{AppResult, Channel, Peer, channels, peer::Summary};

fn persistent(channel: Channel) -> bool {
    matches!(
        channel,
        Channel::Memory(MemoryRegion::SaveRam | MemoryRegion::Rtc)
    )
}

pub(super) fn parse(args: &ArgMatches) -> AppResult<Vec<Channel>> {
    let Some(names) = args.get_one::<String>("replay-memory") else {
        return Ok(vec![]);
    };
    let selected = channels(names)
        .map_err(|error| format!("--replay-memory: {error}; choose from system,vram,save,rtc"))?;
    if selected.iter().any(|c| !matches!(c, Channel::Memory(_))) {
        return Err("--replay-memory accepts only system,vram,save,rtc".into());
    }
    if selected.iter().copied().any(persistent)
        && !args.get_flag("full-context")
        && !args.get_flag("host-owned-saves")
    {
        return Err(
            "--replay-memory: save and rtc need --full-context or --host-owned-saves".into(),
        );
    }
    Ok(selected)
}

pub(super) fn selected(memory: &[Channel], full: bool) -> impl Iterator<Item = Channel> {
    memory
        .iter()
        .copied()
        .filter(move |c| full || !persistent(*c))
}

pub(super) fn validate(summary: &Summary, channels: &[Channel], frame: u64) -> AppResult<()> {
    if let Some((index, reason)) = &summary.invalid {
        return Err(format!(
            "candidate {} invalid at frame {frame}: {reason}",
            channels[*index].name()
        )
        .into());
    }
    if summary.unavailable != 0 {
        let index = summary.unavailable.trailing_zeros() as usize;
        return Err(format!(
            "candidate {} unavailable at frame {frame}",
            channels[index].name()
        )
        .into());
    }
    Ok(())
}

pub(super) fn difference(
    peer: &mut Peer,
    channels: &[Channel],
    before: &Summary,
    frame: u64,
) -> AppResult<Option<String>> {
    if !channels.iter().any(|c| matches!(c, Channel::Memory(_))) {
        return Ok(None);
    }
    let after = peer.refresh(frame)?;
    validate(&after, channels, frame)?;
    for (i, channel) in channels.iter().enumerate() {
        if matches!(channel, Channel::Memory(_)) && before.hashes[i] != after.hashes[i] {
            return Ok(Some(format!(
                "immediately after restore: {} differs at frame {frame}",
                channel.name()
            )));
        }
    }
    Ok(None)
}
