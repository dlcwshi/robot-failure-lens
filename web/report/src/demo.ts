// SPDX-License-Identifier: MPL-2.0
namespace Demo {
  interface Practice {
    result: string;
    intervention: string;
    stage: string;
    note: string;
    frame: number;
    revision: number;
    edited: boolean;
  }
  // Only the built-in catalog reaches this module. No file, storage or export API.
  const practice = new Map<string, Practice>();
  const seconds = (frame: number) => (frame / Motion.fps).toFixed(2) + " s";

  export class Player {
    readonly root: HTMLElement;
    private readonly mode: Motion.Scenario;
    private readonly last: number;
    private frame: number;
    private animation: number | null = null;
    private readonly poses: ReturnType<typeof Motion.pose>[];
    private readonly play: HTMLButtonElement;
    private readonly slider: HTMLInputElement;
    private readonly canvas: HTMLCanvasElement;
    private readonly steps: NodeListOf<HTMLButtonElement>;

    constructor(private readonly run: AuditReport.Run) {
      this.mode = run.result.value === "completed" ? "transfer"
        : run.result.value === "failed" && run.failure_stage.value === "transport" ? "drop" : "approach";
      this.last = Motion.lastFrame(this.mode);
      this.frame = this.mode === "approach" ? 0 : 90;
      this.poses = Array.from({length:this.last + 1}, (_, frame) => Motion.pose(this.mode, frame));
      const template = document.querySelector<HTMLTemplateElement>("#demo-scene")!;
      this.root = template.content.firstElementChild!.cloneNode(true) as HTMLElement;
      this.play = this.root.querySelector(".play")!;
      this.slider = this.root.querySelector(".sim-frame")!;
      this.canvas = this.root.querySelector("canvas")!;
      this.steps = this.root.querySelectorAll(".sim-steps button");
      this.slider.max = String(this.last);
      this.root.querySelector(".sim-duration")!.textContent = seconds(this.last);
      if (this.mode === "approach") this.root.querySelector("figcaption")!.textContent = "合成模拟 · 仅演示接近";
      this.play.onclick = () => this.animation === null ? this.start() : this.pause();
      this.slider.oninput = () => this.seek(Number(this.slider.value));
      this.steps.forEach((button, i) => button.onclick = () => this.seek(this.frame + (i ? 1 : -1)));
      const pick = (event: PointerEvent) => {
        const rect = this.canvas.getBoundingClientRect();
        if (rect.width) this.seek(Math.round((event.clientX - rect.left) / rect.width * this.last));
      };
      this.canvas.onpointerdown = event => {
        this.canvas.setPointerCapture(event.pointerId);
        pick(event);
      };
      this.canvas.onpointermove = event => {
        if (this.canvas.hasPointerCapture(event.pointerId)) pick(event);
      };
      this.show(this.frame);
    }

    pause(): void {
      if (this.animation !== null) cancelAnimationFrame(this.animation);
      this.animation = null;
      this.play.textContent = "▶";
      this.play.setAttribute("aria-label", "播放模拟");
    }

    private start(): void {
      if (this.frame === this.last) this.show(0);
      const initial = this.frame, start = performance.now();
      this.play.textContent = "Ⅱ";
      this.play.setAttribute("aria-label", "暂停模拟");
      const tick = (now: number) => {
        if (!this.root.isConnected || this.animation === null) return;
        const next = Math.min(this.last, initial + Math.floor(Math.max(0, now - start) * Motion.fps / 1000));
        if (next !== this.frame) this.show(next);
        if (next === this.last) this.pause();
        else this.animation = requestAnimationFrame(tick);
      };
      this.animation = requestAnimationFrame(tick);
    }

    private seek(frame: number): void {
      this.pause();
      this.show(Math.max(0, Math.min(this.last, frame)));
    }

    private show(frame: number): void {
      this.frame = frame;
      const p = this.poses[frame]!;
      const transform = (selector: string, x:number, y:number, degrees = 0) =>
        this.root.querySelector(selector)!.setAttribute("transform", `translate(${x} ${y}) rotate(${degrees})`);
      transform(".upper", 145, 139, p.upper);
      transform(".forearm", p.elbowX, p.elbowY, p.forearm);
      transform(".elbow", p.elbowX, p.elbowY);
      transform(".tool", p.x, p.y);
      transform(".jaw-left", -p.gap, 0);
      transform(".jaw-right", p.gap, 0);
      transform(".cube", p.cubeX, p.cubeY);
      this.root.querySelector(".shadow")!.setAttribute("cx", String(p.cubeX));
      this.root.querySelector(".cable")!.setAttribute("d",
        `M123 149Q${p.elbowX - 80} ${p.elbowY - 33} ${p.elbowX} ${p.elbowY - 20}T${p.x} ${p.y - 25}`);
      this.slider.value = String(frame);
      this.slider.setAttribute("aria-valuetext", `模拟帧 ${frame} · ${seconds(frame)}`);
      this.root.querySelector(".sim-time")!.textContent = seconds(frame);
      this.root.querySelector(".frame-label")!.textContent = `模拟帧 ${frame} / ${this.last}`;
      this.steps[0]!.disabled = frame === 0;
      this.steps[1]!.disabled = frame === this.last;
      const output = this.root.querySelector(".trace-values")!;
      const heightValue = document.createElement("strong");
      heightValue.textContent = `高度 ${Math.round(p.height)}`;
      output.replaceChildren(heightValue, `开度 ${Math.round(2 * p.gap)}（示意值）`);
      const ctx = this.canvas.getContext("2d");
      if (!ctx) return;
      const {width, height} = this.canvas;
      ctx.clearRect(0, 0, width, height);
      ctx.lineWidth = 1;
      ctx.strokeStyle = "#dce4ec";
      for (const y of [20, 68, 116]) {
        ctx.beginPath(); ctx.moveTo(0, y); ctx.lineTo(width, y); ctx.stroke();
      }
      for (const key of ["height", "gap"] as const) {
        ctx.strokeStyle = key === "height" ? "#fa6626" : "#3779cb";
        ctx.lineWidth = 3;
        ctx.beginPath();
        this.poses.forEach((pose, i) => {
          const fraction = key === "height" ? pose.height / 65 : (pose.gap - 10) / 10;
          ctx.lineTo(i / this.last * width, 116 - fraction * 96);
        });
        ctx.stroke();
      }
      ctx.fillStyle = "#1c2936";
      ctx.fillRect(Math.min(width - 3, Math.round(frame / this.last * width)), 0, 3, height);
    }

    timeline(host: HTMLElement): void {
      const events: [number, string][] = [[0, "接近"], [32, "到达抓取点"]];
      if (this.mode !== "approach") {
        events.push([40, "闭合夹爪"], [60, "开始搬运"]);
        events.push(this.mode === "drop" ? [Motion.release * Motion.fps, "搬运掉落"] : [140, "到达放置点"]);
      }
      for (const [frame, name] of events) {
        const button = document.createElement("button");
        button.type = "button";
        button.className = "quiet event";
        const time = document.createElement("strong");
        time.textContent = seconds(frame);
        button.append(time, name);
        button.onclick = () => this.seek(frame);
        host.append(button);
      }
    }

    editor(host: HTMLElement, batch: string, stages: Record<string,string>): void {
      const key = JSON.stringify([batch, this.run.run_id]);
      const draft = practice.get(key) ?? {
        result:this.run.result.value, intervention:this.run.intervention.value,
        stage:this.run.failure_stage.value, note:"", frame:this.frame, revision:0, edited:false,
      };
      const state = document.createElement("p");
      state.className = "meta";
      state.setAttribute("role", "status");
      const status = () => {
        state.textContent = draft.edited ? "本页草稿 · 尚未记录" : draft.revision
          ? `演示修订 ${draft.revision} · 模拟帧 ${draft.frame}` : "可练习标注当前模拟帧。";
      };
      const changed = () => {
        draft.edited = true;
        practice.set(key, draft);
        status();
      };
      const field = (title:string, name:"result"|"intervention"|"stage", options:Record<string,string>) => {
        const label = document.createElement("label");
        const select = document.createElement("select");
        for (const [value, text] of Object.entries(options)) select.add(new Option(text, value));
        select.value = draft[name];
        select.onchange = () => { draft[name] = select.value; changed(); };
        label.append(title, select);
        host.append(label);
      };
      field("任务结果", "result", {completed:"完成", failed:"失败", unknown:"未知"});
      field("人工介入", "intervention", {none:"无介入", present:"有介入", unknown:"未知"});
      field("失败环节", "stage", stages);
      const note = document.createElement("textarea");
      note.setAttribute("aria-label", "演示备注");
      note.placeholder = "记录可见现象";
      note.value = draft.note;
      note.oninput = () => { draft.note = note.value; changed(); };
      const save = document.createElement("button");
      save.type = "button";
      save.className = "primary";
      save.textContent = "记录演示标注";
      save.onclick = () => {
        this.pause();
        draft.frame = this.frame;
        draft.revision++;
        draft.edited = false;
        practice.set(key, draft);
        status();
      };
      status();
      host.append(note, save, state);
    }
  }
}
