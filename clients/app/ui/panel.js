// Draws what Leap found. All numbers come from Leap; only the moving average line is worked out here.
const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const $ = (id) => document.getElementById(id);
const W = 488, H = 250, TOP = 12, BOTTOM = 24;

let data;
let range;

const make = (tag, props = {}, ...inside) => {
  const e = Object.assign(document.createElement(tag), props);
  e.append(...inside);
  return e;
};
const draw = (tag, props, text) => {
  const e = document.createElementNS("http://www.w3.org/2000/svg", tag);
  for (const [k, v] of Object.entries(props)) e.setAttribute(k, v);
  if (text !== undefined) e.textContent = text;
  return e;
};

// [name, points of the line, points in its moving average]
const RANGES = {
  "1h": ["1 hour", 60, 5], "1d": ["1 day", 0, 15], "5d": ["5 days", 1e9, 60],
  "20d": ["20 days", 20, 20], "1y": ["1 year", 252, 20], "5y": ["5 years", 1260, 200], all: ["All", 1e9, 200],
};

const number = (v, digits = data.digits) => {
  const options = digits === undefined ? { maximumFractionDigits: 2 } : { minimumFractionDigits: digits, maximumFractionDigits: digits };
  return v.toLocaleString("en-US", options);
};
const big = (v) => v.toLocaleString("en-US", Math.abs(v) >= 10000 ? { notation: "compact", maximumFractionDigits: 2 } : { maximumFractionDigits: 6 });
const withUnit = (v) => (data.unit === "$" ? `$${number(v)}` : `${number(v)} ${data.unit}`.trim());
const time = (t, options) => new Date(t * 1000).toLocaleString("en-US", { timeZone: data.zone, ...options });

function average(points, n) {
  let sum = 0;
  return points.map(([t, v], i) => {
    sum += v - (i >= n ? points[i - n][1] : 0);
    return [t, i >= n - 1 ? sum / n : null];
  });
}

function stock() {
  const [, count, n] = RANGES[range];
  const intraday = ["1h", "1d", "5d"].includes(range);
  const all = intraday ? data.minutes : data.days;
  const day = (t) => time(t, { dateStyle: "short" });
  const start = range === "1d" ? all.findIndex((p) => day(p[0]) === day(all.at(-1)[0])) : Math.max(0, all.length - count);
  const points = all.slice(start);
  const label = (t) => time(t, intraday ? { month: "short", day: "numeric", hour: "numeric", minute: "2-digit" } : { dateStyle: "medium" });
  const tick = (t) => time(t, range === "1h" || range === "1d" ? { hour: "numeric", minute: "2-digit" }
    : range === "5d" || range === "20d" ? { month: "short", day: "numeric" }
    : range === "1y" ? { month: "short", year: "2-digit" } : { year: "numeric" });
  return {
    labels: points.map((p) => label(p[0])),
    ticks: points.map((p) => tick(p[0])),
    series: [
      { name: "Price", values: points.map((p) => p[1]) },
      { name: `Average of ${n} ${intraday ? "minutes" : "trading days"}`, values: average(all, n).slice(start).map((p) => p[1]) },
    ],
  };
}

function plain() {
  const years = data.series.every((s) => s.points.every((p) => typeof p[0] === "number"));
  const keys = [...new Set(data.series.flatMap((s) => s.points.map((p) => p[0])))];
  if (years) keys.sort((a, b) => a - b);
  const labels = keys.map(String);
  const series = data.series.map((s) => {
    const at = new Map(s.points);
    return { name: s.name, values: keys.map((k) => at.get(k) ?? null) };
  });
  return { labels, ticks: labels, series, at: years ? keys : null };
}

function steps(low, high) {
  const raw = (high - low) / 4 || Math.abs(high) || 1;
  const size = 10 ** Math.floor(Math.log10(raw));
  const step = [1, 2, 2.5, 5, 10].map((m) => m * size).find((s) => s >= raw);
  const out = [];
  for (let v = Math.floor(low / step) * step; ; v += step) {
    out.push(Number(v.toPrecision(12)));
    if (v >= high) return out;
  }
}

function chart({ labels, ticks, series, at }) {
  const bars = data.kind === "bar";
  const values = series.flatMap((s) => s.values).filter((v) => v !== null);
  // A bar's length is its value, so bars start at zero.
  const marks = steps(Math.min(...values, ...(bars ? [0] : [])), Math.max(...values, ...(bars ? [0] : [])));
  const [low, high] = [marks[0], marks.at(-1)];
  const left = 10 + 7 * Math.max(...marks.map((m) => big(m).length));
  const right = W - (bars ? 4 : 12);
  const y = (v) => TOP + ((high - v) / (high - low)) * (H - TOP - BOTTOM);
  const count = labels.length;
  const slot = (right - left) / count;
  const x = (i) => {
    if (bars) return left + (i + 0.5) * slot;
    if (at && count > 1) return left + ((at[i] - at[0]) / (at.at(-1) - at[0])) * (right - left);
    return count > 1 ? left + (i / (count - 1)) * (right - left) : (left + right) / 2;
  };
  const svg = draw("svg", { viewBox: `0 0 ${W} ${H}`, role: "img", "aria-label": `${data.title}. ${series.map((s) => s.name).join(", ")}` });
  for (const m of marks) {
    svg.append(draw("line", { class: "grid", x1: left, x2: right, y1: y(m), y2: y(m) }));
    svg.append(draw("text", { x: left - 6, y: y(m) + 4, "text-anchor": "end" }, big(m)));
  }
  const wide = Math.max(...ticks.map((t) => t.length)) * 7 + 16;
  let free = -Infinity;
  ticks.forEach((t, i) => {
    const half = (t.length * 7) / 2;
    const cx = Math.min(Math.max(x(i), left + half), right - half);
    if (cx < free || t === ticks[i - 1]) return;
    svg.append(draw("text", { x: cx, y: H - 6, "text-anchor": "middle" }, t));
    free = cx + Math.max(wide, bars ? 0 : (right - left) / 6);
  });
  series.forEach((s, k) => {
    const color = `c${k + 1}`;
    if (bars) {
      const w = Math.min(24, (slot * 0.8) / series.length - 2);
      s.values.forEach((v, i) => {
        if (v === null) return;
        const bx = x(i) + (k - series.length / 2) * (w + 2) + 1;
        const [a, b] = [y(0), y(v)];
        const r = Math.min(4, w / 2, Math.abs(a - b)) * Math.sign(a - b);
        const c = Math.abs(r);
        svg.append(draw("path", { class: `bar ${color}`, d: `M${bx} ${a}V${b + r}Q${bx} ${b} ${bx + c} ${b}H${bx + w - c}Q${bx + w} ${b} ${bx + w} ${b + r}V${a}Z` }));
        if (series.length === 1 && slot > big(v).length * 7 + 4) {
          svg.append(draw("text", { class: "end", x: x(i), y: v < 0 ? b + 14 : b - 4, "text-anchor": "middle" }, big(v)));
        }
      });
      return;
    }
    let pen = "M";
    let d = "";
    s.values.forEach((v, i) => {
      if (v === null) return (pen = at ? pen : "M");
      d += `${pen}${x(i).toFixed(1)} ${y(v).toFixed(1)}`;
      pen = "L";
    });
    svg.append(draw("path", { class: `line ${color}`, d, "stroke-linejoin": "round", "stroke-linecap": "round" }));
  });
  if (!bars) {
    series.forEach((s, k) => {
      const i = s.values.findLastIndex((v) => v !== null);
      if (i >= 0) svg.append(draw("circle", { class: `dot c${k + 1}`, cx: x(i), cy: y(s.values[i]), r: 4.5 }));
    });
  }
  hover(svg, x, count, labels, series);
  $("plot").querySelector("svg")?.remove();
  $("plot").prepend(svg);
}

function hover(svg, x, count, labels, series) {
  const cross = draw("line", { class: "cross", y1: TOP, y2: H - BOTTOM, visibility: "hidden" });
  svg.append(cross);
  svg.onpointermove = (e) => {
    const box = svg.getBoundingClientRect();
    const px = ((e.clientX - box.left) / box.width) * W;
    let best = 0;
    for (let i = 1; i < count; i++) if (Math.abs(x(i) - px) < Math.abs(x(best) - px)) best = i;
    cross.setAttribute("x1", x(best));
    cross.setAttribute("x2", x(best));
    cross.setAttribute("visibility", "visible");
    const lines = series.filter((s) => s.values[best] !== null).map((s) => `${s.name}: ${withUnit(s.values[best])}`);
    $("tip").textContent = [labels[best], ...lines].join("\n");
    $("tip").hidden = false;
    const at = (x(best) / W) * box.width;
    const w = $("tip").offsetWidth;
    $("tip").style.left = `${Math.max(0, at + 12 + w > box.width ? at - 12 - w : at + 12)}px`;
  };
  svg.onpointerleave = () => {
    cross.setAttribute("visibility", "hidden");
    $("tip").hidden = true;
  };
}

function table({ labels, series }) {
  const rows = labels.map((l, i) => [l, ...series.map((s) => (s.values[i] === null ? "" : number(s.values[i])))]);
  if (data.kind !== "bar") rows.reverse();
  const head = make("tr", {}, ...["", ...series.map((s) => s.name)].map((t) => make("th", { textContent: t })));
  const body = rows.slice(0, 500).map((r) => make("tr", {}, ...r.map((t) => make("td", { textContent: t }))));
  $("table").replaceChildren(make("table", {}, make("thead", {}, head), make("tbody", {}, ...body)));
}

function render() {
  const stocks = data.kind === "stock";
  const view = stocks ? stock() : plain();
  $("legend").replaceChildren(
    ...(view.series.length < 2 ? [] : view.series.map((s, k) => make("span", { className: `c${k + 1}`, textContent: s.name }))),
  );
  $("ranges").hidden = !stocks;
  $("ranges").replaceChildren(
    ...Object.entries(stocks ? RANGES : {}).map(([id, [name]]) => {
      const b = make("button", { textContent: name, onclick: () => ((range = id), render()) });
      b.ariaPressed = String(id === range);
      return b;
    }),
  );
  chart(view);
  table(view);
}

function show(panel) {
  if (!panel) return;
  data = panel;
  range = panel.range;
  $("title").textContent = panel.title;
  $("note").textContent = panel.note;
  $("source").textContent = `Source: ${panel.source}`;
  $("rows").hidden = !panel.rows;
  $("rows").replaceChildren(
    ...(panel.rows ?? []).flatMap(([k, v]) => [make("dt", { textContent: k }), make("dd", { textContent: v })]),
  );
  render();
}

$("numbers").onclick = () => {
  $("table").hidden = !$("table").hidden;
  $("numbers").ariaExpanded = String(!$("table").hidden);
};
const close = () => invoke("close_panel");
$("close").onclick = close;
document.onkeydown = (e) => e.key === "Escape" && close();

new ResizeObserver(() => invoke("fit", { height: $("panel").offsetHeight })).observe($("panel"));
listen("panel", ({ payload }) => show(payload));
show(await invoke("panel"));
