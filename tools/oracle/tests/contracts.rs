//! Authored examples, not raw frontend captures. These run on every host.
use retroflux_oracle::{Frontend::*, Scenario::*, check};

const PULSE: &str = include_str!("../../../tests/compatibility/v1/pulse.frames");
const DIAGNOSTIC: &str = include_str!("../../../tests/compatibility/v1/diagnostic.frames");
const SETTERS: &str = "register callback=input
register callback=sample
register callback=poll
register callback=video
register callback=batch
";
const PROBES: &str = "environment
no_game requested=true accepted=true
environment
no_game requested=true accepted=false
";
const ACTIVE: &str = "environment
no_game requested=true accepted=true
init
load
pixel requested=rgb565 accepted=true
content mode=memory loaded=true
";

#[test]
fn validates_both_sides_despite_different_registration_schedules() {
    let reference = format!(
        "metadata\n{PROBES}{ACTIVE}{SETTERS}register callback=video\n{}unload\ndeinit\n",
        PULSE.replace("run frame=0", &format!("metadata\n{PROBES}run frame=0"))
    );
    let host = format!("{SETTERS}metadata\n{ACTIVE}{PULSE}unload\ndeinit\n");
    let stats = check(PulseMemory, RetroArch, &reference).unwrap();
    assert_eq!(
        (stats.registrations, stats.metadata, stats.probes),
        (6, 2, 4)
    );
    check(PulseMemory, Retroflux, &host).unwrap();
    for (frontend, events) in [(RetroArch, reference), (Retroflux, host)] {
        for (from, to) in [
            ("register callback=input\n", ""),
            (
                "pixel requested=rgb565 accepted=true",
                "pixel requested=rgb565 accepted=false",
            ),
            ("value=0", "value=1"),
            ("consumed=800", "consumed=799"),
            ("poll\ninput", "input"),
            ("run frame=1", "run frame=2"),
            ("unload\ndeinit", "deinit\nunload"),
        ] {
            assert!(
                check(PulseMemory, frontend, &events.replacen(from, to, 1)).is_err(),
                "{from}"
            );
        }
        assert!(check(Pulse, frontend, &events).is_err());
        assert!(check(PulseMemory, frontend, &format!("{events}unexpected\n")).is_err());
    }
}

const STORAGE: &str = "option key=diagnostic_mode accepted=true value=first
update accepted=true changed=false
directory role=system accepted=true value=0
directory role=save accepted=true value=1
";

#[test]
fn rejected_load_requires_deinit_without_playback_or_unload() {
    let trace = format!(
        "metadata
environment
scenario version=1 name=observe-reject
define key=diagnostic_mode choices=first|second accepted=true
no_game requested=true accepted=true
logging accepted=true
{STORAGE}init
{STORAGE}{SETTERS}load
performance level=2 accepted=true
content mode=none loaded=false
deinit
{STORAGE}"
    );
    check(Reject, Retroflux, &trace).unwrap();
    for unexpected in ["unload\ndeinit", "run frame=0\ndeinit", ""] {
        assert!(check(Reject, Retroflux, &trace.replace("deinit", unexpected)).is_err());
    }
    assert_eq!(RetroArch.exit_code(Reject), 0);
    assert_eq!(Retroflux.exit_code(Reject), 1);
}

#[test]
fn reference_memory_requires_nested_probes_and_successful_serialization() {
    let probe = "environment
scenario version=1 name=observe-memory
define key=diagnostic_mode choices=first|second accepted=false
logging accepted=false
option key=diagnostic_mode accepted=false value=none
update accepted=false changed=false
directory role=system accepted=false value=null
directory role=save accepted=false value=null
"
    .repeat(2);
    let frames = DIAGNOSTIC
        .replace("run frame=0", &format!("{probe}run frame=0"))
        .replace(
            "set_av ",
            &format!(
                "{}set_av ",
                probe.replace("environment", "environment nested=true")
            ),
        );
    let trace = format!(
        "metadata
{probe}environment
scenario version=1 name=observe-memory
define key=diagnostic_mode choices=first|second accepted=true
logging accepted=true
{STORAGE}init
{STORAGE}load
performance level=2 accepted=true
pixel requested=rgb565 accepted=true
content mode=memory loaded=true
{SETTERS}{frames}state_size bytes=4
serialize size=4 accepted=true frame=3
unload
deinit
{STORAGE}"
    );
    assert!(check(Memory, RetroArch, &trace).unwrap().serialized);
    for (from, to) in [
        ("nested=true", "nested=false"),
        ("value=first", "value=second"),
        (
            "role=save accepted=true value=1",
            "role=save accepted=true value=0",
        ),
        ("duplicate=true", "duplicate=false"),
        ("state_size bytes=4", "state_size bytes=5"),
        ("serialize size=4 accepted=true frame=3\n", ""),
    ] {
        assert!(
            check(Memory, RetroArch, &trace.replacen(from, to, 1)).is_err(),
            "{from}"
        );
    }
}
