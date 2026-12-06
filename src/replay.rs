// SPDX-License-Identifier: MPL-2.0
use std::{fs::File, io, path::Path};

use anyhow::{Context, Result, bail, ensure};
use arrow_array::{
    Array, FixedSizeListArray, Float32Array, Float64Array, Int8Array, Int16Array, Int32Array,
    Int64Array, LargeListArray, ListArray, RecordBatch, UInt8Array, UInt16Array, UInt32Array,
    UInt64Array,
};
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::{
    dataset::{self, Location},
    parquet_io,
};

#[derive(Default, Serialize)]
pub(crate) struct ActionRows {
    dimensions: usize,
    rows: Vec<ActionSample>,
}

#[derive(Serialize)]
struct ActionSample {
    file_row: u64,
    dataset_index: u64,
    frame_index: u64,
    timestamp_seconds: f64,
    values: Vec<f64>,
}

impl ActionRows {
    pub(crate) fn push(
        &mut self,
        batch: &RecordBatch,
        row: usize,
        file_row: u64,
        dataset_index: u64,
        frame_index: u64,
        timestamp_seconds: f64,
    ) -> Result<()> {
        let values = read_action(batch, row)
            .with_context(|| format!("action file row {file_row}, index {dataset_index}"))?;
        if self.rows.is_empty() {
            self.dimensions = values.len();
            ensure!(self.dimensions > 0, "empty action at file row {file_row}");
        }
        ensure!(
            values.len() == self.dimensions,
            "action file row {file_row} has {} values, expected {}",
            values.len(),
            self.dimensions
        );
        self.rows.push(ActionSample {
            file_row,
            dataset_index,
            frame_index,
            timestamp_seconds,
            values,
        });
        Ok(())
    }
}

const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

fn number(array: &dyn Array, row: usize) -> Result<f64> {
    ensure!(!array.is_null(row), "null action component");
    let values = array.as_any();
    macro_rules! native_numbers {
        ($($ty:ty),* $(,)?) => {$(
            if let Some(values) = values.downcast_ref::<$ty>() {
                let value = f64::from(values.value(row));
                ensure!(value.is_finite(), "nonfinite action component");
                return Ok(value);
            }
        )*};
    }
    native_numbers!(
        Float32Array,
        Float64Array,
        Int8Array,
        Int16Array,
        Int32Array,
        UInt8Array,
        UInt16Array,
        UInt32Array
    );
    if let Some(array) = values.downcast_ref::<Int64Array>() {
        let value = array.value(row);
        ensure!(
            value.unsigned_abs() <= MAX_SAFE_INTEGER,
            "integer action component exceeds JSON safe integer"
        );
        return Ok(value as f64);
    }
    if let Some(array) = values.downcast_ref::<UInt64Array>() {
        let value = array.value(row);
        ensure!(
            value <= MAX_SAFE_INTEGER,
            "integer action component exceeds JSON safe integer"
        );
        return Ok(value as f64);
    }
    bail!("unsupported action component type {}", array.data_type())
}

fn read_action(batch: &RecordBatch, row: usize) -> Result<Vec<f64>> {
    let array = parquet_io::value(batch, "action", row)?;
    let list = if let Some(array) = array.as_any().downcast_ref::<ListArray>() {
        array.value(row)
    } else if let Some(array) = array.as_any().downcast_ref::<LargeListArray>() {
        array.value(row)
    } else if let Some(array) = array.as_any().downcast_ref::<FixedSizeListArray>() {
        array.value(row)
    } else {
        return Ok(vec![number(array, row)?]);
    };
    (0..list.len())
        .map(|i| number(list.as_ref(), i).with_context(|| format!("action component {i}")))
        .collect()
}

#[derive(Serialize)]
pub struct Bundle {
    kind: &'static str,
    schema_version: u32,
    location: Location,
    action_time_source: &'static str,
    actions: ActionRows,
    media: Vec<MediaIdentity>,
}

#[derive(Serialize)]
struct MediaIdentity {
    camera_key: String,
    file: String,
    size_bytes: u64,
    sha256: String,
}

pub fn export(root: &Path, episode: u64) -> Result<Bundle> {
    let mut actions = ActionRows::default();
    let location = dataset::locate_with_actions(root, episode, &mut actions)?;
    let mut media = Vec::new();
    for camera in &location.cameras {
        let read = || -> Result<MediaIdentity> {
            let path = dataset::file(&location.dataset, &camera.file)?;
            let mut input = File::open(path)?;
            let expected_size = input.metadata()?.len();
            let mut hash = Sha256::new();
            let size_bytes = io::copy(&mut input, &mut hash)?;
            ensure!(
                size_bytes == expected_size && size_bytes <= MAX_SAFE_INTEGER,
                "video size changed while reading, or exceeds the JSON safe integer limit"
            );
            Ok(MediaIdentity {
                camera_key: camera.key.clone(),
                file: camera.file.clone(),
                size_bytes,
                sha256: format!("{:x}", hash.finalize()),
            })
        };
        media.push(read().with_context(|| format!("camera {} file {}", camera.key, camera.file))?);
    }
    Ok(Bundle {
        kind: "replay_bundle",
        schema_version: 1,
        location,
        action_time_source: "Parquet timestamp (episode-local raw value)",
        actions,
        media,
    })
}
