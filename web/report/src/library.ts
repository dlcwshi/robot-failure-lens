// SPDX-License-Identifier: MPL-2.0

// Only the service injects this marker. Static builds have no API discovery.
(() => {
  if (!document.querySelector('meta[name="lens-api"][content="v1"]') || !/^https?:$/.test(location.protocol)) return;
  const find = <T extends HTMLElement = HTMLElement>(id: string) => document.getElementById(id) as T;
  const open = find("library-open");
  const library = find("library");
  const status = find("library-status");
  const list = find("dataset-list");
  const detail = find("dataset-detail");
  const password = find<HTMLInputElement>("secret");
  const name = find<HTMLInputElement>("dataset-name");
  const folder = find<HTMLInputElement>("folder");
  let token = "";
  let local = false;
  let active = false;
  let busy = false;
  let expiry = 0;
  let generation = 0;
  const explain:Record<number,string> = {
    400:"请核对目录、文件类型与 meta/info.json，确认数据为受支持的 v3.0 格式。",
    401:"登录失败或会话已失效。",403:"来源或模式不允许此操作。",404:"未找到此数据集。",
    408:"处理超时，请刷新列表核对状态。",409:"同名数据集已存在，或导入时文件发生变化。",
    413:"上传大小、文件数量或元数据超出限制。",429:"操作频繁或已有任务处理中，请稍后重试。",
    507:"已达数据集数量上限。",
  };
  function message(text:string, error=false):void {
    status.textContent=text;
    status.hidden=!text;
    status.classList.toggle("error",error);
  }
  function show():void {
    const comparing=active && !!token && !find("tasks-view").hidden && location.hash==="#compare" && !find("task-result").hidden;
    const historyPage=location.hash==="#reports";
    const taskPage=location.hash==="#tasks" || comparing;
    find("tasks-view").classList.toggle("comparing",comparing);
    if(!historyPage && !taskPage && location.hash!=="#datasets") active=false;
    const editing = active && (historyPage || taskPage || location.hash === "#datasets");
    find("admin-tag").textContent=historyPage?"私有历史快照":comparing?"私有任务对比":taskPage?"实验任务管理":"数据集管理";
    find("tasks-view").hidden=!taskPage;
    find("catalog-view").hidden=taskPage || historyPage;
    find("history-view").hidden=!historyPage;
    library.hidden=!editing;
    find("main").classList.toggle("managing",editing);
    find("admin-tag").hidden=!editing;
    open.textContent=editing ? "返回报告" : historyPage ? "管理历史快照" : taskPage ? "管理实验任务" : token ? "已登录 · 数据集" : "管理数据集";
    find("login-card").hidden=!!token;
    find("library-content").hidden=!token;
    if (!editing) password.value="";
  }
  function reset():void {
    window.clearTimeout(expiry);
    if(active && location.hash==="#compare") location.hash="tasks";
    token="";
    generation++;
    tasks.clear();
    archive.clear();
    password.value=name.value=folder.value="";
    list.replaceChildren();
    detail.replaceChildren();
    show();
  }
  async function request(path:string, data?:object):Promise<unknown> {
    const epoch=generation;
    const headers:Record<string,string>={"X-Lens":"1"};
    if(token) headers.Authorization="Bearer "+token;
    if(data && !(data instanceof FormData)) headers["Content-Type"]="application/json";
    const response=await fetch("/api/v1/"+path,{method:data?"POST":"GET",headers,redirect:"error",cache:"no-store",
      credentials:"omit",body:data instanceof FormData ? data : JSON.stringify(data)});
    const result:unknown=response.ok && response.status!==204 ? await response.json() : null;
    if(path!=="logout" && epoch!==generation) throw new Error("会话已结束。");
    if(!response.ok){
      if(response.status===401 && path!=="logout") reset();
      const taskErrors:Record<number,string>={
        400:"请核对 JSON 格式、重复键、启动清单的版本及批次 ID。",
        404:"找不到数据集、任务或已保存的报告。",
        409:"任务版本已变化，请从列表重新打开。",
        412:"数据集已变化或不可读，操作已停止。请在数据集详情核对文件。",
        413:"输入或报告超过限制，请核对文件大小和启动行数。",
        422:"请核对任务名称、等待时间、dataset_id 和批次。重算须保留原标注并追加更高修订。",
        507:"任务或快照数量已达上限，未覆盖原版本。"
      };
      throw new Error((path.startsWith("tasks") ? taskErrors[response.status] : undefined) ?? explain[response.status] ?? "服务未完成操作，请检查服务状态并刷新。");
    }
    return result;
  }
  async function perform(action:()=>Promise<void>):Promise<void> {
    if(busy) return;
    busy=true;
    library.setAttribute("aria-busy","true");
    message("处理中…");
    try { await action(); message(""); }
    catch(e) { message(e instanceof Error ? e.message : "服务不可用。",true); }
    finally {busy=false;library.removeAttribute("aria-busy");}
  }
  function line(parent:HTMLElement,tag:string,text:string,cls=""):HTMLElement {
    const item=document.createElement(tag);
    item.className=cls;
    item.textContent=text;
    parent.append(item);
    return item;
  }
  interface Dataset {id:string;name:string}
  interface RecordView extends Dataset {
    report:{version:string;episodes:number;files:number;bytes:number;issues:{episode:number;message:string}[]};
    changes:string[];
  }
  function render(data:RecordView):void {
    detail.replaceChildren();
    const {report,changes}=data;
    line(detail,"h2",data.name);
    const create=line(detail,"button","用此数据集创建任务","quiet");
    create.onclick=()=>{if(!busy && tasks.create(data.id)) location.hash="tasks";};
    line(detail,"p",report.version+" · "+report.episodes+" 个 Episode · "+report.files+" 个文件 · "+report.bytes+" 字节","meta");
    line(detail,"p",changes.length?"文件状态异常，以下为导入时快照。":"文件与导入时一致。",changes.length?"message error":"message");
    for(const change of changes) line(detail,"p",change,"change");
    line(detail,"h3","导入质检 · "+report.issues.length+" 条问题");
    for(const issue of report.issues) line(detail,"p","Episode "+issue.episode+" · "+issue.message,"issue");
    line(detail,"p","质检范围为 Rust locate 的结构与区间校验，不含画面判断。点击列表项可重新核对文件。","meta");
  }
  async function refresh():Promise<void> {
    list.replaceChildren();
    detail.replaceChildren();
    const items=await request("datasets") as Dataset[];
    tasks.datasets(items);
    if(!items.length) line(list,"p","暂无已导入的数据集。","meta");
    for(const item of items){
      const button=line(list,"button",item.name,"quiet");
      button.onclick=()=>void perform(async()=>{
        detail.replaceChildren();
        render(await request("datasets/"+encodeURIComponent(item.id)) as RecordView);
      });
    }
    line(detail,"p","从左侧列表选择数据集查看详情。","meta");
  }
  const archive=HistoryPanel.mount(request,perform);
  const tasks=TaskPanel.mount(request,perform,archive.refresh);
  open.hidden=false;
  open.onclick=()=>{
    active=library.hidden;
    if(active && location.hash!=="#tasks" && location.hash!=="#reports") location.hash="datasets";
    show();
  };
  window.addEventListener("hashchange",show);
  window.addEventListener("pagehide",reset);
  find("sign-in").onsubmit=event=>{
    event.preventDefault();
    void perform(async()=>{
      const value=password.value;
      password.value="";
      const login=await request("login",{password:value}) as {token:string;mode:string};
      token=login.token;
      local=login.mode==="local";
      find("mode").textContent=local?"本地目录索引":"服务器上传";
      find("dataset-label").textContent=local?"导入根目录下的相对路径":"数据集名称";
      find("folder-label").hidden=local;
      folder.required=!local;
      expiry=window.setTimeout(()=>{reset();message("会话已到期，请重新登录。");},1800000);
      show();
      await refresh();
      await tasks.refresh();
      await archive.refresh();
    });
  };
  find("sign-out").onclick=()=>{
    if(!tasks.canDiscard()) return;
    const expected=generation+1;
    const pending=request("logout",{}).catch(()=>{
      if(generation===expected && !token) message("本页凭据已清除，服务端退出未确认。",true);
    });
    reset();
    message("");
    void pending;
  };
  find("refresh-library").onclick=()=>void perform(refresh);
  find("import-dataset").onsubmit=event=>{
    event.preventDefault();
    void perform(async()=>{
      detail.replaceChildren();
      let data:unknown;
      if(local) data=await request("datasets",{name:name.value});
      else {
        const body=new FormData();
        body.append("name",name.value);
        for(const file of Array.from(folder.files ?? [])){
          const parts=file.webkitRelativePath.split("/");
          if(parts.length<2) throw new Error("请选择完整数据集目录。");
          body.append(parts.slice(1).join("/"),file);
        }
        data=await request("upload",body);
      }
      name.value=folder.value="";
      await refresh();
      render(data as RecordView);
    });
  };
  show();
})();
