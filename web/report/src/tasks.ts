// SPDX-License-Identifier: MPL-2.0
namespace TaskPanel {
  type Attachment = "launches" | "annotations" | "reviews";
  type Inputs = Record<Attachment, string | null>;
  interface Draft extends Inputs {
    name: string; dataset: string; alias: string | null; wait_a: number; wait_b: number;
  }
  interface Entry { id: string; revision: number; ready: boolean }
  interface Saved extends Entry { draft: Draft }
  interface Output { snapshot_id:string; id: string; revision: number; report: string }

  function append(parent: HTMLElement, tag: string, text: string, cls = ""): HTMLElement {
    const node = document.createElement(tag);
    node.className = cls;
    node.textContent = text;
    parent.append(node);
    return node;
  }

  export function display(parent: HTMLElement, output: Output, historical=false): void {
    const report = AuditReport.parse(output.report);
    const batch = report.batch;
    const percent = new Intl.NumberFormat("zh-CN", {style:"percent", maximumFractionDigits:2});
    const rate = (value: number | null | undefined) => value == null ? "未知" : percent.format(value);
    append(parent, "h2", "批次 " + report.batch_id + " · 修订 " + output.revision);
    append(parent, "p", "启动总数 " + (batch.start_count ?? "未知") + " · 已观测 " + batch.observed_start_count +
      " · 完成 " + batch.completed_count + " · 自主完成 " + batch.autonomous_completed_count +
      " · 结果不明 " + batch.result_unknown_count);
    append(parent, "p", "任务完成率 " + rate(report.overview?.task_completion_rate) +
      " · 自主完成率 " + rate(batch.autonomous_completion_rate));
    const download = append(parent, "button", "下载完整报告 JSON", "quiet");
    download.onclick = () => {
      const link = document.createElement("a");
      link.href = URL.createObjectURL(new Blob([output.report], {type:"application/json"}));
      link.download = "audit-" + output.snapshot_id + ".json";
      link.click();
      window.setTimeout(() => URL.revokeObjectURL(link.href), 1000);
    };
    append(parent,"p","可在原报告入口打开下载的文件查看完整分析。请妥善保管私有报告。","meta");
    const compare=append(parent,"a","查看本任务实验对比","task-compare-link") as HTMLAnchorElement;
    compare.href="#compare";
    compare.hidden=historical;
    const chart=append(parent,"div","","task-chart");
    ReportView.taskComparison(chart,report);
    append(parent,"h3","运行与证据");
    for (const row of report.runs) {
      append(parent,"p",[row.run_id, row.conditions.variant + " 组", row.run_state,
        "结果 " + row.result.value, "介入 " + row.intervention.value, "证据 " + row.evidence_status,
        row.locate ? "Episode " + row.locate.episode_index : "无定位"].join(" · "));
    }
    append(parent,"h3","分析问题 · " + report.issues.length);
    for (const issue of report.issues) {
      append(parent,"p",[issue.run_id ?? "批次", issue.code, issue.file, issue.field, issue.detail].filter(Boolean).join(" · "),"issue");
    }
    parent.hidden = false;
    if(!historical) parent.scrollIntoView({block:"start"});
  }

  export function mount(request:(path:string, data?:object)=>Promise<unknown>,
                        perform:(action:()=>Promise<void>)=>Promise<void>, historyChanged:()=>Promise<void>) {
    const get = <T extends HTMLElement = HTMLElement>(id:string) => document.getElementById(id) as T;
    const field = (id:string) => get<HTMLInputElement>(id);
    const form = get<HTMLFormElement>("task-editor");
    const fields = get<HTMLFieldSetElement>("task-fields");
    const select = get<HTMLSelectElement>("task-dataset");
    const list = get("task-list");
    const result = get("task-result");
    const sources: Attachment[] = ["launches","annotations","reviews"];
    const labels = {launches:"启动清单",annotations:"人工标注",reviews:"证据复核"};
    let current: Saved | null = null;
    let dirty = false;
    let epoch = 0;
    const files: Inputs = {launches:null,annotations:null,reviews:null};
    const canDiscard = () => !dirty || window.confirm("放弃未保存的任务修改？");

    function hideResult(): void {
      result.hidden = true;
      result.replaceChildren();
    }
    function update(): void {
      hideResult();
      get("task-state").textContent = (current ? current.draft.name + " · 修订 " + current.revision : "新任务") +
        (dirty ? " · 未保存" : current ? (current.ready ? " · 已分析" : " · 已保存草稿") : "");
      field("analyze-task").disabled = dirty || !current?.draft.launches;
      field("show-task").disabled = dirty || !current?.ready;
      field("save-task").disabled = !dirty;
    }
    function change(): void {
      dirty = true;
      update();
    }
    function edit(saved:Saved|null, dataset=""): void {
      epoch++;
      current = saved;
      const draft = saved?.draft;
      form.reset();
      field("task-name").value = draft?.name ?? "";
      select.value = draft?.dataset ?? dataset;
      select.disabled = field("task-alias").disabled = !!draft?.launches;
      field("task-alias").value = draft?.alias ?? "";
      field("wait-a").value = String(draft?.wait_a ?? 200);
      field("wait-b").value = String(draft?.wait_b ?? 400);
      const host=get("task-files");
      host.replaceChildren();
      for (const key of sources) {
        files[key] = draft?.[key] ?? null;
        const row=append(host,"div","");
        const label=append(row,"label","");
        const text=append(label,"span",labels[key]+(files[key]===null?" · 未绑定":" · 已绑定，选择可替换"));
        const input=document.createElement("input");
        input.type="file";
        input.accept=".json,application/json";
        input.id="task-"+key;
        label.append(input);
        const remove=document.createElement("button");
        remove.type="button";
        remove.className="quiet";
        remove.textContent="移除";
        remove.onclick=()=>{
          input.value="";
          files[key]=null;
          text.textContent=labels[key]+" · 未绑定";
          change();
        };
        row.append(remove);
      }
      dirty = false;
      update();
    }

    function action(work:()=>Promise<void>): void {
      void perform(async()=>{
        fields.disabled=true;
        try { await work(); } finally { fields.disabled=false; }
      });
    }
    async function refresh(): Promise<void> {
      const items=await request("tasks") as (Entry & {name:string})[];
      list.replaceChildren();
      if (!items.length) append(list,"p","尚无任务。新建草稿后可绑定实际启动清单。","meta");
      for (const item of items) {
        const button=append(list,"button",item.name+" · "+item.id.slice(0,8)+" · "+(item.ready?"已分析":"草稿"),"quiet");
        button.onclick=()=>action(async()=>{
          if(canDiscard()) edit(await request("tasks/"+item.id) as Saved);
        });
      }
    }
    function create(dataset=""): boolean {
      if (fields.disabled || !canDiscard()) return false;
      edit(null,dataset);
      return true;
    }
    get("new-task").onclick=()=>create();
    form.oninput=change;
    form.onchange=change;
    form.onsubmit=event=>{
      event.preventDefault();
      action(async()=>{
        const sequence=epoch;
        const inputs={...files};
        for (const key of sources) {
          const file=field("task-"+key).files?.[0];
          if (file) {
            if (file.size>2*1024*1024) throw new Error(labels[key]+" 超过 2 MiB。");
            inputs[key]=new TextDecoder("utf-8",{fatal:true,ignoreBOM:true}).decode(await file.arrayBuffer());
          }
        }
        if(sequence!==epoch) return;
        const draft:Draft={...inputs,name:field("task-name").value,dataset:select.value,alias:field("task-alias").value || null,
          wait_a:field("wait-a").valueAsNumber,wait_b:field("wait-b").valueAsNumber};
        const saved=await request("tasks",{id:current?.id ?? null, revision:current?.revision ?? 0,draft}) as Saved;
        edit(saved);
        await refresh();
        await historyChanged();
      });
    };
    function showOutput(data:Output):void {
      display(result,data);
      const box=append(result,"section","","recalc");
      append(box,"h3","标注重算");
      append(box,"p","从历史快照下载报告和原标注，在离线报告中追加并导出修订。重算只使用本次提交的复核文件，缺少有效复核的判断保持未知。","meta");
      const input=(label:string,id:string)=>{
        const host=append(box,"label",label);
        const file=document.createElement("input");
        file.id=id;
        file.type="file";
        file.accept=".json,application/json";
        host.append(file);
        return file;
      };
      const annotations=input("追加修订后的完整标注","recalc-annotations");
      const reviews=input("本次证据复核（可选）","recalc-reviews");
      const start=append(box,"button","重算并保存新快照","primary");
      start.onclick=()=>action(async()=>{
        const old=epoch;
        const read=async(file?:File)=>{
          if(!file) return null;
          if(file.size>2*1024*1024) throw new Error("每份输入最多 2 MiB。");
          return new TextDecoder("utf-8",{fatal:true,ignoreBOM:true}).decode(await file.arrayBuffer());
        };
        const labels=await read(annotations.files?.[0]);
        if(!labels) throw new Error("请选择追加修订后的完整标注。");
        const proof=await read(reviews.files?.[0]);
        if(epoch!==old || dirty) return;
        const next=await request("tasks/"+data.id+"/"+data.revision+"/recalculate",
          {snapshot_id:data.snapshot_id,annotations:labels,reviews:proof}) as Output;
        const saved=await request("tasks/"+data.id) as Saved;
        if(next.id!==saved.id || next.revision!==saved.revision) throw new Error("任务已更新，请重新打开。");
        edit(saved);
        showOutput(next);
        await refresh();
        await historyChanged();
      });
    }
    function analyze(compute:boolean): void {
      action(async()=>{
        if (!current || dirty) return;
        hideResult();
        const path="tasks/"+current.id+"/"+current.revision+"/";
        const data=await request(path+(compute?"analyze":"report"),compute?{}:undefined) as Output;
        if(data.id!==current.id || data.revision!==current.revision) throw new Error("任务版本不匹配。");
        current.ready=true;
        update();
        showOutput(data);
        if(compute) {await refresh();await historyChanged();}
      });
    }
    get("analyze-task").onclick=()=>analyze(true);
    get("show-task").onclick=()=>analyze(false);
    window.addEventListener("beforeunload",event=>{
      if(dirty){event.preventDefault();event.returnValue=true;}
    });
    edit(null);
    return {
      create,refresh,canDiscard,
      clear(){ list.replaceChildren();select.replaceChildren();edit(null); },
      datasets(items:{id:string;name:string}[]){
        const id=select.value;
        select.replaceChildren(new Option("请选择数据集",""),...items.map(x=>new Option(x.name,x.id)));
        select.value=id;
      },
    };
  }
}
