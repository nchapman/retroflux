# Battery checkpoints during play

Desktop, handheld (including Miyoo) and Android use the same
[playback worker](../crates/retroflux-frontend/src/playback/worker.rs).
After 10 seconds of uninterrupted play, the next successful nonterminal
step checks SRAM and RTC, even if no new picture was published. Fast-forward
doesn't speed up this monotonic clock. Pause or suspend still checkpoints
immediately after play. Resume starts a new interval; a cancelled launch
without a step writes nothing. This timer doesn't create save states or
change headless, native SDK or Lab runs.

The playback worker copies both regions between steps. One background
thread per active game publishes the copies, holding the same locked files,
RAM layout and conflict baselines until it returns them. While that batch
is in flight, steps only poll for completion: no waits, extra snapshots or
queued writes. The next interval starts when a step observes completion.
If the thread can't start, the worker retains both locks, warns and retries
next interval instead of writing on the frame path.

Pause and suspend wait for any older batch before taking and publishing a
fresh checkpoint. Exit also drains the batch before final capture. These
boundaries can wait for slow storage; a late periodic write cannot overtake
pause, a subsequent menu load or exit. Even on playback errors the worker
joins the writer before returning. An unexpected writer failure ends play
rather than continuing without the save locks.

[Existing storage rules](autosaves.md) apply. A missing image gets its
first checkpoint; unchanged full images aren't rewritten. RAM and RTC
are independent. A filesystem failure produces a status warning and a log
entry, allows the other region to proceed and leaves the failed region
eligible for retry. A core read or restore failure ends play without further
captures. Exit images still require successful teardown, and a failed
battery commit prevents publishing a newer resume state. An interruption
can lose changes since the last successful checkpoint.

## Reference and evidence

The libretro [memory IDs](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/libretro-common/include/libretro.h#L504-L514)
identify the regions, not a persistence schedule. RetroArch 1.22.2
[selects nonempty regions](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/save.c#L220-L253)
and [compares and writes on autosave threads](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/save.c#L93-L145).
It [locks around core execution](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/runloop.c#L7364-L7435)
and [joins each writer on shutdown](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/save.c#L190-L211).
Its [default interval](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/config.def.h#L1315-L1323)
is 10 seconds on selected targets and disabled elsewhere. Retroflux uses
10 seconds everywhere and never shares live core memory with a writer.
This is a source comparison, not a paired device measurement.

In a local release measurement on macOS temporary storage, 50 iterations
of synchronous `SaveFile::autosave` with changed 128 KiB RAM and 16-byte RTC
images took 34.0 ms median and 49.9 ms maximum per pair. The median alone
exceeded two 60 Hz frame periods. This motivated moving publication off the
playback thread; it isn't a measurement of asynchronous frame times.

[Worker tests](../crates/retroflux-frontend/src/playback/worker/saves/tests.rs)
advance a synthetic clock over real temporary files, interrupt play without
exit capture and exercise independent failures and retries. A gated writer
holds both locks across 19 simulated missed deadlines, then releases the
captured bytes before the newer pause checkpoint. The
[playback fixture](../crates/retroflux-frontend/tests/playback.rs) uses the
workspace Pulse libretro core to verify a visible conflict and rejected load.
