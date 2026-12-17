# Retroflux design principles

Retroflux is opinionated by design. Players should be able to start a game
and trust that it looks, sounds and responds as it should without a tuning
guide. These principles apply to the frontend and the emulators we build.
See [compatibility status](compatibility.md) for what we've actually tested.

## Our emulators and yours

For each system we take on, aim for one Retroflux emulator we can recommend
without asking players to choose between speed and accuracy builds.

Prefer a different emulator? [Bring a trusted libretro core](../README.md#run-a-core).
Running compatible third-party cores is a goal in its own right, not just a way
to test our ports. Those cores define [their own options](cli.md#core-options).
We support those choices without adopting every one as a Retroflux setting.

## Make the engineering decisions

Expose choices where players have different needs, such as control bindings,
volume and display scaling. Pick the resampling algorithm, instruction dispatch
and CPU optimizations ourselves. Before adding a setting, ask:

- Why would two players reasonably want different settings?
- Can we solve the underlying problem for everyone instead?
- Is the benefit worth maintaining and testing the new combinations?

Maintainability means **well-managed complexity**. A sophisticated algorithm
behind a small, testable interface can be easier to maintain than three simple
ones with different behavior. Hiding those three behind an advanced menu or
automatic device profiles still leaves three behaviors to verify.

Experiment freely in development. Ship one implementation per job. When we find
a better one, replace the old one rather than turning it into a legacy mode.
Keep useful reference implementations in tests and diagnostics.

## Match the oracle first

When porting an emulator, **make an exact behavioral port first. Only then
choose where to diverge.** The oracle is a pinned upstream build **in a
specific configuration**. Choose and record that configuration up front.
It needn't be the upstream default.

For example, if upstream offers three audio filters, we can select one and
port only that filter. Match its output sample for sample, quirks included.
We don't have to port the other two or expose a filter setting. Exactness
applies to the chosen behavior, not the upstream menu or source layout.

Our [comparison tools](diff.md#establish-port-parity) stop at the first
difference. Change the audio filter on day one and every run can stop at the
first sample, long before a timing bug affects gameplay. Establish a
reproducible, matching baseline before making even seemingly harmless changes
to behavior.

Matching upstream and matching hardware are two different claims. Run public
hardware test suites against both implementations where available. A shared
failure can point to a way to improve on upstream **after parity**. Where
independent evidence is scarce, the oracle may be our only correctness
reference. Preserve its behavior rather than guessing at a fix.

For an existing port, keep demonstrated hardware improvements and document
the strict mismatch instead of reintroducing an upstream bug. See the
[port workflow and handoff template](port-verification.md).

## Decide what fidelity is worth

Protect game behavior, save integrity and timing that games rely on. Preserve
slowdown the original machine exhibited; don't introduce more because the host
can't keep up. Beyond that, weigh what players can see, hear or feel against
sustained performance, power use and the cost of maintaining the code.

For example, a sound chip can trigger interrupts even when the speakers are
muted. Get that timing right. For waveform reconstruction, compare recordings,
listen for artifacts and measure the cost on a budget handheld. If a more
expensive filter makes no audible improvement in representative tests but
causes audio dropouts, ship the cheaper filter, not a quality selector.

For a port, make these trade-offs from the matching baseline. Introduce
one deliberate difference at a time, record its impact and supporting
evidence, and test the new behavior. Keep checking unaffected behavior
against the oracle.

## Measure on the machines people use

Treat low-end ARM handhelds as design targets alongside desktops. For each
system, check sustained full-speed play with headroom on representative devices.
Look for uneven frame pacing, input lag, audio gaps and battery drain. Peak
frames per second on a development Mac can't answer those questions.

Use [gameplay recordings](movies.md) to repeat workloads. Measure release builds
without tracing, and check real playback as well as the core in isolation.
Profile the whole path: converting, copying and scaling a frame for the display
can cost more than producing it. A fix in the frontend can help every core.

Start with portable Rust. If profiling justifies SIMD, prefer portable operations
and verify optimized paths against the same reference behavior. Different CPU
instructions are fine; they shouldn't create different quality modes. Once play
is smooth and efficient on the target hardware, a faster benchmark alone is a
poor reason to complicate the implementation.
