// ABOUTME: Connects the phone controls to the room's authenticated HTTPS API.
// ABOUTME: Updates playback in place while preserving edits, focus and slider gestures.
"use strict";
const el = (id) => document.getElementById(id);
const show = (id, visible) => {
  el(id).hidden = !visible;
};
const say = (message) => {
  el("action-feedback").textContent = message;
};
let state,
  volumeGesture = 0, // Counts slider edits, so that one finished edit cannot end a later one.
  editingVolume = false,
  first = true,
  presetNames = "",
  cover = "",
  coverRetry = 0;
let refreshTimer,
  reading, // The room read in flight.
  outdated = false; // That read began before the latest request for fresh state.

async function api(path, data) {
  const options =
    data === undefined
      ? { signal: AbortSignal.timeout(10000) }
      : {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify(data),
        };
  const response = await fetch("/api/" + path, options);
  const result = await response.json();
  if (!response.ok) {
    if (response.status === 401) {
      show("controls", false);
      show("access", true);
    }
    throw Error(result.error || "The room could not complete this request.");
  }
  return result;
}
function action(element, event, fn) {
  el(element).addEventListener(event, async (e) => {
    e.preventDefault();
    const button =
      e.submitter ||
      (e.currentTarget.tagName === "BUTTON" ? e.currentTarget : null);
    if (button) button.disabled = true;
    say("");
    try {
      await fn();
    } catch (err) {
      say(err.message);
    } finally {
      if (button) button.disabled = false;
    }
  });
}
function tab(name) {
  for (const btn of document.querySelectorAll("[data-tab]")) {
    const current = btn.dataset.tab === name;
    show(btn.dataset.tab, current);
    if (current) btn.setAttribute("aria-current", "page");
    else btn.removeAttribute("aria-current");
  }
  say("");
}
document
  .querySelectorAll("[data-tab]")
  .forEach((btn) => (btn.onclick = () => tab(btn.dataset.tab)));
document.querySelector(".brand").onclick = (e) => {
  e.preventDefault();
  if (state) tab("listen");
};
function time(ms) {
  const sec = Math.floor(ms / 1000);
  return Math.floor(sec / 60) + ":" + String(sec % 60).padStart(2, "0");
}
async function outputs() {
  const sel = el("output"),
    configured = state.settings.player.output,
    saved = sel.value || configured;
  const devices = (await api("outputs")) || [];
  sel.replaceChildren(
    new Option(
      devices.length ? "Choose an output" : "No audio output found",
      "",
    ),
  );
  for (const d of devices) sel.add(new Option(d.name || d.id, d.id));
  if (devices.some((d) => d.id === saved)) sel.value = saved;
  else if (!configured && devices.length === 1) sel.value = devices[0].id;
}
function editBand(band) {
  const row = document.createElement("fieldset");
  row.className = "band";
  row.setAttribute("aria-label", "Equalizer band");
  for (const [field, title, min, max, step] of [
    ["frequency_hz", "Hz", 10, 20000, "any"],
    ["gain_db", "Gain (dB)", -24, 24, "any"],
    ["q", "Q", 0.1, 20, "any"],
  ]) {
    const label = document.createElement("label"),
      input = document.createElement("input");
    label.textContent = title;
    input.type = "number";
    input.min = min;
    input.max = max;
    input.step = step;
    input.value = band[field];
    input.dataset.field = field;
    input.required = true;
    label.append(input);
    row.append(label);
  }
  const remove = document.createElement("button");
  remove.type = "button";
  remove.textContent = "−";
  remove.setAttribute("aria-label", "Remove this band");
  remove.onclick = () => row.remove();
  row.append(remove);
  el("bands").append(row);
}
function loadPreset() {
  const p = state.settings.presets[el("presets").value];
  if (!p) return;
  el("preset-name").value = p.name;
  el("preamp").value = p.preamp_db;
  el("bands").replaceChildren();
  (p.bands || []).forEach(editBand);
}
function formConfig() {
  return {
    name: el("name").value,
    server: el("server").value,
    output: el("output").value,
  };
}
function render() {
  const cfg = state.settings,
    p = state.player,
    live = state.listening;
  el("connection").textContent =
    {
      idle: "Offline",
      connected: "Connected",
      connecting: "Connecting…",
      retrying: "Reconnecting…",
      pairing: "Pairing",
      error: "Needs attention",
    }[p.phase] || p.phase;
  const namedPreset = cfg.selected || "Flat";
  const names = Object.keys(cfg.presets).sort();
  const signature = JSON.stringify(names);
  if (signature !== presetNames) {
    const selected = el("presets").value;
    el("presets").replaceChildren(...names.map((n) => new Option(n, n)));
    el("presets").value = names.includes(selected) ? selected : namedPreset;
    presetNames = signature;
  }
  if (first) {
    el("name").value = cfg.player.name;
    el("server").value = cfg.player.server;
    loadPreset();
    tab(cfg.wanted ? "listen" : "setup");
  }
  el("track").textContent =
    live.title ||
    (live.stream_id
      ? "Music Assistant stream"
      : cfg.wanted
        ? "Waiting for music."
        : "Ready to listen.");
  el("artist").textContent = live.artist || "";
  el("album").textContent = live.album || "";
  el("listen-hint").textContent = live.stream_id
    ? ""
    : p.phase === "connected"
      ? "Choose this room in Music Assistant and play a track."
      : cfg.wanted
        ? p.message
        : "Join Music Assistant in Setup.";
  const params = new URLSearchParams({ id: live.cover_id });
  if (live.cover_scope) params.set("scope", live.cover_scope);
  const coverURL = live.cover_id ? "/api/cover?" + params : "";
  if (
    cover !== coverURL ||
    (cover && el("cover").hidden && Date.now() > coverRetry)
  ) {
    cover = coverURL;
    show("cover", false);
    if (cover) {
      coverRetry = Date.now() + 20000;
      el("cover").src = cover;
    } else el("cover").removeAttribute("src");
  }
  const timed =
    Number.isFinite(live.duration_ms) &&
    live.duration_ms > 0 &&
    Number.isFinite(live.position_ms);
  show("clock", timed);
  if (timed) {
    el("timeline").max = live.duration_ms;
    el("timeline").value = live.position_ms;
    el("elapsed").textContent = time(live.position_ms);
    el("duration").textContent = time(live.duration_ms);
  }
  if (!editingVolume) {
    const db = live.volume_db ?? cfg.player.volume_db;
    el("volume").value = db;
    el("level").textContent =
      db + (cfg.wanted && live.volume_db == null ? " dB (saved)" : " dB");
  }
  show("mute", Boolean(live.stream_id) && live.listener_muted != null);
  el("mute").textContent = live.listener_muted ? "Unmute" : "Mute";
  if (live.server_muted)
    el("listen-hint").textContent = "Muted in Music Assistant.";
  el("received").textContent = live.received_format || "Awaiting stream";
  el("processing").textContent =
    {
      active: "DSP active",
      configured: "Preset configured",
      bypass: "Bypassed",
      recovery_required: "Needs attention",
    }[live.graph_state] || "Awaiting stream";
  el("output-format").textContent = live.output_format || "Awaiting output";
  el("sound-info").textContent =
    state.sound_message || (cfg.desired_preset ? "Saved for this room." : "");
  show("leave", cfg.wanted);
  show("recovery", Boolean(cfg.player.server));
  el("join-button").textContent =
    p.phase === "error" ? "Retry connection" : "Join Music Assistant";
  show("pair-code", Boolean(p.code));
  el("code").textContent = p.code || "";
  el("player-info").textContent = p.message || "";
  show("controls", true);
  show("access", false);
}
el("cover").onload = () => show("cover", true);
el("cover").onerror = () => show("cover", false);
async function readRoom() {
  let next;
  do {
    outdated = false;
    try {
      next = await api("room");
    } catch (err) {
      if (state) el("connection").textContent = "Reconnecting…";
      throw err;
    }
  } while (outdated);
  state = next;
  render();
  first = false;
  el("refresh-feedback").textContent = "";
}
// Resolves after a read that began no earlier than this call, so a command always sees its own result.
async function refresh() {
  outdated = true;
  reading ??= readRoom().finally(() => (reading = undefined));
  await reading;
  if (!el("output").options.length) await outputs();
}
async function poll() {
  clearTimeout(refreshTimer);
  try {
    await refresh();
  } catch (err) {
    el("refresh-feedback").textContent = err.message;
  }
  if (el("access").hidden) refreshTimer = setTimeout(poll, 1500);
}
action("login", "submit", async () => {
  await api("login", { key: el("key").value.trim() });
  show("access", false);
  el("key").value = "";
  await poll();
});
action("refresh", "click", outputs);
action("join", "submit", async () => {
  await api("join", formConfig());
  await refresh();
});
action("pair", "click", async () => {
  if (!el("join").reportValidity()) return;
  await api("pair", formConfig());
  await refresh();
});
action("leave", "click", async () => {
  await api("leave", {});
  await refresh();
});
el("volume").oninput = () => {
  editingVolume = true;
  volumeGesture++;
  el("level").textContent = el("volume").value + " dB";
};
action("volume", "change", async () => {
  const gesture = volumeGesture;
  try {
    await api("volume", { db: Number(el("volume").value) });
  } finally {
    if (gesture === volumeGesture) editingVolume = false;
    await refresh();
  }
});
action("mute", "click", async () => {
  try {
    const muted = state.listening.listener_muted;
    if (muted != null) await api("mute", { muted: !muted });
  } finally {
    await refresh();
  }
});
action("add-band", "click", () => {
  if (el("bands").children.length >= 12)
    throw Error("A preset supports up to 12 bands.");
  editBand({ frequency_hz: 1000, gain_db: 0, q: 1 });
});
action("load", "click", loadPreset);
action("editor", "submit", async () => {
  const bands = Array.from(el("bands").children, (row) =>
    Object.fromEntries(
      Array.from(row.querySelectorAll("input"), (i) => [
        i.dataset.field,
        Number(i.value),
      ]),
    ),
  );
  const name = el("preset-name").value.trim();
  await api("presets", { name, preamp_db: Number(el("preamp").value), bands });
  await refresh();
  if (!Array.from(el("presets").options).some((o) => o.value === name))
    el("presets").add(new Option(name, name));
  el("presets").value = name;
  say("Saved " + name + ".");
});
for (const [button, bypass] of [
  ["apply", false],
  ["bypass", true],
])
  action(button, "click", async () => {
    await api("sound", { preset: el("presets").value, bypass });
    await refresh();
  });
async function start() {
  const key = new URLSearchParams(location.hash.slice(1)).get("key");
  if (location.hash) history.replaceState(null, "", location.pathname);
  if (key) {
    try {
      await api("login", { key });
    } catch (err) {
      say(err.message);
      show("access", true);
      return;
    }
  }
  await poll();
}
start();
