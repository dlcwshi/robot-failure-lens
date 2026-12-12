// SPDX-License-Identifier: MPL-2.0
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt, fs,
    path::Path,
};

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde::{
    Deserialize, Deserializer,
    de::{DeserializeOwned, MapAccess, SeqAccess, Visitor},
};
use serde_json::{Map, Number, Value};
use sha2::{Digest, Sha256};

use super::json_shape::{self, JsonShape, ShapeError};
use super::model::*;

#[derive(Default)]
struct Json {
    value: Value,
    duplicates: Vec<String>,
}

// Keep unrelated fields and rows when a duplicate key is encountered. Neither
// of the key's values can be used as an identity or a judgement.
impl<'de> Deserialize<'de> for Json {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        struct JsonVisitor;
        impl<'de> Visitor<'de> for JsonVisitor {
            type Value = Json;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("JSON")
            }
            fn visit_bool<E: serde::de::Error>(self, v: bool) -> Result<Json, E> {
                Ok(simple(v.into()))
            }
            fn visit_i64<E: serde::de::Error>(self, v: i64) -> Result<Json, E> {
                Ok(simple(v.into()))
            }
            fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<Json, E> {
                Ok(simple(v.into()))
            }
            fn visit_f64<E: serde::de::Error>(self, v: f64) -> Result<Json, E> {
                Ok(simple(Value::Number(
                    Number::from_f64(v).ok_or_else(|| E::custom("invalid number"))?,
                )))
            }
            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Json, E> {
                Ok(simple(v.into()))
            }
            fn visit_unit<E: serde::de::Error>(self) -> Result<Json, E> {
                Ok(Json::default())
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Json, A::Error> {
                let mut nodes = Vec::new();
                let mut duplicates = Vec::new();
                while let Some(child) = seq.next_element::<Json>()? {
                    duplicates.extend(
                        child
                            .duplicates
                            .into_iter()
                            .map(|key| format!("/{}{key}", nodes.len())),
                    );
                    nodes.push(child.value);
                }
                Ok(Json {
                    value: Value::Array(nodes),
                    duplicates,
                })
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Json, A::Error> {
                let mut nodes = Map::new();
                let mut duplicates = Vec::new();
                while let Some((key, child)) = map.next_entry::<String, Json>()? {
                    let pointer = format!("/{}", key.replace('~', "~0").replace('/', "~1"));
                    duplicates.extend(
                        child
                            .duplicates
                            .into_iter()
                            .map(|nested| format!("{pointer}{nested}")),
                    );
                    if nodes.contains_key(&key) {
                        duplicates.push(pointer);
                        nodes.insert(key, Value::Null);
                    } else {
                        nodes.insert(key, child.value);
                    }
                }
                Ok(Json {
                    value: Value::Object(nodes),
                    duplicates,
                })
            }
        }
        de.deserialize_any(JsonVisitor)
    }
}

// Service bindings must be unambiguous before staging files for the CLI engine.
pub(crate) fn unique_document(text: &str) -> Option<Value> {
    let doc = serde_json::from_str::<Json>(text).ok()?;
    doc.duplicates.is_empty().then_some(doc.value)
}

fn simple(value: Value) -> Json {
    Json {
        value,
        duplicates: Vec::new(),
    }
}

#[derive(Serialize)]
pub(super) struct FileIdentity {
    size_bytes: usize,
    sha256: String,
}

fn read_json(d: &mut Diagnostics<'_>) -> Option<(Json, FileIdentity)> {
    let (doc, identity) = match fs::read(d.file)
        .map_err(anyhow::Error::from)
        .and_then(|bytes| {
            let doc = serde_json::from_slice::<Json>(&bytes)?;
            let identity = FileIdentity {
                size_bytes: bytes.len(),
                sha256: format!("{:x}", Sha256::digest(&bytes)),
            };
            Ok((doc, identity))
        }) {
        Ok(doc) => doc,
        Err(e) => {
            d.push("input_unreadable", None, e.to_string());
            return None;
        }
    };
    for path in &doc.duplicates {
        d.push(
            "duplicate_json_key",
            Some(path),
            "ambiguous JSON field discarded",
        );
    }
    Some((doc, identity))
}

pub fn auxiliary<T: JsonShape + DeserializeOwned>(d: &mut Diagnostics<'_>) -> Option<T> {
    auxiliary_with_identity(d).map(|(value, _)| value)
}

pub fn auxiliary_with_identity<T: JsonShape + DeserializeOwned>(
    d: &mut Diagnostics<'_>,
) -> Option<(T, FileIdentity)> {
    let (doc, identity) = read_json(d)?;
    if !doc.duplicates.is_empty() {
        return None;
    }
    match json_shape::decode(&doc.value) {
        Ok(value) => Some((value, identity)),
        Err(e) => {
            d.push(
                "invalid_document",
                (!e.path.is_empty()).then_some(e.path.as_str()),
                e.detail,
            );
            None
        }
    }
}

fn parse<T: JsonShape + DeserializeOwned>(value: Option<&Value>) -> Option<T> {
    json_shape::decode(value?).ok()
}

fn checked<T: JsonShape + DeserializeOwned>(
    record: &Value,
    key: &str,
    prefix: &str,
    d: &mut Diagnostics<'_>,
) -> Option<T> {
    match record
        .get(key)
        .ok_or_else(|| ShapeError::expected("required field missing"))
        .and_then(json_shape::decode)
    {
        Ok(value) => Some(value),
        Err(error) => {
            d.push(
                "invalid_field",
                Some(&format!("{prefix}/{key}{}", error.path)),
                error.detail,
            );
            None
        }
    }
}

fn unexpected(record: &Value, allowed: &[&str], prefix: &str, d: &mut Diagnostics<'_>) -> bool {
    let mut invalid = false;
    if let Some(object) = record.as_object() {
        for key in object.keys().filter(|key| !allowed.contains(&key.as_str())) {
            invalid = true;
            d.push(
                "invalid_field",
                Some(&format!("{prefix}/{key}")),
                "unexpected field",
            );
        }
    }
    invalid
}

fn envelope(doc: &Json, kind: &str, records: &str, d: &mut Diagnostics<'_>) -> bool {
    if doc.value.get("kind").and_then(Value::as_str) != Some(kind) {
        d.push(
            "invalid_document",
            Some("/kind"),
            format!("expected {kind}"),
        );
        return false;
    }
    if doc.value.get("schema_version").and_then(Value::as_u64) != Some(1) {
        d.push(
            "unsupported_schema_version",
            Some("/schema_version"),
            format!("expected {kind} version 1"),
        );
        return false;
    }
    if !doc.value.get(records).is_some_and(Value::is_array) {
        d.push("invalid_document", Some(records), "expected an array");
        return false;
    }
    true
}

fn nonempty(s: &str) -> bool {
    !s.trim().is_empty()
}
fn timestamp(s: &str) -> Option<DateTime<Utc>> {
    if !s.ends_with('Z') {
        return None;
    }
    DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|time| time.to_utc())
}

pub struct Manifest {
    pub batch_id: Option<Id>,
    pub runs: Vec<Launch>,
    pub complete: bool,
    pub identity: Option<FileIdentity>,
}

fn manifest_count(value: Option<&Value>, d: &mut Diagnostics<'_>) -> Option<u64> {
    let coverage = value.and_then(Value::as_object);
    if let Some(coverage) = coverage
        && coverage.len() == 3
        && let (Some(status), Some(count), Some(source)) = (
            coverage.get("status").and_then(Value::as_str),
            coverage.get("declared_start_count"),
            coverage.get("source_ref"),
        )
    {
        match status {
            "unknown"
                if count.is_null()
                    && (source.is_null() || source.as_str().is_some_and(nonempty)) =>
            {
                return None;
            }
            "complete" if source.as_str().is_some_and(nonempty) => {
                if let Some(count) = count.as_u64().filter(|&n| n <= MAX_INTEGER) {
                    return Some(count);
                }
            }
            _ => {}
        }
    }
    d.push(
        "invalid_field",
        Some("/coverage"),
        "invalid coverage declaration or missing provenance",
    );
    None
}

impl Manifest {
    pub fn load(path: &Path, issues: &mut Vec<Issue>) -> Self {
        let mut d = Diagnostics {
            file: path,
            batch_id: None,
            run_id: None,
            issues,
        };
        let mut manifest = Self {
            batch_id: None,
            runs: Vec::new(),
            complete: false,
            identity: None,
        };
        let Some((doc, identity)) = read_json(&mut d) else {
            return manifest;
        };
        let valid_type = envelope(&doc, "launch_manifest", "runs", &mut d);
        manifest.batch_id = checked(&doc.value, "batch_id", "", &mut d);
        d.batch_id = manifest.batch_id.as_ref();
        if !valid_type {
            return manifest;
        }
        manifest.identity = Some(identity);
        let extra = unexpected(
            &doc.value,
            &["kind", "schema_version", "batch_id", "coverage", "runs"],
            "",
            &mut d,
        );
        let mut trustworthy = !extra
            && manifest.batch_id.is_some()
            && !doc
                .duplicates
                .iter()
                .any(|field| !field.starts_with("/runs/"));
        let declared = manifest_count(doc.value.get("coverage"), &mut d);
        let mut by_id = BTreeMap::<Id, Vec<(usize, &Value)>>::new();
        for (row, value) in doc.value["runs"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            let key = parse(value.get("run_id"));
            if let Some(id) = key {
                by_id.entry(id).or_default().push((row, value));
            } else {
                d.push(
                    "invalid_field",
                    Some(&format!("/runs/{row}/run_id")),
                    "unidentifiable launch",
                );
                trustworthy = false;
            }
        }
        for (id, records) in by_id {
            let mut per_run = Diagnostics {
                file: path,
                batch_id: manifest.batch_id.as_ref(),
                run_id: Some(&id),
                issues: d.issues,
            };
            let distinct = deduplicate(
                records.iter().copied(),
                "launch_manifest",
                None,
                &mut per_run,
            );
            let input_rows = records.iter().map(|(row, _)| *row).collect();
            let parsed: Vec<_> = distinct
                .into_iter()
                .map(|(row, value)| parse_launch(value, row, &mut per_run))
                .collect();
            let mut launch = resolve_launch(&id, &parsed, input_rows);
            if parsed.len() > 1 {
                per_run.push(
                    "launch_conflict",
                    None,
                    format!("conflicting launch rows {:?}", launch.input_rows),
                );
                if parsed
                    .iter()
                    .filter_map(|row| row.started_at)
                    .collect::<BTreeSet<_>>()
                    .len()
                    > 1
                {
                    trustworthy = false;
                    launch.locate = None;
                    per_run.push(
                        "launch_id_reused",
                        Some("started_at"),
                        "conflicting known start times",
                    );
                }
            }
            manifest.runs.push(launch);
        }
        if let Some(total) = declared {
            if total != manifest.runs.len() as u64 {
                d.push(
                    "coverage_count_mismatch",
                    Some("/coverage/declared_start_count"),
                    format!(
                        "declared {total}, identified {} unique starts",
                        manifest.runs.len()
                    ),
                );
            } else {
                manifest.complete = trustworthy;
            }
        }
        manifest
    }
}

fn deduplicate<'a>(
    records: impl Iterator<Item = (usize, &'a Value)>,
    kind: &'static str,
    revision: Option<u64>,
    d: &mut Diagnostics<'_>,
) -> Vec<(usize, &'a Value)> {
    let mut groups: Vec<((usize, &Value), usize)> = Vec::new();
    for (row, value) in records {
        if let Some((_, count)) = groups
            .iter_mut()
            .find(|((_, existing), _)| *existing == value)
        {
            *count += 1;
        } else {
            groups.push(((row, value), 1));
        }
    }
    groups
        .into_iter()
        .map(|(record, count)| {
            if count > 1 {
                d.duplicate(kind, revision, count - 1);
            }
            record
        })
        .collect()
}

struct LaunchFields {
    started_at: Option<DateTime<Utc>>,
    run_state: RunState,
    conditions: Conditions,
    locate: Option<Binding>,
    upstream_label: Option<Upstream>,
}

fn parse_launch(value: &Value, row: usize, d: &mut Diagnostics<'_>) -> LaunchFields {
    let prefix = format!("/runs/{row}");
    unexpected(
        value,
        &[
            "run_id",
            "started_at",
            "run_state",
            "conditions",
            "locate",
            "upstream_label",
        ],
        &prefix,
        d,
    );
    let started_at = checked::<Option<String>>(value, "started_at", &prefix, d)
        .flatten()
        .and_then(|s| match timestamp(&s) {
            Some(time) => Some(time),
            None => {
                d.push(
                    "invalid_field",
                    Some(&format!("{prefix}/started_at")),
                    "expected RFC3339 UTC time",
                );
                None
            }
        });
    let conditions = match value.get("conditions").filter(|v| v.is_object()) {
        Some(object) => {
            let path = format!("{prefix}/conditions");
            unexpected(
                object,
                &[
                    "task_id",
                    "start_position_id",
                    "controller_version",
                    "setup_id",
                    "camera_setup_id",
                    "calibration_id",
                    "variant",
                    "close_wait_ms",
                ],
                &path,
                d,
            );
            let mut result = Conditions {
                task_id: checked(object, "task_id", &path, d).flatten(),
                start_position_id: checked(object, "start_position_id", &path, d).flatten(),
                controller_version: checked(object, "controller_version", &path, d).flatten(),
                setup_id: checked(object, "setup_id", &path, d).flatten(),
                camera_setup_id: checked(object, "camera_setup_id", &path, d).flatten(),
                calibration_id: checked(object, "calibration_id", &path, d).flatten(),
                variant: checked(object, "variant", &path, d).unwrap_or_default(),
                close_wait_ms: checked(object, "close_wait_ms", &path, d).flatten(),
            };
            if result.close_wait_ms.is_some_and(|n| n > MAX_INTEGER) {
                d.push(
                    "invalid_field",
                    Some(&format!("{path}/close_wait_ms")),
                    "integer exceeds 2^53−1",
                );
                result.close_wait_ms = None;
            }
            result
        }
        None => {
            d.push(
                "invalid_field",
                Some(&format!("{prefix}/conditions")),
                "expected conditions object",
            );
            Conditions::default()
        }
    };
    let mut locate: Option<Binding> = checked(value, "locate", &prefix, d).flatten();
    if locate
        .as_ref()
        .is_some_and(|binding| binding.locate_schema_version != 1)
    {
        d.push(
            "unsupported_schema_version",
            Some(&format!("{prefix}/locate/locate_schema_version")),
            "expected locate version 1",
        );
        locate = None;
    }
    let upstream_label = checked::<Option<Upstream>>(value, "upstream_label", &prefix, d)
        .flatten()
        .filter(|label| {
            if nonempty(&label.source_ref) {
                true
            } else {
                d.push(
                    "invalid_field",
                    Some(&format!("{prefix}/upstream_label/source_ref")),
                    "source is empty",
                );
                false
            }
        });
    LaunchFields {
        started_at,
        conditions,
        locate,
        upstream_label,
        run_state: checked(value, "run_state", &prefix, d).unwrap_or(RunState::Unknown),
    }
}

fn agreed<'a, R: 'a, T: Clone + Eq + 'a>(
    rows: &'a [R],
    field: impl Fn(&'a R) -> &'a T,
) -> Option<T> {
    let first = field(rows.first()?);
    rows.iter()
        .all(|row| field(row) == first)
        .then(|| first.clone())
}

fn resolve_launch(id: &Id, rows: &[LaunchFields], input_rows: Vec<usize>) -> Launch {
    let conditions = Conditions {
        task_id: agreed(rows, |r| &r.conditions.task_id).flatten(),
        start_position_id: agreed(rows, |r| &r.conditions.start_position_id).flatten(),
        controller_version: agreed(rows, |r| &r.conditions.controller_version).flatten(),
        setup_id: agreed(rows, |r| &r.conditions.setup_id).flatten(),
        camera_setup_id: agreed(rows, |r| &r.conditions.camera_setup_id).flatten(),
        calibration_id: agreed(rows, |r| &r.conditions.calibration_id).flatten(),
        variant: agreed(rows, |r| &r.conditions.variant).unwrap_or_default(),
        close_wait_ms: agreed(rows, |r| &r.conditions.close_wait_ms).flatten(),
    };
    Launch {
        run_id: id.clone(),
        started_at: agreed(rows, |r| &r.started_at).flatten(),
        run_state: agreed(rows, |r| &r.run_state).unwrap_or(RunState::Unknown),
        conditions,
        possible_conditions: rows.iter().map(|r| r.conditions.clone()).collect(),
        locate: agreed(rows, |r| &r.locate).flatten(),
        possible_locations: rows.iter().filter_map(|row| row.locate.clone()).collect(),
        upstream_label: agreed(rows, |r| &r.upstream_label).flatten(),
        input_rows,
    }
}

pub enum Annotations {
    Unreadable,
    Parsed(BTreeMap<Id, SelectedAnnotation>),
}

impl Annotations {
    pub fn load(
        path: &Path,
        manifest: &Manifest,
        issues: &mut Vec<Issue>,
    ) -> (Self, Option<FileIdentity>) {
        let mut d = Diagnostics {
            file: path,
            batch_id: manifest.batch_id.as_ref(),
            run_id: None,
            issues,
        };
        let Some((doc, identity)) = read_json(&mut d) else {
            return (Self::Unreadable, None);
        };
        if !envelope(&doc, "annotations", "annotations", &mut d)
            || unexpected(
                &doc.value,
                &["kind", "schema_version", "batch_id", "annotations"],
                "",
                &mut d,
            )
        {
            return (Self::Unreadable, None);
        }
        let batch: Option<Id> = checked(&doc.value, "batch_id", "", &mut d);
        if batch.is_none() || batch != manifest.batch_id {
            d.push(
                "annotation_batch_mismatch",
                Some("/batch_id"),
                "annotation batch does not match the launch manifest",
            );
            return (Self::Unreadable, None);
        }
        let known: BTreeSet<_> = manifest.runs.iter().map(|launch| &launch.run_id).collect();
        let mut rows = BTreeMap::<Id, Vec<(usize, &Value)>>::new();
        for (i, value) in doc.value["annotations"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            let key: Option<Id> = parse(value.get("run_id"));
            match key {
                Some(id) if known.contains(&id) => rows.entry(id).or_default().push((i, value)),
                Some(id) => {
                    let mut run = Diagnostics {
                        run_id: Some(&id),
                        issues: d.issues,
                        ..d
                    };
                    run.push(
                        "annotation_orphan",
                        Some(&format!("/annotations/{i}/run_id")),
                        "no matching launch",
                    );
                }
                None => d.push(
                    "invalid_field",
                    Some(&format!("/annotations/{i}/run_id")),
                    "unidentifiable annotation",
                ),
            }
        }
        let mut selected = BTreeMap::new();
        for (id, records) in rows {
            let mut run = Diagnostics {
                run_id: Some(&id),
                issues: d.issues,
                ..d
            };
            let values = select_annotation(&records, &doc.duplicates, &mut run);
            selected.insert(id, values);
        }
        (Self::Parsed(selected), Some(identity))
    }
}

fn valid_judgement<T: Default + Eq>(value: &Judgement<T>, raw: &Value) -> bool {
    raw.get("note").is_some()
        && value.note.as_deref().is_none_or(nonempty)
        && (value.value == T::default() || !value.evidence.is_empty())
}

fn revision(value: &Value) -> Option<u64> {
    value
        .get("revision")?
        .as_u64()
        .filter(|n| (1..=MAX_INTEGER).contains(n))
}

fn select_annotation(
    records: &[(usize, &Value)],
    duplicate_keys: &[String],
    d: &mut Diagnostics<'_>,
) -> SelectedAnnotation {
    let mut selected = SelectedAnnotation {
        sources: records
            .iter()
            .map(|(row, value)| AnnotationSource {
                row: *row,
                record: (*value).clone(),
            })
            .collect(),
        ..Default::default()
    };
    let mut by_revision = BTreeMap::<u64, Vec<(usize, &Value)>>::new();
    let mut invalid_revision = false;
    for &(row, value) in records {
        if let Some(rev) = revision(value) {
            by_revision.entry(rev).or_default().push((row, value));
        } else {
            d.push(
                "invalid_annotation_revision",
                Some(&format!("/annotations/{row}/revision")),
                "cannot establish the highest revision",
            );
            invalid_revision = true;
        }
    }
    let latest = by_revision.keys().next_back().copied();
    selected.revision = latest;
    let mut candidates = Vec::new();
    for (rev, rows) in by_revision {
        let distinct = deduplicate(rows.iter().copied(), "annotations", Some(rev), d);
        let is_latest = Some(rev) == latest;
        invalid_revision |= is_latest
            && rows.iter().any(|(row, _)| {
                let prefix = format!("/annotations/{row}/");
                duplicate_keys.iter().any(|key| key.starts_with(&prefix))
            });
        for (row, value) in distinct {
            match json_shape::decode::<Annotation>(value) {
                Ok(a)
                    if timestamp(&a.annotated_at).is_some()
                        && valid_judgement(&a.result, &value["result"])
                        && valid_judgement(&a.intervention, &value["intervention"])
                        && valid_judgement(&a.failure_stage, &value["failure_stage"]) =>
                {
                    debug_assert_eq!(Some(&a.run_id), d.run_id);
                    debug_assert_eq!(a.revision, rev);
                    if is_latest {
                        candidates.push(a);
                    }
                }
                failure => {
                    let error = failure.err().unwrap_or_else(|| {
                        ShapeError::expected("missing evidence, valid note or valid UTC time")
                    });
                    d.push(
                        "invalid_annotation",
                        Some(&format!("/annotations/{row}{}", error.path)),
                        error.detail,
                    );
                    invalid_revision |= is_latest;
                }
            }
        }
    }
    if invalid_revision {
        return selected;
    }
    if candidates.len() > 1 {
        d.push(
            "annotation_conflict",
            None,
            "conflicting highest-revision snapshots",
        );
    }
    selected.result = agreed(&candidates, |a| &a.result);
    selected.intervention = agreed(&candidates, |a| &a.intervention);
    selected.failure_stage = agreed(&candidates, |a| &a.failure_stage);
    selected
}
