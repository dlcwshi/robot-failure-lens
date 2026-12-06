// SPDX-License-Identifier: MPL-2.0

declare const bundledAuditReport: string | null;

(() => {
  function ui<T extends HTMLElement>(id: string): T {
    const element = document.getElementById(id);
    if (!element) throw new Error(`缺少页面控件 ${id}`);
    return element as T;
  }
  function el<K extends keyof HTMLElementTagNameMap>(
    tag: K, className = "", value?: string,
  ): HTMLElementTagNameMap[K] {
    const node = document.createElement(tag);
    if (className) node.className = className;
    if (value !== undefined) node.textContent = value;
    return node;
  }
  function button(label: string, onClick: () => void): HTMLButtonElement {
    const node = el("button", "quiet", label);
    node.type = "button";
    node.addEventListener("click", onClick);
    node.setAttribute("aria-controls", "runs");
    return node;
  }
  const view = ui("report");
  const status = ui("load-status");
  const error = ui("load-error");
  const metrics = ui("batch-metrics");
  const groups = ui("groups");
  const runs = ui("runs");
  const batchIssues = ui("batch-issues");
  const batchId = ui("batch-id");
  const inputs = ui("inputs");
  const inputDetails = ui<HTMLDetailsElement>("input-details");
  const runHeading = ui("runs-heading");
  const runStatus = ui("run-status");
  const picker = ui<HTMLInputElement>("report-file");
  const sample = ui<HTMLButtonElement>("restore-sample");
  const search = ui<HTMLInputElement>("run-search");
  const filter = ui<HTMLSelectElement>("run-filter");

  interface State {
    report: AuditReport.Report;
    issuesByRun: Map<string, AuditReport.Issue[]>;
  }
  let current: State | null = null;
  let activeGroup: AuditReport.Group | null = null;
  let generation = 0;

  const percent = new Intl.NumberFormat("zh-CN", { style: "percent", maximumSignificantDigits: 5 });
  const resultLabel = { completed: "已完成", failed: "失败", unknown: "结果未知" };
  const interventionLabel = { none: "无介入", present: "有介入", unknown: "介入未知" };
  const stageLabel = {
    approach: "接近", grasp: "抓取", lift: "抬升", transport: "搬运",
    place: "放置", release: "释放", not_applicable: "无失败环节", unknown: "环节未知",
  };
  const stateLabel = { finished: "已结束", interrupted: "中断", in_progress: "进行中", unknown: "状态未知" };
  const evidenceLabel = { complete: "完整", partial: "部分可用", unavailable: "不可用", unknown: "未知" };
  const clipLabel = { out_of_bounds: "越界", unavailable: "不可用", located: "已定位", reviewed: "已复核" };
  const alignmentLabel = { unknown: "未知", verified: "已确认", misaligned: "错位" };
  const severityLabel = { info: "提示", warning: "警告", error: "错误" };
  const comparisonLabel = new Map([
    ["denominator_unknown", "启动分母未知"],
    ["conditions_unknown", "分组或比较条件无法确认"],
    ["conditions_differ", "比较条件不一致"],
    ["variant_missing", "缺少 A 组或 B 组"],
    ["zero_denominator", "至少一组的分母为 0"],
    ["treatment_unchanged", "两组的闭爪等待时间相同"],
  ]);
  const fieldLabel = new Map([
    ["group_membership", "所属组"], ["setup_id", "实验设置"], ["camera_setup_id", "相机设置"],
    ["calibration_id", "标定"], ["close_wait_ms", "闭爪等待时间"], ["variant", "A/B 组别"],
  ]);
  const issueLabel = new Map([
    ["invalid_field", "字段无效"], ["invalid_document", "文件结构无效"],
    ["invalid_annotation", "人工标注无效"], ["invalid_review", "证据复核无效"],
    ["upstream_label_disagrees", "上游标签与复核结论不同"], ["annotation_missing", "缺少人工标注"],
    ["evidence_missing", "缺少证据"], ["locate_failed", "定位失败"], ["evidence_out_of_bounds", "证据引用越界"],
    ["launch_conflict", "启动记录冲突"], ["annotation_conflict", "标注修订冲突"],
    ["duplicate_record", "重复记录"], ["evidence_misaligned", "证据时间错位"],
    ["coverage_count_mismatch", "启动总数不一致"], ["whole_run_evidence_required", "需要完整运行的证据"],
  ]);

  const show = (value: string | number | null): string => value === null ? "未知" : String(value);
  const rate = (value: number | null): string => value === null ? "未知" : percent.format(value);
  const ratio = (counts: AuditReport.Counts): string =>
    `自主完成 ${counts.autonomous_completed_count} / 启动总数 ${show(counts.start_count)}`;
  const groupName = (variant: AuditReport.Group["variant"]): string => variant === "unknown" ? "未知组" : `${variant} 组`;
  const range = (value: { start: number; end_exclusive: number }): string => `[${value.start}, ${value.end_exclusive})`;
  const scopeKey = (item: AuditReport.Scope): string =>
    JSON.stringify([item.task_id, item.start_position_id, item.controller_version]);
  const scopeName = (item: AuditReport.Scope): string =>
    `任务 ${show(item.task_id)} · 起点 ${show(item.start_position_id)} · 版本 ${show(item.controller_version)}`;
  function grid(entries: ReadonlyArray<readonly [string, string | number | null]>): HTMLElement {
    const list = el("dl", "detail-grid");
    for (const [name, value] of entries) {
      const pair = el("div");
      pair.append(el("dt", "", name), el("dd", "", show(value)));
      list.append(pair);
    }
    return list;
  }

  function makeMetric(label: string, value: string, extra: string, action?: HTMLButtonElement): HTMLElement {
    const metric = el("div", "metric");
    metric.append(el("p", "metric-label", label), el("p", "metric-value", value), el("p", "meta", extra));
    if (action) metric.append(action);
    return metric;
  }
  function renderBatch(report: AuditReport.Report): void {
    batchId.textContent = `批次 ${show(report.batch_id)}`;
    const tally = report.batch;
    metrics.replaceChildren(
      makeMetric("自主完成比例", rate(tally.autonomous_completion_rate), ratio(tally)),
      makeMetric("已观察启动", String(tally.observed_start_count), `启动总数 ${show(tally.start_count)}`,
        button("查看全部运行", () => jumpToRuns("all"))),
      makeMetric("结果未知", String(tally.result_unknown_count), `完成 ${tally.completed_count} · 失败 ${tally.failed_count}`,
        button("筛查结果未知", () => jumpToRuns("unknown"))),
      makeMetric("人工介入", String(tally.intervention_count), `介入未知 ${tally.intervention_unknown_count}`,
        button("筛查有介入", () => jumpToRuns("intervention"))),
    );
  }

  function renderGroups(report: AuditReport.Report): void {
    const sections = new Map<string, {
      scope: AuditReport.Scope; comparison: AuditReport.Comparison | null; groups: AuditReport.Group[];
    }>();
    for (const item of report.comparisons) {
      sections.set(scopeKey(item), { scope: item, comparison: item, groups: [] });
    }
    for (const group of report.groups) {
      const key = scopeKey(group);
      const section = sections.get(key) ?? { scope: group, comparison: null, groups: [] };
      section.groups.push(group);
      sections.set(key, section);
    }

    const cards: HTMLElement[] = [];
    for (const { scope, comparison, groups: groupRows } of sections.values()) {
      const card = el("div", "cohort");
      const heading = el("div", "section-heading");
      heading.append(el("h3", "", scopeName(scope)));
      if (comparison?.status === "comparable") {
        heading.append(el("span", "pill good", "可比较"));
      } else if (comparison) {
        heading.append(el("span", "pill note", "不可比较"));
      }
      card.append(heading);
      if (comparison?.status === "not_comparable") {
        const reason = comparison.reason === null ? "报告未提供原因"
          : comparisonLabel.get(comparison.reason) ?? comparison.reason;
        card.append(el("p", "meta", reason));
      }
      if (comparison?.fields.length) {
        card.append(el("p", "meta", `涉及条件 · ${comparison.fields.map(k => fieldLabel.get(k) ?? k).join("、")}`));
      }
      if (comparison?.close_wait_ms) {
        const { a, b } = comparison.close_wait_ms;
        card.append(el("p", "meta", `闭爪等待时间 · A ${a} 毫秒，B ${b} 毫秒`));
      }
      const groupGrid = el("div", "group-grid");
      for (const group of groupRows) groupGrid.append(groupCard(group));
      if (groupRows.length > 0) card.append(groupGrid);
      cards.push(card);
    }
    groups.replaceChildren(...(cards.length ? cards : [el("p", "muted", "报告中没有分组或 A/B 比较记录。")]));
  }

  function conditions(item: AuditReport.Conditions): Array<[string, string | number | null]> {
    return [
      ["实验设置", item.setup_id], ["相机设置", item.camera_setup_id], ["标定", item.calibration_id],
      ["闭爪等待时间", item.close_wait_ms === null ? null : `${item.close_wait_ms} 毫秒`],
    ];
  }

  function groupCard(item: AuditReport.Group): HTMLElement {
    const name = groupName(item.variant);
    const card = el("div", "group-card");
    const heading = el("div", "section-heading");
    heading.append(el("h4", "", name), el("strong", "", rate(item.autonomous_completion_rate)));
    card.append(heading, el("p", "meta", ratio(item)));
    card.append(el("p", "meta",
      `已观察 ${item.observed_start_count} · 完成 ${item.completed_count} · 失败 ${item.failed_count} · 结果未知 ${item.result_unknown_count} · 有介入 ${item.intervention_count} · 介入未知 ${item.intervention_unknown_count}`));
    if (item.unresolved_membership.length) {
      card.append(el("p", "meta", `归属影响分母 · ${item.unresolved_membership.join("、")}`));
    }
    if (item.profiles.length) {
      const details = el("details");
      details.append(el("summary", "", "查看组内实际条件"));
      for (const profile of item.profiles) {
        details.append(el("p", "meta", `该条件下已观察 ${profile.observed_start_count} 次`),
          grid(conditions(profile.conditions)));
      }
      card.append(details);
    }
    card.append(button(`筛查 ${name}`, () => jumpToRuns("all", item)));
    return card;
  }

  function clips(item: AuditReport.Evidence): HTMLElement {
    const card = el("div", "clip");
    const ref = item.reference;
    const source = ref.source === "video_samples" ? `视频样本 · ${ref.camera_key}` : "动作物理行";
    card.append(el("h4", "", `${source} ${range(ref)} · ${clipLabel[item.status]}`));
    const fields: Array<[string, string | null]> = [
      ["证据文件", item.file], ["时间来源", item.time_source],
      ["该运行可用范围", item.source_range && range(item.source_range)],
    ];
    if (item.container_seconds !== null) fields.push(["容器时间", `${range(item.container_seconds)} 秒`]);
    card.append(grid(fields));
    return card;
  }

  function decision(
    title: string, value: string, item: { evidence: AuditReport.Evidence[]; note: string | null; review_source: string | null },
    run: AuditReport.Run,
  ): HTMLElement {
    const card = el("div", "decision");
    card.append(el("h4", "", `${title} · ${value}`));
    if (item.note !== null) card.append(el("p", "", item.note));
    if (item.review_source !== null) card.append(el("p", "meta", `复核来源 · ${item.review_source}`));
    if (item.evidence.length) {
      for (const evidence of item.evidence) {
        const detail = clips(evidence);
        if (ReplayPanel.canOpen(run, evidence)) {
          const open = button("定位此片段", () => ReplayPanel.open(run, evidence));
          open.setAttribute("aria-controls", "replay-panel");
          detail.append(open);
        }
        card.append(detail);
      }
    }
    else card.append(el("p", "meta", "没有证据引用。"));
    return card;
  }

  function issueCard(issue: AuditReport.Issue): HTMLElement {
    const item = el("article", "issue");
    const heading = el("div", "pills");
    const color = issue.severity === "error" ? "problem" : issue.severity === "warning" ? "note" : "";
    heading.append(el("span", `pill ${color}`, severityLabel[issue.severity]));
    const name = issueLabel.get(issue.code);
    if (name) heading.append(el("strong", "", name));
    heading.append(el("code", "", issue.code));
    item.append(heading, el("p", "", issue.detail));
    const entries: Array<[string, string | number | null]> = [["来源文件", issue.file]];
    if (issue.run_id !== null) entries.push(["关联运行", issue.run_id]);
    if (issue.field !== null) entries.push(["字段", issue.field]);
    if (issue.kind !== null) entries.push(["记录类型", issue.kind]);
    if (issue.revision !== null) entries.push(["修订号", issue.revision]);
    if (issue.dropped_count !== null) entries.push(["去重副本数", issue.dropped_count]);
    item.append(grid(entries));
    return item;
  }

  function showIssues(issues: AuditReport.Issue[], fallback: string): HTMLElement {
    const stack = el("div", "issues");
    stack.append(...(issues.length ? issues.map(issueCard) : [el("p", "muted", fallback)]));
    return stack;
  }

  function locateDetails(row: AuditReport.Run): HTMLElement {
    const details = el("details");
    details.append(el("summary", "", "查看定位范围与限制"));
    if (row.location === null) {
      details.append(el("p", "muted", "报告没有可用的定位结果。"));
      return details;
    }
    const location = row.location;
    details.append(grid([
      ["数据集", location.dataset], ["数据版本", location.dataset_version], ["Episode", location.episode_index],
      ["帧率", location.fps], ["元数据文件", location.episode_metadata.file], ["元数据行", location.episode_metadata.row],
      ["动作文件", location.actions.file], ["动作物理行", range(location.actions.file_rows)],
      ["动作全局索引", range(location.actions.dataset_indices)],
      ["动作时间范围", `${range(location.actions.timestamp_seconds)} 秒`],
      ["末行时间", `${location.actions.observed_last_timestamp_seconds} 秒`], ["动作时间来源", location.actions.time_source],
    ]));
    for (const camera of location.cameras) {
      details.append(el("h4", "", camera.key), grid([
        ["视频文件", camera.file], ["名义区间", `${range(camera.nominal_seconds)} 秒`],
        ["名义时间来源", camera.nominal_time_source],
        ["容器样本", range(camera.verified_container_samples)], ["容器时间", `${range(camera.verified_container_seconds)} 秒`],
        ["容器时间来源", camera.container_time_source],
      ]));
    }
    const limits = el("ul");
    for (const text of location.limitations) limits.append(el("li", "", text));
    if (limits.childElementCount) details.append(limits);
    return details;
  }

  function runCard(row: AuditReport.Run, issues: AuditReport.Issue[]): HTMLElement {
    const details = el("details", "run");
    const summary = el("summary");
    const pills = el("span", "pills");
    pills.append(
      el("span", "pill", groupName(row.conditions.variant)),
      el("span", `pill ${row.result.value === "completed" ? "good" : row.result.value === "failed" ? "problem" : "note"}`, resultLabel[row.result.value]),
      el("span", "pill", stateLabel[row.run_state]),
    );
    if (issues.length) pills.append(el("span", "pill note", `${issues.length} 条问题`));
    summary.append(el("span", "run-id", row.run_id), pills);
    const body = el("div", "run-body");
    const condition = row.conditions;
    body.append(grid([
      ["任务", condition.task_id], ["起点", condition.start_position_id], ["程序版本", condition.controller_version],
      ...conditions(condition),
      ["启动时间", row.started_at], ["启动清单行（零基）", row.input_rows.join("、")],
      ["证据完整性", evidenceLabel[row.evidence_status]], ["跨来源对齐", alignmentLabel[row.cross_source_alignment]],
      ["证据复核来源", row.evidence_review_source], ["标注修订", row.annotation_revision],
      ["绑定的数据集", row.locate?.dataset_id ?? null], ["绑定的 Episode", row.locate?.episode_index ?? null],
    ]));
    if (ReplayPanel.canOpen(row)) {
      const open = button("查看视频与动作", () => ReplayPanel.open(row));
      open.setAttribute("aria-controls", "replay-panel");
      body.append(open);
    }
    const edit = button("编辑人工标注", () => AnnotationPanel.open(row));
    edit.setAttribute("aria-controls", "annotation-panel");
    body.append(edit);
    body.append(
      decision("任务结果", resultLabel[row.result.value], row.result, row),
      decision("人工介入", interventionLabel[row.intervention.value], row.intervention, row),
      decision("失败环节", stageLabel[row.failure_stage.value], row.failure_stage, row),
      locateDetails(row),
    );
    if (row.upstream_label !== null || row.annotation_sources.length) {
      const original = el("details");
      original.append(el("summary", "", "查看原始标签与标注修订"));
      if (row.upstream_label !== null) {
        original.append(el("h4", "", "上游标签"),
          grid([["来源", row.upstream_label.source_ref], ["归一结果", resultLabel[row.upstream_label.normalized_result]]]),
          el("pre", "", JSON.stringify(row.upstream_label.raw, null, 2)));
      }
      for (const item of row.annotation_sources) {
        original.append(el("h4", "", `标注文件行 ${item.row}（零基）`),
          el("pre", "", JSON.stringify(item.record, null, 2)));
      }
      body.append(original);
    }
    body.append(el("h4", "", "本次运行问题"), showIssues(issues, "报告未记录本次运行的问题。"));
    details.append(summary, body);
    return details;
  }

  function jumpToRuns(value: string, group: AuditReport.Group | null = null): void {
    activeGroup = group;
    search.value = "";
    filter.value = value;
    renderRuns();
    runHeading.focus();
  }

  function renderRuns(): void {
    if (!current) return;
    const { report, issuesByRun } = current;
    const query = search.value.trim().toLowerCase();
    const selected = filter.value;
    const group = activeGroup;
    const matches = report.runs.filter(row => {
      if (group && (scopeKey(row.conditions) !== scopeKey(group) || row.conditions.variant !== group.variant)) return false;
      if (!row.run_id.toLowerCase().includes(query)) return false;
      if (selected === "issues") return !!issuesByRun.get(row.run_id)?.length;
      if (selected === "intervention") return row.intervention.value === "present";
      return selected === "all" || row.result.value === selected;
    });
    runStatus.textContent = `${group ? `${scopeName(group)} · ${groupName(group.variant)} · ` : ""}显示 ${matches.length} / ${report.runs.length} 条运行`;
    runs.replaceChildren(...(matches.length ? matches.map(row => runCard(row, issuesByRun.get(row.run_id) ?? []))
      : [el("p", "message", "没有符合当前条件的运行。")]));
  }

  function resetReport(): number {
    const token = ++generation;
    current = null;
    ReplayPanel.reset();
    AnnotationPanel.setReport(null);
    view.hidden = true;
    activeGroup = null;
    filter.value = "all";
    search.value = "";
    inputDetails.open = false;
    for (const node of [metrics, groups, runs, inputs, batchIssues, batchId, runStatus]) node.replaceChildren();
    error.hidden = true;
    error.textContent = "";
    status.hidden = false;
    return token;
  }

  function failLoad(problem: unknown, preserveReport = false): void {
    if (!preserveReport) status.hidden = true;
    error.textContent = problem instanceof Error ? problem.message : "无法读取报告。";
    error.hidden = false;
  }

  function load(report: AuditReport.Report, label: string): void {
    const issuesByRun = new Map(report.runs.map(row => [row.run_id, [] as AuditReport.Issue[]]));
    const outside: AuditReport.Issue[] = [];
    for (const issue of report.issues) {
      const list = issue.run_id === null ? undefined : issuesByRun.get(issue.run_id);
      if (list) list.push(issue);
      else outside.push(issue);
    }
    current = { report, issuesByRun };
    AnnotationPanel.setReport(report);
    renderBatch(report);
    renderGroups(report);
    renderRuns();
    batchIssues.replaceChildren(showIssues(outside, "报告未记录批次或未归属问题。"));
    inputs.replaceChildren(grid([
      ["启动清单", report.inputs.launch_manifest], ["标注文件", report.inputs.annotations],
      ["数据集映射", report.inputs.datasets], ["复核文件", report.inputs.reviews],
    ]));
    status.textContent = label;
    view.hidden = false;
  }

  function replaceReport(text: string, label: string): void {
    const parsed = AuditReport.parse(text);
    const awaiting = AnnotationPanel.hasPending();
    if (!AnnotationPanel.canReplace(parsed)) {
      throw new Error("新文件与当前导出的标注或批次不匹配，或仍有未导出修改。当前报告和草稿已保留。");
    }
    resetReport();
    load(parsed, awaiting ? `${label} · 已打开重算报告` : label);
  }

  async function readFile(file: File): Promise<void> {
    const preserve = AnnotationPanel.hasPending();
    const token = preserve ? ++generation : resetReport();
    if (!preserve) status.textContent = `正在读取 ${file.name}`;
    try {
      const bytes = await file.arrayBuffer();
      let content: string;
      try {
        content = new TextDecoder("utf-8", { fatal: true }).decode(bytes);
      } catch {
        throw new Error("文件不是有效的 UTF-8 文本。");
      }
      if (token === generation) replaceReport(content, `当前报告 · ${file.name}`);
    } catch (e) {
      if (token === generation) {
        if (!preserve) resetReport();
        failLoad(e, preserve);
      }
    }
  }

  const included = typeof bundledAuditReport === "string" ? bundledAuditReport : null;
  function showSample(): void {
    if (included === null) return;
    ++generation;
    const preserve = AnnotationPanel.hasPending();
    try {
      replaceReport(included, "当前报告 · 内置样例");
    } catch (e) {
      if (!preserve) resetReport();
      failLoad(e, preserve);
    }
  }

  ui("open-report").addEventListener("click", () => picker.click());
  picker.addEventListener("change", () => {
    const file = picker.files?.item(0);
    picker.value = "";
    if (file) void readFile(file);
  });
  sample.hidden = included === null;
  sample.addEventListener("click", showSample);
  search.addEventListener("input", renderRuns);
  filter.addEventListener("change", renderRuns);
  ui("clear-filters").addEventListener("click", () => {
    activeGroup = null;
    search.value = "";
    filter.value = "all";
    renderRuns();
  });
  showSample();
})();
