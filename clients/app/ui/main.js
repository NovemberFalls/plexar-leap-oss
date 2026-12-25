const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const $ = (id) => document.getElementById(id);

let now;
let busy = false;
let coding = false;
let steps = 0;

const show = (id, on = true) => ($(id).hidden = !on);
const fail = (e) => say(String(e), true);

function say(text, bad = false) {
  $("status").textContent = text;
  $("status").classList.toggle("bad", bad);
  $("status").title = text; // the line may be too narrow for all of it
}

const idle = () => {
  $("mic").classList.toggle("awake", now.always && now.awake);
  if (!now.agreed) say("");
  else if (coding) say(`${coding} is still working`);
  else if (!now.always) say("Hold right Ctrl and speak");
  else say(now.awake ? "I\u2019m listening. Say \u201cLeap\u201d to pause" : "Say \u201cLeap\u201d to start talking");
};

function working(on) {
  busy = on;
  show("halt", on || coding);
  show("mode", !on);
  $("gear").disabled = on;
  $("mic").disabled = on || !now.agreed || now.always;
}

function card(name) {
  name ??= now.agreed ? null : "consent";
  for (const id of ["guide", "settings", "consent", "offer"]) show(id, id === name);
  show("answer", false);
  $("gear").ariaExpanded = String(name === "settings");
  invoke("reading", { on: !!name });
}

function answer(text) {
  const before = $("answer").hidden ? "" : `${$("said").textContent}\n\n`;
  card(null);
  $("said").textContent = before + text;
  show("answer");
  invoke("reading", { on: true });
}

function settings(open) {
  card(open ? "settings" : null);
  if (!open) return;
  show("setup", !now.agreed);
  show("wrong", false);
  $("key").value = "";
  const list = $("planners");
  list.querySelectorAll("label").forEach((l) => l.remove());
  for (const p of now.planners) {
    const label = document.createElement("label");
    const radio = Object.assign(document.createElement("input"), {
      type: "radio", name: "planner", value: p.id, checked: p.id === now.planner,
    });
    const pays = Object.assign(document.createElement("span"), { className: "small", textContent: p.pays });
    label.append(radio, p.name, pays);
    list.append(label);
  }
  const maker = $("maker");
  maker.replaceChildren(new Option(now.makers.length ? `Automatic: ${now.makers[0]}` : "None found", ""));
  for (const name of now.makers) maker.add(new Option(name, name));
  maker.value = now.makers.includes(now.maker) ? now.maker : "";
  maker.disabled = !now.makers.length;
  show("more", !now.makers.includes("Plexar Harness"));
  picked();
}

async function offer() {
  now = await invoke("state");
  show("offerkey", !now.plexar);
  show("offerwrong", false);
  $("harnesskey").value = "";
  $("install").textContent = now.harness ? "Continue" : "Install";
  card("offer");
}

const chosen = () => now.planners.find((p) => p.id === document.querySelector("[name=planner]:checked")?.value);

function picked() {
  const p = chosen();
  show("keyrow", !!p?.key);
  show("getkey", !!p?.page);
  $("key").placeholder = p?.ready ? "Saved. Type a new one to replace it" : "Paste your key";
}

function guide() {
  $("hush").checked = !now.guide;
  $("next").textContent = now.agreed ? "Got it" : "Next";
  card("guide");
}

async function load(starting = false) {
  now = await invoke("state");
  $("version").textContent = `Version ${now.version}`;
  $("who").textContent = now.recipient || "nobody";
  // A planner without its key cannot say who receives the screen.
  if (starting && now.guide) guide();
  else settings(now.recipient === null);
  $("mode").ariaChecked = String(now.always);
  working(busy);
  if (!busy && !$("status").textContent) idle();
}

$("planners").addEventListener("change", picked);
$("gear").onclick = () => settings($("settings").hidden);
$("other").onclick = () => settings(true);
$("back").onclick = () => settings(false);
$("close").onclick = () => {
  say("Closing");
  invoke("quit");
};

$("read").onclick = () => card(null);
$("how").onclick = guide;
$("notes").onclick = () => invoke("show_notes").catch(fail);
$("errors").onclick = () => invoke("show_errors").catch(fail);
$("getkey").onclick = () => invoke("get_key", { planner: chosen().id }).catch(fail);
$("next").onclick = async () => {
  now.guide = !$("hush").checked;
  await invoke("guide", { show: now.guide }).catch(fail);
  settings(!now.agreed);
};

$("save").onclick = async () => {
  show("wrong", false);
  $("save").disabled = true;
  $("save").textContent = "Checking";
  try {
    await invoke("choose", { planner: chosen().id, key: $("key").value || null });
    await load();
  } catch (e) {
    $("wrong").textContent = e;
    show("wrong");
  }
  $("save").disabled = false;
  $("save").textContent = "Save";
};
$("maker").onchange = () => {
  now.maker = $("maker").value;
  invoke("maker", { name: now.maker }).catch(fail);
};
$("more").onclick = () => offer().catch(fail);
$("getharnesskey").onclick = () => invoke("get_key", { planner: "plexar" }).catch(fail);
$("notnow").onclick = () => {
  invoke("decline");
  card(null);
};
$("install").onclick = async () => {
  show("offerwrong", false);
  $("install").disabled = $("notnow").disabled = true;
  say("Getting ready");
  try {
    await invoke("install", { key: $("harnesskey").value || null });
    now = await invoke("state");
    card(null);
    if (!coding) say("Plexar Harness is installed");
  } catch (e) {
    $("offerwrong").textContent = e;
    show("offerwrong");
    idle();
  }
  $("install").disabled = $("notnow").disabled = false;
};
$("ok").onclick = () => invoke("agree").then(() => load()).catch(fail);

$("halt").onclick = () => {
  say("Stopping");
  invoke("stop");
};
$("mode").onclick = async () => {
  await invoke("always", { on: !now.always }).catch(fail);
  $("status").textContent = "";
  await load();
};

const hold = (on) => invoke("hold", { on });
$("mic").onpointerdown = (e) => {
  e.currentTarget.setPointerCapture(e.pointerId);
  hold(true);
};
for (const end of ["pointerup", "pointercancel", "lostpointercapture"]) $("mic").addEventListener(end, () => hold(false));
$("mic").onkeydown = (e) => e.key === " " && !e.repeat && hold(true);
$("mic").onkeyup = (e) => e.key === " " && hold(false);
$("mic").onblur = () => hold(false);

listen("voice", ({ payload: v }) => {
  $("mic").classList.toggle("on", "level" in v || !!v.listen);
  if ("level" in v) return $("mic").style.setProperty("--level", Math.min(1, Math.sqrt(v.level) * 2.5));
  if ("get" in v) say(`Downloading the speech model, once: ${v.get}% of 2.4 GB`);
  if (v.load) say("Starting the speech model");
  if (v.idle) idle();
  if (v.listen) say("Listening");
  if (v.think) say("Understanding");
  if (v.nothing) say("I heard nothing.");
  if (v.error) say(v.error, true);
  if (v.logged) say(v.logged);
  if ("awake" in v) {
    now.awake = v.awake;
    idle();
  }
  if (v.task && busy) say(`Next: ${v.task}`);
});

listen("coding", ({ payload }) => {
  coding = payload.on && payload.who;
  working(busy);
  if (!coding) answer(payload.text);
  if (!coding && !busy) idle();
});

listen("offer", () => offer().catch(fail));
listen("install", ({ payload }) => say(payload < 100 ? `Downloading Plexar Harness: ${payload}%` : "Installing Plexar Harness"));

listen("begin", ({ payload }) => {
  settings(false);
  steps = 0;
  working(true);
  say(payload);
});

listen("line", ({ payload }) => {
  if (payload.startsWith("(")) return; // timings
  if (payload.startsWith("Leap: ")) return answer(payload.slice(6));
  if (payload.startsWith("ok")) steps += 1;
  say(payload.replace(/^(ok|failed|refused:)\s+/, (_, w) => (w === "ok" ? `Step ${steps}: ` : "Did not work: ")));
});
listen("done", ({ payload }) => {
  working(payload.more);
  say(payload.text, !payload.ok && !payload.text.startsWith("stopped"));
  // Some planners put their whole answer in done.
  if ($("status").scrollWidth > $("status").clientWidth) answer(payload.text);
});

new ResizeObserver(() => invoke("fit", { height: $("bar").offsetHeight })).observe($("bar"));
load(true).catch(fail);
