// SPDX-License-Identifier: MPL-2.0
use std::{collections::BTreeMap, fmt, path::PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Deserializer, Serialize, de::Error};
use serde_json::Value;

use super::json_shape::{self, JsonShape, ShapeError, object_shape};

pub const MAX_INTEGER: u64 = (1 << 53) - 1;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(try_from = "String")]
pub struct Id(String);

impl TryFrom<String> for Id {
    type Error = &'static str;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        let first = value.as_bytes().first();
        if value.len() <= 128
            && first.is_some_and(u8::is_ascii_alphanumeric)
            && value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        {
            Ok(Self(value))
        } else {
            Err("invalid identifier")
        }
    }
}

impl fmt::Display for Id {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

pub fn safe_uint<'de, D: Deserializer<'de>>(de: D) -> Result<u64, D::Error> {
    let n = u64::deserialize(de)?;
    if n <= MAX_INTEGER {
        Ok(n)
    } else {
        Err(D::Error::custom("integer exceeds 2^53−1"))
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum RunState {
    Finished,
    Interrupted,
    InProgress,
    Unknown,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
pub enum Variant {
    A,
    B,
    #[default]
    #[serde(rename = "unknown")]
    Unknown,
}

#[derive(Clone, Debug, Default, Serialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct Conditions {
    pub task_id: Option<Id>,
    pub start_position_id: Option<Id>,
    pub controller_version: Option<Id>,
    pub variant: Variant,
    pub setup_id: Option<Id>,
    pub camera_setup_id: Option<Id>,
    pub calibration_id: Option<Id>,
    pub close_wait_ms: Option<u64>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    pub dataset_id: Id,
    #[serde(deserialize_with = "safe_uint")]
    pub episode_index: u64,
    pub locate_schema_version: u32,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Upstream {
    pub source_ref: String,
    pub raw: Value,
    pub normalized_result: TaskResult,
}

pub struct Launch {
    pub run_id: Id,
    pub started_at: Option<DateTime<Utc>>,
    pub run_state: RunState,
    pub conditions: Conditions,
    pub possible_conditions: Vec<Conditions>,
    pub locate: Option<Binding>,
    pub possible_locations: Vec<Binding>,
    pub upstream_label: Option<Upstream>,
    pub input_rows: Vec<usize>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TaskResult {
    Completed,
    Failed,
    #[default]
    Unknown,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Intervention {
    None,
    Present,
    #[default]
    Unknown,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Approach,
    Grasp,
    Lift,
    Transport,
    Place,
    Release,
    NotApplicable,
    #[default]
    Unknown,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Field {
    Result,
    Intervention,
    FailureStage,
}

impl Field {
    pub fn name(self) -> &'static str {
        match self {
            Self::Result => "result",
            Self::Intervention => "intervention",
            Self::FailureStage => "failure_stage",
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(deny_unknown_fields)]
pub struct Span {
    #[serde(deserialize_with = "safe_uint")]
    pub start: u64,
    #[serde(deserialize_with = "safe_uint")]
    pub end_exclusive: u64,
}

impl Span {
    pub fn contains(self, clip: Self) -> bool {
        clip.start < clip.end_exclusive
            && self.start <= clip.start
            && clip.end_exclusive <= self.end_exclusive
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "source", rename_all = "snake_case", deny_unknown_fields)]
pub enum EvidenceRef {
    VideoSamples {
        camera_key: Id,
        #[serde(deserialize_with = "safe_uint")]
        start: u64,
        #[serde(deserialize_with = "safe_uint")]
        end_exclusive: u64,
    },
    ActionFileRows {
        #[serde(deserialize_with = "safe_uint")]
        start: u64,
        #[serde(deserialize_with = "safe_uint")]
        end_exclusive: u64,
    },
}

impl EvidenceRef {
    pub fn span(&self) -> Span {
        match self {
            Self::VideoSamples {
                start,
                end_exclusive,
                ..
            }
            | Self::ActionFileRows {
                start,
                end_exclusive,
            } => Span {
                start: *start,
                end_exclusive: *end_exclusive,
            },
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Judgement<T> {
    pub value: T,
    pub evidence: Vec<EvidenceRef>,
    pub note: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Annotation {
    pub run_id: Id,
    #[serde(deserialize_with = "safe_uint")]
    pub revision: u64,
    #[serde(rename = "annotator_id")]
    pub _annotator_id: Id,
    pub annotated_at: String,
    pub result: Judgement<TaskResult>,
    pub intervention: Judgement<Intervention>,
    pub failure_stage: Judgement<Stage>,
}

#[derive(Clone, Debug, Serialize)]
pub struct AnnotationSource {
    pub row: usize,
    pub record: Value,
}

#[derive(Default)]
pub struct SelectedAnnotation {
    pub revision: Option<u64>,
    pub result: Option<Judgement<TaskResult>>,
    pub intervention: Option<Judgement<Intervention>>,
    pub failure_stage: Option<Judgement<Stage>>,
    pub sources: Vec<AnnotationSource>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Coverage {
    WholeRun,
    Partial,
    Unavailable,
    #[default]
    Unknown,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Alignment {
    Verified,
    Misaligned,
    #[default]
    Unknown,
}

#[derive(Clone, Copy, Debug, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceStatus {
    Complete,
    Partial,
    Unavailable,
    #[default]
    Unknown,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceReview {
    pub coverage: Coverage,
    pub ranges: Vec<Span>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewedJudgement {
    pub judgement: Value,
    pub requires_alignment: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Review {
    pub source_ref: String,
    pub locate: Binding,
    pub revision: Option<u64>,
    pub video: BTreeMap<Id, SourceReview>,
    pub actions: SourceReview,
    pub alignment: Alignment,
    pub judgements: BTreeMap<Field, ReviewedJudgement>,
}

macro_rules! strings_in_json {
    ($($type:ty),* $(,)?) => {$(
        impl JsonShape for $type {
            fn check(value: &Value) -> Result<(), ShapeError> { String::check(value) }
        }
    )*};
}

strings_in_json!(
    Id,
    RunState,
    Variant,
    TaskResult,
    Intervention,
    Stage,
    Coverage,
    Alignment
);
object_shape!(Binding {
    dataset_id: Id,
    episode_index: u64,
    locate_schema_version: u32
});
object_shape!(Upstream {
    source_ref: String,
    raw: Value,
    normalized_result: TaskResult
});
object_shape!(Span {
    start: u64,
    end_exclusive: u64
});
object_shape!(Annotation {
    run_id: Id, revision: u64, annotator_id: Id, annotated_at: String,
    result: Judgement<TaskResult>, intervention: Judgement<Intervention>,
    failure_stage: Judgement<Stage>
});
object_shape!(SourceReview { coverage: Coverage, ranges: Vec<Span> });
object_shape!(ReviewedJudgement { judgement: Judgement<String>, requires_alignment: bool });
object_shape!(Review {
    source_ref: String, locate: Binding, revision: Option<u64>, video: BTreeMap<Id, SourceReview>,
    actions: SourceReview, alignment: Alignment, judgements: BTreeMap<Field, ReviewedJudgement>
});

impl<T: JsonShape> JsonShape for Judgement<T> {
    fn check(value: &Value) -> Result<(), ShapeError> {
        let object = json_shape::record(value, &["value", "evidence", "note"])?;
        json_shape::field::<T>(object, "value")?;
        json_shape::field::<Vec<EvidenceRef>>(object, "evidence")?;
        json_shape::field::<Option<String>>(object, "note")
    }
}

impl JsonShape for EvidenceRef {
    fn check(value: &Value) -> Result<(), ShapeError> {
        let object = match json_shape::object(value)?
            .get("source")
            .and_then(Value::as_str)
        {
            Some("video_samples") => {
                let object =
                    json_shape::record(value, &["source", "camera_key", "start", "end_exclusive"])?;
                json_shape::field::<Id>(object, "camera_key")?;
                object
            }
            Some("action_file_rows") => {
                json_shape::record(value, &["source", "start", "end_exclusive"])?
            }
            _ => {
                return Err(ShapeError::expected(
                    "expected video_samples or action_file_rows as a JSON string",
                )
                .at("source"));
            }
        };
        json_shape::field::<u64>(object, "start")?;
        json_shape::field::<u64>(object, "end_exclusive")
    }
}

#[derive(Debug, Serialize)]
pub struct Issue {
    pub code: &'static str,
    pub severity: &'static str,
    pub file: PathBuf,
    pub batch_id: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_id: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dropped_count: Option<usize>,
    pub detail: String,
}

pub struct Diagnostics<'a> {
    pub file: &'a std::path::Path,
    pub batch_id: Option<&'a Id>,
    pub run_id: Option<&'a Id>,
    pub issues: &'a mut Vec<Issue>,
}

impl Diagnostics<'_> {
    pub fn push(&mut self, code: &'static str, field: Option<&str>, detail: impl Into<String>) {
        self.issues.push(Issue {
            code,
            severity: match code {
                "input_unreadable"
                | "invalid_document"
                | "unsupported_schema_version"
                | "duplicate_json_key"
                | "invalid_field"
                | "invalid_annotation"
                | "invalid_annotation_revision"
                | "invalid_review" => "error",
                _ => "warning",
            },
            file: self.file.to_path_buf(),
            batch_id: self.batch_id.cloned(),
            run_id: self.run_id.cloned(),
            field: field.map(str::to_owned),
            kind: None,
            revision: None,
            dropped_count: None,
            detail: detail.into(),
        });
    }

    pub fn duplicate(&mut self, kind: &'static str, revision: Option<u64>, dropped: usize) {
        self.push(
            "duplicate_record",
            None,
            format!("removed {dropped} identical record(s)"),
        );
        if let Some(issue) = self.issues.last_mut() {
            issue.severity = "info";
            issue.kind = Some(kind);
            issue.revision = revision;
            issue.dropped_count = Some(dropped);
        }
    }
}
