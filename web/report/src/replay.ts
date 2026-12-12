// SPDX-License-Identifier: MPL-2.0

namespace ReplayPanel {
  type Run = AuditReport.Run;
  type Evidence = AuditReport.Evidence;
  type Location = AuditReport.Location;
  type Camera = AuditReport.Camera;
  type Bundle = AuditReport.Replay;
  type Span = { start: number; end_exclusive: number };

  interface PickedMedia {
    file: File;
    digest?: Promise<string>;
  }

  const panel = document.getElementById("replay-panel")!;
  const savedBundles = new Map<string, Bundle>();
  let original: PickedMedia | null = null;
  let current: ReplaySession | null = null;

  function node<K extends keyof HTMLElementTagNameMap>(tag: K, content?: string): HTMLElementTagNameMap[K] {
    const element = document.createElement(tag);
    if (content !== undefined) element.textContent = content;
    return element;
  }

  function statusNode(): HTMLElement {
    const element = node("p");
    element.className = "message";
    element.setAttribute("role", "status");
    return element;
  }

  function label<T extends HTMLElement>(title: string, control: T): HTMLLabelElement {
    const wrapper = node("label", title);
    wrapper.append(control);
    return wrapper;
  }

  function fileInput(accept: string): HTMLInputElement {
    const input = node("input");
    input.type = "file";
    input.accept = accept;
    return input;
  }

  function button(text: string, handler: () => void): HTMLButtonElement {
    const result = node("button", text);
    result.type = "button";
    result.className = "quiet";
    result.addEventListener("click", handler);
    return result;
  }

  function contains(outer: Span, inner: Span): boolean {
    return inner.start < inner.end_exclusive && outer.start <= inner.start && inner.end_exclusive <= outer.end_exclusive;
  }

  export function canOpen(run: Run, clip?: Evidence): boolean {
    const location = run.location;
    if (!location?.cameras.length || run.locate?.episode_index !== location.episode_index
      || run.locate.locate_schema_version !== location.schema_version) return false;
    if (!clip) return true;
    if (clip.status !== "located" && clip.status !== "reviewed") return false;
    const consistent = (file: string, range: Span) => clip.file === file
      && clip.source_range?.start === range.start
      && clip.source_range.end_exclusive === range.end_exclusive;
    const ref = clip.reference;
    if (ref.source === "video_samples") {
      return location.cameras.some(camera => camera.key === ref.camera_key
        && consistent(camera.file, camera.verified_container_samples)
        && contains(camera.verified_container_samples, ref));
    }
    return consistent(location.actions.file, location.actions.file_rows) && contains(location.actions.file_rows, ref);
  }

  export function prepare(run: Run): void {
    if (current?.run === run || !run.location || !canOpen(run)) return;
    dismissUnless(null);
    panel.hidden = false;
    current = new ReplaySession(run, run.location);
  }

  export function pause(): void { current?.pause(); }

  export function open(run: Run, clip?: Evidence): void {
    if (!run.location || !canOpen(run, clip)) return;
    current?.dispose();
    panel.hidden = false;
    current = new ReplaySession(run, run.location, clip);
    panel.querySelector("h2")!.focus();
  }

  // Retain report-local file bindings between runs, but never an unrelated player.
  export function dismissUnless(selected: Run | null): void {
    if (!current || current.run === selected) return;
    current.dispose();
    current = null;
    panel.replaceChildren();
    panel.hidden = true;
  }

  export function reset(): void {
    dismissUnless(null);
    original = null;
    savedBundles.clear();
  }

  function digest(media: PickedMedia): Promise<string> {
    if (!media.digest) {
      media.digest = media.file.arrayBuffer().then(AuditReport.sha256);
    }
    return media.digest;
  }

  function seconds(camera: Camera, sample: number): number {
    return sample * camera.container_ticks_per_sample / camera.container_ticks_per_second;
  }

  function issueMessage(error: unknown): string {
    return error instanceof Error ? error.message : "读取或定位失败。";
  }

  class ReplaySession {
    private readonly cameraSelect = node("select");
    private readonly bundleInput = fileInput(".json,application/json");
    private readonly mediaInput = fileInput(".mp4,video/mp4");
    private readonly filesStatus = statusNode();
    private readonly frameStatus = statusNode();
    private readonly result = node("output");
    private readonly videoHost = node("div");
    private readonly slider = node("input");
    private readonly channel = node("select");
    private readonly plot = node("canvas");
    private readonly curveTime = node("p");
    private readonly trace = node("p");
    private readonly seekControls = node("div");
    private readonly curveArea = node("div");
    private readonly buttons: HTMLButtonElement[];
    private readonly play = button("逐帧播放", () => this.togglePlayback());
    private playing = false;
    private advance = 0;
    private bundle: Bundle | null;
    private binding = 0;
    private bundleRequest = 0;
    private seekRequest = 0;
    private callback = 0;
    private timeout = 0;
    private video: HTMLVideoElement | null = null;
    private url: string | null = null;
    private ready = false;
    private confirmed: number | null = null;
    private firstObserved: number | null = null;
    private disposed = false;

    constructor(readonly run: Run, private readonly location: Location, private readonly clip?: Evidence) {
      this.bundle = savedBundles.get(run.run_id) ?? null;
      const heading = node("h2", `视频与动作 · ${run.run_id}`);
      heading.tabIndex = -1;
      const top = node("div");
      top.className = "section-heading";
      top.append(heading);
      if (clip) top.append(button("查看整段", () => open(run)));
      top.append(button("关闭视频与动作", () => {
        dismissUnless(null);
        document.getElementById("runs-heading")?.focus();
      }));
      const ref = clip?.reference;
      for (const camera of location.cameras) {
        if (ref?.source === "video_samples" && ref.camera_key !== camera.key) continue;
        this.cameraSelect.add(new Option(camera.key, camera.key));
      }
      const files = node("div");
      files.className = "toolbar replay-inputs";
      this.bundleInput.hidden = true;
      this.mediaInput.hidden = true;
      files.append(button("打开回放数据 JSON", () => this.bundleInput.click()), this.bundleInput,
        button("选择原片 MP4", () => this.mediaInput.click()), this.mediaInput, label("相机", this.cameraSelect));
      this.videoHost.className = "replay-video";
      this.slider.type = "range";
      this.slider.step = "1";
      this.seekControls.className = "replay-seek";
      this.buttons = [
        this.play,
        button("上一帧", () => this.go(this.frame() - 1)),
        button("下一帧", () => this.go(this.frame() + 1)),
        button("重新定位", () => this.go(this.frame())),
      ];
      this.seekControls.append(label("定位局部帧", this.slider), ...this.buttons);
      this.result.className = "replay-current";
      this.result.hidden = true;
      this.result.setAttribute("aria-live", "polite");
      this.plot.width = 640;
      this.plot.height = 142;
      this.plot.setAttribute("role", "img");
      this.plot.setAttribute("aria-label", "动作曲线。可使用定位局部帧滑块选择对应位置。");
      this.curveTime.className = "meta";
      this.trace.className = "meta";
      this.curveArea.append(node("h3", "动作曲线"), label("动作分量", this.channel), this.plot, this.curveTime, this.trace);
      const body = node("div");
      body.className = "replay-layout";
      const image = node("div");
      image.append(this.videoHost, this.frameStatus, this.result, this.seekControls);
      body.append(image, this.curveArea);
      const limits = node("p", "视频按浏览器实际呈现的时间核对。动作按同次运行内的行序号关联，设备物理同步未验证。");
      limits.className = "meta";
      panel.replaceChildren(top, limits, files, this.filesStatus, body);

      this.cameraSelect.addEventListener("change", () => this.bindMedia());
      this.channel.addEventListener("change", () => this.draw());
      this.bundleInput.addEventListener("change", () => {
        const file = this.bundleInput.files?.item(0);
        this.bundleInput.value = "";
        if (file) void this.readBundle(file);
      });
      this.mediaInput.addEventListener("change", () => {
        const file = this.mediaInput.files?.item(0);
        this.mediaInput.value = "";
        if (file) {
          original = { file };
          this.bindMedia();
        }
      });
      this.slider.addEventListener("input", () => this.go(this.frame()));
      this.plot.addEventListener("click", event => {
        if (!this.ready) return;
        const bounds = this.bounds();
        const rect = this.plot.getBoundingClientRect();
        const pct = Math.min(1, Math.max(0, (event.clientX - rect.left) / rect.width));
        this.go(bounds.start + Math.round(pct * (bounds.end_exclusive - bounds.start - 1)));
      });
      this.refreshChannels();
      this.bindMedia();

    }

    pause(): void {
      this.playing = false;
      window.clearTimeout(this.advance);
      this.play.textContent = "逐帧播放";
    }

    private togglePlayback(): void {
      if (this.playing) {
        this.pause();
        return;
      }
      if (!this.ready || this.confirmed === null) return;
      this.playing = true;
      this.play.textContent = "暂停播放";
      const range = this.bounds();
      const next = this.confirmed + 1;
      this.go(next < range.end_exclusive ? next : range.start, undefined, true);
    }

    dispose(): void {
      this.disposed = true;
      this.bundleRequest++;
      this.clearVideo();
    }

    private camera(): Camera {
      return this.location.cameras.find(camera => camera.key === this.cameraSelect.value)!;
    }

    // All controls use episode-local action indices. Convert a verified
    // reference to the same coordinate system before applying its bounds.
    private bounds(): Span {
      const camera = this.camera().verified_container_samples;
      const ref = this.clip?.reference;
      if (!ref) return { start: 0, end_exclusive: camera.end_exclusive - camera.start };
      const offset = ref.source === "video_samples" ? camera.start : this.location.actions.file_rows.start;
      return { start: ref.start - offset, end_exclusive: ref.end_exclusive - offset };
    }

    private frame(): number { return Number(this.slider.value); }

    private refreshChannels(): void {
      this.channel.replaceChildren();
      for (let i = 0; this.bundle && i < this.bundle.actions.dimensions; i++) {
        this.channel.add(new Option(`分量 ${i + 1}`, String(i)));
      }
      this.curveArea.hidden = this.bundle === null;
    }

    private async readBundle(file: File): Promise<void> {
      const request = ++this.bundleRequest;
      this.bundle = null;
      savedBundles.delete(this.run.run_id);
      this.refreshChannels();
      this.clearVideo();
      this.message(this.filesStatus, `正在读取 ${file.name}`);
      try {
        const bytes = await file.arrayBuffer();
        const content = new TextDecoder("utf-8", { fatal: true }).decode(bytes);
        if (this.disposed || request !== this.bundleRequest) return;
        this.bundle = AuditReport.parseReplay(content, this.location);
        savedBundles.set(this.run.run_id, this.bundle);
        this.refreshChannels();
        this.bindMedia();
      } catch (error) {
        if (!this.disposed && request === this.bundleRequest) {
          this.message(this.filesStatus, issueMessage(error), true);
        }
      }
    }

    private message(element: HTMLElement, text: string, error = false): void {
      element.textContent = text;
      element.classList.toggle("error", error);
    }

    private clearCorrespondence(): void {
      this.play.disabled = !this.playing;
      this.confirmed = null;
      if (this.video) this.video.classList.remove("frame-confirmed");
      this.result.textContent = "";
      this.result.hidden = true;
      this.draw();
    }

    private cancelSeek(): void {
      this.seekRequest++;
      window.clearTimeout(this.timeout);
      if (this.video && this.callback && this.video.cancelVideoFrameCallback) {
        this.video.cancelVideoFrameCallback(this.callback);
      }
      this.callback = 0;
    }

    private clearVideo(): void {
      this.pause();
      this.binding++;
      this.cancelSeek();
      this.ready = false;
      this.firstObserved = null;
      this.setControls(false);
      this.clearCorrespondence();
      this.frameStatus.textContent = "";
      if (this.video) {
        this.video.onerror = null;
        this.video.onloadeddata = null;
        this.video.onplay = null;
        this.video.removeAttribute("src");
        this.video.load();
      }
      this.videoHost.replaceChildren(node("p", "当前没有已确认的画面。"));
      this.video = null;
      if (this.url) URL.revokeObjectURL(this.url);
      this.url = null;
    }

    private setControls(enabled: boolean): void {
      this.slider.disabled = !enabled;
      for (const button of this.buttons) button.disabled = !enabled;
    }

    private bindMedia(): void {
      this.clearVideo();
      const bind = this.binding;
      const bounds = this.bounds();
      this.slider.min = String(bounds.start);
      this.slider.max = String(bounds.end_exclusive - 1);
      this.slider.value = this.slider.min;
      this.draw();
      if (!this.bundle) {
        this.message(this.filesStatus, `请选择 Episode ${this.location.episode_index} 的 Rust replay JSON。`);
        return;
      }
      const camera = this.camera();
      const identity = this.bundle.media.find(item => item.camera_key === camera.key);
      if (!original || !identity) {
        this.message(this.filesStatus, `请选择原片 ${camera.file}`);
        return;
      }
      const selected = original;
      this.message(this.filesStatus, `正在校验 ${selected.file.name}`);
      void (async () => {
        try {
          if (selected.file.size !== identity.size_bytes || await digest(selected) !== identity.sha256) {
            throw new Error("原片大小或 SHA-256 不匹配。请重新选择本相机的原片。");
          }
          if (this.disposed || bind !== this.binding) return;
          this.attachVideo(selected.file, bind);
        } catch (error) {
          if (!this.disposed && bind === this.binding) this.message(this.filesStatus, issueMessage(error), true);
        }
      })();
    }

    private attachVideo(file: File, bind: number): void {
      const video = node("video");
      if (typeof video.requestVideoFrameCallback !== "function") {
        this.message(this.filesStatus, "浏览器无法反馈实际呈现帧，无法联动。", true);
        return;
      }
      this.video = video;
      video.preload = "auto";
      video.muted = true;
      video.playsInline = true;
      video.disablePictureInPicture = true;
      video.addEventListener("contextmenu", event => event.preventDefault());
      const stillCurrent = () => !this.disposed && this.binding === bind;
      video.onplay = () => {
        if (!stillCurrent()) return;
        video.pause();
        this.pause();
        this.cancelSeek();
        this.clearCorrespondence();
        this.message(this.frameStatus, "画面状态已改变，请重新定位。");
      };
      this.videoHost.replaceChildren(video, node("p", "等待已确认画面。"));
      const fail = (text: string) => {
        if (!stillCurrent()) return;
        this.clearVideo();
        this.message(this.filesStatus, text, true);
      };
      this.message(this.filesStatus, `已核对原片 · ${file.name}，等待首次画面。`);
      this.timeout = window.setTimeout(() => {
        fail("原片已匹配，但浏览器未能确认首次画面。请重新选择原片。");
      }, 12000);
      video.onerror = () => fail("原片已匹配，但播放器报告错误。重新选择原片后从当前范围首帧开始。");
      let hasData = false;
      const start = () => {
        const presented = this.firstObserved;
        if (!stillCurrent() || this.ready || !hasData || presented === null) return;
        window.clearTimeout(this.timeout);
        this.ready = true;
        this.setControls(true);
        this.message(this.filesStatus, `已核对原片 · ${file.name}`);
        this.go(this.frame(), presented);
      };
      // loadeddata and the first presentation may arrive in either order.
      // A pending seek must not cancel that first observation.
      video.onloadeddata = () => { hasData = true; start(); };
      const observeFirst: VideoFrameRequestCallback = (_, frame) => {
        if (!stillCurrent()) return;
        if (!Number.isFinite(frame.mediaTime)) {
          this.callback = video.requestVideoFrameCallback(observeFirst);
          return;
        }
        this.callback = 0;
        this.firstObserved = frame.mediaTime;
        start();
      };
      this.callback = video.requestVideoFrameCallback(observeFirst);
      this.url = URL.createObjectURL(file);
      video.src = this.url;
    }

    private go(frame: number, initialPresentation?: number, advancing = false): void {
      if (!advancing) this.pause();
      const video = this.video;
      const bundle = this.bundle;
      if (!this.ready || !video || !bundle) return;
      const bounds = this.bounds();
      const previousConfirmed = this.confirmed;
      this.cancelSeek();
      this.clearCorrespondence();
      frame = Math.max(bounds.start, Math.min(frame, bounds.end_exclusive - 1));
      const action = bundle.actions.rows[frame];
      if (!action) return;
      this.slider.value = String(frame);
      const camera = this.camera();
      const globalFrame = camera.verified_container_samples.start + frame;
      const desired = seconds(camera, globalFrame);
      const request = seconds(camera, globalFrame + 0.5);
      const seek = this.seekRequest;
      this.message(this.frameStatus, `请求容器 ${request} 秒，等待样本 ${globalFrame} 的实际画面。`);
      const current = () => !this.disposed && seek === this.seekRequest && video === this.video;
      const confirm = (pts: number) => {
        if (!current()) return;
        window.clearTimeout(this.timeout);
        this.confirmed = frame;
        this.play.disabled = false;
        if (this.playing && frame + 1 < bounds.end_exclusive) {
          // Never advance on the requested time alone. Wait for each observed PTS.
          this.advance = window.setTimeout(() => {
            if (current() && this.playing) this.go(frame + 1, undefined, true);
          }, Math.max(100, seconds(camera, 1) * 1000));
        } else this.pause();
        this.message(this.frameStatus, `已确认样本 ${globalFrame} · 实际帧时间 ${pts} 秒`);
        this.result.textContent = `局部帧 ${frame} · 动作物理行 ${action.file_row} · 全局索引 ${action.dataset_index}\n动作时间 ${action.timestamp_seconds} 秒\n动作 [${action.values.join(", ")}]`;
        this.result.hidden = false;
        video.classList.add("frame-confirmed");
        this.draw();
        const watch: VideoFrameRequestCallback = (_, meta) => {
          if (!current()) return;
          if (!Number.isFinite(meta.mediaTime) || Math.abs(meta.mediaTime - desired) > 1e-6) {
            this.pause();
            this.cancelSeek();
            this.clearCorrespondence();
            this.message(this.frameStatus, "画面已改变，动作对应关系已隐藏。请重新定位。", true);
          } else {
            this.callback = video.requestVideoFrameCallback(watch);
          }
        };
        this.callback = video.requestVideoFrameCallback(watch);
      };
      const presented = initialPresentation ?? (camera.container_total_samples === 1 ? this.firstObserved : null);
      if (presented !== null && video.paused && !video.seeking && Math.abs(presented - desired) <= 1e-6) {
        confirm(presented);
        return;
      }
      let lastObserved: number | null = null;
      this.timeout = window.setTimeout(() => {
        if (!current()) return;
        this.cancelSeek();
        this.pause();
        this.play.disabled = true;
        this.message(this.frameStatus,
          lastObserved === null ? "未收到实际帧，当前动作对应关系已隐藏。"
            : `实际帧 ${lastObserved} 秒未匹配当前请求，动作对应关系已隐藏。`, true);
      }, 6500);
      const seekTo = (index: number, matched: (pts: number) => void): void => {
        const expected = seconds(camera, index);
        const observe: VideoFrameRequestCallback = (_, meta) => {
          if (!current()) return;
          lastObserved = meta.mediaTime;
          if (Math.abs(meta.mediaTime - expected) <= 1e-6) matched(meta.mediaTime);
          else this.callback = video.requestVideoFrameCallback(observe);
        };
        this.callback = video.requestVideoFrameCallback(observe);
        video.currentTime = seconds(camera, index + 0.5);
      };
      // A seek within an already presented frame may not emit a new callback.
      // Move to a neighboring sample under the hidden video, then seek back.
      const currentSample = Math.floor(video.currentTime * camera.container_ticks_per_second / camera.container_ticks_per_sample);
      if (camera.container_total_samples > 1 && (currentSample === globalFrame || previousConfirmed === frame)) {
        seekTo(globalFrame === 0 ? 1 : globalFrame - 1, () => seekTo(globalFrame, confirm));
      } else {
        seekTo(globalFrame, confirm);
      }
    }

    private draw(): void {
      const context = this.plot.getContext("2d");
      if (!context) return;
      const width = this.plot.width, height = this.plot.height;
      context.clearRect(0, 0, width, height);
      if (!this.bundle) return;
      const bounds = this.bounds();
      const rows = this.bundle.actions.rows.slice(bounds.start, bounds.end_exclusive);
      const channel = Number(this.channel.value);
      const values = rows.map(row => row.values[channel] ?? 0);
      let scale = 1;
      for (const value of values) scale = Math.max(scale, Math.abs(value));
      const displayValues = values.map(value => value / scale);
      let low = 1, high = -1;
      for (const value of displayValues) {
        low = Math.min(low, value);
        high = Math.max(high, value);
      }
      const x = (i: number) => values.length === 1 ? width / 2 : 2 + i * (width - 4) / (values.length - 1);
      const y = (value: number) => high === low ? height / 2 : height - 9 - (value - low) / (high - low) * (height - 18);
      context.strokeStyle = "#126d63";
      context.lineWidth = 2;
      context.beginPath();
      for (const [i, value] of displayValues.entries()) {
        if (i === 0) context.moveTo(x(i), y(value));
        else context.lineTo(x(i), y(value));
      }
      context.stroke();
      if (values.length === 1) {
        context.fillStyle = "#126d63";
        context.fillRect(width / 2 - 2, height / 2 - 2, 4, 4);
      }
      if (this.confirmed !== null) {
        const position = x(this.confirmed - bounds.start);
        context.beginPath();
        context.strokeStyle = "#813b14";
        context.moveTo(position, 0);
        context.lineTo(position, height);
        context.stroke();
      }
      this.curveTime.textContent = `动作时间 ${rows[0]?.timestamp_seconds} 至 ${rows.at(-1)?.timestamp_seconds} 秒 · ${values.length} 行`;
      this.trace.textContent = `时间来源 · ${this.bundle.action_time_source}`;
    }
  }
}
