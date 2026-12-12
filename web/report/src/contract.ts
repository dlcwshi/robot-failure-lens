// SPDX-License-Identifier: MPL-2.0

// The browser consumes a display projection of audit_report v1. These checks
// validate the JSON shape. Counts, comparisons and judgments come from Rust.
namespace AuditReport {
  type Read<T> = (input: unknown, path: string) => T;
  type Fields = Record<string, Read<unknown>>;

  function invalid(path: string, expected: string): never {
    throw new Error(`${path} 应为${expected}。`);
  }

  function object(input: unknown, path: string): Record<string, unknown> {
    if (typeof input !== "object" || input === null || Array.isArray(input)) {
      return invalid(path, "对象");
    }
    return input as Record<string, unknown>;
  }

  function record<T extends Fields>(fields: T): Read<{ [K in keyof T]: ReturnType<T[K]> }> {
    return (input, path) => {
      const source = object(input, path);
      const parsed = Object.entries(fields).map(([key, read]) => [
        key, read(Object.hasOwn(source, key) ? source[key] : undefined, `${path}.${key}`),
      ]);
      return Object.fromEntries(parsed) as { [K in keyof T]: ReturnType<T[K]> };
    };
  }
  function closed<T extends Fields>(fields: T): Read<{ [K in keyof T]: ReturnType<T[K]> }> {
    const read = record(fields);
    return (input, path) => {
      if (Object.keys(object(input, path)).some(key => !Object.hasOwn(fields, key))) {
        return invalid(path, "仅含契约字段的对象");
      }
      return read(input, path);
    };
  }

  function array<T>(read: Read<T>): Read<T[]> {
    return (input, path) => Array.isArray(input)
      ? input.map((value: unknown, i) => read(value, `${path}[${i}]`))
      : invalid(path, "数组");
  }
  function nullable<T>(read: Read<T>): Read<T | null> {
    return (input, path) => input === null ? null : read(input, path);
  }
  function optional<T>(read: Read<T>, fallback: T): Read<T> {
    return (input, path) => input === undefined ? fallback : read(input, path);
  }
  function oneOf<const T extends readonly string[]>(...values: T): Read<T[number]> {
    return (input, path) => typeof input === "string" && values.includes(input)
      ? input : invalid(path, `以下值之一（${values.join("、")}）`);
  }

  const text: Read<string> = (input, path) => typeof input === "string" ? input : invalid(path, "字符串");
  const id: Read<string> = (input, path) => {
    const value = text(input, path);
    if (!/^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$/.test(value)) return invalid(path, "有效标识符");
    return value;
  };
  const number: Read<number> = (input, path) => typeof input === "number" && Number.isFinite(input)
    ? input : invalid(path, "有限数值");
  const uint: Read<number> = (input, path) => typeof input === "number" && Number.isSafeInteger(input) && input >= 0
    ? input : invalid(path, "非负安全整数");
  const rate: Read<number> = (input, path) => {
    const value = number(input, path);
    return value >= 0 && value <= 1 ? value : invalid(path, "0 到 1 的比例");
  };
  const raw: Read<unknown> = (input, path) => input === undefined ? invalid(path, "JSON 值") : input;
  const v1: Read<1> = (input, path) => input === 1 ? 1 : invalid(path, "版本 1");
  const span = record({ start: uint, end_exclusive: uint });
  const seconds = record({ start: number, end_exclusive: number });
  const result = oneOf("completed", "failed", "unknown");
  const intervention = oneOf("none", "present", "unknown");
  const failureStage = oneOf("approach", "grasp", "lift", "transport", "place", "release", "not_applicable", "unknown");
  const variant = oneOf("A", "B", "unknown");
  const scopeFields = {
    task_id: nullable(id),
    start_position_id: nullable(id),
    controller_version: nullable(id),
  };
  const condition = record({
    ...scopeFields, variant,
    setup_id: nullable(id), camera_setup_id: nullable(id), calibration_id: nullable(id),
    close_wait_ms: nullable(uint),
  });
  const countFields = {
    observed_start_count: uint, start_count: nullable(uint),
    completed_count: uint, failed_count: uint, result_unknown_count: uint,
    intervention_count: uint, intervention_unknown_count: uint,
    autonomous_completed_count: uint, autonomous_completion_rate: nullable(rate),
  };
  const counts = record(countFields);
  const stageCount = record({stage: failureStage, count: uint, run_ids: array(id)});
  const breakdown = record({
    schema_version:v1, task_completion_rate:nullable(rate), run_ids:array(id),
    failed_run_ids:array(id), failure_stages:array(stageCount),
  });
  const percentagePoints: Read<number> = (input,path) => {
    const value = number(input,path);
    return Math.abs(value)<=100 ? value : invalid(path,"−100 到 100 的百分点差");
  };
  const difference = record({
    schema_version:v1, task_completion_pp:percentagePoints, autonomous_completion_pp:percentagePoints,
  });
  const group = record({
    breakdown: optional(nullable(breakdown),null),
    ...scopeFields, variant, ...countFields,
    unresolved_membership: optional(array(id), []),
    profiles: array(record({ conditions: condition, observed_start_count: uint })),
  });
  const comparison = record({
    difference_b_minus_a: optional(nullable(difference),null),
    ...scopeFields, status: oneOf("comparable", "not_comparable"),
    reason: optional(nullable(text), null),
    fields: optional(array(text), []),
    close_wait_ms: optional(nullable(record({ a: uint, b: uint })), null),
  });

  const videoReference = record({
    ...{ start: uint, end_exclusive: uint },
    source: oneOf("video_samples"), camera_key: id,
  });
  const actionReference = record({
    start: uint, end_exclusive: uint, source: oneOf("action_file_rows"),
  });
  const evidence = record({
    reference(input, path) {
      return object(input, path).source === "video_samples"
        ? videoReference(input, path) : actionReference(input, path);
    },
    status: oneOf("out_of_bounds", "unavailable", "located", "reviewed"),
    file: nullable(text), source_range: nullable(span), time_source: nullable(text),
    container_seconds: nullable(seconds),
  });
  function judgment<T>(value: Read<T>) {
    return record({ value, evidence: array(evidence), note: nullable(text), review_source: nullable(text) });
  }
  const location = record({
    schema_version: v1, dataset: text, dataset_version: text, episode_index: uint, fps: number,
    episode_metadata: record({ file: text, row: uint }),
    actions: record({
      file: text, file_rows: span, dataset_indices: span,
      timestamp_seconds: seconds, observed_last_timestamp_seconds: number, time_source: text,
    }),
    cameras: array(record({
      key: id, file: text, nominal_seconds: seconds, nominal_time_source: text,
      verified_container_samples: span, verified_container_seconds: seconds,
      container_time_source: text,
      container_total_samples: uint, container_ticks_per_second: uint, container_ticks_per_sample: uint,
    })),
    limitations: array(text),
  });
  const run = record({
    run_id: id, input_rows: array(uint), started_at: nullable(text),
    run_state: oneOf("finished", "interrupted", "in_progress", "unknown"),
    conditions: condition,
    locate: nullable(record({ dataset_id: id, episode_index: uint, locate_schema_version: v1 })),
    location: nullable(location),
    upstream_label: nullable(record({ source_ref: text, raw, normalized_result: result })),
    evidence_status: oneOf("complete", "partial", "unavailable", "unknown"),
    evidence_review_source: nullable(text),
    cross_source_alignment: oneOf("verified", "misaligned", "unknown"),
    annotation_revision: nullable(uint),
    annotation_sources: array(record({ row: uint, record: raw })),
    result: judgment(result),
    intervention: judgment(intervention),
    failure_stage: judgment(failureStage),
  });
  const issue = record({
    code: text, severity: oneOf("info", "warning", "error"), file: text,
    batch_id: nullable(id), run_id: optional(nullable(id), null), field: optional(nullable(text), null),
    kind: optional(nullable(text), null), revision: optional(nullable(uint), null),
    dropped_count: optional(nullable(uint), null), detail: text,
  });
  const identity = record({ size_bytes: uint, sha256(input, path) {
    const digest = text(input, path);
    return /^[0-9a-f]{64}$/.test(digest) ? digest : invalid(path, "SHA-256 小写十六进制值");
  } });
  const identities = record({ launch_manifest: nullable(identity), annotations: nullable(identity), datasets: nullable(identity) });
  // Optional Rust projection. Unavailable values stay null, including gaps in a trend.
  const pointFields = record({
    first_start: uint, last_start: uint, task_completion_rate: nullable(rate),
  });
  function trendPoint(input: unknown, path: string) {
    const point = pointFields(input, path);
    if (point.first_start < 1 || point.last_start < point.first_start) {
      return invalid(path, "从 1 起且首尾有序的启动区间");
    }
    return point;
  }
  const overview = record({
    schema_version: v1,
    task_completion_rate: optional(nullable(rate), undefined),
    trend: optional(nullable(array(trendPoint)), undefined),
  });
  const report = record({
    kind: oneOf("audit_report"), schema_version: v1, batch_id: nullable(id),
    overview: optional(nullable(overview), null),
    inputs: record({ launch_manifest: text, annotations: text, datasets: text, reviews: nullable(text),
      identities: optional(nullable(identities), null) }),
    batch: counts, runs: array(run), groups: array(group), comparisons: array(comparison), issues: array(issue),
  });

  export type Counts = ReturnType<typeof counts>;
  export type Conditions = ReturnType<typeof condition>;
  export type Group = ReturnType<typeof group>;
  export type Comparison = ReturnType<typeof comparison>;
  export type Scope = Pick<Comparison, keyof typeof scopeFields>;
  export type Run = ReturnType<typeof run>;
  export type Issue = ReturnType<typeof issue>;
  export type Evidence = ReturnType<typeof evidence>;
  export type Location = ReturnType<typeof location>;
  export type Camera = Location["cameras"][number];
  export type Report = ReturnType<typeof report>;

  const replay = record({
    kind: oneOf("replay_bundle"), schema_version: v1, location,
    action_time_source: text,
    actions: record({ dimensions: uint, rows: array(record({
      file_row: uint, dataset_index: uint, frame_index: uint,
      timestamp_seconds: number, values: array(number),
    })) }),
    media: array(record({ camera_key: id, file: text, size_bytes: uint, sha256: text })),
  });
  export type Replay = ReturnType<typeof replay>;
  export type MediaIdentity = Replay["media"][number];
  export type FileIdentity = ReturnType<typeof identity>;

  const annotationReference: Read<ReturnType<typeof videoReference> | ReturnType<typeof actionReference>> =
    (input, path) => object(input, path).source === "video_samples"
      ? closed({ source: oneOf("video_samples"), camera_key: id, start: uint, end_exclusive: uint })(input, path)
      : closed({ source: oneOf("action_file_rows"), start: uint, end_exclusive: uint })(input, path);
  function annotationJudgment<T>(value: Read<T>) {
    const read = closed({ value, evidence: array(annotationReference), note: nullable(text) });
    return (input: unknown, path: string) => {
      const judgment = read(input, path);
      if ((judgment.value !== "unknown" && !judgment.evidence.length)
        || (judgment.note !== null && !judgment.note.trim())) {
        return invalid(path, "含必要证据及有效备注的标注");
      }
      return judgment;
    };
  }
  const annotation = closed({
    run_id: id, revision(input, path) {
      const revision = uint(input, path);
      return revision > 0 ? revision : invalid(path, "正整数");
    },
    annotator_id: id, annotated_at(input, path) {
      const value = text(input, path);
      return value.endsWith("Z") && Number.isFinite(Date.parse(value)) ? value : invalid(path, "UTC 时间");
    },
    result: annotationJudgment(result),
    intervention: annotationJudgment(intervention),
    failure_stage: annotationJudgment(failureStage),
  });
  const annotations = closed({
    kind: oneOf("annotations"), schema_version: v1, batch_id: id, annotations: array(annotation),
  });
  export type Annotation = ReturnType<typeof annotation>;
  export type Annotations = ReturnType<typeof annotations>;
  export type AnnotationRef = ReturnType<typeof annotationReference>;

  export function parseAnnotations(source: string): Annotations {
    let input: unknown;
    try {
      input = JSON.parse(source);
    } catch {
      throw new Error("原标注 JSON 无效。");
    }
    return annotations(input, "原标注");
  }

  export async function sha256(bytes: BufferSource): Promise<string> {
    if (!globalThis.crypto?.subtle) throw new Error("当前浏览器环境无法校验 SHA-256。");
    const digest = await crypto.subtle.digest("SHA-256", bytes);
    return Array.from(new Uint8Array(digest), n => n.toString(16).padStart(2, "0")).join("");
  }

  export function parseReplay(source: string, expected: Location): Replay {
    let input: unknown;
    try {
      input = JSON.parse(source.replace(/^\uFEFF/, ""));
    } catch {
      throw new Error("回放文件 JSON 无效。");
    }
    const root = object(input, "回放文件");
    if (root.kind !== "replay_bundle" || root.schema_version !== 1) {
      throw new Error("需要 Rust replay 导出的 v1 回放文件。");
    }
    const bundle = replay(root, "回放文件");
    // Both location objects have already been projected using the same fields.
    if (JSON.stringify(bundle.location) !== JSON.stringify(expected)) {
      throw new Error("回放文件与当前运行的定位不一致。请选择该数据集与 Episode 对应的导出文件。");
    }
    const { rows, dimensions } = bundle.actions;
    const action = expected.actions;
    const length = action.file_rows.end_exclusive - action.file_rows.start;
    if (!rows.length || dimensions === 0 || length !== rows.length
      || action.dataset_indices.end_exclusive - action.dataset_indices.start !== length
      || rows[0]?.timestamp_seconds !== action.timestamp_seconds.start
      || rows.at(-1)?.timestamp_seconds !== action.observed_last_timestamp_seconds) {
      throw new Error("回放动作数量或首末时间与定位不一致。");
    }
    let previous = -1;
    for (const [i, row] of rows.entries()) {
      if (row.frame_index !== i || row.file_row !== action.file_rows.start + i
        || row.dataset_index !== action.dataset_indices.start + i || row.timestamp_seconds < 0
        || row.timestamp_seconds <= previous || row.values.length !== dimensions) {
        throw new Error(`回放动作行 ${i} 的索引、时间或分量不一致。`);
      }
      previous = row.timestamp_seconds;
    }
    if (bundle.media.length !== expected.cameras.length) throw new Error("回放文件的相机数量不符。");
    for (const camera of expected.cameras) {
      const sample = camera.verified_container_samples;
      const media = bundle.media.filter(item => item.camera_key === camera.key);
      const identity = media[0];
      if (media.length !== 1 || !identity || identity.file !== camera.file || !identity.size_bytes
        || !/^[0-9a-f]{64}$/.test(identity.sha256) || sample.end_exclusive - sample.start !== length
        || sample.end_exclusive > camera.container_total_samples
        || !camera.container_ticks_per_second || !camera.container_ticks_per_sample) {
        throw new Error(`相机 ${camera.key} 的回放范围或文件校验信息无效。`);
      }
    }
    return bundle;
  }

  export function parse(source: string): Report {
    let input: unknown;
    try {
      input = JSON.parse(source.replace(/^\uFEFF/, ""));
    } catch {
      throw new Error("JSON 格式无效。请选择完整的 Rust audit 输出文件。");
    }
    const root = object(input, "报告");
    if (root.kind !== "audit_report") throw new Error("文件类型无效。需要 Rust audit 生成的 audit_report。");
    if (root.schema_version !== 1) throw new Error("不支持此报告版本。当前仅支持 audit_report v1。");
    const parsed = report(root, "报告");
    const ids = new Set<string>();
    for (const item of parsed.runs) {
      if (ids.has(item.run_id)) throw new Error("报告包含重复运行编号，无法安全关联问题。");
      ids.add(item.run_id);
    }
    // Check link integrity before enabling navigation. Never infer a missing
    // distribution, denominator or comparison from the displayed rows.
    const rows = new Map(parsed.runs.map(row=>[row.run_id,row]));
    const scope = (x:Scope)=>JSON.stringify([x.task_id,x.start_position_id,x.controller_version]);
    const keys = new Set<string>();
    for(const g of parsed.groups) {
      const key = scope(g)+"/"+g.variant;
      if(keys.has(key)) throw new Error("报告包含重复分组。");
      keys.add(key);
      const data=g.breakdown;
      if(!data) continue;
      const members=new Set(data.run_ids);
      const failures=new Set(data.failed_run_ids);
      const linked=new Set<string>();
      const stages=new Set<string>();
      const bad=()=>invalid("分组运行关联","同组且不重复的运行编号");
      if(members.size!==data.run_ids.length || members.size!==g.observed_start_count ||
         failures.size!==data.failed_run_ids.length || failures.size!==g.failed_count) bad();
      for(const id of members) {
        const row=rows.get(id);
        if(!row || scope(row.conditions)!==scope(g) || row.conditions.variant!==g.variant) bad();
      }
      for(const bucket of data.failure_stages) {
        if(stages.has(bucket.stage) || bucket.count!==bucket.run_ids.length) bad();
        stages.add(bucket.stage);
        for(const id of bucket.run_ids) {
          const row=rows.get(id);
          if(!members.has(id) || !failures.has(id) || linked.has(id) ||
             row?.result.value!=="failed" || row.failure_stage.value!==bucket.stage) bad();
          linked.add(id);
        }
      }
      if(linked.size!==failures.size) bad();
      if(!g.start_count && data.task_completion_rate!==null) invalid("分组完成率","未知");
    }
    const compared=new Set<string>();
    for(const item of parsed.comparisons) {
      const key=scope(item);
      if(compared.has(key)) throw new Error("报告包含重复比较范围。");
      compared.add(key);
      if(item.difference_b_minus_a && (item.status!=="comparable" ||
        !["A","B"].every(variant=>parsed.groups.some(g=>scope(g)===key && g.variant===variant &&
          !!g.start_count && g.breakdown && g.breakdown.task_completion_rate!==null && g.autonomous_completion_rate!==null)))) {
        invalid("百分点差","可比较且含两组指标的报告字段");
      }
    }
    return parsed;
  }
}
