// SPDX-License-Identifier: MPL-2.0
mod support;

use std::{
    fs,
    process::{Command, Output},
};

use serde_json::{Value, json};
use support::{Dataset, FRONT, MovieTiming, SIDE, mp4, mp4_with_timing};

fn locate(dataset: &Dataset, episode: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_robot-failure-lens"))
        .arg("locate")
        .arg(&dataset.0)
        .arg(episode)
        .output()
        .unwrap()
}

fn success(dataset: &Dataset, episode: &str) -> Value {
    let output = locate(dataset, episode);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn failure(dataset: &Dataset, episode: &str, expected: &[&str]) {
    let output = locate(dataset, episode);
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    for fragment in expected {
        assert!(
            stderr.contains(fragment),
            "missing {fragment:?} in {stderr}"
        );
    }
}

#[test]
fn locates_adjacent_episodes_and_camera_specific_files() {
    let dataset = Dataset::new();
    let first = success(&dataset, "0");
    let next = success(&dataset, "1");
    assert_eq!(next["schema_version"], 1);
    assert_eq!(
        next["episode_metadata"]["file"],
        "meta/episodes/chunk-001/file-000.parquet"
    );
    assert_eq!(
        next["actions"]["file_rows"],
        json!({"start":0, "end_exclusive":1})
    );
    assert_eq!(
        next["actions"]["dataset_indices"],
        json!({"start":2, "end_exclusive":3})
    );
    assert_eq!(
        first["cameras"][0]["verified_container_samples"],
        json!({"start":0, "end_exclusive":2})
    );
    assert_eq!(
        next["cameras"][0]["verified_container_samples"],
        json!({"start":2, "end_exclusive":3})
    );
    assert_eq!(
        next["cameras"][0]["nominal_seconds"]["end_exclusive"],
        0.2 + 0.1
    );
    assert_eq!(
        next["cameras"][0]["verified_container_seconds"],
        json!({"start":0.2, "end_exclusive":0.3})
    );
    assert_eq!(next["cameras"][1]["file"], SIDE);
    assert_eq!(
        next["cameras"][1]["verified_container_samples"],
        json!({"start":0, "end_exclusive":1})
    );
}

#[test]
fn rejects_equal_length_overlap_and_off_grid_offsets() {
    let dataset = Dataset::new();
    dataset.episode(1, (0.0, 0.1), None);
    failure(
        &dataset,
        "0",
        &[
            FRONT,
            "overlapping video ranges",
            "episodes 0 and 1",
            "[0, 1)",
        ],
    );
    dataset.episode(1, (0.21, 0.31), None);
    failure(
        &dataset,
        "1",
        &["episode 1", "cam.front/from_timestamp", "frame grid"],
    );
}

#[test]
fn rejects_out_of_bounds_missing_and_damaged_media() {
    let dataset = Dataset::new();
    dataset.episode(1, (0.3, 0.4), None);
    failure(
        &dataset,
        "1",
        &[FRONT, "episode 1", "exceeds MP4 sample count"],
    );
    dataset.episode(1, (0.2, 0.3), None);
    dataset.write(FRONT, &mp4(3, 1));
    failure(&dataset, "1", &[FRONT, "outside mdat"]);
    fs::remove_file(dataset.0.join(SIDE)).unwrap();
    dataset.write(FRONT, &mp4(3, 0));
    failure(&dataset, "1", &[SIDE, "inspect"]);
}

#[test]
fn accepts_rounding_up_without_changing_the_sample_interval() {
    let dataset = Dataset::new();
    // Three samples at 10 fps. 0.3 s is 3.6 movie ticks, rounded up to 4.
    dataset.write(
        FRONT,
        &mp4_with_timing(
            3,
            0,
            MovieTiming {
                timescale: 12,
                movie_ticks: 4,
                track_ticks: 4,
                edit_ticks: Some(4),
            },
        ),
    );
    let result = success(&dataset, "1");
    assert_eq!(
        result["cameras"][0]["verified_container_samples"],
        json!({"start":2, "end_exclusive":3})
    );
    assert_eq!(
        result["cameras"][0]["verified_container_seconds"],
        json!({"start":0.2, "end_exclusive":0.3})
    );
}

#[test]
fn rejects_movie_track_or_edit_end_before_the_sample_end() {
    let dataset = Dataset::new();
    let cases = [
        // Reproduces the audit: all headers end at 0.2 s, exactly the final PTS.
        (5, 1, 1, Some(1), "elst"),
        // Isolate each limiting header with all others rounding up.
        (5, 2, 2, Some(1), "elst"),
        (12, 4, 3, None, "tkhd"),
        (12, 3, 4, None, "mvhd"),
        // 0.25 s keeps the last PTS but clips the last sample interval.
        (12, 4, 4, Some(3), "elst"),
    ];
    for (timescale, movie_ticks, track_ticks, edit_ticks, field) in cases {
        dataset.write(
            FRONT,
            &mp4_with_timing(
                3,
                0,
                MovieTiming {
                    timescale,
                    movie_ticks,
                    track_ticks,
                    edit_ticks,
                },
            ),
        );
        failure(
            &dataset,
            "1",
            &[FRONT, field, "ends before the final video sample ends"],
        );
    }
}

#[test]
fn rejects_rounding_up_by_a_full_sample() {
    let dataset = Dataset::new();
    // At 5 movie ticks/s, rounding to 0.4 s adds exactly one sample period.
    dataset.write(
        FRONT,
        &mp4_with_timing(
            3,
            0,
            MovieTiming {
                timescale: 5,
                movie_ticks: 2,
                track_ticks: 2,
                edit_ticks: Some(2),
            },
        ),
    );
    failure(
        &dataset,
        "1",
        &[
            FRONT,
            "elst",
            "extends beyond a rounding tick or a video sample",
        ],
    );
}

#[test]
fn rejects_missing_metadata_fields_and_episode() {
    let dataset = Dataset::new();
    failure(&dataset, "2", &["episode 2", "total_episodes"]);
    dataset.episode(1, (0.2, 0.3), Some("videos/cam.side/to_timestamp"));
    failure(
        &dataset,
        "1",
        &[
            "chunk-001/file-000.parquet",
            "missing Parquet field videos/cam.side/to_timestamp",
        ],
    );
}

#[test]
fn rejects_wrong_missing_and_misaligned_action_rows() {
    let dataset = Dataset::new();
    dataset.actions([Some(1)], [0.0]);
    failure(
        &dataset,
        "1",
        &["file-001.parquet", "action row 0", "index=1, expected 2"],
    );
    dataset.actions([None], [0.0]);
    failure(&dataset, "1", &["action row 0", "null field index"]);
    dataset.actions([], []);
    failure(&dataset, "1", &["missing rows for episode 1"]);
    dataset.actions([Some(2)], [0.1]);
    failure(
        &dataset,
        "1",
        &["expected episode 1", "timestamp", "expected local frame 0"],
    );
}

#[test]
fn rejects_unsafe_camera_key() {
    let dataset = Dataset::new();
    dataset.info("../outside");
    failure(&dataset, "0", &["unsafe video key"]);
}

#[cfg(unix)]
#[test]
fn rejects_escaping_symlink() {
    let dataset = Dataset::new();
    fs::remove_file(dataset.0.join(FRONT)).unwrap();
    std::os::unix::fs::symlink("/dev/null", dataset.0.join(FRONT)).unwrap();
    failure(&dataset, "1", &[FRONT, "unsafe symlink"]);
}
