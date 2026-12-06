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
  const group = record({
    ...scopeFields, variant, ...countFields,
    unresolved_membership: optional(array(id), []),
    profiles: array(record({ conditions: condition, observed_start_count: uint })),
  });
  const comparison = record({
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
  const report = record({
    kind: oneOf("audit_report"), schema_version: v1, batch_id: nullable(id),
    inputs: record({ launch_manifest: text, annotations: text, datasets: text, reviews: nullable(text) }),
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
  export type Report = ReturnType<typeof report>;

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
    return parsed;
  }
}
