// `node clients/app/tests/bar.mjs`: the bar's script on a stand-in page. When does Leap talk, and how is it silenced?
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import vm from "node:vm";

const file = (name) => readFileSync(new URL(`../ui/${name}`, import.meta.url), "utf8");
const html = file("index.html");
const tick = () => new Promise((r) => setTimeout(r, 5));

async function bar(answers) {
  const spoken = [], calls = [], heard = {}, all = {};
  const make = (id) => {
    const classes = new Set();
    return {
      id, hidden: new RegExp(`<[^>]*id="${id}"[^>]*\\shidden`).test(html), textContent: "", value: "", style: { setProperty() {} },
      scrollWidth: 0, clientWidth: 100, options: [],
      classList: { toggle: (c, on) => (on ? classes.add(c) : classes.delete(c)), contains: (c) => classes.has(c) },
      addEventListener() {}, querySelectorAll: () => [], append() {}, replaceChildren() {}, add() {},
    };
  };
  const byId = (id) => {
    assert.ok(html.includes(`id="${id}"`), `index.html has no #${id}`);
    return (all[id] ??= make(id));
  };
  const state = {
    always: true, awake: true, guide: false, voice: false, windows: true, answers, speaker: "", speakers: [], version: "1", planner: "p",
    planners: [{ id: "p", name: "P", pays: "", key: false, ready: true }], agreed: true, maker: "", makers: [], harness: true, recipient: "x", plexar: true,
  };
  let end;
  const speech = {
    getVoices: () => [{ localService: true, lang: "en-US", default: true }],
    speak: (w) => { spoken.push(w.text); end = w.onend; },
    cancel: () => { calls.push(["cancel"]); end?.(); },
  };
  const scope = {
    document: { getElementById: byId, createElement: () => make("new"), querySelector: () => null },
    Audio: class { pause() {} play() { return Promise.resolve(); } },
    AudioContext: class {}, ResizeObserver: class { observe() {} }, Option: class {},
    SpeechSynthesisUtterance: class { constructor(text) { this.text = text; } },
    speechSynthesis: speech, setTimeout, clearTimeout, console, Promise,
  };
  scope.window = scope;
  scope.__TAURI__ = {
    core: { invoke: async (name, args) => { calls.push([name, args]); return name === "state" ? { ...state } : name === "parts" ? null : undefined; } },
    event: { listen: (name, f) => (heard[name] = f) },
  };
  vm.runInNewContext(file("main.js"), scope);
  await tick();
  const send = async (name, payload) => { heard[name]({ payload }); await tick(); };
  const task = async (lines, done) => {
    await send("begin", "x");
    for (const l of lines) await send("line", l);
    all.status.scrollWidth = done.text.length > 40 ? 500 : 50;
    await send("done", { ok: true, more: false, ...done });
  };
  return { el: byId, spoken, calls, send, task, told: (name) => calls.filter((c) => c[0] === name).at(-1)?.[1] };
}

const LONG = "done: All windows minimized, Chrome relaunched and placed on the right half of the screen.";
let b = await bar("aloud");
await b.task(["ok      window W1 minimize", "ok      open \"Chrome\""], { text: LONG });
assert.deepEqual(b.spoken, [], "a command that worked is not read aloud");
assert.equal(b.el("answer").hidden, true, "and opens no card");
assert.match(b.el("status").textContent, /All windows minimized/);

await b.task([], { text: LONG });
assert.equal(b.el("answer").hidden, false, "a planner that puts its whole answer in done is still shown");

await b.task(["ok      open \"Chrome\""], { text: `stuck: ${LONG}`, ok: false });
assert.equal(b.el("answer").hidden, false, "why it failed can be read in full");
assert.equal(b.spoken.filter((s) => s.startsWith("stuck")).length, 0);

b = await bar("aloud");
await b.task(["ok      read", "Leap: The page is about cats."], { text: "done: answered" });
assert.equal(b.el("said").textContent, "The page is about cats.");
assert.equal(b.el("answer").hidden, false);
assert.deepEqual(b.spoken, ["The page is about cats."], "an answer is read aloud");
assert.deepEqual({ ...b.told("answering") }, { on: true }, "Rust knows that an answer is there");
assert.equal(b.el("silence").hidden, false, "it can be silenced while it is read");
assert.equal(b.el("aloudnow").hidden, true);
b.el("silence").onclick();
await tick();
assert.ok(b.calls.some((c) => c[0] === "cancel"));
assert.equal(b.el("answer").hidden, false, "silencing keeps the text");
assert.equal(b.el("silence").hidden, true);
assert.equal(b.el("aloudnow").hidden, false);
b.el("aloudnow").onclick();
await tick();
assert.equal(b.spoken.length, 2, "and it can be read again");
await b.send("voice", { answer: "quiet" });
assert.equal(b.el("silence").hidden, true);
assert.equal(b.el("answer").hidden, false);
await b.send("voice", { answer: "close" });
assert.equal(b.el("answer").hidden, true);
assert.deepEqual({ ...b.told("answering") }, { on: false });
assert.ok(b.calls.some((c) => c[0] === "close_panel"), "a chart goes with it");

b = await bar("show");
await b.task(["Leap: Four."], { text: "done: answered" });
assert.equal(b.el("answer").hidden, false);
assert.deepEqual(b.spoken, [], "show: shown, not read");
await b.send("voice", { answer: "read" });
assert.deepEqual(b.spoken, ["Four."], "until they ask for it");

b = await bar("ask");
await b.task(["Leap: Four.", "Leap: Five."], { text: "done: answered" });
assert.equal(b.el("answer").hidden, true, "ask: the text waits");
assert.equal(b.el("showanswer").hidden, false);
assert.match(b.el("status").textContent, /answer/i);
assert.deepEqual(b.spoken, []);
assert.deepEqual({ ...b.told("answering") }, { on: true });
b.el("showanswer").onclick();
await tick();
assert.equal(b.el("answer").hidden, false);
assert.equal(b.el("said").textContent, "Four.\n\nFive.");
assert.equal(b.el("showanswer").hidden, true);
assert.deepEqual(b.spoken, []);

b = await bar("ask");
await b.task(["Leap: Four."], { text: "done: answered" });
await b.send("voice", { answer: "close" });
assert.equal(b.el("showanswer").hidden, true, "never mind");
await b.task(["Leap: Six."], { text: "done: answered" });
await b.send("voice", { answer: "show" });
assert.equal(b.el("said").textContent, "Six.", "an old answer does not come back");

for (const [mode, want] of [["aloud", "aloud"], ["ask", "ask"]]) {
  b = await bar(mode);
  b.el("gear").onclick();
  assert.equal(b.el("answers").value, want);
  b.el("answers").value = "show";
  b.el("answers").onchange();
  assert.deepEqual({ ...b.told("answers") }, { how: "show" });
}
b = await bar("aloud");
await b.send("voice", { update: true });
assert.ok(b.calls.some((c) => c[0] === "check_updates"), "asked for by voice");
assert.equal(b.el("update").disabled, false, "and it can be asked for again");

b = await bar("aloud");
await b.send("begin", "x");
await b.send("ask", { text: "Leap wants to send something. Yes or no?", line: "press #3" });
assert.equal(b.el("exact").textContent, "press #3", "with what a yes is for");
assert.equal(b.el("question").hidden, false, "a question shows");
assert.match(b.spoken.at(-1), /Yes or no/);
await b.send("voice", { sure: true });
assert.equal(b.told("reply"), undefined, "a yes from the room is no answer");
b.el("yea").onclick();
await tick();
assert.deepEqual({ ...b.told("reply") }, { yes: true });
await b.send("asked", null);
assert.equal(b.el("question").hidden, true, "and goes when it is answered");
console.log("the bar is right");
process.exit(0);
