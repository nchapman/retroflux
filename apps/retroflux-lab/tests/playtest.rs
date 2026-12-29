#![cfg(unix)]

#[path = "../../../tests/support/mod.rs"]
mod support;

use std::fs;
use std::io::{BufRead, BufReader, Cursor, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;

use base64::prelude::{BASE64_STANDARD, Engine};
use retroflux_recording::Replay;
use serde_json::Value;

fn pulse() -> &'static Path {
    static CORE: OnceLock<PathBuf> = OnceLock::new();
    CORE.get_or_init(|| support::build_core("retroflux-pulse-libretro"))
}

fn play(dir: &Path, core: &Path) -> Command {
    let mut cmd = base_play(dir, core);
    cmd.args(["--choice", "idle"]);
    cmd
}

fn base_play(dir: &Path, core: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_retroflux-lab"));
    cmd.env_remove("RETROFLUX_DECISION_URL")
        .env_remove("DECISION_URL")
        .current_dir(dir)
        .args(["playtest", "--core"])
        .arg(core)
        .args(["--record-input", "route.rfr"]);
    cmd
}

fn masks(dir: &Path) -> Vec<u16> {
    let mut recording = Replay::open(&dir.join("route.rfr")).unwrap();
    (0..recording.frames())
        .map(|_| {
            let bytes = recording.read_frame().unwrap();
            assert!(bytes[2..].iter().all(|&b| b == 0));
            u16::from_le_bytes([bytes[0], bytes[1]])
        })
        .collect()
}

// Exercise the protocol with the synthetic Pulse core only, not game content.
fn pad_reply(choices: &str) -> String {
    let answers = ["direction", "a", "b", "start", "select", "timeline"]
        .into_iter()
        .zip(choices.bytes().map(char::from))
        .rev()
        .map(|(id, key)| serde_json::json!({"id": id, "type": "choice", "choice": key}))
        .collect::<Vec<_>>();
    serde_json::json!({"decisions": answers}).to_string()
}

#[test]
fn direct_control_taps_a_held_button_without_releasing_other_controls() {
    let dir = support::TestDir::new("direct");
    let mut cmd = base_play(&dir.0, pulse());
    cmd.args(["--experiment", "direct", "--decisions", "2", "--hold", "6"]);
    let result = model(cmd, &[&pad_reply("ICCAA"), &pad_reply("IBCAA")], |body| {
        assert_eq!(body["decisions"].as_array().unwrap().len(), 5);
        assert_eq!(
            body["decisions"][0]["options"][8]["description"],
            "down+right"
        );
    });
    assert!(result.status.success(), "{result:?}");
    // Down, Right and B throughout. Release A for one step before the tap.
    assert_eq!(
        masks(&dir.0),
        [
            0x1a1, 0x1a1, 0x1a1, 0x1a1, 0x1a1, 0x1a1, 0xa1, 0x1a1, 0x1a1, 0x1a1, 0x1a1, 0xa1
        ]
    );
}

#[test]
fn undo_replays_the_retained_prefix_and_only_memory_reports_discarded_moves() {
    for mode in ["rewind", "memory"] {
        let dir = support::TestDir::new(mode);
        let mut cmd = base_play(&dir.0, pulse());
        cmd.args(["--experiment", mode, "--decisions", "5", "--hold", "3"]);
        cmd.args(["--capture-decisions", "direct.rfdecisions"]);
        let mut turns = Vec::new();
        let result = model(
            cmd,
            &[
                &pad_reply("DAAAA"),
                &pad_reply("EAAAAA"),
                &pad_reply("AACAAA"),
                &pad_reply("AAAAAC"),
                &pad_reply("ABAAA"),
            ],
            |body| turns.push(body),
        );
        assert!(result.status.success(), "{result:?}");
        assert_eq!(masks(&dir.0), [64, 64, 64, 256, 256, 0]);
        assert_eq!(
            turns[3]["decisions"][5]["options"]
                .as_array()
                .unwrap()
                .len(),
            4
        );
        let after = turns[4]["state"].as_str().unwrap();
        assert!(after.contains("left"));
        assert_eq!(after.contains("right, then hold b"), mode == "memory");
        assert_eq!(turns[4]["decisions"].as_array().unwrap().len(), 5);
        let log = events(&dir.0.join("direct.rfdecisions"));
        let undo = log.iter().find(|e| e["kind"] == "rewind").unwrap();
        assert_eq!(undo["discarded"].as_array().unwrap().len(), 2);
        assert_eq!(undo["destination"], log.last().unwrap()["route"][0]);
        assert_eq!(log.last().unwrap()["route"].as_array().unwrap().len(), 2);
    }
}

#[test]
fn undo_stops_at_the_prefix_and_restores_its_held_buttons() {
    let dir = support::TestDir::new("pad-prefix");
    let mut setup = base_play(&dir.0, pulse());
    setup.args(["--experiment", "direct", "--decisions", "1"]);
    let out = model(setup, &[&pad_reply("ACAAA")], |_| {});
    assert!(out.status.success(), "{out:?}");
    fs::rename(dir.0.join("route.rfr"), dir.0.join("prefix.rfr")).unwrap();

    let mut cmd = base_play(&dir.0, pulse());
    cmd.args([
        "--experiment",
        "rewind",
        "--prefix-input",
        "prefix.rfr",
        "--decisions",
        "3",
    ]);
    let mut turns = Vec::new();
    let out = model(
        cmd,
        &[
            &pad_reply("AAAAA"),
            &pad_reply("AAAAAB"),
            &pad_reply("ABAAA"),
        ],
        |body| turns.push(body),
    );
    assert!(out.status.success(), "{out:?}");
    assert_eq!(turns[0], turns[2]);
    assert!(turns[0]["state"].as_str().unwrap().contains("held: [A]"));
    assert_eq!(
        turns[1]["decisions"][5]["options"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(masks(&dir.0), [256, 256, 256, 0, 256, 0]);
}

#[test]
fn direct_shutdown_publishes_only_executed_frames() {
    let dir = support::TestDir::new("direct-shutdown");
    let core = support::build_core("retroflux-test-core");
    let mut cmd = base_play(&dir.0, &core);
    cmd.env("RETROFLUX_SCENARIO", "observe").args([
        "--experiment",
        "rewind",
        "--decisions",
        "3",
        "--hold",
        "5",
    ]);
    let out = model(cmd, &[&pad_reply("AAAAA")], |_| {});
    assert!(out.status.success(), "{out:?}");
    assert_eq!(masks(&dir.0), [0, 0, 0]);
}

#[test]
fn experiments_require_an_explicit_model_and_room_for_a_tap() {
    for extra in [
        &[][..],
        &[
            "--player",
            "model",
            "--goal",
            "test",
            "--endpoint",
            "http://localhost",
            "--hold",
            "2",
        ],
    ] {
        let dir = support::TestDir::new("pad-guard");
        let out = base_play(&dir.0, Path::new("not-a-core"))
            .args(["--experiment", "direct", "--decisions", "2"])
            .args(extra)
            .output()
            .unwrap();
        assert!(!out.status.success());
        assert!(String::from_utf8_lossy(&out.stderr).contains("--experiment requires"));
        assert!(!dir.0.join("route.rfr").exists());
    }
}

#[test]
fn invalid_controller_reply_cannot_publish_a_partial_route() {
    for reply in [
        pad_reply("AAAA"),
        pad_reply("ZAAAA"),
        pad_reply("AAAAA").replace("select", "start"),
    ] {
        let dir = support::TestDir::new("invalid-pad");
        let mut cmd = base_play(&dir.0, pulse());
        cmd.args(["--experiment", "direct", "--decisions", "2"]);
        let out = model(cmd, &[&pad_reply("AAAAA"), &reply], |_| {});
        assert!(!out.status.success());
        assert!(!dir.0.join("route.rfr").exists());
    }
}

#[test]
fn tap_preview_records_one_pressed_frame_even_after_a_hold() {
    for preview in ["auto", "replay"] {
        let dir = support::TestDir::new("tap");
        let mut cmd = base_play(&dir.0, pulse());
        cmd.args([
            "--choice",
            "right",
            "--choice",
            "right~",
            "--decisions",
            "3",
            "--hold",
            "4",
            "--preview",
            preview,
        ]);
        let out = model(cmd, &[A, B, B], |body| {
            assert!(body["state"].as_str().unwrap().contains("~ means tap"));
        });
        assert!(out.status.success(), "{out:?}");
        assert_eq!(
            masks(&dir.0),
            [128, 128, 128, 128, 0, 128, 0, 0, 0, 128, 0, 0]
        );
    }
}

#[test]
fn fresh_presses_rearm_without_interrupting_other_buttons() {
    for preview in ["auto", "replay"] {
        let dir = support::TestDir::new("press");
        let mut cmd = base_play(&dir.0, pulse());
        cmd.args([
            "--choice",
            "right+b+a",
            "--choice",
            "right+b+a!",
            "--decisions",
            "3",
            "--hold",
            "4",
            "--preview",
            preview,
        ]);
        let mut turn = 0;
        let out = model(cmd, &[A, B, B], |body| {
            assert!(body["state"].as_str().unwrap().contains("fresh press"));
            let options = &body["decisions"][0]["options"];
            assert_eq!(
                options[0]["description"]
                    .as_str()
                    .unwrap()
                    .starts_with("hold "),
                turn == 1
            );
            assert!(
                options[1]["description"]
                    .as_str()
                    .unwrap()
                    .starts_with("right+b+a! →")
            );
            turn += 1;
        });
        assert!(out.status.success(), "{out:?}");
        assert_eq!(
            String::from_utf8_lossy(&out.stderr).contains("Using checkpoint previews"),
            preview == "auto"
        );
        assert_eq!(
            masks(&dir.0),
            [
                0x181, 0x181, 0x181, 0x181, 0x81, 0x181, 0x181, 0x81, 0x181, 0x181, 0x181, 0x81,
            ]
        );
    }
}

#[test]
fn maximum_decision_budget_records_every_turn() {
    let dir = support::TestDir::new("max-decisions");
    let mut cmd = play(&dir.0, pulse());
    cmd.args(["--choice", "b", "--decisions", "256", "--hold", "1"]);
    let mut replies = [A; 256];
    replies[128..].fill(B);
    let out = model(cmd, &replies, |_| {});
    assert!(out.status.success(), "{out:?}");
    assert_eq!(masks(&dir.0), [[0; 128], [1; 128]].concat());
}

#[test]
fn checkpoint_previews_match_power_on_previews() {
    let dir = support::TestDir::new("checkpoint");
    let mut cmd = play(&dir.0, pulse());
    cmd.args(["--choice", "b", "--decisions", "5", "--hold", "3"]);
    let out = cmd.output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let log = String::from_utf8_lossy(&out.stderr);
    assert!(log.contains("Using checkpoint previews"), "{out:?}");
    assert!(!log.contains("using replay previews"), "{out:?}");
    let path = dir.0.join("route.rfr");
    let fast = fs::read(&path).unwrap();
    fs::remove_file(&path).unwrap();
    let out = cmd.args(["--preview", "replay"]).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(fs::read(&path).unwrap(), fast);
    fs::remove_file(&path).unwrap();
    let out = cmd.args(["--preview-jobs", "2"]).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(fs::read(path).unwrap(), fast);
}

#[test]
fn unsupported_checkpoints_fall_back_without_touching_the_live_session() {
    // state-reject declines capture; state-variable declines a restore
    // from the four-byte initial state after advancing to eight bytes.
    for scenario in ["state-reject", "state-variable", "state-single"] {
        let dir = support::TestDir::new(scenario);
        let out = state_probe(&dir.0, scenario).output().unwrap();
        assert!(out.status.success(), "{out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("using replay previews"),
            "{out:?}"
        );
        assert_eq!(masks(&dir.0), [0, 0]);
    }
}

fn state_probe(dir: &Path, scenario: &str) -> Command {
    let core = support::build_core("retroflux-test-core");
    let mut cmd = play(dir, &core);
    cmd.env("RETROFLUX_SCENARIO", scenario).args([
        "--player",
        "first",
        "--choice",
        "a",
        "--hold",
        "1",
        "--decisions",
        "2",
    ]);
    cmd
}

#[test]
fn restored_video_drift_blocks_publication_but_replay_mode_works() {
    let dir = support::TestDir::new("checkpoint-drift");
    let mut cmd = state_probe(&dir.0, "state-video-drift");
    let out = cmd.output().unwrap();
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr)
            .contains("checkpoint preview diverged at frame 1 (resumed branch: video)"),
        "{out:?}"
    );
    assert!(!dir.0.join("route.rfr").exists());

    let out = cmd.args(["--preview", "replay"]).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(masks(&dir.0), [0, 0]);
}

#[test]
fn restored_audio_drift_does_not_replace_uninterrupted_audio() {
    let dir = support::TestDir::new("resampler");
    let out = state_probe(&dir.0, "state-audio-drift").output().unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("Using checkpoint previews"));
    assert_eq!(masks(&dir.0), [0, 0]);
}

#[test]
fn novelty_recording_replays_without_a_player_and_exposes_a_stride_change() {
    let dir = support::TestDir::new("novelty");
    let output = play(&dir.0, pulse())
        .env("RETROFLUX_DECISION_URL", "invalid")
        .args(["--choice", "b", "--decisions", "3"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("Verified 9 frames from power-on"));
    assert_eq!(masks(&dir.0), [0, 0, 0, 1, 1, 1, 1, 1, 1]);
    let mut diff = Command::new(env!("CARGO_BIN_EXE_retroflux-lab"));
    diff.current_dir(&dir.0)
        .args(["diff", "--reference"])
        .arg(pulse())
        .arg("--candidate")
        .arg(pulse())
        .args(["--replay-input", "route.rfr"]);
    let matched = diff.output().unwrap();
    assert!(matched.status.success(), "{matched:?}");
    assert!(String::from_utf8_lossy(&matched.stdout).contains("Matched 9 frames"));
    let changed = diff
        .args(["--candidate-option", "pulse_stride=2"])
        .output()
        .unwrap();
    assert_eq!(changed.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&changed.stdout).contains("First difference at frame 2"));
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
}

fn model(command: Command, replies: &[&str], observe: impl FnMut(Value) + Send) -> Output {
    serve_model(command, "200 OK", replies, observe)
}

fn serve_model(
    mut command: Command,
    status: &str,
    replies: &[&str],
    observe: impl FnMut(Value) + Send,
) -> Output {
    command.args(["--player", "model", "--goal", "Keep the bar red"]);
    with_server(command, status, replies, observe, |cmd, url| {
        cmd.env("RETROFLUX_DECISION_URL", "invalid")
            .arg("--endpoint")
            .arg(url);
    })
}

fn with_server(
    mut command: Command,
    status: &str,
    replies: &[&str],
    mut observe: impl FnMut(Value) + Send,
    configure: impl FnOnce(&mut Command, &str),
) -> Output {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    configure(
        &mut command,
        &format!("http://{address}/upstream/test/v1/decisions"),
    );
    command
        .env("HTTP_PROXY", "http://127.0.0.1:1")
        .env("NO_PROXY", "");
    std::thread::scope(|scope| {
        scope.spawn(|| {
            for reply in replies {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(&stream);
                let mut lines = reader.by_ref().lines().map(Result::unwrap);
                let request_line = lines.next().unwrap();
                let headers = lines
                    .take_while(|line| !line.is_empty())
                    .map(|line| line.to_ascii_lowercase())
                    .collect::<Vec<_>>();
                assert!(
                    headers
                        .iter()
                        .any(|h| h == "content-type: application/json")
                );
                let size = headers
                    .iter()
                    .find_map(|h| h.strip_prefix("content-length: "))
                    .unwrap()
                    .parse()
                    .unwrap();
                let mut body = vec![0; size];
                reader.read_exact(&mut body).unwrap();
                let request: Value = serde_json::from_slice(&body).unwrap();
                if request.get("messages").is_some() {
                    assert_eq!(request_line, "POST /v1/chat/completions HTTP/1.1");
                    assert_eq!(request["model"], "test");
                } else {
                    assert_eq!(request_line, "POST /upstream/test/v1/decisions HTTP/1.1");
                }
                observe(request);
                write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n\
                    Content-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                    reply.len()
                )
                .unwrap();
            }
        });
        let out = command.output().unwrap();
        // Wake the listener if the command failed before the expected request.
        let _ = TcpStream::connect(address);
        out
    })
}

const A: &str = r#"{"decisions":[{"id":"move","type":"choice","choice":"A"}]}"#;
const B: &str = r#"{"decisions":[{"id":"move","type":"choice","choice":"B","probabilities":{"B":0.9,"A":0.1}}]}"#;

fn first_row(image: &Value) -> Vec<u8> {
    let (rgb, stride) = decode_rgb(image);
    rgb[..stride].to_vec()
}

fn decode_rgb(image: &Value) -> (Vec<u8>, usize) {
    let url = image
        .as_str()
        .unwrap()
        .strip_prefix("data:image/png;base64,")
        .unwrap();
    let bytes = BASE64_STANDARD.decode(url).unwrap();
    let mut reader = png::Decoder::new(Cursor::new(bytes)).read_info().unwrap();
    let mut rgb = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut rgb).unwrap();
    assert_eq!(info.color_type, png::ColorType::Rgb);
    (rgb, info.line_size)
}

#[test]
fn decisions_see_simulated_outcomes_but_only_chosen_chords_reach_the_next_turn() {
    let dir = support::TestDir::new("decide");
    let mut cmd = play(&dir.0, pulse());
    cmd.args([
        "--choice",
        "right+b",
        "--decisions",
        "2",
        "--hold",
        "2",
        "--set-option",
        "pulse_stride=2",
    ]);
    let mut requests = Vec::new();
    let out = model(cmd, &[B, A], |request| {
        assert!(!dir.0.join("route.rfr").exists());
        requests.push(request);
    });
    assert!(out.status.success(), "{out:?}");
    for request in &requests {
        assert!(request.get("model").is_none());
        assert_eq!(request["order_passes"], 2);
    }
    let first = &requests[0];
    assert_eq!(first["decisions"][0]["instructions"], "Keep the bar red");
    assert_eq!(first["state"], "Now: no image. Choices preview 2 frames.");
    assert_eq!(first["decisions"].as_array().unwrap().len(), 1);
    let question = &first["decisions"][0];
    assert_eq!(question["id"], "move");
    assert_eq!(question["type"], "choice");
    assert_eq!(question["options"][0]["key"], "A");
    assert_eq!(question["options"][1]["key"], "B");
    assert!(
        question["options"][1]["description"]
            .as_str()
            .unwrap()
            .contains("right+b")
    );
    let images = first["images"].as_array().unwrap();
    assert_eq!(images.len(), 2);
    let idle = first_row(&images[0]);
    let chord = first_row(&images[1]);
    let column = idle.len() / 16;
    assert_eq!(&idle[2 * column..][..3], [0, 255, 0]);
    assert_eq!(&chord[14 * column..][..3], [255, 0, 0]);
    let next = &requests[1];
    assert_eq!(next["images"].as_array().unwrap().len(), 3);
    assert_eq!(next["images"][0], images[1]);
    assert!(next["state"].as_str().unwrap().contains("right+b"));
    assert_eq!(
        next["decisions"][0]["options"][1]["description"],
        "hold right+b → image 3"
    );
    assert_eq!(masks(&dir.0), [0x81, 0x81, 0, 0]);
}

fn review(frame: usize, advice: &str) -> String {
    let message = serde_json::json!({
        "observation": "Bar color checked", "achieved_frame": frame, "instructions": advice
    });
    serde_json::json!({"choices":[{
        "finish_reason":"stop", "message":{"content":message.to_string()}
    }]})
    .to_string()
}

fn coach(after: usize, rewind: &str, achieved: usize) -> String {
    coach_with_progress(after, rewind, achieved, "")
}

fn coach_with_progress(after: usize, rewind: &str, achieved: usize, progress: &str) -> String {
    let message = serde_json::json!({
        "assessment": "Observed the bar", "evidence_frame":achieved, "instructions":"Change color",
        "lookahead":"When the bar turns red, keep it red. Otherwise switch sides.",
        "progress":progress, "review_after":after, "branch":rewind,
        "inspect":[{"x":0,"y":0},{"x":100,"y":100}],
    });
    serde_json::json!({"choices":[{"finish_reason":"stop", "message":{"content":message.to_string()}}]}).to_string()
}

#[test]
fn recovery_diagnoses_before_showing_paired_retry_choices() {
    let dir = support::TestDir::new("planner-recovery");
    let mut cmd = play(&dir.0, pulse());
    cmd.args([
        "--choice",
        "b",
        "--choice",
        "right",
        "--hold",
        "30",
        "--planner-every",
        "4",
        "--until-goal",
        "stop",
        "--planner-recovery",
        "--capture-decisions",
        "recovery.rfdecisions",
    ]);
    let mut requests = Vec::new();
    let out = model(
        cmd,
        &[
            &coach(4, "keep", 0),
            A,
            B,
            A,
            B,
            &coach(1, "recover", 0),
            &coach(1, "nearest", 0),
            B,
            &coach(1, "keep", 120),
        ],
        |req| requests.push(req),
    );
    assert!(out.status.success(), "{out:?}");
    let log = String::from_utf8_lossy(&out.stderr);
    assert!(log.contains("discard 1 moves → frame 90"), "{log}");
    let branches = |i: usize| {
        requests[i]["response_format"]["json_schema"]["schema"]["properties"]["branch"]["enum"]
            .clone()
    };
    assert_eq!(branches(0), serde_json::json!(["keep"]));
    assert_eq!(branches(5), serde_json::json!(["keep", "recover"]));
    assert!(
        !requests[5]["messages"][1]["content"]
            .to_string()
            .contains("rewind 0.50s")
    );
    assert_eq!(
        branches(6),
        serde_json::json!(["nearest", "earlier", "earliest"])
    );
    assert!(requests[6].get("max_tokens").is_none());
    let capture = dir.0.join("recovery.rfdecisions");
    let events = events(&capture);
    let recovery = events.iter().find(|e| e["role"] == "recovery").unwrap();
    let mut request = recovery["body"].clone();
    restore_images(&capture, &mut request);
    assert_eq!(request, requests[6]);
    let parts = requests[6]["messages"][1]["content"].as_array().unwrap();
    assert_eq!(parts.iter().filter(|p| p["type"] == "image_url").count(), 6);
    assert!(
        parts[1]["text"]
            .as_str()
            .unwrap()
            .contains("Before frame 90")
    );
    assert!(
        parts[3]["text"]
            .as_str()
            .unwrap()
            .contains("After frame 120")
    );
}

#[test]
fn recovery_cannot_skip_diagnosis_invent_a_target_or_claim_success() {
    for (diagnosis, recovery) in [
        (coach(1, "nearest", 0), None),
        (coach(1, "recover", 60), None),
        (coach(1, "recover", 0), Some(coach(1, "unlisted", 0))),
        (coach(1, "recover", 0), Some(coach(1, "nearest", 30))),
        (coach(1, "recover", 0), Some(coach(1, "keep", 0))),
    ] {
        let dir = support::TestDir::new("planner-invalid-recovery");
        let mut cmd = play(&dir.0, pulse());
        cmd.args([
            "--choice",
            "b",
            "--choice",
            "right",
            "--hold",
            "30",
            "--planner-every",
            "1",
            "--until-goal",
            "stop",
            "--planner-recovery",
        ]);
        let opening = coach(1, "keep", 0);
        let mut replies = vec![opening.as_str(), A, &opening, B, &diagnosis];
        replies.extend(recovery.as_deref());
        let out = model(cmd, &replies, |_| {});
        assert!(!out.status.success());
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("invalid planner"),
            "{out:?}"
        );
    }
}

#[test]
fn coach_can_retry_three_game_seconds_across_reviews_then_stop_on_new_evidence() {
    for mode in ["auto", "replay"] {
        let dir = support::TestDir::new("planner-retry");
        let mut cmd = play(&dir.0, pulse());
        cmd.args([
            "--choice",
            "b",
            "--choice",
            "right",
            "--hold",
            "30",
            "--preview",
            mode,
            "--planner-every",
            "4",
            "--until-goal",
            "stop",
        ]);
        let mut requests = Vec::new();
        let out = model(
            cmd,
            &[
                &coach(1, "keep", 0),
                A,
                &coach_with_progress(3, "keep", 0, "first marker"),
                B,
                B,
                B,
                &coach_with_progress(3, "keep", 0, "both markers"),
                A,
                A,
                A,
                &coach(1, "rewind 3.00s", 0),
                B,
                &coach(1, "keep", 60),
            ],
            |req| requests.push(req),
        );
        assert!(out.status.success(), "{out:?}");
        let log = String::from_utf8_lossy(&out.stderr);
        assert!(log.contains("discard 6 moves → frame 30"), "{log}");
        assert!(log.contains("goal achieved at frame 60"));
        assert!(
            requests[0]["response_format"]["json_schema"]["schema"]["required"]
                .as_array()
                .unwrap()
                .iter()
                .any(|field| field == "progress")
        );
        let opening = requests[0]["messages"][1]["content"].to_string();
        assert!(!opening.contains("Screen samples"));
        let samples = requests[2]["messages"][1]["content"].to_string();
        assert!(samples.contains("Screen samples at frame 30"), "{samples}");
        assert!(samples.contains("(0%,0%)") && samples.contains("(100%,100%)"));
        let labels = requests[10]["messages"][1]["content"].to_string();
        assert!(labels.contains("0.50s") && labels.contains("rewind 3.00s"));
        assert!(labels.contains("both markers"));
        let retry = &requests[11];
        let advice = retry["decisions"][0]["instructions"].as_str().unwrap();
        assert!(advice.contains("first marker"));
        assert!(!advice.contains("both markers"));
        assert!(
            requests[12]["messages"][1]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("first marker")
        );
        assert!(!retry["state"].as_str().unwrap().contains("Played:"));
        assert_eq!(retry["images"][0], requests[1]["images"][0]);
        let options = retry["decisions"][0]["options"].as_array().unwrap();
        assert_eq!(options.len(), 2);
        assert!(
            options[1]["description"]
                .as_str()
                .unwrap()
                .starts_with("right")
        );
        assert!(
            requests[12]["messages"][1]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("Discarded attempt")
        );
        assert_eq!(masks(&dir.0), [vec![0; 30], vec![128; 30]].concat());
    }
}

#[test]
fn rewind_preserves_preview_follow_up_when_choices_shrink() {
    for (preview, follow) in [("auto", "b"), ("replay", "right")] {
        let dir = support::TestDir::new("planner-follow-up");
        let mut cmd = play(&dir.0, pulse());
        cmd.args([
            "--choice",
            "b",
            "--choice",
            "right",
            "--hold",
            "30",
            "--planner-every",
            "1",
            "--planner-rewind",
            "--decisions",
            "2",
            "--preview",
            preview,
            "--preview-after",
            follow,
        ]);
        let mut turns = Vec::new();
        let keep = coach(1, "keep", 0);
        let out = model(
            cmd,
            &[&keep, A, &coach(1, "rewind 0.50s", 0), A, &keep],
            |r| {
                if r.get("decisions").is_some() {
                    turns.push(r);
                }
            },
        );
        assert!(out.status.success(), "{out:?}");
        let future = |turn: usize, option: usize| {
            let description = turns[turn]["decisions"][0]["options"][option]["description"]
                .as_str()
                .unwrap();
            let (_, image) = description
                .split_once(&format!(" then {follow} → image "))
                .expect(description);
            &turns[turn]["images"][image.parse::<usize>().unwrap() - 1]
        };
        // The same b preview moves from second to first when idle is excluded.
        assert_eq!(future(0, 1), future(1, 0));
        assert_eq!(masks(&dir.0), [1; 30]);
    }
}

#[test]
fn repeated_retries_remember_more_than_the_last_failed_move() {
    let dir = support::TestDir::new("planner-repeat");
    let mut cmd = play(&dir.0, pulse());
    cmd.args([
        "--choice",
        "right",
        "--choice",
        "left",
        "--choice",
        "b",
        "--hold",
        "30",
        "--planner-every",
        "1",
        "--planner-rewind",
        "--decisions",
        "3",
    ]);
    let retry = coach(1, "rewind 0.50s", 0);
    let mut requests = Vec::new();
    let out = model(
        cmd,
        &[
            &coach(1, "keep", 0),
            A,
            &retry,
            A,
            &retry,
            A,
            &coach(1, "keep", 0),
        ],
        |r| requests.push(r),
    );
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        requests[5]["decisions"][0]["options"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(masks(&dir.0), vec![64; 30]);
}

#[test]
fn repeated_rewinds_move_the_retry_frontier_to_an_earlier_choice() {
    let dir = support::TestDir::new("planner-escalate");
    let mut cmd = play(&dir.0, pulse());
    cmd.args([
        "--choice",
        "b",
        "--hold",
        "30",
        "--planner-every",
        "1",
        "--planner-rewind",
        "--decisions",
        "6",
    ]);
    let keep = coach(1, "keep", 0);
    let retry = coach(1, "rewind 0.50s", 0);
    let earlier = coach(1, "rewind 1.00s", 0);
    let mut requests = Vec::new();
    let out = model(
        cmd,
        &[
            &keep, A, &keep, A, &retry, B, &retry, A, &retry, B, &earlier, B, &keep,
        ],
        |req| requests.push(req),
    );
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        requests[10]["response_format"]["json_schema"]["schema"]["properties"]["branch"]["enum"],
        serde_json::json!(["keep", "rewind 1.00s"])
    );
    assert_eq!(masks(&dir.0), vec![1; 30]);
}

#[test]
fn continuous_play_can_pass_the_fixed_session_limit() {
    let dir = support::TestDir::new("planner-continuous");
    let mut cmd = play(&dir.0, pulse());
    cmd.args([
        "--choice",
        "b",
        "--hold",
        "1",
        "--planner-every",
        "8",
        "--until-goal",
        "stop",
    ]);
    let keep = coach(8, "keep", 0);
    let finish = coach(8, "keep", 264);
    let mut replies = vec![keep.as_str()];
    for window in 1..=33 {
        replies.extend([B; 8]);
        replies.push(if window == 33 { &finish } else { &keep });
    }
    let out = model(cmd, &replies, |_| {});
    assert!(out.status.success(), "{out:?}");
    assert_eq!(masks(&dir.0), vec![1; 264]);
}

#[test]
fn rewind_skips_choices_with_identical_visible_outcomes() {
    let dir = support::TestDir::new("planner-no-fork");
    let mut cmd = play(&dir.0, pulse());
    cmd.args([
        "--choice",
        "right",
        "--hold",
        "30",
        "--planner-every",
        "1",
        "--planner-rewind",
        "--decisions",
        "2",
    ]);
    let mut requests = Vec::new();
    let out = model(
        cmd,
        &[
            &coach(1, "keep", 0),
            A,
            &coach(1, "keep", 0),
            B,
            &coach(1, "keep", 0),
        ],
        |r| requests.push(r),
    );
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        requests[2]["response_format"]["json_schema"]["schema"]["properties"]["branch"]["enum"],
        serde_json::json!(["keep"])
    );
}

#[test]
fn routine_four_move_guidance_requires_probes_and_a_long_enough_interval() {
    for (probes, interval, routine) in [
        (false, "4", false),
        (true, "3", false),
        (true, "4", true),
        (true, "8", true),
    ] {
        let dir = support::TestDir::new("coach-routine");
        let mut cmd = play(&dir.0, pulse());
        cmd.args([
            "--choice",
            "b",
            "--planner-every",
            interval,
            "--until-goal",
            "stop",
        ]);
        if probes {
            cmd.args(["--probe-control", "idle", "b"]);
        }
        let mut requests = Vec::new();
        let out = model(cmd, &[&coach(1, "keep", 0), B, &coach(1, "keep", 3)], |r| {
            requests.push(r)
        });
        assert!(out.status.success(), "{out:?}");
        for i in [0, 2] {
            let content = requests[i]["messages"][1]["content"].to_string();
            assert_eq!(content.contains("review_after = 4"), routine);
            let intervals = &requests[i]["response_format"]["json_schema"]["schema"]["properties"]
                ["review_after"]["enum"];
            assert_eq!(intervals[0], 1);
            assert_eq!(
                intervals.as_array().unwrap().last().unwrap(),
                interval.parse::<u32>().unwrap()
            );
            if probes {
                assert!(requests[i].get("max_tokens").is_none());
            }
        }
        assert!(
            !requests[1]["decisions"][0]["instructions"]
                .to_string()
                .contains("review_after")
        );
    }
}

#[test]
fn responsive_waiting_prompts_a_new_plan_and_advances_the_coaching_horizon() {
    let dir = support::TestDir::new("coach-horizon");
    let mut cmd = play(&dir.0, pulse());
    cmd.args([
        "--choice",
        "b",
        "--planner-every",
        "8",
        "--until-goal",
        "stop",
        "--probe-control",
        "idle",
        "b",
    ]);
    let mut requests = Vec::new();
    let out = model(
        cmd,
        &[
            &coach(8, "keep", 0),
            A,
            A,
            A,
            &coach(1, "keep", 0),
            B,
            &coach(1, "keep", 12),
        ],
        |r| requests.push(r),
    );
    assert!(out.status.success(), "{out:?}");
    let instructions = |i: usize| {
        requests[i]["decisions"][0]["instructions"]
            .as_str()
            .unwrap()
    };
    assert!(instructions(1).contains("Change color"));
    assert!(instructions(2).contains("Move 2 of 8"));
    assert!(instructions(2).contains("When the bar turns red"));
    assert!(!instructions(2).contains("Change color"));
    let prompt = requests[4]["messages"][1]["content"][0]["text"]
        .as_str()
        .unwrap();
    assert!(prompt.contains("When the bar turns red"));
    assert!(prompt.contains("repeated idle"));
    assert!(instructions(5).contains("Move 1 of 1"));
    assert_eq!(masks(&dir.0), [vec![0; 9], vec![1; 3]].concat());
}

#[test]
fn planner_can_end_an_unproductive_wait_without_picking_the_next_input() {
    let dir = support::TestDir::new("coach-break-wait");
    let mut cmd = play(&dir.0, pulse());
    cmd.args([
        "--choice",
        "b",
        "--choice",
        "right",
        "--planner-every",
        "8",
        "--until-goal",
        "stop",
        "--probe-control",
        "idle",
        "b",
    ]);
    let mut requests = Vec::new();
    let out = model(
        cmd,
        &[
            &coach(8, "keep", 0),
            A,
            A,
            A,
            &coach(2, "break wait", 0),
            A,
            A,
            &coach(1, "keep", 15),
        ],
        |r| {
            if r.get("messages").is_some() {
                let branches =
                    &r["response_format"]["json_schema"]["schema"]["properties"]["branch"]["enum"];
                assert_eq!(
                    branches
                        .as_array()
                        .unwrap()
                        .contains(&serde_json::json!("break wait")),
                    requests.len() == 4
                );
            }
            requests.push(r);
        },
    );
    assert!(out.status.success(), "{out:?}");
    let options = |i: usize| requests[i]["decisions"][0]["options"].as_array().unwrap();
    assert_eq!(options(5).len(), 2);
    assert_eq!(options(6).len(), 3);
    assert_eq!(masks(&dir.0), [vec![0; 9], vec![1; 3], vec![0; 3]].concat());
}

#[test]
fn unresponsive_waits_do_not_interrupt_the_plan() {
    let dir = support::TestDir::new("coach-wait");
    let mut cmd = play(&dir.0, pulse());
    cmd.args([
        "--choice",
        "b",
        "--choice",
        "right",
        "--planner-every",
        "4",
        "--until-goal",
        "stop",
        "--probe-control",
        "idle",
        "right",
    ]);
    let out = model(
        cmd,
        &[&coach(4, "keep", 0), A, A, A, A, &coach(1, "keep", 12)],
        |_| {},
    );
    assert!(out.status.success(), "{out:?}");
    assert_eq!(masks(&dir.0), [0; 12]);
}

#[test]
fn follow_up_probes_report_video_response_without_committing_extra_frames() {
    for mode in ["auto", "replay"] {
        for (probe, response) in [("b", "retains control"), ("right", "no control response")] {
            let dir = support::TestDir::new("control-probes");
            let mut cmd = play(&dir.0, pulse());
            cmd.args([
                "--choice",
                "b",
                "--choice",
                "right",
                "--preview",
                mode,
                "--planner-every",
                "1",
                "--until-goal",
                "stop",
                "--probe-control",
                "idle",
                probe,
                "--capture-decisions",
                "probe.rfdecisions",
            ]);
            let mut requests = Vec::new();
            let out = model(
                cmd,
                &[&coach(1, "keep", 0), B, &coach(1, "keep", 3)],
                |request| requests.push(request),
            );
            assert!(out.status.success(), "{out:?}");
            for option in requests[1]["decisions"][0]["options"].as_array().unwrap() {
                assert!(
                    option["description"].as_str().unwrap().contains(response),
                    "{option}"
                );
            }
            let log = events(&dir.0.join("probe.rfdecisions"));
            let turn = log.iter().find(|e| e["kind"] == "decision").unwrap();
            for option in turn["options"].as_array().unwrap() {
                assert_eq!(option["responsive"], probe == "b");
            }
            assert_eq!(masks(&dir.0), [1; 3]);
        }
    }
}

#[test]
fn continuous_play_rejects_stop_file_aliases_before_play() {
    let dir = support::TestDir::new("planner-stop-alias");
    std::os::unix::fs::symlink(".", dir.0.join("alias")).unwrap();
    for stop in [dir.0.join("route.rfr"), PathBuf::from("alias/route.rfr")] {
        let out = play(&dir.0, pulse())
            .args(["--choice", "b", "--planner-every", "4", "--until-goal"])
            .arg(stop)
            .output()
            .unwrap();
        assert!(!out.status.success());
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("distinct from --record-input"),
            "{out:?}"
        );
        assert!(!dir.0.join("route.rfr").exists());
    }
}

#[test]
fn continuous_play_saves_a_verified_prefix_on_stop() {
    let dir = support::TestDir::new("planner-stop");
    let mut cmd = play(&dir.0, pulse());
    cmd.args([
        "--choice",
        "b",
        "--planner-every",
        "4",
        "--until-goal",
        "stop",
    ]);
    let out = model(cmd, &[&coach(4, "keep", 0), B], |req| {
        if req.get("decisions").is_some() {
            fs::write(dir.0.join("stop"), []).unwrap();
        }
    });
    assert!(out.status.success(), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("Stop requested"));
    assert_eq!(masks(&dir.0), [1; 3]);
}

#[test]
fn rewind_rejects_out_of_history_and_overlong_advice() {
    for reply in [
        coach(0, "keep", 0),
        coach(4, "keep", 0),
        coach(1, "rewind 3.00s", 0),
        coach(1, "keep", 0).replace(
            "When the bar turns red, keep it red. Otherwise switch sides.",
            " ",
        ),
        coach(1, "keep", 0).replace("When the bar turns red", &"x".repeat(2049)),
    ] {
        let dir = support::TestDir::new("invalid-coach");
        let mut cmd = play(&dir.0, pulse());
        cmd.args([
            "--choice",
            "b",
            "--planner-every",
            "3",
            "--planner-rewind",
            "--decisions",
            "1",
        ]);
        let out = model(cmd, &[&reply], |_| {});
        assert!(!out.status.success());
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("invalid planner"),
            "{out:?}"
        );
        assert!(!dir.0.join("route.rfr").exists());
    }
}

#[test]
fn planner_updates_advice_from_played_views_and_stops_on_a_cited_frame() {
    let dir = support::TestDir::new("planner");
    let mut cmd = play(&dir.0, pulse());
    cmd.args([
        "--choice",
        "right+b",
        "--hold",
        "2",
        "--decisions",
        "6",
        "--planner-every",
        "2",
    ]);
    let mut requests = Vec::new();
    let out = model(
        cmd,
        &[
            &review(0, "Find the bar"),
            A,
            A,
            &review(0, "Change its color"),
            B,
            A,
            &review(6, "Done"),
        ],
        |request| requests.push(request),
    );
    assert!(out.status.success(), "{out:?}");
    let prompt = |i: usize| {
        requests[i]["messages"][1]["content"][0]["text"]
            .as_str()
            .unwrap()
    };
    assert!(prompt(0).contains("Keep the bar red"));
    assert!(prompt(3).contains("Find the bar"));
    assert!(prompt(3).contains("Bar color checked"));
    assert!(prompt(6).contains("Keep the bar red"));
    for (i, advice) in [
        (1, "Find the bar"),
        (2, "Find the bar"),
        (4, "Change its color"),
        (5, "Change its color"),
    ] {
        assert_eq!(requests[i]["decisions"][0]["instructions"], advice);
    }
    let images: Vec<_> = requests[3]["messages"][1]["content"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|item| item.get("image_url").map(|image| &image["url"]))
        .collect();
    assert_eq!(images.len(), 2);
    assert_eq!(images[0], &requests[1]["images"][0]);
    assert_ne!(images[0], &requests[1]["images"][1]);
    assert!(String::from_utf8_lossy(&out.stderr).contains("reports goal achieved at frame 6"));
    assert_eq!(masks(&dir.0), [0, 0, 0, 0, 0x81, 0x81, 0, 0]);
}

#[test]
fn player_tip_stays_with_each_move_but_not_planner_reviews() {
    let dir = support::TestDir::new("player-tip");
    let mut cmd = play(&dir.0, pulse());
    cmd.args([
        "--choice",
        "b",
        "--decisions",
        "2",
        "--planner-every",
        "1",
        "--player-tip",
        "  B changes color.  ",
    ]);
    let mut requests = Vec::new();
    let out = model(
        cmd,
        &[
            &review(0, "Find the bar"),
            A,
            &review(0, "Turn it red"),
            B,
            &review(0, "Keep going"),
        ],
        |request| requests.push(request),
    );
    assert!(out.status.success(), "{out:?}");
    for i in [0, 2, 4] {
        assert!(!requests[i].to_string().contains("B changes color."));
    }
    for (i, advice) in [(1, "Find the bar"), (3, "Turn it red")] {
        assert_eq!(
            requests[i]["decisions"][0]["instructions"],
            format!("B changes color.\n{advice}")
        );
    }
}

#[test]
fn player_tip_requires_nonempty_text_and_planned_previews() {
    for (tip, args, error) in [
        ("", vec!["--planner-every", "1"], "nonempty --player-tip"),
        (" \t", vec!["--planner-every", "1"], "nonempty --player-tip"),
        ("Press B", vec![], "--planner-every"),
        ("Press B", vec!["--experiment", "direct"], "--experiment"),
    ] {
        let dir = support::TestDir::new("invalid-player-tip");
        let mut cmd = base_play(&dir.0, Path::new("missing"));
        if !args.contains(&"--experiment") {
            cmd.args(["--choice", "idle", "--choice", "b"]);
        }
        let out = cmd
            .args([
                "--player",
                "model",
                "--goal",
                "red",
                "--endpoint",
                "http://localhost/upstream/test/v1/decisions",
                "--decisions",
                "1",
                "--player-tip",
                tip,
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(!out.status.success());
        assert!(
            String::from_utf8_lossy(&out.stderr).contains(error),
            "{out:?}"
        );
    }
}

#[test]
fn planner_reviews_a_short_final_window_and_rejects_unseen_evidence() {
    for (frame, success) in [(0, true), (1, false)] {
        let dir = support::TestDir::new("final-review");
        let mut cmd = play(&dir.0, pulse());
        cmd.args(["--choice", "b", "--decisions", "1", "--planner-every", "8"]);
        let out = model(
            cmd,
            &[
                &review(0, "Find the bar"),
                A,
                &review(frame, "Keep looking"),
            ],
            |_| {},
        );
        assert_eq!(out.status.success(), success, "{out:?}");
        assert_eq!(dir.0.join("route.rfr").exists(), success);
        let log = String::from_utf8_lossy(&out.stderr);
        assert!(
            log.contains(if success {
                "goal not confirmed by frame 3"
            } else {
                "invalid planner review"
            }),
            "{log}"
        );
    }
}

#[test]
fn planner_rejects_truncation_blank_advice_and_success_before_play() {
    for reply in [
        review(0, "try again").replace("\"stop\"", "\"length\""),
        review(0, "   "),
        review(3, "already won"),
        A.to_owned(),
    ] {
        let dir = support::TestDir::new("bad-review");
        let mut cmd = play(&dir.0, pulse());
        cmd.args(["--choice", "b", "--decisions", "1", "--planner-every", "1"]);
        let out = model(cmd, &[&reply], |_| {});
        assert!(!out.status.success());
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("invalid planner review"),
            "{out:?}"
        );
        assert!(!dir.0.join("route.rfr").exists());
    }
}

#[test]
fn planner_requires_explicit_model_and_llama_swap_route() {
    for (args, error) in [
        (vec![], "requires --player model"),
        (vec!["--player-tip", "Press B"], "requires --player model"),
        (
            vec![
                "--player",
                "model",
                "--goal",
                "red",
                "--endpoint",
                "http://localhost/v1/decisions",
            ],
            "expects http://HOST",
        ),
    ] {
        let dir = support::TestDir::new("planner-opt-in");
        let mut cmd = play(&dir.0, pulse());
        let out = cmd
            .args(["--choice", "b", "--decisions", "1", "--planner-every", "2"])
            .args(args)
            .output()
            .unwrap();
        assert!(!out.status.success());
        assert!(
            String::from_utf8_lossy(&out.stderr).contains(error),
            "{out:?}"
        );
        assert!(!dir.0.join("route.rfr").exists());
    }
}

#[test]
fn filmstrip_pairs_only_the_last_three_played_inputs_with_their_screens() {
    let dir = support::TestDir::new("filmstrip");
    let mut cmd = play(&dir.0, pulse());
    cmd.args(["--choice", "b", "--hold", "2", "--decisions", "6"]);
    let mut turns = Vec::new();
    let out = model(cmd, &[B, A, B, B, A, A], |request| turns.push(request));
    assert!(out.status.success(), "{out:?}");

    // Pulse has no frame at power-on. History must not shift preview labels
    // for missing images or include the unchosen alternative.
    let chosen = |turn: usize, choice: usize| {
        let description = turns[turn]["decisions"][0]["options"][choice]["description"]
            .as_str()
            .unwrap();
        let (_, number) = description.rsplit_once("image ").unwrap();
        &turns[turn]["images"][number.parse::<usize>().unwrap() - 1]
    };
    assert_eq!(turns[2]["images"].as_array().unwrap().len(), 3);
    assert_eq!(turns[2]["images"][0], *chosen(0, 1));
    assert_eq!(turns[2]["images"][1], *chosen(1, 0));

    let last = &turns[5];
    let images = last["images"].as_array().unwrap();
    assert_eq!(images.len(), 4);
    for (i, choice) in [0, 1, 1, 0].into_iter().enumerate() {
        assert!(&images[i] == chosen(i + 1, choice), "wrong image at {i}");
    }
    let state = last["state"].as_str().unwrap();
    assert!(
        state.contains("image 1 --b (2)--> image 2 --b (2)--> image 3 --idle (2)--> image 4"),
        "{state}"
    );
    assert!(state.contains("Now: image 4"));
    for (option, label) in last["decisions"][0]["options"]
        .as_array()
        .unwrap()
        .iter()
        .zip(["idle → image 1", "b → image 3"])
    {
        assert_eq!(option["description"], label);
    }
}

#[test]
fn hypothetical_follow_up_matches_next_preview_but_is_not_recorded() {
    for preview in ["auto", "replay"] {
        let dir = support::TestDir::new("preview-after");
        let mut cmd = play(&dir.0, pulse());
        cmd.args([
            "--choice",
            "b",
            "--hold",
            "2",
            "--decisions",
            "3",
            "--preview",
            preview,
            "--preview-after",
            "b",
        ]);
        let mut turns = Vec::new();
        let out = model(cmd, &[B, A, A], |body| turns.push(body));
        assert!(out.status.success(), "{out:?}");
        assert_eq!(masks(&dir.0), [1, 1, 0, 0, 0, 0]);
        for (i, selected) in [1, 0].into_iter().enumerate() {
            let option = |turn: usize, index: usize| {
                turns[turn]["decisions"][0]["options"][index]["description"]
                    .as_str()
                    .unwrap()
                    .split_once(" then b → image ")
                    .unwrap()
            };
            let future = option(i, selected).1.parse::<usize>().unwrap();
            let actual = option(i + 1, 1)
                .0
                .split_once(" → image ")
                .unwrap()
                .1
                .parse::<usize>()
                .unwrap();
            assert_eq!(
                turns[i]["images"][future - 1],
                turns[i + 1]["images"][actual - 1]
            );
        }
    }
}

#[test]
fn preview_grid_preserves_pixels_and_maps_shared_choices_to_the_same_cell() {
    let run = |grid| {
        let dir = support::TestDir::new("preview-grid");
        let mut cmd = play(&dir.0, pulse());
        cmd.args(["--choice", "b", "--hold", "2", "--decisions", "6"]);
        if grid {
            cmd.arg("--preview-grid");
        }
        let mut turns = Vec::new();
        let out = model(cmd, &[B, A, B, B, A, A], |request| turns.push(request));
        assert!(out.status.success(), "{out:?}");
        turns.pop().unwrap()
    };
    let plain = run(false);
    let grid = run(true);
    let originals = plain["images"].as_array().unwrap();
    assert_eq!(originals.len(), 4);
    assert_eq!(grid["images"].as_array().unwrap().len(), 1);
    let (pixels, stride) = decode_rgb(&grid["images"][0]);
    assert_eq!((stride, pixels.len()), (512 * 3, 512 * 512 * 3));
    for (i, original) in originals.iter().enumerate() {
        let (rgb, row) = decode_rgb(original);
        let x = (i % 2 * 256 + (256 - row / 3) / 2) * 3;
        let y = i / 2 * 256 + (256 - rgb.len() / row) / 2;
        for (j, expected) in rgb.chunks_exact(row).enumerate() {
            let start = (y + j) * stride + x;
            assert_eq!(&pixels[start..start + row], expected);
        }
    }
    assert!(
        grid["state"]
            .as_str()
            .unwrap()
            .contains("Now: image 1 bottom right")
    );
    let options = &grid["decisions"][0]["options"];
    assert_eq!(options[0]["description"], "idle → image 1 top left");
    assert_eq!(options[1]["description"], "b → image 1 bottom left");
}

#[test]
fn checkpoint_worker_reuses_the_boundary_screen_not_the_previous_alternative() {
    let dir = support::TestDir::new("checkpoint-screen");
    let core = support::build_core("retroflux-test-core");
    let mut cmd = play(&dir.0, &core);
    cmd.env("RETROFLUX_SCENARIO", "state-skip-video")
        .env("RETROFLUX_TRACE", "events")
        .args(["--choice", "a", "--hold", "1", "--decisions", "2"]);
    let mut turns = Vec::new();
    let out = model(cmd, &[A, B], |request| turns.push(request));
    assert!(out.status.success(), "{out:?}");

    // At the second boundary idle draws white, then A skips video. Its
    // preview must retain the original black screen despite that white draw.
    let next = &turns[1];
    assert_eq!(&first_row(&next["images"][0])[..3], [0, 0, 0]);
    assert_eq!(&first_row(&next["images"][1])[..3], [255, 255, 255]);
    let options = &next["decisions"][0]["options"];
    assert_eq!(options[0]["description"], "idle → image 2");
    assert_eq!(options[1]["description"], "a → image 1");
    // Live, branch, witness, then final verifier. No per-choice loads.
    let events = fs::read_to_string(dir.0.join("events")).unwrap();
    assert_eq!(events.matches("content mode=none loaded=true").count(), 4);
    assert_eq!(events.matches("serialize size=").count(), 2);
    assert_eq!(events.matches("restore size=").count(), 4);
}

#[test]
fn previews_retain_the_visible_screen_across_steps_without_video() {
    let dir = support::TestDir::new("skip-video");
    let core = support::build_core("retroflux-test-core");
    let mut cmd = play(&dir.0, &core);
    cmd.env("RETROFLUX_SCENARIO", "skip-video").args([
        "--choice",
        "a",
        "--hold",
        "2",
        "--decisions",
        "2",
    ]);
    let mut turns = Vec::new();
    let out = model(cmd, &[B, A], |request| turns.push(request));
    assert!(out.status.success(), "{out:?}");
    // Only step one draws. The chosen red screen stays visible even if the
    // entire second hold skips video, including after releasing the button.
    let first = turns[0]["images"].as_array().unwrap();
    assert_eq!(first.len(), 2);
    assert_eq!(&first_row(&first[0])[..3], [0, 255, 0]);
    assert_eq!(&first_row(&first[1])[..3], [255, 0, 0]);
    let next = &turns[1];
    assert_eq!(next["images"].as_array().unwrap(), &first[1..]);
    let options = &next["decisions"][0]["options"];
    assert_eq!(options[0]["description"], "idle → image 1");
    assert_eq!(options[1]["description"], "hold a → image 1");
    assert_eq!(masks(&dir.0), [0x100, 0x100, 0, 0]);
}

#[test]
fn prefix_starts_decisions_at_the_last_screen_and_stays_in_the_new_recording() {
    let dir = support::TestDir::new("prefix");
    let mut setup = play(&dir.0, pulse());
    setup.args(["--choice", "b", "--decisions", "1", "--hold", "2"]);
    let mut screen = Value::Null;
    let out = model(setup, &[B], |request| screen = request["images"][1].clone());
    assert!(out.status.success(), "{out:?}");
    let prefix = dir.0.join("prefix.rfr");
    fs::rename(dir.0.join("route.rfr"), &prefix).unwrap();
    let original = fs::read(&prefix).unwrap();

    let mut cmd = play(&dir.0, pulse());
    cmd.args([
        "--choice",
        "b",
        "--decisions",
        "1",
        "--prefix-input",
        "prefix.rfr",
    ]);
    let out = model(cmd, &[A], |request| {
        assert_eq!(request["images"][0], screen);
        assert_eq!(
            request["decisions"][0]["options"][1]["description"],
            "hold b → image 3"
        );
    });
    assert!(out.status.success(), "{out:?}");
    assert_eq!(masks(&dir.0), [1, 1, 0, 0, 0]);
    assert_eq!(fs::read(prefix).unwrap(), original);
}

#[test]
fn prefix_for_other_content_is_rejected_without_publishing() {
    let dir = support::TestDir::new("prefix-content");
    let mut cmd = play(&dir.0, pulse());
    cmd.args(["--choice", "b", "--decisions", "1"]);
    assert!(cmd.output().unwrap().status.success());
    fs::rename(dir.0.join("route.rfr"), dir.0.join("prefix.rfr")).unwrap();
    fs::write(dir.0.join("other.pulse"), [3]).unwrap();
    let out = cmd
        .args(["--prefix-input", "prefix.rfr", "other.pulse"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("different content"));
    assert!(!dir.0.join("route.rfr").exists());
}

#[test]
fn mixed_previews_can_hint_at_new_views_without_changing_the_selection() {
    let dir = support::TestDir::new("views");
    let mut cmd = play(&dir.0, pulse());
    cmd.args([
        "--choice",
        "b",
        "--decisions",
        "3",
        "--hold",
        "16",
        "--prefer-new-views",
    ]);
    // Pulse wraps in 16 steps. Select the unchanged screen despite the hint.
    let mut turns = Vec::new();
    let out = model(cmd, &[B, B, A], |request| turns.push(request));
    assert!(out.status.success(), "{out:?}");
    assert!(!turns[0]["state"].as_str().unwrap().contains("Prefer"));
    assert!(
        turns[1]["state"]
            .as_str()
            .unwrap()
            .contains("Prefer new views")
    );
    let options = &turns[1]["decisions"][0]["options"];
    assert_eq!(options[0]["description"], "idle → image 2 (new view)");
    assert_eq!(options[1]["description"], "hold b → image 1 (same view)");
    assert_eq!(masks(&dir.0), [[1; 32].as_slice(), &[0; 16]].concat());
}

#[test]
fn view_hints_distinguish_backtracking_from_standing_still() {
    let dir = support::TestDir::new("recent-view");
    let mut cmd = play(&dir.0, pulse());
    cmd.args([
        "--choice",
        "b",
        "--decisions",
        "3",
        "--hold",
        "2",
        "--prefer-new-views",
    ]);
    let mut turns = Vec::new();
    let out = model(cmd, &[B, A, A], |request| turns.push(request));
    assert!(out.status.success(), "{out:?}");
    let options = &turns[2]["decisions"][0]["options"];
    assert_eq!(options[1]["description"], "b → image 1 (recent view)");
    assert_eq!(options[0]["description"], "idle → image 3 (new view)");
}

#[test]
fn shutdown_mid_hold_keeps_only_executed_steps() {
    let dir = support::TestDir::new("play-shutdown");
    let core = support::build_core("retroflux-test-core");
    let out = play(&dir.0, &core)
        .env("RETROFLUX_SCENARIO", "observe")
        .args([
            "--player",
            "first",
            "--choice",
            "start",
            "--hold",
            "5",
            "--decisions",
            "3",
        ])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("Core requested shutdown"));
    assert_eq!(masks(&dir.0), [0, 0, 0]);

    fs::rename(dir.0.join("route.rfr"), dir.0.join("end.rfr")).unwrap();
    let out = play(&dir.0, &core)
        .env("RETROFLUX_SCENARIO", "observe")
        .args([
            "--choice",
            "a",
            "--decisions",
            "1",
            "--prefix-input",
            "end.rfr",
        ])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("shut down during prefix at frame 3"));
    assert!(!dir.0.join("route.rfr").exists());
}

#[test]
fn terminal_follow_up_is_reported_but_does_not_end_the_first_turn() {
    let core = support::build_core("retroflux-test-core");
    for preview in ["auto", "replay"] {
        let dir = support::TestDir::new("terminal-follow-up");
        let mut cmd = play(&dir.0, &core);
        cmd.env("RETROFLUX_SCENARIO", "observe").args([
            "--choice",
            "start",
            "--hold",
            "2",
            "--decisions",
            "1",
            "--preview",
            preview,
            "--preview-after",
            "idle",
        ]);
        let mut turns = Vec::new();
        let out = model(cmd, &[A], |request| turns.push(request));
        assert!(out.status.success(), "{out:?}");
        assert_eq!(masks(&dir.0), [0, 0]);
        assert_eq!(
            turns[0]["decisions"][0]["options"][0]["description"],
            "idle → image 1 (then idle ends play)"
        );
    }
}

#[test]
fn terminal_preview_reports_executed_steps_instead_of_the_hold_limit() {
    let dir = support::TestDir::new("model-shutdown");
    let core = support::build_core("retroflux-test-core");
    let mut cmd = play(&dir.0, &core);
    cmd.env("RETROFLUX_SCENARIO", "observe").args([
        "--choice",
        "start",
        "--hold",
        "5",
        "--decisions",
        "3",
    ]);
    let out = model(cmd, &[A], |request| {
        let option = &request["decisions"][0]["options"][0];
        assert_eq!(option["key"], "A");
        assert_eq!(
            option["description"],
            "idle → image 1 (ends play after 3 steps)"
        );
    });
    assert!(out.status.success(), "{out:?}");
    assert_eq!(masks(&dir.0), [0, 0, 0]);
}

#[test]
fn changed_content_at_final_replay_blocks_publication() {
    let dir = support::TestDir::new("unstable");
    let content = dir.0.join("start.pulse");
    fs::write(&content, [1]).unwrap();
    let mut cmd = play(&dir.0, pulse());
    cmd.args(["--choice", "b", "--decisions", "1"])
        .arg(&content);
    let out = model(cmd, &[A], |_| fs::write(&content, [2]).unwrap());
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("replay diverged at frame 0"),
        "{out:?}"
    );
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
    assert!(!dir.0.join("route.rfr").exists());
}

#[test]
fn invalid_model_reply_does_not_publish_partial_recordings() {
    let dir = support::TestDir::new("bad-player");
    for reply in [
        r#"{"decisions":[{"id":"move","type":"choice","choice":"C"}]}"#,
        r#"{"decisions":[{"id":"other","type":"choice","choice":"B"}]}"#,
        r#"{"decisions":[{"id":"move","type":"choice","choice":"A"},{"id":"move","type":"choice","choice":"B"}]}"#,
        "false",
        "not json",
    ] {
        let mut cmd = play(&dir.0, pulse());
        cmd.args(["--choice", "b", "--decisions", "2"]);
        let out = model(cmd, &[A, reply], |_| {});
        assert!(!out.status.success());
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 0);
    }
}

#[test]
fn model_does_not_forward_screens_to_redirects_or_accept_oversized_replies() {
    let dir = support::TestDir::new("model-http");
    let target = TcpListener::bind("127.0.0.1:0").unwrap();
    target.set_nonblocking(true).unwrap();
    let redirect = format!(
        "307 Temporary Redirect\r\nLocation: http://{}/",
        target.local_addr().unwrap()
    );
    let oversized = format!("{A}{}", " ".repeat(65536));
    for (status, body) in [(redirect.as_str(), A), ("200 OK", oversized.as_str())] {
        let mut cmd = play(&dir.0, pulse());
        cmd.args(["--choice", "b", "--decisions", "1"]);
        let out = serve_model(cmd, status, &[body], |_| {});
        assert!(!out.status.success());
        assert_eq!(
            target.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 0);
    }
}

#[test]
fn existing_recording_is_never_overwritten() {
    let dir = support::TestDir::new("existing");
    let path = dir.0.join("route.rfr");
    fs::write(&path, "keep").unwrap();
    let out = play(&dir.0, pulse())
        .args(["--choice", "b", "--decisions", "1"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert_eq!(fs::read(path).unwrap(), b"keep");
}

#[test]
fn model_reads_exported_decision_urls_only_after_opt_in() {
    for key in ["RETROFLUX_DECISION_URL", "DECISION_URL"] {
        let dir = support::TestDir::new("model-env");
        let mut cmd = play(&dir.0, pulse());
        cmd.args([
            "--choice",
            "b",
            "--decisions",
            "1",
            "--player",
            "model",
            "--goal",
            "red",
        ]);
        let out = with_server(
            cmd,
            "200 OK",
            &[B],
            |_| {},
            |cmd, url| {
                cmd.env("DECISION_URL", "invalid").env(key, url);
            },
        );
        assert!(out.status.success(), "{out:?}");
        assert_eq!(masks(&dir.0), [1; 3]);
    }
}

#[test]
fn suite_uses_the_selected_dotenv_instead_of_ambient_settings() {
    let dir = support::TestDir::new("suite-env");
    fs::write(
        dir.0.join("plan.json"),
        serde_json::json!({
            "version": 1, "cases": [{"id":"pilot", "goal":"red", "recording":"route.rfr",
            "choices":["idle", "b"], "decisions":1, "hold":3}]
        })
        .to_string(),
    )
    .unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_retroflux-lab"));
    cmd.current_dir(&dir.0)
        .env("RETROFLUX_DECISION_URL", "invalid")
        .args(["suite", "generate", "plan.json", "--reference"])
        .arg(pulse())
        .args(["--player", "model", "--env-file", ".env"]);
    let out = with_server(
        cmd,
        "200 OK",
        &[B],
        |_| {},
        |_, url| {
            fs::write(
                dir.0.join(".env"),
                format!("# trusted\nDECISION_URL=invalid\nRETROFLUX_DECISION_URL='{url}'\n"),
            )
            .unwrap();
        },
    );
    assert!(out.status.success(), "{out:?}");
    assert_eq!(masks(&dir.0), [1; 3]);
}

#[test]
fn dotenv_is_explicit_and_invalid_files_do_not_echo_values_or_fall_back() {
    let dir = support::TestDir::new("env-errors");
    let mut cmd = play(&dir.0, pulse());
    cmd.args([
        "--choice",
        "b",
        "--decisions",
        "1",
        "--player",
        "model",
        "--goal",
        "red",
    ]);
    fs::write(dir.0.join(".env"), "RETROFLUX_DECISION_URL=invalid").unwrap();
    let out = cmd.output().unwrap();
    assert!(String::from_utf8_lossy(&out.stderr).contains("--player model needs"));
    cmd.args(["--env-file", ".env"])
        .env("DECISION_URL", "invalid");
    for (contents, reason) in [
        ("OTHER=private-value", "missing RETROFLUX"),
        (
            "DECISION_URL=private-value\nDECISION_URL=again",
            "duplicate",
        ),
        ("OTHER='private-value", "invalid dotenv"),
        ("RETROFLUX_DECISION_URL=\"${DECISION_URL}\"", "literal"),
    ] {
        fs::write(dir.0.join(".env"), contents).unwrap();
        let out = cmd.output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success() && err.contains(reason) && !err.contains("private-value"),
            "{out:?}"
        );
    }
}

#[test]
fn model_requires_explicit_opt_in_endpoint_and_goal() {
    let dir = support::TestDir::new("opt-in");
    for args in [
        ["--player", "model", "--goal", "red"],
        ["--player", "model", "--endpoint", "http://localhost"],
        ["--goal", "red", "--endpoint", "http://localhost"],
        ["--player", "first", "--prefer-new-views", "game.pulse"],
    ] {
        let out = play(&dir.0, Path::new("missing"))
            .args(["--choice", "b", "--decisions", "1"])
            .args(args)
            .output()
            .unwrap();
        assert!(!out.status.success());
        assert!(
            !String::from_utf8_lossy(&out.stderr).contains("worker"),
            "{out:?}"
        );
    }
}

#[test]
fn reject_invalid_controls_and_budgets_before_loading_the_oracle() {
    let dir = support::TestDir::new("bad-choice");
    for args in [
        ["--choice", "b+B", "--decisions", "1"],
        ["--choice", "bad", "--decisions", "1"],
        ["--choice", "idle", "--decisions", "1"],
        ["--choice", "b", "--decisions", "257"],
        ["--choice", "b", "--decisions", "0"],
    ] {
        let out = play(&dir.0, Path::new("missing"))
            .args(args)
            .output()
            .unwrap();
        assert!(!out.status.success());
        assert!(
            !String::from_utf8_lossy(&out.stderr).contains("worker"),
            "{out:?}"
        );
    }
}

#[test]
fn live_uses_only_played_screens_and_records_selected_gestures() {
    let dir = support::TestDir::new("live");
    let mut cmd = play(&dir.0, pulse());
    cmd.args([
        "--live",
        "--choice",
        "b!",
        "--decisions",
        "3",
        "--set-option",
        "pulse_stride=2",
        "--divergent-input",
        "unstable.rfr",
    ]);
    let mut turns = Vec::new();
    let out = model(cmd, &[B, A, B], |request| turns.push(request));
    assert!(out.status.success(), "{out:?}");
    for (i, turn) in turns.iter().enumerate() {
        assert_eq!(turn["images"].as_array().unwrap().len(), i);
        assert!(!turn["state"].as_str().unwrap().contains("preview"));
        let question = &turn["decisions"][0];
        assert_eq!(question["instructions"], "Keep the bar red");
        assert_eq!(question["options"][0]["description"], "idle");
        assert_eq!(question["options"][1]["description"], "b!");
    }
    assert!(
        turns[2]["state"]
            .as_str()
            .unwrap()
            .contains("no image --b! (3)--> image 1 --idle (3)--> image 2")
    );
    assert_eq!(masks(&dir.0), [1, 1, 0, 0, 0, 0, 1, 1, 0]);
    assert!(!dir.0.join("unstable.rfr").exists());
}

#[test]
fn live_runs_one_session_then_one_fresh_replay_even_on_shutdown() {
    let dir = support::TestDir::new("live-shutdown");
    let core = support::build_core("retroflux-test-core");
    let trace = dir.0.join("trace");
    let mut cmd = play(&dir.0, &core);
    cmd.env("RETROFLUX_SCENARIO", "observe")
        .env("RETROFLUX_TRACE", &trace)
        .args(["--live", "--choice", "b", "--decisions", "3", "--hold", "5"]);
    let out = model(cmd, &[B], |_| {});
    assert!(out.status.success(), "{out:?}");
    assert_eq!(masks(&dir.0), [1, 1, 1]);
    let log = fs::read_to_string(trace).unwrap();
    assert_eq!(
        log.lines().filter(|&line| line == "init").count(),
        2,
        "{log}"
    );
    assert_eq!(
        log.lines()
            .filter(|line| line.starts_with("run frame="))
            .count(),
        6
    );
}

#[test]
fn live_planner_reviews_played_frames_without_promising_lookahead() {
    let dir = support::TestDir::new("live-planner");
    let mut cmd = play(&dir.0, pulse());
    cmd.args([
        "--live",
        "--choice",
        "b",
        "--decisions",
        "3",
        "--planner-every",
        "1",
    ]);
    let out = model(
        cmd,
        &[&review(0, "Find the bar"), B, &review(3, "Done")],
        |request| {
            if let Some(messages) = request.get("messages") {
                assert!(
                    messages[0]["content"]
                        .as_str()
                        .unwrap()
                        .contains("only played screens")
                );
            } else {
                assert_eq!(request["decisions"][0]["instructions"], "Find the bar");
            }
        },
    );
    assert!(out.status.success(), "{out:?}");
    assert_eq!(masks(&dir.0), [1, 1, 1]);
}

#[test]
fn live_replay_mismatch_fails_and_only_retains_explicit_diagnostic_input() {
    for retain in [false, true] {
        let dir = support::TestDir::new("live-mismatch");
        let content = dir.0.join("start.pulse");
        fs::write(&content, [1]).unwrap();
        let mut cmd = play(&dir.0, pulse());
        cmd.args(["--live", "--choice", "b", "--decisions", "1"])
            .arg(&content);
        if retain {
            cmd.args([
                "--divergent-input",
                "unstable.rfr",
                "--capture-decisions",
                "live.rfdecisions",
            ]);
        }
        let out = model(cmd, &[B], |_| fs::write(&content, [2]).unwrap());
        let log = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success());
        assert!(
            log.contains("replay diverged at frame 0 (content"),
            "{out:?}"
        );
        assert!(!log.contains("Verified"));
        assert!(!dir.0.join("route.rfr").exists());
        assert_eq!(
            fs::read_dir(&dir.0).unwrap().count(),
            1 + 2 * usize::from(retain)
        );
        if retain {
            assert!(log.contains("UNVERIFIED"));
            let journal = events(&dir.0.join("live.rfdecisions"));
            assert_eq!(journal.last().unwrap()["status"], "failed");
            assert!(journal.last().unwrap()["recording_blake3"].is_null());
            assert!(
                journal
                    .iter()
                    .any(|e| e["kind"] == "replay" && e["verdict"] == "diverged")
            );
            let diagnostic = journal.iter().find(|e| e["kind"] == "diagnostic").unwrap();
            assert_eq!(
                diagnostic["unverified_blake3"],
                blake3::hash(&fs::read(dir.0.join("unstable.rfr")).unwrap()).to_string()
            );
            let mut input = Replay::open(&dir.0.join("unstable.rfr")).unwrap();
            assert_eq!(input.frames(), 3);
            for _ in 0..3 {
                assert_eq!(input.read_frame().unwrap()[0], 1);
            }
        }
    }
}

#[test]
fn live_rejects_offline_previews_and_aliased_or_existing_outputs() {
    let dir = support::TestDir::new("live-invalid");
    fs::write(dir.0.join("existing.rfr"), b"keep").unwrap();
    for (extra, expected) in [
        (&[][..], "--live requires --player model"),
        (&["--preview", "auto"], "cannot be used"),
        (
            &["--planner-rewind", "--planner-every", "1"],
            "cannot be used",
        ),
        (&["--divergent-input", "./route.rfr"], "distinct"),
        (&["--divergent-input", "existing.rfr"], "already exists"),
    ] {
        let mut cmd = play(&dir.0, pulse());
        cmd.args(["--live", "--choice", "b", "--decisions", "1"])
            .args(extra);
        if !extra.is_empty() {
            cmd.args([
                "--player",
                "model",
                "--goal",
                "test",
                "--endpoint",
                "http://127.0.0.1:1/v1/decisions",
            ]);
        }
        let out = cmd.output().unwrap();
        assert!(!out.status.success());
        assert!(
            String::from_utf8_lossy(&out.stderr).contains(expected),
            "{out:?}"
        );
    }
    assert_eq!(fs::read(dir.0.join("existing.rfr")).unwrap(), b"keep");
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
}

fn events(dir: &Path) -> Vec<Value> {
    let mut files: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|s| s == "json"))
        .collect();
    files.sort();
    files
        .iter()
        .enumerate()
        .map(|(index, path)| {
            let event: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
            assert_eq!(event["id"], index + 1);
            event
        })
        .collect()
}

fn restore_images(dir: &Path, value: &mut Value) {
    match value {
        Value::Object(fields) if fields.contains_key("png") => {
            let bytes = fs::read(dir.join(fields["png"].as_str().unwrap())).unwrap();
            assert_eq!(fields["png"], format!("{}.png", blake3::hash(&bytes)));
            *value = Value::String(format!(
                "data:image/png;base64,{}",
                BASE64_STANDARD.encode(bytes)
            ));
        }
        Value::Object(fields) => fields.values_mut().for_each(|v| restore_images(dir, v)),
        Value::Array(items) => items.iter_mut().for_each(|v| restore_images(dir, v)),
        _ => {}
    }
}

#[test]
fn decision_capture_reconstructs_model_views_and_both_sides_of_a_fork_offline() {
    let dir = support::TestDir::new("capture");
    let capture = dir.0.join("pilot.rfdecisions");
    let run = |root: &Path, enabled: bool| {
        let mut cmd = play(root, pulse());
        cmd.args([
            "--choice",
            "b",
            "--choice",
            "right",
            "--hold",
            "30",
            "--decisions",
            "3",
            "--planner-every",
            "1",
            "--planner-rewind",
            "--preview-grid",
        ]);
        if enabled {
            cmd.arg("--capture-decisions").arg(&capture);
        }
        let keep = coach(1, "keep", 0);
        let mut requests = Vec::new();
        let out = model(
            cmd,
            &[
                &keep,
                A,
                &keep,
                A,
                &coach(1, "rewind 0.50s", 0),
                A,
                &coach(1, "keep", 60),
            ],
            |req| {
                if enabled && requests.len() == 2 {
                    // Snapshot at an interruption boundary, before the next response.
                    let partial = events(&capture);
                    assert_eq!(partial[0]["status"], "incomplete");
                    assert_eq!(partial.last().unwrap()["kind"], "request");
                    assert!(partial.iter().any(|e| e["kind"] == "played"));
                }
                requests.push(req);
            },
        );
        assert!(out.status.success(), "{out:?}");
        requests
    };
    let baseline = support::TestDir::new("uncaptured");
    let expected = run(&baseline.0, false);
    assert_eq!(fs::read_dir(&baseline.0).unwrap().count(), 1);
    assert_eq!(run(&dir.0, true), expected);
    let recording = fs::read(dir.0.join("route.rfr")).unwrap();
    assert_eq!(recording, fs::read(baseline.0.join("route.rfr")).unwrap());

    // From here only the private journal is needed, not Pulse or the service.
    let log = events(&capture);
    let by_kind = |kind: &str| log.iter().filter(|e| e["kind"] == kind).collect::<Vec<_>>();
    let restored = by_kind("request")
        .iter()
        .map(|e| {
            let mut body = e["body"].clone();
            restore_images(&capture, &mut body);
            body
        })
        .collect::<Vec<_>>();
    assert_eq!(restored, expected);
    let plays = by_kind("played");
    let decisions = by_kind("decision");
    let rewind = by_kind("rewind")[0];
    let end = log.last().unwrap();
    assert_eq!(plays.len(), 3);
    assert_eq!(plays[1]["frame"], plays[2]["frame"]);
    assert_eq!(plays[1]["action"], "idle");
    assert_eq!(plays[2]["action"], "b");
    assert_eq!(rewind["destination"], plays[0]["id"]);
    assert_eq!(rewind["discarded"], serde_json::json!([plays[1]["id"]]));
    for i in 1..=2 {
        assert_eq!(decisions[i]["parent"], plays[0]["id"]);
        assert_eq!(plays[i]["decision"], decisions[i]["id"]);
        assert_eq!(decisions[i]["options"][0]["inputs"], plays[i]["inputs"]);
        assert_eq!(decisions[i]["current"], plays[0]["view"]);
        assert!(decisions[i].get("selected").is_none());
    }
    assert_eq!(
        end["route"],
        serde_json::json!([plays[0]["id"], plays[2]["id"]])
    );
    assert_eq!(
        end["recording_blake3"],
        blake3::hash(&recording).to_string()
    );
    assert_eq!(end["stop"], "goal_claim");
    assert_eq!(
        by_kind("accepted_review").last().unwrap()["evidence_frame"],
        60
    );
    assert_eq!(
        by_kind("accepted_review").last().unwrap()["evidence"],
        plays[2]["id"]
    );
    assert_eq!(by_kind("replay")[0]["verdict"], "matched");
    // Repack three original 16x8 views vertically instead of the served grid.
    let mut strip = Vec::new();
    for option in decisions[0]["options"].as_array().unwrap() {
        let bytes = fs::read(capture.join(option["view"].as_str().unwrap())).unwrap();
        let mut reader = png::Decoder::new(Cursor::new(bytes)).read_info().unwrap();
        let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut pixels).unwrap();
        assert_eq!(
            (info.width, info.height, info.color_type),
            (16, 8, png::ColorType::Rgba)
        );
        strip.extend(pixels);
    }
    assert_eq!(strip.len(), 16 * 24 * 4);
    assert_eq!(decode_rgb(&restored[1]["images"][0]).1, 512 * 3);
}

#[test]
fn decision_capture_keeps_rejected_answers_not_transport_or_paths() {
    use std::os::unix::fs::PermissionsExt;
    let dir = support::TestDir::new("capture-rejected");
    let mut cmd = play(&dir.0, pulse());
    cmd.args([
        "--choice",
        "b",
        "--decisions",
        "2",
        "--capture-decisions",
        "private.rfdecisions",
    ]);
    let out = model(
        cmd,
        &[
            r#"{"headers":{"Authorization":"private-key"},"endpoint":"private-url","usage":{"cost":0.2,"private":"private-key"},"decisions":[{"id":"move","type":"choice","choice":"Z","headers":"private-key"}]}"#,
        ],
        |_| {},
    );
    assert!(!out.status.success());
    let path = dir.0.join("private.rfdecisions");
    assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o077, 0);
    let log = events(&path);
    let response = log.iter().find(|e| e["kind"] == "response").unwrap();
    assert_eq!(response["body"]["decisions"][0]["choice"], "Z");
    assert_eq!(response["body"]["usage"]["cost"], 0.2);
    assert_eq!(log.last().unwrap()["status"], "failed");
    let text = serde_json::to_string(&log).unwrap();
    for secret in [
        "private-key",
        "private-url",
        "127.0.0.1",
        "http://",
        dir.0.to_str().unwrap(),
        pulse().to_str().unwrap(),
    ] {
        assert!(!text.contains(secret));
    }
    assert!(!dir.0.join("route.rfr").exists());
}

#[test]
fn decision_capture_offline_keeps_duplicate_views_and_refuses_overwrite() {
    let dir = support::TestDir::new("offline-capture");
    let mut cmd = play(&dir.0, pulse());
    cmd.args([
        "--player",
        "first",
        "--choice",
        "a",
        "--choice",
        "up",
        "--decisions",
        "1",
        "--capture-decisions",
        "test.rfdecisions",
    ]);
    let out = cmd.output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let path = dir.0.join("test.rfdecisions");
    let log = events(&path);
    assert!(!log.iter().any(|e| e["kind"] == "request"));
    let options = &log.iter().find(|e| e["kind"] == "decision").unwrap()["options"];
    assert_eq!(options.as_array().unwrap().len(), 3);
    assert!(options[0]["view"].is_string());
    assert_eq!(options[0]["view"], options[2]["view"]);
    assert_ne!(options[0]["inputs"], options[2]["inputs"]);
    assert_eq!(log.last().unwrap()["stop"], "decision_budget");
    fs::remove_file(dir.0.join("route.rfr")).unwrap();
    assert!(!cmd.output().unwrap().status.success());
    assert_eq!(log, events(&path));
}
