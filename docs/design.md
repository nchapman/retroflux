# Retroflux design principles

Retroflux is opinionated by design. Players should be able to start a game
and trust that it looks, sounds and responds as it should without a tuning
guide. These principles apply to the frontend and the emulators we build.
See [compatibility status](compatibility.md) for what we've actually tested.

## Simple for players, composable for developers

**Retroflux is a collection of composable emulation capabilities.** Our
frontend is one opinionated way to put them together. It should use the same
public interfaces as any other application, without privileged access to
component internals.

Developers should be able to use as much or as little of Retroflux as they
need. For example, a native Android app should be able to use our player
with its own library, UI and display surface, without adopting our desktop
window loop. A launcher should be able to use our library without running
an emulator.

Separate what a component can do from when an application chooses to do it
and how the UI presents it. For example:

- **Capability:** Capture, validate and restore a snapshot.
- **Application policy:** Capture a snapshot on quit and offer to resume it
  on the next launch.
- **UI:** Show a preview and bind Resume to X.

Keep dependencies and ownership explicit. A component shouldn't need global
application state, a particular menu or an unrelated platform service to do
its job. Let real applications guide where we draw [component boundaries](architecture.md#workspace-boundaries).

### Compose before extending

Start with a concrete use case. Before adding a public API, ask:

1. Can the application build this from existing pieces?
2. If not, what reusable capability is missing?
3. Which decisions should stay with the application?

The [UI toolkit](ui.md#extending-the-toolkit) is one example. A label or a
whole row can become clickable with `on_click`. The toolkit reports the
application's message without knowing whether it opens a folder, starts a
game or changes a preference. A new screen doesn't require a new widget.

### Trace a capability across the platform

Start with two small examples: how a core author uses the capability and how
an application supplies it without importing our desktop player. Trace them
through native playback, libretro import **and export**, and headless Lab
verification. Identify who negotiates, owns and releases each resource, what
happens on rejection or loss, and how existing cores keep working.

Not every adapter needs every feature. Mark each path supported, planned,
unsupported or inapplicable, with evidence and a reason. Prove the common
contract with the same core in more than one host before stabilizing it.
For example, [hardware video](sdk-video.md) separates producing a game
image from transporting, testing and displaying it.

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

For example, a faster video transport that skips the compositor is an
experiment, not a player option. [Verify the ordinary playback path](hardware-bench.md#presentation-gate)
with effects and menus before counting a speedup.

## Choose the oracle

**Choose the emulator with the best balance of accuracy, performance, and code quality.**

**Good libretro integration is non-negotiable.** Only rank cores that also
support deterministic replay and reproducible builds.

## Match the oracle first

For emulator ports, **the pinned upstream emulator is the sole correctness
reference**. Choose and record one specific configuration up front. It needn't
be the upstream default.

For example, if upstream offers three audio filters, we can select one and
port only that filter. Match its output sample for sample, quirks included.
We don't have to port the other two or expose a filter setting. Exactness
applies to the chosen behavior, not the upstream menu or source layout.

Our [comparison tools](diff.md#establish-port-parity) stop at the first
difference. Change the audio filter on day one and every run can stop at the
first sample, long before a timing bug affects gameplay. Establish a
reproducible, matching baseline before making even seemingly harmless changes
to behavior.

If an external test disagrees, use the oracle's observed result for the port.
Defer hardware accuracy work to a separate future effort. Don't alternate
between expectations or introduce a compatibility toggle. See the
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

For ports, make these choices when selecting the reference configuration.
Once pinned, optimize without changing the agreed output.

## Measure on the machines people use

Treat low-end ARM handhelds as design targets alongside desktops. For each
system, check sustained full-speed play with headroom on representative devices.
Look for uneven frame pacing, input lag, audio gaps and battery drain. Peak
frames per second on a development Mac can't answer those questions.

Use [gameplay recordings](recordings.md) to repeat workloads. Measure release builds
without tracing, and check real playback as well as the core in isolation.
Profile the whole path: converting, copying and scaling a frame for the display
can cost more than producing it. A fix in the frontend can help every core.

Start with portable Rust. If profiling justifies SIMD, prefer portable operations
and verify optimized paths against the same reference behavior. Different CPU
instructions are fine; they shouldn't create different quality modes. Once play
is smooth and efficient on the target hardware, a faster benchmark alone is a
poor reason to complicate the implementation.
