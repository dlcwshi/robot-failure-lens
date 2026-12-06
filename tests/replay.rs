// SPDX-License-Identifier: MPL-2.0
#[allow(dead_code)]
mod support;

use std::{
    fs,
    process::{Command, Output},
    sync::Arc,
};

use arrow_array::{ArrayRef, Float32Array, Int64Array, ListArray, types::Float32Type};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use support::{Dataset, FRONT, parquet};

fn invoke(dataset: &Dataset, command: &str, episode: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_robot-failure-lens"))
        .env_clear()
        .env("PATH", "/nonexistent")
        .arg(command)
        .arg(&dataset.0)
        .arg(episode)
        .output()
        .unwrap()
}

fn success(dataset: &Dataset, command: &str, episode: &str) -> Value {
    let run = invoke(dataset, command, episode);
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    serde_json::from_slice(&run.stdout).unwrap()
}

#[test]
fn binds_adjacent_runs_to_the_same_mp4_and_only_their_own_action_rows() {
    let data = Dataset::new();
    let first = success(&data, "replay", "0");
    let second = success(&data, "replay", "1");
    assert_eq!(first["location"], success(&data, "locate", "0"));
    assert_eq!(second["location"], success(&data, "locate", "1"));
    assert_eq!(second["schema_version"], 1);
    let video = fs::read(data.0.join(FRONT)).unwrap();
    assert_eq!(first["media"][0], second["media"][0]);
    assert_eq!(
        second["media"][0]["sha256"],
        format!("{:x}", Sha256::digest(&video))
    );
    assert_eq!(second["media"][0]["size_bytes"], video.len());
    assert_ne!(first["media"][1]["file"], second["media"][1]["file"]);
    assert_eq!(first["actions"]["rows"].as_array().unwrap().len(), 2);
    assert_eq!(
        second["actions"]["rows"],
        json!([
            {"file_row":0,"dataset_index":2,"frame_index":0,"timestamp_seconds":0.0,"values":[1.0]}
        ])
    );
}

fn vector(data: &Dataset, values: Vec<Option<f32>>) {
    let integer = |value| Arc::new(Int64Array::from(vec![value])) as ArrayRef;
    parquet(
        &data.prepare("data/chunk-000/file-001.parquet"),
        vec![
            ("index".into(), integer(2)),
            ("episode_index".into(), integer(1)),
            ("frame_index".into(), integer(0)),
            ("timestamp".into(), Arc::new(Float32Array::from(vec![0.0]))),
            (
                "action".into(),
                Arc::new(ListArray::from_iter_primitive::<Float32Type, _, _>([Some(
                    values,
                )])),
            ),
        ],
    );
}

#[test]
fn exports_vector_values_and_refuses_null_or_nonfinite_components() {
    let data = Dataset::new();
    vector(&data, vec![Some(2.5), Some(-3.25)]);
    let report = success(&data, "replay", "1");
    assert_eq!(report["actions"]["dimensions"], 2);
    assert_eq!(report["actions"]["rows"][0]["values"], json!([2.5, -3.25]));
    for (value, expected) in [
        (None, "null action component"),
        (Some(f32::INFINITY), "nonfinite action component"),
    ] {
        vector(&data, vec![Some(2.5), value]);
        let replay = invoke(&data, "replay", "1");
        assert!(!replay.status.success());
        assert!(replay.stdout.is_empty());
        let error = String::from_utf8_lossy(&replay.stderr);
        assert!(
            error.contains(expected)
                && error.contains("file-001.parquet")
                && error.contains("action file row 0"),
            "{error}"
        );
        // RB-002 only checks that the action cell exists.
        assert!(invoke(&data, "locate", "1").status.success());
    }
}
