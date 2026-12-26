const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const $ = (id) => document.getElementById(id);

function show({ said, heard, error, start }) {
  $("heard").className = error ? "bad" : "small";
  $("heard").textContent = error ?? start ?? heard ?? "";
  if (start) $("lines").replaceChildren();
  if (!said) return;
  const p = document.createElement("p");
  p.textContent = said;
  p.dataset.tauriDragRegion = "";
  $("lines").append(p);
  while ($("lines").children.length > 2) $("lines").firstChild.remove();
}

$("close").onclick = () => invoke("stop_captions");
await listen("captions", ({ payload }) => show(payload));
show(await invoke("captions_now"));
