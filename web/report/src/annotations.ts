// SPDX-License-Identifier: MPL-2.0

namespace AnnotationPanel {
  type Run = AuditReport.Run;
  type Report = AuditReport.Report;
  type Annotation = AuditReport.Annotation;
  type Ref = AuditReport.AnnotationRef;
  type Field = "result" | "intervention" | "failure_stage";
  type Choice = { label: string; key: string; start: number; end_exclusive: number; ref: Ref };

  const panel = document.getElementById("annotation-panel")!;
  const banner = document.getElementById("annotation-pending")!;
  const fields = ["result", "intervention", "failure_stage"] as const;
  const names: Record<Field, string> = { result: "任务结果", intervention: "人工介入", failure_stage: "失败环节" };
  const options: Record<Field, ReadonlyArray<readonly [string, string]>> = {
    result: [["unknown", "未知"], ["completed", "完成"], ["failed", "失败"]],
    intervention: [["unknown", "未知"], ["none", "无介入"], ["present", "有介入"]],
    failure_stage: [
      ["unknown", "未知"], ["approach", "接近"], ["grasp", "抓取"], ["lift", "抬升"],
      ["transport", "搬运"], ["place", "放置"], ["release", "释放"], ["not_applicable", "无失败环节"],
    ],
  };
  let current: Editor | null = null;

  function element<K extends keyof HTMLElementTagNameMap>(
    tag: K, text?: string, className?: string,
  ): HTMLElementTagNameMap[K] {
    const result = document.createElement(tag);
    if (text !== undefined) result.textContent = text;
    if (className) result.className = className;
    return result;
  }
  function label(title: string, input: HTMLElement): HTMLLabelElement {
    const result = element("label", title);
    result.append(input);
    return result;
  }
  function button(text: string, onclick: () => void): HTMLButtonElement {
    const result = element("button", text, "quiet");
    result.type = "button";
    result.addEventListener("click", onclick);
    return result;
  }
  function formatError(error: unknown): string {
    return error instanceof Error ? error.message : "无法处理标注。";
  }

  function sameIdentity(a?: AuditReport.FileIdentity | null, b?: AuditReport.FileIdentity | null): boolean {
    return !!a && !!b && a.size_bytes === b.size_bytes && a.sha256 === b.sha256;
  }
  function context(report: Report): string {
    return JSON.stringify(report.runs.map(run => [
      run.run_id, run.input_rows, run.started_at, run.run_state, run.conditions, run.locate, run.location,
    ]));
  }
  interface RefDraft { source: string; start: string; end: string }
  interface FieldDraft { value: string; note: string; evidence: RefDraft[] }
  interface Draft {
    run: Run;
    base: Annotation | null;
    fields: Record<Field, FieldDraft>;
  }
  interface Export {
    text: string;
    identity: AuditReport.FileIdentity;
    revision: number;
  }

  export function setReport(report: Report | null): void {
    current?.dispose();
    current = report === null ? null : new Editor(report);
    panel.hidden = true;
    panel.replaceChildren();
    updateBanner();
  }
  export function hasPending(): boolean { return current?.hasPending() ?? false; }
  export function canReplace(report: Report): boolean {
    return !current || !current.hasPending() || current.matchesRecalculation(report);
  }
  export function dismissUnless(run: Run | null): void {
    current?.dismissUnless(run);
  }

  export function open(run: Run): void {
    if (!current) return;
    current.show(run);
  }

  function updateBanner(): void {
    const pending = current?.pendingLabel() ?? "";
    banner.textContent = pending;
    banner.hidden = pending.length === 0;
  }

  window.addEventListener("beforeunload", event => {
    if (!current?.hasUnexported()) return;
    event.preventDefault();
    event.returnValue = true;
  });

  function sourceKey(ref: Ref): string {
    return ref.source === "action_file_rows" ? "actions" : `video:${ref.camera_key}`;
  }
  function choices(run: Run): Choice[] {
    if (!run.location || run.locate?.episode_index !== run.location.episode_index
      || run.locate.locate_schema_version !== run.location.schema_version) return [];
    const {actions, cameras} = run.location;
    const sources: Ref[] = [
      { source: "action_file_rows", ...actions.file_rows },
      ...cameras.map(camera => ({
        source: "video_samples" as const, camera_key: camera.key, ...camera.verified_container_samples,
      })),
    ];
    return sources.filter(ref => ref.start < ref.end_exclusive).map(ref => ({
      key: sourceKey(ref),
      label: ref.source === "action_file_rows"
        ? "动作物理行 · Parquet 时间戳" : `视频样本 · ${ref.camera_key} · MP4 容器时基`,
      start: ref.start, end_exclusive: ref.end_exclusive, ref,
    }));
  }

  function starter(base: Annotation | null, field: Field): FieldDraft {
    const value = base?.[field];
    return {
      value: value?.value ?? "unknown",
      note: value?.note ?? "",
      evidence: (value?.evidence ?? []).map(ref => ({
        source: sourceKey(ref), start: String(ref.start), end: String(ref.end_exclusive),
      })),
    };
  }

  function inputIndex(value: string): number {
    return /^\d+$/.test(value) ? Number(value) : NaN;
  }

  function judgment(run: Run, field: Field, draft: FieldDraft) {
    const available = choices(run);
    const evidence = draft.evidence.map(item => {
      const range = available.find(source => item.source === source.key);
      const start = inputIndex(item.start);
      const end_exclusive = inputIndex(item.end);
      if (!range || !Number.isSafeInteger(start) || !Number.isSafeInteger(end_exclusive)
        || start < range.start || start >= end_exclusive || end_exclusive > range.end_exclusive) {
        throw new Error(`${run.run_id} 的${names[field]}证据无效。请选择本运行的来源及范围内的半开区间。`);
      }
      return { ...range.ref, start, end_exclusive };
    });
    if (draft.value !== "unknown" && !evidence.length) {
      throw new Error(`${run.run_id} 的${names[field]}缺少证据。请添加证据或选择未知。`);
    }
    return { value: draft.value, evidence, note: draft.note.trim() ? draft.note : null };
  }

  class Editor {
    private original: AuditReport.Annotations | null = null;
    private readonly drafts = new Map<string, Draft>();
    private currentRun: Run | null = null;
    private annotator = "";
    private revision = 0;
    private read = 0;
    private disposed = false;
    private exporting = false;
    private exported: Export | null = null;
    private heading: HTMLElement | null = null;
    private feedback: HTMLElement | null = null;

    constructor(private readonly report: Report) {}

    dispose(): void {
      this.disposed = true;
      this.read++;
    }
    hasPending(): boolean { return this.drafts.size !== 0; }
    hasUnexported(): boolean { return this.hasPending() && this.exported?.revision !== this.revision; }
    pendingLabel(): string {
      if (!this.hasPending()) return "";
      if (this.hasUnexported()) return `统计待更新 · 有未导出的标注修改（${Array.from(this.drafts.keys()).join("、")}）。下方仍是上一份 Rust 报告。`;
      return "统计待更新 · 标注已导出。请用 Rust audit 重算，再打开对应的新报告。";
    }

    matchesRecalculation(report: Report): boolean {
      const next = report.inputs.identities;
      const previous = this.report.inputs.identities;
      return !this.hasUnexported() && report.batch_id === this.report.batch_id
        && sameIdentity(next?.annotations, this.exported?.identity)
        && sameIdentity(next?.launch_manifest, previous?.launch_manifest)
        && sameIdentity(next?.datasets, previous?.datasets)
        && context(report) === context(this.report);
    }

    private feedbackText(text: string, warning = false): void {
      if (!this.feedback) return;
      this.feedback.textContent = text;
      this.feedback.classList.toggle("error", warning);
    }
    private changed(): void {
      this.revision++;
      updateBanner();
    }

    private baseFor(run: Run): Annotation | null {
      const records = this.original?.annotations.filter(record => record.run_id === run.run_id) ?? [];
      if (!records.length && run.annotation_revision === null) return null;
      const latest = records.filter(record => record.revision === run.annotation_revision);
      const first = latest[0];
      if (!first || records.some(record => record.revision > first.revision)) {
        throw new Error("报告中的修订号与原标注不一致。请先用 Rust 重新生成报告。");
      }
      if (latest.some(record => JSON.stringify(record) !== JSON.stringify(first))) {
        throw new Error("当前运行的最高修订有冲突。请先核对冲突记录。");
      }
      return first;
    }

    private async readOriginal(file: File): Promise<void> {
      if (this.hasPending()) {
        this.feedbackText("当前仍有标注修改。请选择继续编辑，或先放弃本次修改。", true);
        return;
      }
      const token = ++this.read;
      this.original = null;
      this.render();
      this.feedbackText(`正在校验 ${file.name}`);
      try {
        const identities = this.report.inputs.identities;
        const expected = identities?.annotations;
        if (!expected || !this.report.batch_id) throw new Error("此报告缺少原标注校验信息。请用当前 Rust audit 重新生成报告。");
        if (!identities.launch_manifest || !identities.datasets) {
          throw new Error("此报告缺少启动清单或数据集映射的校验信息。请核对输入后重新生成报告。");
        }
        const bytes = await file.arrayBuffer();
        if (bytes.byteLength !== expected.size_bytes || await AuditReport.sha256(bytes) !== expected.sha256) {
          throw new Error("原标注与当前报告不匹配。请选择生成此报告时使用的原文件。");
        }
        const badKeys = this.report.issues.some(issue =>
          issue.code === "duplicate_json_key" && issue.file === this.report.inputs.annotations);
        if (badKeys) throw new Error("Rust 报告指出原标注含有重复 JSON 键。请先修复原标注并重算。");
        const doc = AuditReport.parseAnnotations(new TextDecoder("utf-8", { fatal:true }).decode(bytes));
        if (doc.batch_id !== this.report.batch_id) throw new Error("原标注批次与报告不一致。");
        if (this.disposed || token !== this.read || this.hasPending()) return;
        this.original = doc;
        this.render();
        this.feedbackText(`原标注已校验 · ${file.name}`);
      } catch (error) {
        if (!this.disposed && token === this.read) this.feedbackText(formatError(error), true);
      }
    }

    dismissUnless(run: Run | null): void {
      if (this.currentRun === run) return;
      this.currentRun = null;
      this.feedback = null;
      panel.hidden = true;
      panel.replaceChildren();
    }

    show(run: Run): void {
      this.currentRun = run;
      panel.hidden = false;
      this.render();
      this.heading?.focus();
    }

    private render(): void {
      const run = this.currentRun;
      if (!run) return;
      this.heading = element("h2", `人工标注 · ${run.run_id}`);
      this.heading.tabIndex = -1;
      const title = element("div", undefined, "section-heading");
      title.append(this.heading, button("收起人工标注", () => {
        panel.hidden = true;
        document.getElementById("runs-heading")?.focus();
      }));
      this.feedback = element("p", this.original ? "原标注已校验。" : "请选择生成此报告时使用的原始标注。",
        "message");
      this.feedback.setAttribute("role", "status");
      const picker = element("input");
      picker.type = "file";
      picker.accept = ".json,application/json";
      picker.hidden = true;
      picker.addEventListener("change", () => {
        const file = picker.files?.item(0);
        picker.value = "";
        if (file) void this.readOriginal(file);
      });
      const toolbar = element("div", undefined, "toolbar");
      const exportButton = button("导出标注 JSON", () => void this.exportAnnotations());
      exportButton.disabled = !this.original;
      toolbar.append(button("打开原标注 JSON", () => picker.click()), picker, exportButton,
        button("放弃本次修改", () => {
          if (!this.hasPending() || !window.confirm("放弃本页的标注修改和重算跟踪吗？已下载的文件仍会保留。")) return;
          this.drafts.clear();
          this.exported = null;
          this.changed();
          this.render();
          this.feedbackText("本页草稿已放弃。");
        }));
      panel.replaceChildren(title, toolbar, this.feedback);
      panel.append(element("p",
        "只引用本次运行内的样本或动作行。Rust 复核通过后才会更新判断。新修订需要独立复核记录。",
        "meta"));
      const help = element("details", undefined, "definitions");
      help.append(element("summary", "如何重算并核对新报告"),
        element("p", "导出后用同一启动清单和数据集映射运行下方命令，将占位文件名替换为实际路径。仅使用与新修订匹配的独立复核。"),
        element("pre", "robot-failure-lens audit launches.json exported-annotations.json datasets.json reviews.json > updated-report.json"),
        element("p", "通过「打开本地报告」选择新报告。缺少匹配复核时，相关判断会保留为未知。"));
      panel.append(help);
      if (!this.original) return;
      let draft: Draft;
      try {
        const base = this.baseFor(run);
        draft = this.drafts.get(run.run_id) ?? {
          run, base, fields: { result: starter(base, "result"), intervention: starter(base, "intervention"), failure_stage: starter(base, "failure_stage") },
        };
      } catch (error) {
        this.feedbackText(formatError(error), true);
        return;
      }
      const author = element("input");
      author.type = "text";
      author.placeholder = "例如 reviewer-01";
      author.value = this.annotator;
      author.addEventListener("input", () => { this.annotator = author.value; if (this.hasPending()) this.changed(); });
      panel.append(label("本次标注人", author));
      panel.append(element("p", `原修订号 ${draft.base?.revision ?? "无"}。导出时保留旧记录并追加一个新修订。`, "meta"));
      const track = () => {
        this.drafts.set(run.run_id, draft);
        this.changed();
      };
      for (const field of fields) panel.append(this.renderField(draft, field, track));
    }

    private renderField(draft: Draft, field: Field, track: () => void): HTMLElement {
      const data = draft.fields[field];
      const group = element("fieldset", undefined, "annotation-field");
      group.append(element("legend", names[field]));
      const state = element("select");
      for (const [value, title] of options[field]) state.add(new Option(title, value));
      state.value = data.value;
      state.addEventListener("change", () => { data.value = state.value; track(); });
      const note = element("textarea");
      note.rows = 2;
      note.value = data.note;
      note.addEventListener("input", () => { data.note = note.value; track(); });
      group.append(label(`${names[field]}判断`, state), label(`${names[field]}备注`, note));
      const available = choices(draft.run);
      const refs = element("div", undefined, "annotation-refs");
      group.append(refs);
      const renderRefs = () => {
        const rows = data.evidence.map((item, index) => {
          const row = element("div", undefined, "annotation-ref");
          const source = element("select");
          if (!available.some(choice => choice.key === item.source)) {
            source.add(new Option(item.source ? "原引用来源不可用" : "请选择来源", item.source));
          }
          for (const range of available) source.add(new Option(range.label, range.key));
          source.value = item.source;
          const start = element("input");
          const end = element("input");
          const bounds = element("p", undefined, "meta");
          const updateBounds = () => {
            const selected = available.find(range => range.key === source.value);
            bounds.textContent = selected ? `本运行允许 [${selected.start}, ${selected.end_exclusive})`
              : source.value ? "当前运行没有此来源。" : "选择来源后显示可用范围。";
          };
          for (const input of [start, end]) {
            input.type = "text";
            input.inputMode = "numeric";
          }
          start.value = item.start;
          end.value = item.end;
          source.addEventListener("change", () => {
            item.source = source.value;
            item.start = start.value = "";
            item.end = end.value = "";
            updateBounds();
            track();
          });
          start.addEventListener("input", () => { item.start = start.value; track(); });
          end.addEventListener("input", () => { item.end = end.value; track(); });
          row.append(label("证据来源", source), label("开始（含）", start), label("结束（不含）", end),
            button("移除引用", () => { data.evidence.splice(index, 1); track(); renderRefs(); }), bounds);
          updateBounds();
          return row;
        });
        refs.replaceChildren(...rows);
      };
      renderRefs();
      const add = button(`添加${names[field]}证据`, () => {
        data.evidence.push({ source: "", start: "", end: "" });
        track();
        renderRefs();
        refs.lastElementChild?.querySelector("select")?.focus();
      });
      add.disabled = !available.length;
      group.append(add);
      if (!available.length) group.append(element("p", "本运行没有可用定位范围。", "meta"));
      return group;
    }

    private async exportAnnotations(): Promise<void> {
      if (this.exporting) return;
      if (!this.original || !this.hasPending()) {
        this.feedbackText("尚无可导出的标注修改。", true);
        return;
      }
      this.exporting = true;
      try {
        let exportFile = this.exported;
        if (exportFile?.revision !== this.revision) {
          const version = this.revision;
          const extra = [];
          const now = new Date().toISOString();
          for (const draft of this.drafts.values()) {
            const result = judgment(draft.run, "result", draft.fields.result);
            const intervention = judgment(draft.run, "intervention", draft.fields.intervention);
            const failure_stage = judgment(draft.run, "failure_stage", draft.fields.failure_stage);
            if (draft.base && fields.every(field =>
              JSON.stringify({ result, intervention, failure_stage }[field]) === JSON.stringify(draft.base?.[field]))) continue;
            extra.push({ run_id: draft.run.run_id, revision: (draft.base?.revision ?? 0) + 1,
              annotator_id: this.annotator.trim(), annotated_at: now, result, intervention, failure_stage });
          }
          if (!extra.length) {
            this.feedbackText("草稿与原标注一致，没有新增修订。");
            return;
          }
          const text = JSON.stringify({ ...this.original, annotations: [...this.original.annotations, ...extra] }, null, 2) + "\n";
          AuditReport.parseAnnotations(text);
          const bytes = new TextEncoder().encode(text);
          const hash = await AuditReport.sha256(bytes);
          if (this.disposed || version !== this.revision) {
            if (!this.disposed) this.feedbackText("导出期间草稿已变化。请重新导出。", true);
            return;
          }
          exportFile = { text, identity:{ size_bytes:bytes.byteLength,sha256:hash }, revision:version };
          this.exported = exportFile;
        }
        const url = URL.createObjectURL(new Blob([exportFile.text], { type:"application/json" }));
        const link = element("a");
        link.href = url;
        link.download = `${this.original.batch_id}-annotations.json`;
        document.body.append(link);
        link.click();
        link.remove();
        window.setTimeout(() => URL.revokeObjectURL(url), 2000);
        updateBanner();
        this.feedbackText("已导出原记录及新修订。请用 Rust audit 核对并重算，旧统计仍待更新。");
      } catch (error) {
        this.feedbackText(formatError(error), true);
      } finally {
        this.exporting = false;
      }
    }
  }
}
