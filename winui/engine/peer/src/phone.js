"use strict";

const el = id => document.getElementById(id);
const invite = location.hash.slice(1);
history.replaceState(null, "", "/");
const valid = text => /^[\p{L}\p{N} ._'-]{1,32}$/u.test(text) && /[\p{L}\p{N}]/u.test(text);
const pause = ms => new Promise(resolve => setTimeout(resolve, ms));
const fmt = number => number.toLocaleString(undefined, { maximumFractionDigits: 2 });
const statusText = text => { el("status").textContent = text; };
function notice(text = "") {
  el("notice").textContent = text;
  el("notice").hidden = !text;
}
const rooms = new Map();
let station, block, current, selected = null;

async function post(path, key, body, stop) {
  const control = new AbortController();
  const abort = () => control.abort();
  const timer = setTimeout(abort, station?.timeout ?? 8000);
  if (stop?.aborted) abort();
  stop?.addEventListener("abort", abort);
  try {
    const response = await fetch(`/v1/${path}`, {
      method: "POST", body, signal: control.signal, credentials: "omit",
      mode: "same-origin", cache: "no-store", redirect: "error",
      headers: { Authorization: `Bearer ${key}` }
    });
    if (response.status === 409) throw new Error("The station is busy. Try again when ready.");
    if (!response.ok || response.headers.get("X-Rusty-Speed") !== "1")
      throw new Error("Session unavailable. Scan a fresh code on the PC.");
    if (response.headers.get("Content-Type") === "application/json") return await response.json();
    const bytes = await response.arrayBuffer();
    if (bytes.byteLength !== (path === "down" ? station.block : 0))
      throw new Error("Incomplete transfer.");
  } finally {
    clearTimeout(timer);
    stop?.removeEventListener("abort", abort);
  }
}

function choose(cell) {
  notice();
  selected = cell;
  for (const [i, button] of Array.from(el("map").children).entries()) {
    button.setAttribute("aria-pressed", String(i === cell));
  }
  el("room").value = rooms.get(cell)?.name ?? "";
}

for (let i = 0; i < 9; i++) {
  const button = document.createElement("button");
  button.textContent = String(i + 1);
  button.setAttribute("aria-label", `Square ${i + 1}`);
  button.setAttribute("aria-pressed", "false");
  button.onclick = () => { choose(i); if (!rooms.has(i)) el("room").focus(); };
  el("map").append(button);
}
el("clear").onclick = () => choose(null);
el("room").oninput = () => notice();

function draw(samples) {
  const rate = us => station.block * 8 / us;
  const peak = Math.max(1, ...samples.down.map(rate), ...samples.up.map(rate));
  for (const [key, plot] of [["down", "download"], ["up", "upload"]]) {
    const list = samples[key];
    el(key).textContent = list.length
      ? `${fmt(rate(list.reduce((a, b) => a + b) / list.length))} Mbps` : "—";
    el(plot).setAttribute("points", list.map((us, i) =>
      `${4 + 292 * i / (station.rounds - 1)},${64 - 60 * rate(us) / peak}`).join(" "));
  }
  el("progress").value = (samples.idle.length + samples.down.length + samples.up.length) /
    (station.probes + 2 * station.rounds);
}

async function run({ ticket, room }) {
  current = new AbortController();
  const signal = current.signal;
  const send = (path, body) => post(path, ticket, body, signal);
  async function timed(path, body) {
    const start = performance.now();
    await send(path, body);
    return Math.max(1, Math.round((performance.now() - start) * 1000));
  }
  const samples = { idle: [], down: [], up: [], loaded: [] };
  const report = () => send("report", JSON.stringify(samples));
  const label = room ? `${room.name} · ` : "";
  notice();
  el("location").disabled = true;
  el("measure").hidden = true;
  el("cancel").hidden = false;
  el("title").textContent = label + "Latency";
  el("latency").textContent = "Checking the local connection…";
  draw(samples);
  try {
    await Promise.all([send("echo"), send("echo")]);
    for (let i = 0; i < station.probes; i++) {
      samples.idle.push(await timed("echo"));
      draw(samples);
    }
    await report();
    let metrics;
    for (const direction of ["down", "up"]) {
      el("title").textContent = label + (direction === "down" ? "Download" : "Upload");
      for (let i = 0; i < station.rounds; i++) {
        const [elapsed, loaded] = await Promise.all([
          timed(direction, direction === "up" ? block : undefined),
          pause(1).then(() => timed("echo"))
        ]);
        samples[direction].push(elapsed);
        samples.loaded.push(loaded);
        draw(samples);
        metrics = await report();
      }
    }
    el("title").textContent = label + "Complete";
    el("latency").textContent = `Idle ${fmt(metrics[2])} ms · Jitter ${fmt(metrics[3])} ms · Loaded ${fmt(metrics[4])} ms`;
    if (room) {
      rooms.set(room.cell, room);
      const button = el("map").children[room.cell];
      const value = document.createElement("b");
      value.textContent = fmt(metrics[0]);
      button.textContent = room.name;
      button.append(value);
      button.setAttribute("aria-label", `${room.name}, ${value.textContent} Mbps`);
      if (selected === room.cell) choose(null);
    }
  } catch {
    const canceled = signal.aborted;
    current.abort();
    el("title").textContent = canceled ? "Canceled" : "Test interrupted";
    el("latency").textContent = "Only completed results are kept. Check the PC before retrying.";
    try { await post("cancel", ticket); } catch { /* The PC may have already ended this run. */ }
  } finally {
    current = null;
    el("location").disabled = false;
    el("measure").hidden = false;
    el("cancel").hidden = true;
  }
}

function end(text) {
  current?.abort();
  station = block = null;
  el("tests").hidden = el("leave").hidden = el("intro").hidden = true;
  statusText(text);
}

async function listen() {
  while (station) {
    try {
      const state = await post("poll", station.key);
      if (!station) return;
      el("measure").disabled = state.busy;
      statusText(`${station.station} · ${state.busy && !state.test ? "Busy" : "Connected"}`);
      if (state.test) await run(state.test);
    } catch {
      if (station) end("Disconnected. Scan a new QR code to rejoin.");
      return;
    }
    await pause(850);
  }
}

el("join").onclick = async () => {
  const name = el("device").value.trim();
  if (!valid(name)) return statusText("Use letters, digits, spaces or . _ - ' for the device name.");
  el("join").disabled = true;
  try {
    station = await post("join", invite, JSON.stringify(name));
    if (station.block !== 8388608 || station.rounds !== 6 || station.probes !== 6)
      throw new Error("Incompatible station. Scan a new code.");
    block = new Uint8Array(station.block);
    for (let i = 0; i < block.length; i += 65536) crypto.getRandomValues(block.subarray(i, i + 65536));
    el("intro").hidden = true;
    el("tests").hidden = el("leave").hidden = false;
    await listen();
  } catch {
    end("Unable to join. Check Wi-Fi and scan a fresh code on the PC.");
  }
};
el("measure").onclick = async () => {
  const name = el("room").value.trim();
  if ((name || selected !== null) && (selected === null || !valid(name)))
    return notice("Select a square and enter a room name using letters, digits, spaces or . _ - '.");
  notice();
  el("measure").disabled = true;
  try {
    await post("measure", station.key, JSON.stringify(name ? { name, cell: selected } : null));
  } catch (error) {
    notice(error.message);
  }
};
el("cancel").onclick = () => current?.abort();
el("leave").onclick = async () => {
  const key = station.key;
  end("You left the local session.");
  try { await post("leave", key); } catch { /* Idle pairings also expire automatically. */ }
};
if (!/^[a-f0-9]{48}$/.test(invite)) {
  end("Scan a new QR code in Rusty Speed Test on your PC.");
}
