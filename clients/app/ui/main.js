const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const $ = (id) => document.getElementById(id);

let now;
let busy = false;
let coding = false;
let steps = 0;
let acted = false;
let waiting = "";
const getting = {}; // how much of each download is here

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

const talking = (on) => { show("silence", on); show("aloudnow", !on); };
const answering = () => invoke("answering", { on: !$("answer").hidden || !!waiting });

function card(name) {
  name ??= now.agreed ? (now.speaker === null && now.answers === "aloud" ? "voices" : null) : "consent";
  if (name === "voices" && $("voices").hidden) voices();
  if (name !== "voices") sample.pause();
  if (!$("teach").hidden && name !== "teach") invoke("learn", { on: false });
  for (const id of ["guide", "settings", "consent", "offer", "teach", "voices"]) show(id, id === name);
  show("answer", false);
  $("gear").ariaExpanded = String(name === "settings");
  invoke("reading", { on: !!name });
  answering();
}

// Only voices on this computer: the others send the text to Microsoft.
// Some Linux web views have none, or no voices: answers are only shown there.
const speech = window.speechSynthesis;
const voice = () => {
  const own = (speech?.getVoices() ?? []).filter((v) => v.localService);
  return own.find((v) => v.lang.startsWith("en") && v.default) ?? own.find((v) => v.lang.startsWith("en"));
};
speech?.getVoices(); // the first call only loads them

const sample = new Audio();
let turn = 0; // goes up when Leap has to be quiet
let queue = Promise.resolve();
let speakers; // the sound output for Leap's own voice
let playing;
let slow = false; // this computer takes too long for Leap's own voice

function hush() {
  turn += 1;
  playing?.stop();
  speech?.cancel();
  talking(false);
  invoke("talks", { seconds: 0 });
}

function speak(text, force = false) {
  if (!force && now.answers !== "aloud") return;
  talking(true);
  const mine = turn;
  queue = queue.then(async () => {
    if (mine !== turn) return;
    talking(true); // the text before this one just ended
    if (!(await own(text, mine)) && mine === turn) await system(text);
    if (mine === turn) {
      await invoke("talks", { seconds: 0 });
      talking(false);
    }
  }).catch(() => {
    talking(false);
    invoke("talks", { seconds: 0 });
  });
}

async function system(text) {
  if (!voice()) return;
  const words = Object.assign(new SpeechSynthesisUtterance(text), { voice: voice(), rate: 1.1 });
  const done = new Promise((end) => (words.onend = words.onerror = end));
  // Leap stops listening first. If the end is never told, it listens again after that time.
  const seconds = 5 + Math.ceil(text.length / 9);
  await invoke("talks", { seconds });
  speech.speak(words);
  await Promise.race([done, wait(seconds)]);
}

const wait = (seconds) => new Promise((end) => setTimeout(end, seconds * 1000));

/** Say it with Leap's own voice, each part made while the one before plays. False: nothing was said. */
async function own(text, mine) {
  const parts = slow ? null : await invoke("parts", { text });
  if (!parts) return false;
  const make = (part) => part && invoke("sound", { part }).catch(() => null);
  let next = make(parts[0]);
  for (let i = 0; i < parts.length; i += 1) {
    const clip = await (i || !voice() ? next : Promise.race([next, wait(8)]));
    if (mine !== turn) return true;
    if (!clip) {
      if (!i) slow = clip === undefined;
      return i > 0;
    }
    next = make(parts[i + 1]);
    if (clip.byteLength) await play(new Float32Array(clip), mine);
    if (mine !== turn) return true;
  }
  return true;
}

async function play(clip, mine) {
  speakers ??= new AudioContext();
  await speakers.resume();
  const buffer = speakers.createBuffer(1, clip.length, 24000);
  buffer.copyToChannel(clip, 0);
  // Longer than it lasts: the next part may still have to be made.
  await invoke("talks", { seconds: Math.ceil(buffer.duration) + 15 });
  if (mine !== turn) return invoke("talks", { seconds: 0 });
  const source = Object.assign(speakers.createBufferSource(), { buffer });
  source.connect(speakers.destination);
  const done = new Promise((end) => (source.onended = end));
  playing = source;
  source.start();
  await Promise.race([done, wait(buffer.duration + 3)]);
}

const named = (id) => id[3].toUpperCase() + id.slice(4);

function voices() {
  const kinds = { bm: "British men", bf: "British women", am: "American men", af: "American women" };
  const list = $("speaker");
  list.replaceChildren();
  for (const [kind, label] of Object.entries(kinds)) {
    const group = Object.assign(document.createElement("optgroup"), { label });
    group.append(...now.speakers.filter((id) => id.startsWith(kind)).map((id) => new Option(named(id), id)));
    list.append(group);
  }
  if (voice()) list.add(new Option("The voice of this computer, no download", ""));
  list.value = now.speaker ?? "bm_george";
  $("usevoice").disabled = list.selectedIndex < 0;
  $("hear").disabled = !list.value;
  $("notvoice").textContent = now.speaker === null ? "Not now" : "Back";
}

async function choose(id) {
  await invoke("speaker", { id });
  now.speaker = id;
  slow = false;
}

function answer(text, quiet = false, wait = now.answers === "ask") {
  if (wait) {
    waiting = waiting ? `${waiting}\n\n${text}` : text;
    show("showanswer");
    say("Answer ready: \u201cshow it\u201d");
    return answering();
  }
  const before = $("answer").hidden ? "" : `${$("said").textContent}\n\n`;
  card(null);
  $("said").textContent = before + text;
  show("answer");
  invoke("reading", { on: true });
  answering();
  // A folder is for the eyes.
  if (!quiet) speak(text.split(/\n\n(?=[A-Z]:\\)/)[0]);
}

function reveal() {
  if (!waiting) return;
  const text = waiting;
  waiting = "";
  show("showanswer", false);
  answer(text, true, false);
  if (!busy) idle();
}

function drop() {
  waiting = "";
  show("showanswer", false);
  answering();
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
  $("answers").value = now.answers;
  $("voicenote").textContent = now.voice ? "Always listen follows only your voice" : "Always listen follows anyone it hears";
  $("voice").textContent = now.voice ? "Forget my voice" : "Follow only me";
  $("voice").disabled = !now.agreed;
  show("voicerow", now.windows);
  show("makerrow", now.windows);
  $("changevoice").textContent = now.speaker ? `Voice: ${named(now.speaker)}` : "Choose a voice";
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

$("read").onclick = () => {
  hush();
  card(null);
};
$("silence").onclick = hush;
$("aloudnow").onclick = () => speak($("said").textContent.split(/\n\n(?=[A-Z]:\\)/)[0], true);
$("showanswer").onclick = reveal;
$("how").onclick = guide;
$("notes").onclick = () => invoke("show_notes").catch(fail);
$("errors").onclick = () => invoke("show_errors").catch(fail);
const update = async () => {
  $("update").disabled = true;
  say("Checking for updates");
  try {
    const found = await invoke("check_updates");
    if (found) say(found);
    if ($("status").scrollWidth > $("status").clientWidth) answer(found, true, false);
  } catch (e) {
    fail(e);
  }
  $("update").disabled = false;
};
$("update").onclick = update;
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
$("answers").onchange = () => {
  now.answers = $("answers").value;
  if (now.answers !== "aloud") hush();
  invoke("answers", { how: now.answers }).catch(fail);
};
$("changevoice").onclick = () => card("voices");
$("speaker").onchange = $("hear").onclick = () => {
  hush();
  const id = $("speaker").value;
  $("usevoice").disabled = $("speaker").selectedIndex < 0;
  $("hear").disabled = !id;
  sample.pause();
  if (!id) return;
  sample.src = `voices/${id}.mp3`;
  // So Leap does not take it for a request.
  invoke("talks", { seconds: 6 });
  sample.play().catch((e) => e.name === "AbortError" || fail(e));
};
$("usevoice").onclick = () => choose($("speaker").value).then(() => card(null)).catch(fail);
$("notvoice").onclick = () => {
  if (now.speaker !== null) return settings(true);
  choose("").then(() => card(null)).catch(fail);
};
$("voice").onclick = async () => {
  if (now.voice) {
    await invoke("forget_voice").catch(fail);
    now = await invoke("state");
    return settings(true);
  }
  hush();
  $("part").textContent = "";
  $("sentence").textContent = "One moment";
  card("teach");
  invoke("learn", { on: true });
};
$("unteach").onclick = () => {
  settings(true);
  idle();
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
  hush();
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
  if ("get" in v) getting.model = v.get;
  if ("getvoice" in v) getting.voice = v.getvoice;
  if (v.load) getting.model = null;
  if ("get" in v || v.getvoice) {
    const parts = [getting.model != null && `speech model ${getting.model}% of 2.4 GB`, getting.voice != null && `voice ${getting.voice}%`];
    if (!busy) say(`Downloading, once: ${parts.filter(Boolean).join(", ")}`);
  } else if ("getvoice" in v && !busy) idle();
  if (v.load) say("Starting the speech model");
  if (v.hush) hush();
  if (v.teach) {
    $("sentence").textContent = v.teach;
    $("part").textContent = v.part;
    say("Listening");
  }
  if (v.learned) {
    now.voice = true;
    card(null);
    say("Leap knows your voice now");
  }
  if (v.unlearned) {
    settings(true);
    say(v.unlearned, true);
  }
  if (v.thanks && !busy) {
    if (!$("answer").hidden) {
      hush();
      card(null);
    }
    drop();
    invoke("close_panel").catch(fail);
    idle();
  }
  if (v.answer === "close") {
    hush();
    drop();
    card(null);
    invoke("close_panel").catch(fail);
    if (!busy) idle();
  }
  if (v.answer === "quiet") hush();
  if (v.answer === "show" || v.answer === "read") reveal();
  if (v.answer === "read" && !$("answer").hidden) speak($("said").textContent.split(/\n\n(?=[A-Z]:\\)/)[0], true);
  if (v.stranger) say("I only follow the voice I know");
  if (v.sure) say("Click Yes, or hold right Ctrl and say it");
  if (v.idle) idle();
  if (v.update) update();
  if (v.listen) say("Listening");
  if (v.think) say("Understanding");
  if (v.nothing) say("I heard nothing.");
  if (v.error) say(v.error, true);
  if (v.logged) say(v.logged);
  if (v.reminder) {
    say(v.reminder);
    speak(v.reminder);
  }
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

listen("ask", ({ payload }) => {
  hush();
  card(null);
  $("asks").textContent = payload.text;
  $("exact").textContent = payload.line;
  show("question");
  say("Yes or no?");
  speak(payload.text);
});
listen("asked", () => {
  hush();
  show("question", false);
});
for (const [id, yes] of [["yea", true], ["nay", false]]) $(id).onclick = () => invoke("reply", { yes }).catch(fail);
listen("offer", () => offer().catch(fail));
listen("install", ({ payload }) => say(payload < 100 ? `Downloading Plexar Harness: ${payload}%` : "Installing Plexar Harness"));

listen("begin", ({ payload }) => {
  hush();
  acted = false;
  drop();
  settings(false);
  steps = 0;
  working(true);
  say(payload);
});

listen("line", ({ payload }) => {
  if (payload.startsWith("(")) return; // timings
  if (payload.startsWith("Leap: ")) return answer(payload.slice(6));
  if (payload.startsWith("ok")) steps += 1;
  const verb = payload.match(/^ok\s+(\w+)/)?.[1];
  if (verb && !["read", "stock", "stats", "data", "wait"].includes(verb)) acted = true;
  say(payload.replace(/^(ok|failed|refused:)\s+/, (_, w) => (w === "ok" ? `Step ${steps}: ` : "Did not work: ")));
});
listen("done", ({ payload }) => {
  working(payload.more);
  say(payload.text, !payload.ok && !payload.text.startsWith("stopped"));
  // Some planners put their whole answer in done.
  if ((!acted || !payload.ok) && $("status").scrollWidth > $("status").clientWidth) answer(payload.text, !payload.ok);
  else if (payload.text.startsWith("unclear: ")) speak(payload.text.slice(9));
  if (waiting) say("Answer ready: \u201cshow it\u201d");
});

new ResizeObserver(() => invoke("fit", { height: $("bar").offsetHeight })).observe($("bar"));
load(true).catch(fail);
