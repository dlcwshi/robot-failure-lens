// SPDX-License-Identifier: MPL-2.0

declare const bundledAuditReport: string | null;
declare const demoAuditReports: readonly string[];

const ReportView = (() => {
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
  const variant = ui<HTMLSelectElement>("group-filter");
  const intervention = ui<HTMLSelectElement>("intervention-filter");
  const previousPage = ui<HTMLButtonElement>("previous-page");
  const nextPage = ui<HTMLButtonElement>("next-page");
  const reviewCurrent = ui<HTMLButtonElement>("review-current");
  const pageSize = 10;
  let pageNumber = 1;
  let reviewTarget: HTMLDetailsElement | null = null;
  const demoBatch = ui<HTMLSelectElement>("demo-batch");
  const backToDemo = ui("restore-demo");
  const sourceTag = ui("source-tag");
  const title = ui("page-title");
  const navigation = Array.from(document.querySelectorAll<HTMLAnchorElement>("nav a"));
  const pages = Array.from(document.querySelectorAll<HTMLElement>("[data-pages]"));
  const pageTitles = new Map([
    ["overview", "实验概览"], ["datasets", "数据集"], ["tasks", "实验任务"],
    ["review", "失败复核"], ["compare", "A/B 实验对比"], ["reports", "历史报告"],
  ]);

  type Source = "demo" | "bundled" | "local";

  interface State {
    source: Source;
    report: AuditReport.Report;
    issuesByRun: Map<string, AuditReport.Issue[]>;
  }
  let current: State | null = null;
  let activeGroup: AuditReport.Group | null = null;
  let linkedRuns: Set<string> | null = null;
  let linkedStage: Stage | undefined;
  let generation = 0;
  let selection: {row: AuditReport.Run; details: HTMLDetailsElement; demo: Demo.Player | null} | null = null;
  const workspace = ui("workspace");
  const tools = ui("review-tools");
  const focus = ui("review-focus");
  const dossier = ui<HTMLDetailsElement>("review-evidence");

  function pausePlayers(): void {
    selection?.demo?.pause();
    ReplayPanel.pause();
  }
  document.addEventListener("visibilitychange", () => { if (document.hidden) pausePlayers(); });

  function renderPage(): void {
    const hash = location.hash.slice(1);
    const page = pageTitles.has(hash) ? hash : "overview";
    title.textContent = page === "overview" && current?.source === "demo"
      ? "桌面抓放实验" : pageTitles.get(page)!;
    document.title = `Robot Failure Lens · ${title.textContent}`;
    for (const link of navigation) {
      if (link.hash === "#" + page) link.setAttribute("aria-current", "page");
      else link.removeAttribute("aria-current");
    }
    for (const section of pages) section.hidden = !section.dataset.pages!.split(" ").includes(page);
    pausePlayers();
    workspace.classList.toggle("review-layout", page === "review");
    ui("queue-heading").textContent = page === "review" ? "复核运行" : "运行记录";
    renderWorkspace();
  }

  window.addEventListener("hashchange", () => {
    renderPage();
    const target = reviewTarget;
    reviewTarget = null;
    if (location.hash === "#review" && target?.isConnected) {
      focusRun(target);
      return;
    }
    title.focus({ preventScroll: true });
    window.scrollTo(0, 0);
  });
  document.querySelector(".skip")!.addEventListener("click", event => {
    event.preventDefault();
    ui("main").focus();
  });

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
    const total = tally.start_count;
    const taskRate = report.overview?.task_completion_rate;
    metrics.replaceChildren(
      makeMetric("启动次数", show(total), `已观察 ${tally.observed_start_count} 次`,
        button("查看全部运行", () => jumpToRuns("all"))),
      makeMetric("任务完成率", taskRate === undefined ? "未提供" : rate(taskRate),
        `已完成 ${tally.completed_count} 次`, button("筛查已完成", () => jumpToRuns("completed"))),
      makeMetric("自主完成率", rate(tally.autonomous_completion_rate), `自主完成 ${tally.autonomous_completed_count} 次`),
      makeMetric("任务失败", String(tally.failed_count), "不含结果未知",
        button("筛查失败", () => jumpToRuns("failed"))),
      makeMetric("结果未知", String(tally.result_unknown_count), "计入启动次数",
        button("筛查结果未知", () => jumpToRuns("unknown"))),
      makeMetric("人工介入", String(tally.intervention_count), `介入未知 ${tally.intervention_unknown_count} 次`,
        button("筛查有介入", () => jumpToRuns("intervention"))),
    );
    const trend = report.overview?.trend;
    const chart = ui("outcomes");
    ui("window-label").textContent = trend?.length ? "按启动序号分段" : "";
    if (trend?.length) {
      chart.replaceChildren(CompletionTrend.draw(trend, rate));
    } else {
      const reason = trend === undefined ? "当前报告未提供趋势。"
        : total === null ? "启动总数未知，无法确认完整区间。"
        : total === 0 ? "当前批次没有启动记录。" : "缺少可确认的启动顺序或趋势数据。";
      chart.replaceChildren(el("p", "meta", reason));
    }
  }

  function readOnlyCard(heading: string, hint: string): HTMLElement {
    const card = el("div", "surface");
    card.append(el("h2", "", heading), el("p", "meta", hint));
    return card;
  }

  function renderReferences(report: AuditReport.Report): void {
    ui("report-info").replaceChildren(grid([
      ["报告版本", `audit_report v${report.schema_version}`], ["批次", report.batch_id],
      ["启动总数", report.batch.start_count], ["自主完成率", rate(report.batch.autonomous_completion_rate)],
    ]));

    const datasets = readOnlyCard("数据集引用", "仅列出当前报告引用的运行与数据集。");
    const coverage = readOnlyCard("证据状态", "按运行查看报告中的证据完整性。");
    const tasks = readOnlyCard("任务与起点", "当前报告的只读实验条件。");
    const parameters = readOnlyCard("组别与参数", "同一组存在不同设置时逐项列出。");
    for (const run of report.runs) {
      const ref = run.locate;
      datasets.append(referenceRow(run.run_id, ref ? `${ref.dataset_id} · Episode ${ref.episode_index}` : "无定位引用"));
      coverage.append(referenceRow(run.run_id, evidenceLabel[run.evidence_status]));
    }
    if (!report.runs.length) {
      datasets.append(el("p", "message", "当前报告没有运行记录。"));
      coverage.append(el("p", "message", "当前报告没有证据记录。"));
    }
    const scopes = new Map(report.groups.map(group => [scopeKey(group), group]));
    for (const group of scopes.values()) tasks.append(referenceRow(show(group.task_id),
      `起点 ${show(group.start_position_id)} · 版本 ${show(group.controller_version)}`));
    for (const group of report.groups) {
      const detail = el("details", "definitions");
      detail.append(el("summary", "", `${groupName(group.variant)} · ${scopeName(group)}`));
      for (const profile of group.profiles) detail.append(grid(conditions(profile.conditions)));
      if (!group.profiles.length) detail.append(el("p", "meta", "未提供组内条件。"));
      parameters.append(detail);
    }
    if (!report.groups.length) {
      tasks.append(el("p", "message", "当前报告没有任务分组。"));
      parameters.append(el("p", "message", "未提供分组参数。"));
    }
    ui("dataset-page").replaceChildren(datasets, coverage);
    ui("task-page").replaceChildren(tasks, parameters);
  }

  function referenceRow(label: string, value: string): HTMLElement {
    const row = el("div", "reference-row");
    row.append(el("strong", "", label), el("span", "", value));
    return row;
  }

  type Stage = AuditReport.Run["failure_stage"]["value"];
  type Drill = (group:AuditReport.Group, failures:boolean, stage?:Stage)=>void;
  function linkedIds(group:AuditReport.Group, failed:boolean, stage?:Stage): string[] | null {
    const data=group.breakdown;
    if(!data) return null;
    if(stage) return data.failure_stages.find(item=>item.stage===stage)?.run_ids ?? [];
    return failed ? data.failed_run_ids : data.run_ids;
  }

  function renderGroups(report: AuditReport.Report, host:HTMLElement, drill:Drill): void {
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
    const cards:HTMLElement[]=[];
    for(const {scope,comparison,groups:rows} of sections.values()) {
      const block=el("section","ab-block");
      const card=el("div","cohort");
      const heading=el("div","section-heading");
      heading.append(el("h2","","闭爪等待时间对照"));
      const comparable=comparison?.status==="comparable";
      heading.append(el("span",comparable?"pill good":"pill note",
        !comparison?"未提供判定":comparable?"可比较":"不可比较"));
      card.append(heading,el("p","meta","批次 "+show(report.batch_id)+" · "+scopeName(scope)));
      if(comparison?.status==="not_comparable") {
        const reason=comparison.reason===null?"报告未提供原因":comparisonLabel.get(comparison.reason)??comparison.reason;
        const fields=comparison.fields.map(k=>fieldLabel.get(k)??k);
        card.append(el("p","ab-warning",reason+(fields.length?" · "+fields.join("、"):"")));
      }
      const panels=el("div","group-grid");
      const conditionsPanel=el("div","cohort ab-conditions");
      conditionsPanel.append(el("h3","","实验条件"),grid([
        ["任务",scope.task_id],["起点",scope.start_position_id],["程序基线",scope.controller_version],
      ]));
      for(const group of rows) {
        const side=el("section","ab-side");
        side.dataset.variant=group.variant;
        const name=groupName(group.variant);
        const wait=group.variant==="A"?comparison?.close_wait_ms?.a:
          group.variant==="B"?comparison?.close_wait_ms?.b:undefined;
        const waits=Array.from(new Set(group.profiles.map(p=>p.conditions.close_wait_ms)));
        const waitLabel=wait!==undefined?wait+" ms":waits.map(n=>n===null?"未知":n+" ms").join(" / ");
        side.append(el("h4","",name+"　/　"+(waitLabel||"等待时间未知")));
        const values=el("div","ab-values");
        const metric=(label:string,n:number|null|undefined)=>{
          const box=el("div");
          box.append(el("strong","",n===undefined?"未提供":rate(n)),el("span","meta",label));
          if(comparable && n!=null) box.append(bar(n,1,label));
          return box;
        };
        values.append(metric("任务完成率",group.breakdown?.task_completion_rate),
          metric("自主完成率",group.autonomous_completion_rate));
        side.append(values,el("p","",group.completed_count+" 完成　"+group.failed_count+" 失败　"+group.result_unknown_count+" 结果未知"),
          el("p","meta",ratio(group)+" · 已观察 "+group.observed_start_count),
          el("p","meta","有介入 "+group.intervention_count+" · 介入未知 "+group.intervention_unknown_count));
        if(group.unresolved_membership.length) {
          side.append(el("p","ab-warning","归属影响分母 · "+group.unresolved_membership.join("、")));
        }
        const links=el("div","ab-links");
        links.append(drillLink("筛查 "+name,()=>drill(group,false),!group.observed_start_count),
          drillLink("查看 "+group.failed_count+" 次失败 →",()=>drill(group,true),!group.failed_count));
        side.append(links);
        panels.append(side);
        const details=el("details");
        details.append(el("summary","",name+" · 查看组内实际条件"));
        for(const profile of group.profiles) {
          details.append(el("p","meta","已观察 "+profile.observed_start_count+" 次"),grid(conditions(profile.conditions)));
        }
        if(!group.profiles.length) details.append(el("p","meta","未提供组内条件。"));
        conditionsPanel.append(details);
      }
      card.append(panels);
      const delta=comparison?.difference_b_minus_a;
      if(delta) {
        const pp=new Intl.NumberFormat("zh-CN",{maximumFractionDigits:3,signDisplay:"exceptZero"});
        card.append(el("p","ab-delta","B 组 − A 组　任务完成率 "+pp.format(delta.task_completion_pp)+
          " 个百分点　·　自主完成率 "+pp.format(delta.autonomous_completion_pp)+" 个百分点"));
      }
      card.append(el("p","meta","仅描述本批次的观察结果，不能据此判断失败原因。"));
      const lower=el("div","ab-lower");
      const dist=el("section","cohort");
      dist.append(el("h3","","失败分布"),el("p","meta","仅含结果为失败的运行 · 按可见环节计次 · 点击次数复核"));
      if(rows.some(g=>!g.breakdown)) dist.append(el("p","message","部分组未提供环节分布。可用新版 Rust 重新分析。"));
      const stages=new Set(rows.flatMap(g=>g.breakdown?.failure_stages.map(s=>s.stage)??[]));
      for(const stage of stages) {
        const line=el("div","ab-stage");
        line.append(el("span","",stage==="not_applicable"?"标为不适用":stageLabel[stage]));
        const bars=el("div","ab-bars");
        for(const group of rows) {
          const bucket=group.breakdown?.failure_stages.find(s=>s.stage===stage);
          if(!bucket) continue;
          const link=drillLink("",()=>drill(group,true,stage),!bucket.count);
          link.dataset.variant=group.variant;
          link.dataset.stage=stage;
          link.setAttribute("aria-label",groupName(group.variant)+" "+stageLabel[stage]+" "+bucket.count+" 次失败");
          link.append(el("span","",group.variant==="unknown"?"未知":group.variant),
            bar(bucket.count,report.batch.failed_count||1,stageLabel[stage]),el("b","",String(bucket.count)));
          bars.append(link);
        }
        line.append(bars);
        dist.append(line);
      }
      lower.append(dist,conditionsPanel);
      block.append(card,lower);
      cards.push(block);
    }
    host.replaceChildren(...(cards.length?cards:[el("p","muted","报告中没有分组或 A/B 比较记录。")]));
  }

  function bar(value:number,max:number,label:string):HTMLProgressElement {
    const node=el("progress");
    node.max=max;
    node.value=value;
    node.setAttribute("aria-label",label);
    return node;
  }
  function drillLink(label:string,click:()=>void,disabled:boolean):HTMLButtonElement {
    const node=el("button","ab-link",label);
    node.type="button";
    node.disabled=disabled;
    node.onclick=click;
    return node;
  }
  function taskComparison(host:HTMLElement,report:AuditReport.Report):void {
    const chart=el("div");
    const review=el("section","task-drill");
    review.tabIndex=-1;
    host.append(chart,review);
    renderGroups(report,chart,(group,failed,stage)=>{
      const links=linkedIds(group,failed,stage);
      const ids=links && new Set(links);
      const rows=report.runs.filter(row=>ids?ids.has(row.run_id):
        scopeKey(row.conditions)===scopeKey(group) && row.conditions.variant===group.variant &&
        (!failed || row.result.value==="failed"));
      review.replaceChildren(el("h3","","只读复核 · "+groupName(group.variant)+" · "+
        (stage?stageLabel[stage]:failed?"失败":"全部运行")),el("p","meta",scopeName(group)));
      for(const row of rows) {
        const item=el("details");
        item.append(el("summary","",row.run_id+" · "+resultLabel[row.result.value]+" · "+stageLabel[row.failure_stage.value]));
        item.ontoggle=()=>{
          if(item.open && item.childElementCount===1) {
            item.append(runBody(row,report.issues.filter(i=>i.run_id===row.run_id),undefined,true));
          }
        };
        review.append(item);
      }
      review.focus();
      review.scrollIntoView({block:"start"});
    });
  }

  function conditions(item: AuditReport.Conditions): Array<[string, string | number | null]> {
    return [
      ["实验设置", item.setup_id], ["相机设置", item.camera_setup_id], ["标定", item.calibration_id],
      ["闭爪等待时间", item.close_wait_ms === null ? null : `${item.close_wait_ms} 毫秒`],
    ];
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
    run: AuditReport.Run, readOnly = false,
  ): HTMLElement {
    const card = el("div", "decision");
    card.append(el("h4", "", `${title} · ${value}`));
    if (item.note !== null) card.append(el("p", "", item.note));
    if (item.review_source !== null) card.append(el("p", "meta", `复核来源 · ${item.review_source}`));
    if (item.evidence.length) {
      for (const evidence of item.evidence) {
        const detail = clips(evidence);
        if (!readOnly && current?.source !== "demo" && ReplayPanel.canOpen(run, evidence)) {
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

  function resultPill(row: AuditReport.Run): HTMLElement {
    const result = row.result.value;
    const color = result === "completed" ? "good" : result === "failed" ? "problem" : "note";
    return el("span", "pill " + color, resultLabel[result]);
  }

  function focusRun(details: HTMLDetailsElement): void {
    details.open = true;
    details.querySelector("summary")!.focus({preventScroll:true});
    window.scrollTo(0, 0);
  }

  function reviewRun(details: HTMLDetailsElement): void {
    if (location.hash === "#review") focusRun(details);
    else {
      reviewTarget = details;
      location.hash = "review";
    }
  }

  function renderWorkspace(): void {
    const review = workspace.classList.contains("review-layout");
    focus.hidden = !review;
    tools.hidden = dossier.hidden = !review || !selection;
    tools.replaceChildren();
    ui("review-body").replaceChildren();
    ui("review-identity").replaceChildren();
    ui("simulation").replaceChildren();
    const guide = ui("review-guidance");
    guide.textContent = "没有可选运行，请调整队列筛选条件。";
    if (!selection || !current) return;
    const {row, demo, details} = selection;
    if (!review) {
      if (demo) ui("review-summary").prepend(demo.root);
      return;
    }
    const identity = ui("review-identity");
    identity.append(el("strong", "", row.run_id), el("span", "", groupName(row.conditions.variant)), resultPill(row));
    const timeline = el("section", "surface timeline");
    const editor = el("section", "surface practice");
    const info = el("p", "meta", `${interventionLabel[row.intervention.value]} · 证据${evidenceLabel[row.evidence_status]}`);
    if (demo) {
      ui("simulation").append(demo.root);
      guide.textContent = "模拟时间与曲线仅作交互示意，不能用作原片证据。";
      timeline.append(el("h2", "", "模拟时间线"));
      demo.timeline(timeline);
      editor.append(el("h2", "", "人工标注练习"));
      demo.editor(editor, demoBatch.value, stageLabel);
      editor.append(el("p", "meta", "仅本页有效，刷新清除。不导出、不重算，不影响原报告。"));
    } else {
      guide.textContent = ReplayPanel.canOpen(row)
        ? "导入本次回放 JSON 和匹配的原片，按浏览器实际呈现帧定位。"
        : "没有可用的定位信息。请核对证据和运行问题。";
      ReplayPanel.prepare(row);
      timeline.append(el("h2", "", "证据定位"));
      for (const [label, field] of [["任务结果", row.result], ["人工介入", row.intervention], ["失败环节", row.failure_stage]] as const) {
        for (const clip of field.evidence) {
          const ref = clip.reference;
          const origin = ref.source === "video_samples" ? `${ref.camera_key} 样本` : "动作行";
          const jump = button(`${label} · ${clipLabel[clip.status]}`, () => ReplayPanel.open(row, clip));
          jump.disabled = !ReplayPanel.canOpen(row, clip);
          jump.classList.add("event");
          jump.setAttribute("aria-controls", "replay-panel");
          jump.append(el("span", "meta", `${origin} ${range(ref)}`));
          timeline.append(jump);
        }
      }
      if (!timeline.querySelector("button")) timeline.append(el("p", "meta", "本次运行没有证据引用。"));
      const edit = button("编辑人工标注", () => AnnotationPanel.open(row));
      edit.setAttribute("aria-controls", "annotation-panel");
      edit.className = "primary";
      editor.append(el("h2", "", "人工标注"), el("p", "", `原修订 · ${row.annotation_revision ?? "无"}`),
        edit, el("p", "meta", "核对原标注，导出新修订后用 Rust audit 重算。"));
    }
    timeline.append(info);
    tools.append(timeline, editor);
    const body = runBody(row, current.issuesByRun.get(row.run_id) ?? []);
    ui("review-body").append(body);
    details.querySelector("summary")!.setAttribute("aria-current", "true");
  }

  function selectRun(row: AuditReport.Run, details: HTMLDetailsElement): void {
    if (!details.isConnected || !current) return;
    if (selection?.details === details) return;
    selection?.demo?.pause();
    selection?.details.classList.remove("selected");
    selection?.details.querySelector("summary")?.removeAttribute("aria-current");
    const demo = current.source === "demo" ? new Demo.Player(row) : null;
    selection = {row, details, demo};
    dossier.open = false;
    ReplayPanel.dismissUnless(row);
    AnnotationPanel.dismissUnless(row);
    details.classList.add("selected");
    const summary = ui("review-summary");
    const caption = el("div", "run-caption");
    caption.append(el("strong", "", row.run_id), el("span", "", groupName(row.conditions.variant)),
      resultPill(row), el("span", "", stageLabel[row.failure_stage.value]));
    summary.replaceChildren();
    if (demo) {
      summary.append(caption);
    } else {
      summary.append(caption, grid([
        ["数据集", row.locate?.dataset_id ?? null], ["Episode", row.locate?.episode_index ?? null],
        ["证据状态", evidenceLabel[row.evidence_status]], ["启动时间", row.started_at],
      ]));
      if (ReplayPanel.canOpen(row)) {
        const open = button("载入本次回放", () => ReplayPanel.open(row));
        open.setAttribute("aria-controls", "replay-panel");
        summary.append(open);
      } else {
        summary.append(el("p", "meta", "缺少有效的定位信息，无法打开回放。"));
      }
    }
    reviewCurrent.disabled = false;
    reviewCurrent.onclick = () => reviewRun(details);
    renderWorkspace();
  }

  function runCard(row: AuditReport.Run, issues: AuditReport.Issue[]): HTMLDetailsElement {
    const details = el("details", "run");
    const summary = el("summary");
    summary.append(el("span", "run-id", row.run_id),
      el("span", "", groupName(row.conditions.variant)), resultPill(row),
      el("span", "", interventionLabel[row.intervention.value]),
      el("span", "stage", stageLabel[row.failure_stage.value]),
      el("span", "evidence", "证据" + evidenceLabel[row.evidence_status]));
    details.addEventListener("click", event => {
      if (event.target instanceof Element && event.target.closest("summary,button")) selectRun(row, details);
    }, true);
    summary.addEventListener("click", event => {
      if (!workspace.classList.contains("review-layout")) return;
      event.preventDefault();
      if (window.matchMedia("(max-width: 900px)").matches) {
        focus.focus({preventScroll:true});
        focus.scrollIntoView({block:"start"});
      }
    });
    details.append(summary, runBody(row, issues, details));
    return details;
  }

  function runBody(row: AuditReport.Run, issues: AuditReport.Issue[], details?: HTMLDetailsElement, readOnly = false): HTMLElement {
    const body = el("div", "run-body");
    const context = el("div", "pills");
    context.append(el("span", "pill", stateLabel[row.run_state]));
    if (issues.length) context.append(el("span", "pill note", `${issues.length} 条问题`));
    if (details) context.append(button("复核此运行", () => reviewRun(details)));
    body.append(context);
    const condition = row.conditions;
    body.append(grid([
      ["任务", condition.task_id], ["起点", condition.start_position_id], ["程序版本", condition.controller_version],
      ...conditions(condition),
      ["启动时间", row.started_at], ["启动清单行（零基）", row.input_rows.join("、")],
      ["证据完整性", evidenceLabel[row.evidence_status]], ["跨来源对齐", alignmentLabel[row.cross_source_alignment]],
      ["证据复核来源", row.evidence_review_source], ["标注修订", row.annotation_revision],
      ["绑定的数据集", row.locate?.dataset_id ?? null], ["绑定的 Episode", row.locate?.episode_index ?? null],
    ]));
    if (!readOnly && current?.source !== "demo" && ReplayPanel.canOpen(row)) {
      const open = button("查看视频与动作", () => ReplayPanel.open(row));
      open.setAttribute("aria-controls", "replay-panel");
      body.append(open);
    }
    if (!readOnly && current?.source !== "demo") {
      const edit = button("编辑人工标注", () => AnnotationPanel.open(row));
      edit.setAttribute("aria-controls", "annotation-panel");
      body.append(edit);
    }
    body.append(
      decision("任务结果", resultLabel[row.result.value], row.result, row, readOnly),
      decision("人工介入", interventionLabel[row.intervention.value], row.intervention, row, readOnly),
      decision("失败环节", stageLabel[row.failure_stage.value], row.failure_stage, row, readOnly),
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
    return body;
  }

  function clearFilters(): void {
    activeGroup = null;
    linkedRuns=null;
    linkedStage=undefined;
    search.value = "";
    filter.value = variant.value = intervention.value = "all";
    pageNumber = 1;
  }

  function jumpToRuns(value: string, group: AuditReport.Group | null = null, stage?:Stage): void {
    clearFilters();
    if (group) {
      activeGroup = group;
      const ids=linkedIds(group,value==="failed",stage);
      linkedRuns=ids && new Set(ids);
      linkedStage=stage;
      variant.value = group.variant;
      location.hash = "review";
    }
    if (value === "intervention") intervention.value = "present";
    else filter.value = value;
    renderRuns();
    if (!group) runHeading.focus();
  }

  function renderRuns(): void {
    if (!current) return;
    const { report, issuesByRun } = current;
    const query = search.value.trim().toLowerCase();
    const group = activeGroup;
    const matches = report.runs.filter(row => {
      if (linkedRuns && !linkedRuns.has(row.run_id)) return false;
      if (group && scopeKey(row.conditions) !== scopeKey(group)) return false;
      if (variant.value !== "all" && row.conditions.variant !== variant.value) return false;
      if (intervention.value !== "all" && row.intervention.value !== intervention.value) return false;
      if (!row.run_id.toLowerCase().includes(query)) return false;
      if (filter.value === "issues") return !!issuesByRun.get(row.run_id)?.length;
      return filter.value === "all" || row.result.value === filter.value;
    });
    const scopeStatus = ui("scope-status");
    scopeStatus.hidden = !group;
    scopeStatus.textContent = group ? `限定范围 · ${scopeName(group)}${linkedStage?" · "+stageLabel[linkedStage]:""}` : "";
    const pages = Math.ceil(matches.length / pageSize);
    pageNumber = Math.max(1, Math.min(pageNumber, pages));
    const start = (pageNumber - 1) * pageSize;
    const rows = matches.slice(start, start + pageSize);
    previousPage.disabled = pageNumber <= 1;
    nextPage.disabled = pageNumber >= pages;
    ui("run-count").textContent = String(matches.length);
    runStatus.textContent = pages ? `匹配 ${matches.length} / ${report.runs.length} 条 · 第 ${pageNumber} / ${pages} 页`
      : `匹配 0 / ${report.runs.length} 条`;
    const cards = rows.map(row => runCard(row, issuesByRun.get(row.run_id) ?? []));
    runs.replaceChildren(...cards);
    const index = Math.max(0, rows.findIndex(row => row.result.value === "failed"));
    const selected = rows[index];
    const card = cards[index];
    if (selected && card) selectRun(selected, card);
    else {
      selection?.demo?.pause();
      selection = null;
      ReplayPanel.dismissUnless(null);
      AnnotationPanel.dismissUnless(null);
      renderWorkspace();
      runs.append(el("p", "message", "没有符合当前条件的运行。"));
      ui("review-summary").replaceChildren(el("p", "meta", "没有可选运行。"));
      reviewCurrent.disabled = true;
      reviewCurrent.onclick = null;
    }
  }

  function resetReport(): number {
    const token = ++generation;
    selection?.demo?.pause();
    selection = null;
    current = null;
    ReplayPanel.reset();
    AnnotationPanel.setReport(null);
    view.hidden = true;
    clearFilters();
    reviewTarget = null;
    reviewCurrent.disabled = true;
    reviewCurrent.onclick = null;
    previousPage.disabled = nextPage.disabled = true;
    inputDetails.open = false;
    for (const node of [metrics, groups, runs, inputs, batchIssues, batchId, runStatus]) node.replaceChildren();
    for (const id of ["outcomes", "window-label", "run-count", "scope-status", "review-summary", "review-guidance", "dataset-page", "task-page", "report-info"]) {
      ui(id).replaceChildren();
    }
    sourceTag.textContent = "未载入";
    sourceTag.removeAttribute("data-source");
    demoBatch.hidden = true;
    backToDemo.hidden = false;
    sample.hidden = included === null;
    status.textContent = "";
    error.hidden = true;
    error.textContent = "";
    status.hidden = false;
    renderPage();
    return token;
  }

  function failLoad(problem: unknown, preserveReport = false): void {
    if (!preserveReport) status.hidden = true;
    error.textContent = problem instanceof Error ? problem.message : "无法读取报告。";
    error.hidden = false;
  }

  function load(report: AuditReport.Report, label: string, source: Source): void {
    const issuesByRun = new Map(report.runs.map(row => [row.run_id, [] as AuditReport.Issue[]]));
    const outside: AuditReport.Issue[] = [];
    for (const issue of report.issues) {
      const list = issue.run_id === null ? undefined : issuesByRun.get(issue.run_id);
      if (list) list.push(issue);
      else outside.push(issue);
    }
    current = { report, issuesByRun, source };
    const demo = source === "demo";
    sourceTag.dataset.source = source;
    sourceTag.textContent = demo ? "演示数据" : source === "local" ? "本地报告" : "内置报告";
    demoBatch.hidden = !demo;
    backToDemo.hidden = demo;
    sample.hidden = included === null || source === "bundled";
    AnnotationPanel.setReport(demo ? null : report);
    renderBatch(report);
    renderGroups(report,groups,(group,failed,stage)=>jumpToRuns(failed?"failed":"all",group,stage));
    renderRuns();
    renderReferences(report);
    batchIssues.replaceChildren(showIssues(outside, "报告未记录批次或未归属问题。"));
    inputs.replaceChildren(grid([
      ["启动清单", report.inputs.launch_manifest], ["标注文件", report.inputs.annotations],
      ["数据集映射", report.inputs.datasets], ["复核文件", report.inputs.reviews],
    ]));
    status.textContent = label;
    renderPage();
    view.hidden = false;
  }

  function replaceReport(text: string, label: string, source: Source): void {
    const parsed = AuditReport.parse(text);
    const awaiting = AnnotationPanel.hasPending();
    if (awaiting && (source !== "local" || !AnnotationPanel.canReplace(parsed))) {
      throw new Error("新文件与当前导出的标注或批次不匹配，或仍有未导出修改。当前报告和草稿已保留。");
    }
    resetReport();
    load(parsed, awaiting ? `${label} · 已打开重算报告` : label, source);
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
      if (token === generation) replaceReport(content, `当前报告 · ${file.name}`, "local");
    } catch (e) {
      if (token === generation) {
        if (!preserve) resetReport();
        failLoad(e, preserve);
      }
    }
  }

  const included = typeof bundledAuditReport === "string" ? bundledAuditReport : null;
  function showBuiltIn(source: "demo" | "bundled"): void {
    ++generation;
    const preserve = AnnotationPanel.hasPending();
    try {
      const content = source === "demo" ? demoAuditReports[demoBatch.selectedIndex] : included;
      if (!content) throw new Error("无法载入内置报告。请检查构建目录中的 sample.js。");
      replaceReport(content, source === "demo" ? "合成抓放记录 · 模拟回放" : "当前报告 · 内置报告", source);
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
  demoBatch.add(new Option("桌面抓放 · 百次启动", "desktop"));
  demoBatch.add(new Option("对照 · 四次启动", "complete"));
  demoBatch.add(new Option("对照 · 启动总数未知", "partial"));
  demoBatch.addEventListener("change", () => showBuiltIn("demo"));
  backToDemo.addEventListener("click", () => showBuiltIn("demo"));
  sample.addEventListener("click", () => showBuiltIn("bundled"));
  function refreshMatches(event:Event): void {
    if(event.target===variant || event.target===filter) {
      linkedRuns=null;
      linkedStage=undefined;
    }
    pageNumber = 1;
    renderRuns();
  }
  search.addEventListener("input", refreshMatches);
  for (const field of [variant, intervention, filter]) field.addEventListener("change", refreshMatches);
  for (const control of [previousPage, nextPage]) {
    control.addEventListener("click", () => {
      pageNumber += control === nextPage ? 1 : -1;
      renderRuns();
      runHeading.focus();
    });
  }
  ui("clear-filters").addEventListener("click", () => {
    clearFilters();
    renderRuns();
  });
  showBuiltIn(included === null ? "demo" : "bundled");
  return {taskComparison};
})();
