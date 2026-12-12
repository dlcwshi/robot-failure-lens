// SPDX-License-Identifier: MPL-2.0
namespace HistoryPanel {
  interface Snapshot {
    id:string; task_id:string; revision:number; name:string; dataset:string; dataset_name:string;
    batch_id:string; created:string|null; event:"analysis"|"legacy"|"recalculation";
    parent:string|null; sha256:string;
  }
  interface Detail extends Snapshot {
    alias:string; wait_a:number; wait_b:number; report:string; annotations:string;
    current_revision:number|null; source_changed:boolean;
  }
  const events={analysis:"分析",legacy:"旧库迁入",recalculation:"标注重算"};
  function line(parent:HTMLElement,tag:string,text:string,style=""):HTMLElement {
    const node=document.createElement(tag);
    node.textContent=text;
    node.className=style;
    parent.append(node);
    return node;
  }
  export function mount(request:(path:string)=>Promise<unknown>,perform:(action:()=>Promise<void>)=>Promise<void>){
    const batch=document.getElementById("history-batch") as HTMLSelectElement;
    const search=document.getElementById("history-search") as HTMLInputElement;
    const list=document.getElementById("history-list")!;
    const detail=document.getElementById("history-detail")!;
    let rows:Snapshot[]=[];
    let epoch=0;

    function render(item:Detail):void {
      detail.replaceChildren();
      line(detail,"h2",item.name+" · "+events[item.event]);
      line(detail,"p",item.created??"原分析时间未记录","meta");
      line(detail,"p","快照 "+item.id+" · 报告 SHA-256 "+item.sha256,"meta");
      if(item.parent) line(detail,"p","重算来源 "+item.parent,"meta");
      line(detail,"p","任务 "+item.task_id+" · 修订 "+item.revision+" · A / B 等待 "+item.wait_a+" / "+item.wait_b+" ms");
      line(detail,"p","数据集 "+item.dataset_name+" · "+item.alias+" · "+item.dataset,"meta");
      if(item.current_revision!==item.revision) {
        line(detail,"p",item.current_revision===null?"当前任务已不可用。":"任务已修改，当前修订 "+item.current_revision+"。","message error");
      }
      line(detail,"p",item.source_changed?"源数据已变化、缺失或不可读取。下方保留原分析结果。":"文件摘要与导入时一致。",item.source_changed?"message error":"message");
      const download=line(detail,"button","下载原标注 JSON","quiet");
      download.onclick=()=>{
        const link=document.createElement("a");
        link.href=URL.createObjectURL(new Blob([item.annotations],{type:"application/json"}));
        link.download="annotations-"+item.id+".json";
        link.click();
        window.setTimeout(()=>URL.revokeObjectURL(link.href),1000);
      };
      const host=line(detail,"section","","snapshot-result");
      TaskPanel.display(host,{id:item.task_id,revision:item.revision,report:item.report,snapshot_id:item.id},true);
      detail.scrollIntoView({block:"start"});
    }
    function filter():void {
      epoch++;
      detail.replaceChildren();
      list.replaceChildren();
      const query=search.value.trim().toLowerCase();
      for(const row of rows) {
        if(batch.value && row.batch_id!==batch.value) continue;
        if(![row.name,row.task_id,row.dataset_name,row.dataset,row.id,row.batch_id].some(x=>x.toLowerCase().includes(query))) continue;
        const button=line(list,"button",row.name+" · "+row.batch_id+" · "+events[row.event],"quiet");
        line(button,"span",(row.created??"时间未知")+" · v"+row.revision+" · "+row.id.slice(0,10),"meta");
        button.onclick=()=>void perform(async()=>{
          const token=++epoch;
          detail.replaceChildren();
          const value=await request("history/"+row.id) as Detail;
          if(token!==epoch) return;
          if(value.id!==row.id || value.sha256!==row.sha256) throw new Error("快照身份不匹配，请刷新。");
          render(value);
        });
      }
      if(!list.children.length) line(list,"p","没有匹配的历史快照。","meta");
      line(detail,"p","选择快照查看当时的结果、输入状态和证据。","meta");
    }
    async function refresh():Promise<void>{
      const items=await request("history") as Snapshot[];
      rows=items;
      const selected=batch.value;
      const batches=new Set(items.map(row=>row.batch_id));
      batch.replaceChildren(new Option("全部批次",""),...Array.from(batches,id=>new Option(id,id)));
      if(batches.has(selected)) batch.value=selected;
      filter();
    }
    batch.onchange=filter;
    search.oninput=filter;
    document.getElementById("refresh-history")!.onclick=()=>void perform(refresh);
    return {refresh,clear(){
      epoch++;
      rows=[];
      search.value="";
      batch.replaceChildren();
      list.replaceChildren();
      detail.replaceChildren();
    }};
  }
}
