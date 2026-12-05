// SPDX-License-Identifier: MPL-2.0
use std::{fs::File, path::Path};

use anyhow::{Context, Result, bail, ensure};
use arrow_array::{Array, Float32Array, Float64Array, Int32Array, Int64Array, RecordBatch};
use parquet::arrow::{
    ProjectionMask,
    arrow_reader::{ParquetRecordBatchReader, ParquetRecordBatchReaderBuilder},
};

pub fn projected(path: &Path, fields: &[&str]) -> Result<ParquetRecordBatchReader> {
    let builder = ParquetRecordBatchReaderBuilder::try_new(File::open(path)?)?;
    let roots: Vec<_> = fields
        .iter()
        .map(|field| {
            builder
                .schema()
                .index_of(field)
                .map_err(|_| anyhow::anyhow!("missing Parquet field {field}"))
        })
        .collect::<Result<_>>()?;
    let mask = ProjectionMask::roots(builder.parquet_schema(), roots);
    Ok(builder.with_projection(mask).build()?)
}

pub fn value<'a>(batch: &'a RecordBatch, field: &str, row: usize) -> Result<&'a dyn Array> {
    let column = batch
        .column_by_name(field)
        .with_context(|| format!("missing field {field}"))?;
    ensure!(!column.is_null(row), "null field {field}");
    Ok(column.as_ref())
}

pub fn integer(batch: &RecordBatch, field: &str, row: usize) -> Result<u64> {
    let column = value(batch, field, row)?.as_any();
    let number = if let Some(column) = column.downcast_ref::<Int64Array>() {
        column.value(row)
    } else if let Some(column) = column.downcast_ref::<Int32Array>() {
        i64::from(column.value(row))
    } else {
        bail!("{field} must be a signed integer");
    };
    u64::try_from(number).with_context(|| format!("{field} is negative"))
}

pub fn seconds(batch: &RecordBatch, field: &str, row: usize) -> Result<(f64, f64)> {
    let column = value(batch, field, row)?.as_any();
    let result = if let Some(column) = column.downcast_ref::<Float64Array>() {
        (column.value(row), f64::EPSILON)
    } else if let Some(column) = column.downcast_ref::<Float32Array>() {
        (f64::from(column.value(row)), f64::from(f32::EPSILON))
    } else {
        bail!("{field} must be float32 or float64");
    };
    ensure!(result.0.is_finite() && result.0 >= 0.0, "invalid {field}");
    Ok(result)
}
