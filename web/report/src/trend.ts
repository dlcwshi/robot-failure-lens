// SPDX-License-Identifier: MPL-2.0
namespace CompletionTrend {
  type Points = NonNullable<NonNullable<AuditReport.Report["overview"]>["trend"]>;

  function svg<K extends keyof SVGElementTagNameMap>(tag: K, attrs: Record<string, string | number>) {
    const element = document.createElementNS("http://www.w3.org/2000/svg", tag);
    for (const [key, value] of Object.entries(attrs)) element.setAttribute(key, String(value));
    return element;
  }

  // Each point is one Rust-provided interval, including a possibly shorter last interval.
  export function draw(points: Points, rate: (value: number | null) => string): HTMLElement {
    const frame = document.createElement("div");
    frame.className = "trend";
    const width = Math.max(520, 106 * points.length);
    const plot = svg("svg", {viewBox: `0 0 ${width} 216`, role:"img"});
    if (points.length > 5) {
      frame.tabIndex = 0;
      frame.setAttribute("aria-label", "横向滚动查看所有启动区间");
      plot.setAttribute("width", String(width));
    }
    const label = (x: number, y: number, value: string, className = "") => {
      const text = svg("text", {x, y, "text-anchor":"middle", class:className});
      text.textContent = value;
      plot.append(text);
    };
    const gradient = svg("linearGradient", {id:"trend-fill", gradientUnits:"userSpaceOnUse", x1:0, x2:0, y1:32, y2:176});
    for (const offset of [0, 1]) {
      gradient.append(svg("stop", {offset, "stop-color":"#ff702e", "stop-opacity":offset ? 0 : 0.26}));
    }
    const defs = svg("defs", {});
    defs.append(gradient);
    plot.append(defs);
    const bottom = 176;
    const base = points.every(p => p.task_completion_rate === null || p.task_completion_rate >= 0.65) ? 0.6 : 0;
    for (let i = 0; i <= 4; i++) {
      const y = 32 + 36 * i;
      label(23, y + 5, rate(1 - i * (1 - base) / 4));
      plot.append(svg("line", {x1:51, x2:width - 24, y1:y, y2:y, stroke:"#dfe5ec", "stroke-dasharray":"4 4"}));
    }
    const markers = svg("g", {});
    const description: string[] = [];
    let previous: { x:number; y:number; last:number } | undefined;
    for (const [index, point] of points.entries()) {
      const value = point.task_completion_rate;
      const interval = `${point.first_start}–${point.last_start}`;
      description.push(`第 ${interval} 次启动 · ${rate(value)}`);
      const x = points.length === 1 ? width / 2 : 88 + index * (width - 140) / (points.length - 1);
      label(x, 205, interval);
      if (value === null) {
        label(x, 105, "未知");
        previous = undefined;
        continue;
      }
      const y = bottom - 144 * (value - base) / (1 - base);
      if (previous && previous.last + 1 === point.first_start) {
        plot.append(svg("polygon", {
          points:`${previous.x},${bottom} ${previous.x},${previous.y} ${x},${y} ${x},${bottom}`, fill:"url(#trend-fill)",
        }), svg("line", {x1:previous.x, x2:x, y1:previous.y, y2:y, stroke:"#fa6626", "stroke-width":3}));
      }
      label(x, y - 13, rate(value), "trend-value");
      markers.append(svg("circle", {cx:x, cy:y, r:5, fill:"white", stroke:"#fa6626", "stroke-width":3}));
      previous = { x, y, last:point.last_start };
    }
    plot.append(markers);
    plot.setAttribute("aria-label", description.join("，"));
    frame.append(plot);
    return frame;
  }
}
