// Railworld Studio: the page. Everything it learns or sends goes through the backend's commands.
const invoke = window.__TAURI__.core.invoke;

const STEPS = {
  server: "Server", survey: "Vermessen", plan: "Planen", works: "Erdbau",
  tracks: "Gleise", signals: "Signale", catenary: "Oberleitung", package: "Packen",
};
const STATES = { waiting: "wartet", running: "läuft", review: "Plan prüfen", done: "fertig", failed: "fehlgeschlagen" };
const POLL_MS = 3000;

let config = null;
let target = "local";
let reachable = false;

const $ = (sel) => document.querySelector(sel);

// ---- targets -------------------------------------------------------------------------------------------------

function fillTargets() {
  const select = $("#target");
  select.replaceChildren();
  const add = (value, label) => {
    const o = document.createElement("option");
    o.value = value;
    o.textContent = label;
    select.append(o);
  };
  add("local", "Dieser Rechner");
  for (const r of config.remotes) add(r.name, r.name);
  if (![...select.options].some((o) => o.value === target)) target = "local";
  select.value = target;
}

async function checkTarget() {
  const dot = $("#target-state");
  try {
    const health = await invoke("api", { target, method: "GET", path: "/health", body: null });
    reachable = true;
    dot.className = "dot up";
    dot.title = "erreichbar";
    checkServerVersion(health);
  } catch (e) {
    reachable = false;
    dot.className = "dot down";
    dot.title = String(e);
    serverNotice = null;
    renderNotices();
  }
  $("#local-start").hidden = reachable || target !== "local";
  $("#order button[type=submit]").disabled = !reachable;
  if (!reachable) {
    $("#jobs-note").textContent = target === "local" ? "Der Dienst auf diesem Rechner läuft nicht." : "Server nicht erreichbar.";
  }
}

async function startLocal() {
  const button = $("#local-start");
  button.disabled = true;
  button.textContent = "startet …";
  try {
    await invoke("local_start");
  } catch (e) {
    $("#jobs-note").textContent = String(e);
  }
  button.disabled = false;
  button.textContent = "Dienst starten";
  await refresh();
}

// ---- order form ----------------------------------------------------------------------------------------------

function formParams() {
  const form = new FormData($("#order"));
  const params = {};
  for (const [key, value] of form.entries()) {
    const v = String(value).trim();
    if (v === "") continue;
    params[key] = key === "name" ? v : Number(v);
  }
  if ("seed" in params && !Number.isInteger(params.seed)) delete params.seed;
  params.review = $("#order input[name=review]").checked;
  return params;
}

function updateRanges() {
  for (const out of document.querySelectorAll("output[data-for]")) {
    const input = $(`input[name=${out.dataset.for}]`);
    out.textContent = input.value + (out.dataset.unit || "");
  }
  // A rough guess from the builds so far: the area to survey and build on, and the stations' tracks.
  const p = formParams();
  const km = (2 * p.size) / 1000;
  const minutes = Math.round(3 + 0.03 * km * km + 1.2 * p.stations + 0.8 * (p.branches || 0));
  const fits = Math.floor((km * 1000) / p.spacing) ** 2;
  let text = `Etwa ${minutes < 90 ? minutes + " Minuten" : (minutes / 60).toFixed(1) + " Stunden"} auf einem kräftigen Rechner.`;
  if (p.stations > fits) text += ` Für ${p.stations} Bahnhöfe mit ${p.spacing} m Abstand ist die Karte eher zu klein.`;
  $("#estimate").textContent = text;
}

/**
 * Puts a job's settings, its seed among them, into the order form: the same world again, with what the planner and
 * the mods have learnt since. Left to check and start by hand.
 */
function orderAgain(params) {
  const form = $("#order");
  for (const field of form.querySelectorAll("input[name], select[name]")) {
    if (!(field.name in params)) continue;
    const value = params[field.name];
    if (field.type === "checkbox") field.checked = Boolean(value);
    // 0 GB is the automatic share of the machine: the field stays empty for it.
    else field.value = field.name === "memory_gb" && !value ? "" : String(value);
  }
  updateRanges();
  const from = $("#order-from");
  from.textContent = `Einstellungen und Seed von „${params.name}“ übernommen. Prüfen, dann „Welt generieren“.`;
  from.hidden = false;
  form.scrollIntoView({ behavior: "smooth", block: "start" });
  form.querySelector("input[name=name]").focus({ preventScroll: true });
}

async function order(event) {
  event.preventDefault();
  const error = $("#order-error");
  error.hidden = true;
  const button = $("#order button[type=submit]");
  button.disabled = true;
  try {
    // A server builds with the same mods as this machine's folder: what it lacks goes over first.
    if (target !== "local") {
      button.textContent = "Mods werden übertragen …";
      const synced = await invoke("sync_mods", { target });
      if (synced.sent || synced.removed) {
        $("#jobs-note").textContent = `${synced.sent} Mods übertragen, ${synced.removed} entfernt`;
      }
    }
    await invoke("api", { target, method: "POST", path: "/jobs", body: formParams() });
    $("#order input[name=name]").value = "";
    $("#order input[name=seed]").value = "";
    $("#order-from").hidden = true;
    await refresh();
  } catch (e) {
    error.textContent = String(e);
    error.hidden = false;
  }
  button.textContent = "Welt generieren";
  button.disabled = !reachable;
}

// ---- maps ----------------------------------------------------------------------------------------------------

// Open maps by target and job: their element moves into each new rendering of the job, so zoom and position stay.
const maps = new Map();
const autoOpened = new Set();
// Buttons asking "Wirklich …?" by target, job and action, until when they ask.
const armed = new Map();

async function openMap(key, id) {
  const preview = await invoke("api", { target, method: "GET", path: `/jobs/${id}/preview.json`, body: null });
  const wrap = document.createElement("div");
  wrap.className = "map";
  const canvas = document.createElement("canvas");
  const legend = document.createElement("div");
  legend.className = "legend";
  const lines = preview.lines.reduce((n, l) => ({ ...n, [l.kind]: (n[l.kind] || 0) + 1 }), {});
  const bridges = preview.structures.filter((s) => s.kind === "bridge").length;
  const tunnels = preview.structures.length - bridges;
  for (const [cls, label] of [
    ["fast", "Schnellfahrstrecke"], ["main", "Hauptstrecke"], ["branch", "Nebenbahn"], ["station", "Bahnhofsgleise"],
    ["bridge", `${bridges} Brücken`], ["tunnel", `${tunnels} Tunnel`], ["stop", `${preview.stations.length} Bahnhöfe`],
  ]) {
    if (["fast", "main", "branch"].includes(cls) && !lines[cls]) continue;
    const item = document.createElement("span");
    item.className = `key ${cls}`;
    item.textContent = label;
    legend.append(item);
  }
  const hint = document.createElement("span");
  hint.className = "hint";
  hint.textContent = "Mausrad zoomt · ziehen verschiebt · Doppelklick zeigt alles";
  legend.append(hint);
  wrap.append(canvas, legend);
  const map = new window.PlanMap(canvas, preview);
  maps.set(key, { wrap, map });
  // Drawn once it is on the page and has its size.
  requestAnimationFrame(() => requestAnimationFrame(() => map.draw()));
}

// ---- jobs ----------------------------------------------------------------------------------------------------

/** What the job cards' downloads are called. */
const LABELS = { "world.zip": "Welt", "mods.zip": "Mods", "modpack.mrpack": "Modrinth-Pack", "modpack-mods.mrpack": "Pack ohne Welt", "server.zip": "Server-Zip" };

/**
 * Downloads started from a card, by target/job/file: what to show under it. Kept here, not in the card, which is
 * drawn anew every few seconds.
 */
const fetches = new Map();
/** Open panels of temporary download links, by target/job. */
const linkPanels = new Map();

/** The address a computer is reached at, for links others open. */
function baseUrl() {
  if (target === "local") return "http://127.0.0.1:7878";
  return (config?.remotes.find((r) => r.name === target)?.url || "").replace(/\/+$/, "");
}

/**
 * Opens or closes a job's panel of temporary links: one per download, good for the time chosen and without the
 * token, for a panel's "download from URL" (Pelican, Pterodactyl) or a browser on another machine.
 */
async function toggleLinks(job, node) {
  const key = `${target}/${job.id}`;
  if (linkPanels.has(key)) {
    linkPanels.get(key).remove();
    linkPanels.delete(key);
    return;
  }
  const panel = document.createElement("div");
  panel.className = "links";
  linkPanels.set(key, panel);
  node.querySelector(".job-actions").before(panel);
  const head = document.createElement("div");
  head.className = "links-head";
  const title = document.createElement("span");
  title.className = "links-title";
  title.textContent = "Download-Links";
  const hours = document.createElement("select");
  for (const [h, text] of [[1, "1 Stunde"], [24, "24 Stunden"], [168, "7 Tage"]]) hours.add(new Option(`gültig ${text}`, h, h === 24, h === 24));
  head.append(title, hours);
  const rows = document.createElement("div");
  rows.className = "links-rows";
  const note = document.createElement("p");
  note.className = "links-note";
  note.textContent =
    target === "local"
      ? "Diese Links zeigen auf diesen Rechner und gehen nur hier. Für einen Server im Netz den Auftrag dort bauen."
      : "Ohne Token nutzbar, je Link nur diese eine Datei und nur bis zum Ablauf. Etwa in Pelican unter „Download from URL“ einfügen; die Server-Zip ist ein fertiger NeoForge-Server.";
  panel.append(head, rows, note);
  const make = async () => {
    rows.replaceChildren();
    const base = baseUrl();
    for (const file of ["server.zip", "world.zip", "modpack.mrpack", "modpack-mods.mrpack", "mods.zip"]) {
      const row = document.createElement("div");
      row.className = "link-row";
      const label = document.createElement("span");
      label.className = "link-label";
      label.textContent = LABELS[file];
      const field = document.createElement("input");
      field.readOnly = true;
      field.value = "wird erstellt …";
      const copy = document.createElement("button");
      copy.type = "button";
      copy.className = "ghost";
      copy.textContent = "Kopieren";
      copy.disabled = true;
      row.append(label, field, copy);
      rows.append(row);
      try {
        const link = await invoke("api", { target, method: "POST", path: `/jobs/${job.id}/${file}/link`, body: { hours: Number(hours.value) } });
        field.value = base + link.path;
        field.title = `gültig bis ${new Date(link.expires * 1000).toLocaleString("de-DE")}`;
        copy.disabled = false;
        copy.addEventListener("click", async () => {
          await navigator.clipboard.writeText(field.value);
          copy.textContent = "Kopiert";
          setTimeout(() => (copy.textContent = "Kopieren"), 1500);
        });
        field.addEventListener("focus", () => field.select());
      } catch (e) {
        field.value = german(String(e));
        row.classList.add("failed");
      }
    }
  };
  hours.addEventListener("change", make);
  await make();
}

/** The element that shows a job's downloads, by job id, kept across the card's redrawing. */
const fetchLines = new Map();

/** Shows every download under its job's card, with how far it is while it runs. */
async function showFetches() {
  let progress = {};
  try {
    progress = (await invoke("downloads")) || {};
  } catch {
    // An app without the command shows the text alone.
  }
  for (const [key, f] of fetches) {
    if (f.until && Date.now() > f.until) fetches.delete(key);
  }
  for (const card of document.querySelectorAll(".job[data-id]")) {
    let line = card.querySelector(".job-fetch");
    const mine = [...fetches].filter(([key, f]) => key.startsWith(`${target}/`) && f.job === card.dataset.id);
    if (!mine.length) {
      line?.remove();
      continue;
    }
    if (!line) {
      // The same element into the card drawn anew, its bars where they were.
      line = fetchLines.get(card.dataset.id) || document.createElement("div");
      line.className = "job-fetch";
      fetchLines.set(card.dataset.id, line);
      card.querySelector(".job-detail").after(line);
    }
    // The rows already there are changed in place, so the bar glides on instead of starting over each time.
    const rows = mine.map(([key, f]) => {
      const fresh = fetchRow(f, progress[key], key);
      fresh.dataset.key = key;
      const old = [...line.children].find((r) => r.dataset.key === key);
      if (!old) return fresh;
      old.className = fresh.className;
      old.querySelector(".fetch-state").textContent = fresh.querySelector(".fetch-state").textContent;
      // The cancel button stays as it is (it may say it is stopping) while the download runs, and goes after.
      const button = old.querySelector(".fetch-cancel");
      if (button && !fresh.querySelector(".fetch-cancel")) button.remove();
      if (!button && fresh.querySelector(".fetch-cancel")) old.querySelector(".fetch-side").append(fresh.querySelector(".fetch-cancel"));
      old.querySelector(".bar").className = fresh.querySelector(".bar").className;
      old.querySelector(".fill").style.width = fresh.querySelector(".fill").style.width;
      old.querySelector(".fetch-meta").textContent = fresh.querySelector(".fetch-meta").textContent;
      return old;
    });
    // Put in anew only when rows came or went: every putting in starts the bar's stripes over.
    if (rows.length !== line.children.length || rows.some((r, i) => line.children[i] !== r)) line.replaceChildren(...rows);
  }
}
setInterval(() => fetches.size && showFetches(), 500);

// The stripes of a bar whose end is not known yet move with the clock, not with a CSS animation: the card is drawn
// anew every few seconds, and an animation started over each time it was.
(function stripes() {
  const shift = `${Math.round((performance.now() / 25) % 32)}px 0`;
  for (const fill of document.querySelectorAll(".fetch .bar.unknown .fill")) fill.style.backgroundPosition = shift;
  requestAnimationFrame(stripes);
})();

/**
 * One download as a card of its own: its name and state, a bar like the steps' (yellow while it loads, green once
 * saved, red when it broke off), and below it how much, how fast and how long still.
 */
function fetchRow(f, p, key) {
  const el = (tag, cls, text) => {
    const e = document.createElement(tag);
    if (cls) e.className = cls;
    if (text !== undefined) e.textContent = text;
    return e;
  };
  const mb = (n) => (n / 1048576).toLocaleString("de-DE", { maximumFractionDigits: n < 10485760 ? 1 : 0 });
  const loading = p && !f.until;
  if (loading) {
    // Speed over the last seconds, evened out so the time left does not jump about.
    const now = performance.now();
    if (f.at && now > f.at) {
      const rate = ((p[0] - f.bytes) / (now - f.at)) * 1000;
      f.rate = f.rate ? f.rate * 0.8 + rate * 0.2 : rate;
    }
    f.at = now;
    f.bytes = p[0];
  }
  const state = f.cancelled ? "cancelled" : f.failed ? "failed" : f.until ? "done" : loading ? "running" : "waiting";
  const row = el("div", `fetch ${state}`);
  const head = el("div", "fetch-head");
  const words = { cancelled: "abgebrochen", failed: "fehlgeschlagen", done: "gespeichert", running: "lädt", waiting: "wird vorbereitet" };
  const side = el("span", "fetch-side");
  side.append(el("span", "fetch-state", words[state]));
  if (state === "running" || state === "waiting") {
    const stop = el("button", "fetch-cancel ghost", "Abbrechen");
    stop.type = "button";
    stop.title = "Download abbrechen";
    stop.addEventListener("click", async () => {
      stop.disabled = true;
      stop.textContent = "bricht ab …";
      await invoke("cancel_download", { key });
    });
    side.append(stop);
  }
  head.append(el("span", "fetch-label", f.label), side);
  const bar = el("div", "bar");
  const fill = el("div", "fill");
  const share = loading && p[1] ? p[0] / p[1] : null;
  fill.style.width = state === "done" || state === "failed" ? "100%" : share !== null ? `${Math.max(2, share * 100)}%` : "100%";
  if (state === "waiting" || (loading && share === null)) bar.classList.add("unknown");
  bar.append(fill);
  let meta = "";
  if (loading) {
    const parts = [p[1] ? `${mb(p[0])} / ${mb(p[1])} MB` : `${mb(p[0])} MB`];
    if (share !== null) parts.unshift(`${Math.floor(share * 100)} %`);
    if (f.rate > 0) {
      parts.push(`${mb(f.rate)} MB/s`);
      if (p[1]) parts.push(`noch ${duration(Math.max(1, Math.round((p[1] - p[0]) / f.rate)))}`);
    }
    meta = parts.join(" · ");
  } else if (state === "waiting") {
    meta = "Der Server packt die Datei, das dauert bei einer großen Welt eine Minute.";
  } else {
    meta = f.text;
  }
  row.append(head, bar, el("div", "fetch-meta", meta));
  return row;
}

function duration(seconds) {
  if (seconds < 60) return `${seconds} s`;
  const m = Math.floor(seconds / 60);
  return m < 60 ? `${m} min` : `${Math.floor(m / 60)} h ${m % 60} min`;
}

function describe(p) {
  const km = ((2 * p.size) / 1000).toLocaleString("de-DE", { maximumFractionDigits: 1 });
  const fast = p.fast_stations ? ` · ${p.fast_stations} Halte an der Schnellfahrstrecke` : "";
  return `${km} × ${km} km · ${p.stations} Bahnhöfe · ${p.spacing} m Abstand · ${p.branches} Nebenbahnen${fast} · Seed ${p.seed}`;
}

// What the service reports, in German where it says something known.
const ERRORS = [
  [/^cancelled$/, "abgebrochen"],
  [/^the service stopped while the job ran$/, "Der Dienst wurde beendet, während der Auftrag lief."],
  [/found only (\d+) place\(s\) level and dry enough/, "Nur $1 Plätze eben und trocken genug für einen Bahnhof: größere Karte oder kleinerer Abstand."],
  [/no mods in|mods folder/, "Auf dem Rechner fehlen die Mods: in den Einstellungen den Mods-Ordner angeben."],
  [/no way through the terrain/, "Zwischen zwei Bahnhöfen fand sich keine Trasse durch das Gelände: anderer Seed oder größere Karte."],
  [/^the server stopped \(exit (?:status|code): (-?\d+)\) before "(.*)"$/, "Der Minecraft-Server hat sich mit Code $1 beendet, bevor „$2“ kam."],
  [/^the server failed: (.*)$/, "Der Minecraft-Server ist abgestürzt: $1"],
];

// The first line is the message; what follows (the server's crash report and last log lines) stays as it is.
function german(full) {
  const [message, ...rest] = full.split("\n");
  let tail = rest.length ? "\n" + rest.join("\n") : "";
  // The one cause the user can mend at once, said before the log.
  if (/OutOfMemoryError/.test(full)) {
    tail = "\nDem Server ging der Arbeitsspeicher aus. Gib dem Job unter „Speicher des Servers (GB)“ mehr, etwa 8 bis 12 GB, oder lass weniger Jobs gleichzeitig laufen." + tail;
  }
  for (const [pattern, text] of ERRORS) {
    const m = message.match(pattern);
    if (m) return text.replace(/\$(\d)/g, (_, i) => m[i]) + tail;
  }
  return full;
}

/// The built network in a line, from what the steps reported.
function summary(job) {
  const detail = (name) => job.steps.find((s) => s.name === name)?.detail || "";
  const n = (text, re) => (text.match(re) || [])[1];
  const parts = [];
  const tracks = detail("tracks");
  const laid = n(tracks, /(\d+) of \d+ connections laid/);
  if (laid) parts.push(`${laid} Gleisverbindungen`);
  const stops = n(tracks, /(\d+) of \d+ stops/);
  if (stops) parts.push(`${stops} Halte`);
  const signals = n(detail("signals"), /signals: (\d+) set/);
  if (signals) parts.push(`${signals} Signale`);
  const masts = n(detail("catenary"), /done: (\d+) masts/);
  if (masts) parts.push(`${masts} Oberleitungsmasten`);
  const size = n(detail("package"), /\((\d+) MB\)/);
  if (size) parts.push(`${size} MB`);
  return parts.join(" · ");
}

// Open log views by "target/job": each reads the job's server log every few seconds, kept across redrawing.
const logPanels = new Map();
const LOG_POLL_MS = 3000;

/** Opens or closes the live view of a job's Minecraft server log under its card. */
function toggleLog(key, id) {
  if (logPanels.has(key)) {
    const open = logPanels.get(key);
    clearInterval(open.timer);
    open.wrap.remove();
    logPanels.delete(key);
    return;
  }
  const wrap = document.createElement("div");
  wrap.className = "job-log";
  const head = document.createElement("p");
  head.className = "hint";
  head.textContent = "Server-Log wird geladen …";
  const pre = document.createElement("pre");
  wrap.append(head, pre);
  const jobTarget = target;
  const load = async () => {
    try {
      const log = await invoke("api", { target: jobTarget, method: "GET", path: `/jobs/${id}/log`, body: null });
      // Following the end unless the user scrolled up to read.
      const atEnd = pre.scrollTop + pre.clientHeight >= pre.scrollHeight - 24;
      head.textContent = `Server-Log (${log.server}), die letzten ${log.lines.length} Zeilen, alle ${LOG_POLL_MS / 1000} s neu`;
      pre.textContent = log.lines.join("\n");
      if (atEnd) pre.scrollTop = pre.scrollHeight;
    } catch (e) {
      head.textContent = /no server log yet|no such file/.test(String(e)) ? "Noch kein Server-Log: der Server ist noch nicht gestartet." : `Log nicht lesbar: ${e}`;
    }
  };
  logPanels.set(key, { wrap, timer: setInterval(load, LOG_POLL_MS) });
  load();
}

function renderJob(job) {
  const node = $("#job-template").content.firstElementChild.cloneNode(true);
  node.dataset.id = job.id;
  node.querySelector(".job-name").textContent = job.params.name;
  node.querySelector(".job-params").textContent = describe(job.params);
  const badge = node.querySelector(".badge");
  const discarded = job.state === "failed" && job.error === "discarded";
  const cancelled = job.state === "failed" && (job.error === "cancelled" || discarded);
  badge.textContent = job.cancelling ? "bricht ab …" : discarded ? "verworfen" : cancelled ? "abgebrochen" : STATES[job.state] || job.state;
  badge.classList.add(cancelled || job.cancelling ? "cancelled" : job.state);
  if (job.state === "review") node.classList.add("review");

  const now = Math.floor(Date.now() / 1000);
  const steps = node.querySelector(".steps");
  let current = null;
  for (const step of job.steps) {
    const li = document.createElement("li");
    // A cancel is no error: the step it stopped at stays grey.
    li.className = cancelled && step.state === "failed" ? "waiting" : step.state;
    const bar = document.createElement("div");
    bar.className = "bar";
    const fill = document.createElement("div");
    fill.className = "fill";
    const percent = step.state === "done" ? 100 : step.state === "running" ? Math.max(4, step.progress || 0) : 0;
    fill.style.width = percent + "%";
    bar.append(fill);
    li.append(bar, STEPS[step.name] || step.name);
    // How long it took, or runs so far.
    const end = step.state === "running" ? now : step.finished;
    if (step.started && end && step.state !== "waiting") {
      const took = document.createElement("span");
      took.className = "took";
      took.textContent = duration(Math.max(0, end - step.started));
      li.append(took);
    }
    li.title = step.detail || "";
    steps.append(li);
    if (step.state === "running" || step.state === "failed") current = step;
  }

  const started = job.steps[0].started;
  const finished = [...job.steps].reverse().find((s) => s.finished)?.finished;
  let detail = "";
  if (job.cancelling) {
    detail = "Wird abgebrochen: der Minecraft-Server speichert die Welt und stoppt, das dauert bis zu einer Minute.";
  } else if (job.state === "review") {
    detail = "Geplant. Der Bau wartet, bis du den Netzplan freigibst.";
  } else if (job.state === "running" && current) {
    const since = current.started ? ` seit ${duration(now - current.started)}` : "";
    detail = `${STEPS[current.name]}${current.progress ? " " + current.progress + " %" : ""}${since} · Auftrag läuft seit ${duration(now - started)}`;
  } else if (job.state === "done" && started && finished) {
    detail = `In ${duration(finished - started)} gebaut · ${summary(job)}`;
  }
  node.querySelector(".job-detail").textContent = detail;
  node.querySelector(".job-error").textContent = job.state === "failed" && !cancelled ? german(job.error || "") : "";

  const actions = node.querySelector(".job-actions");
  const action = (label, fn, cls) => {
    const b = document.createElement("button");
    b.textContent = label;
    if (cls) b.className = cls;
    b.addEventListener("click", async () => {
      b.disabled = true;
      try { await fn(); } catch (e) { node.querySelector(".job-error").textContent = String(e); }
      b.disabled = false;
    });
    actions.append(b);
  };
  // An action that asks once more in its own button before it acts; the question outlasts the list's redrawing.
  const confirmed = (label, question, what, fn, cls) => {
    const b = document.createElement("button");
    const armedKey = `${target}/${job.id}/${what}`;
    const isArmed = () => (armed.get(armedKey) || 0) > Date.now();
    const show = () => {
      b.textContent = isArmed() ? question : label;
      b.className = `${cls || ""} danger${isArmed() ? " armed" : ""}`;
    };
    show();
    b.addEventListener("click", async () => {
      if (!isArmed()) {
        armed.set(armedKey, Date.now() + 4000);
        show();
        setTimeout(show, 4100);
        return;
      }
      armed.delete(armedKey);
      b.disabled = true;
      try { await fn(); } catch (e) { node.querySelector(".job-error").textContent = String(e); }
      b.disabled = false;
    });
    return b;
  };
  if ((job.state === "waiting" || job.state === "running" || job.state === "review") && !job.cancelling) {
    actions.append(confirmed("Abbrechen", "Wirklich abbrechen?", "cancel", async () => {
      await invoke("api", { target, method: "POST", path: `/jobs/${job.id}/cancel`, body: null });
      await refresh();
    }));
  }
  const planned = job.steps.find((s) => s.name === "plan")?.state === "done";
  const key = `${target}/${job.id}`;
  // A plan to approve opens its map by itself, once: closed again, it stays closed.
  if (job.state === "review" && !autoOpened.has(key) && !maps.has(key)) {
    autoOpened.add(key);
    openMap(key, job.id).then(refresh).catch(() => {});
  }
  if (job.state === "review") {
    const bar = document.createElement("div");
    bar.className = "review-bar";
    const question = document.createElement("p");
    question.textContent = "Passt dieser Netzplan?";
    const build = document.createElement("button");
    build.className = "ok";
    build.textContent = "So bauen";
    build.addEventListener("click", async () => {
      build.disabled = true;
      try {
        await invoke("api", { target, method: "POST", path: `/jobs/${job.id}/approve`, body: null });
        maps.delete(key);
      } catch (e) { node.querySelector(".job-error").textContent = String(e); }
      await refresh();
    });
    const reroll = document.createElement("button");
    reroll.textContent = "Anderer Seed";
    reroll.addEventListener("click", async () => {
      reroll.disabled = true;
      try {
        await invoke("api", { target, method: "POST", path: `/jobs/${job.id}/reroll`, body: null });
        maps.delete(key);
      } catch (e) { node.querySelector(".job-error").textContent = String(e); }
      await refresh();
    });
    bar.append(question, build, reroll);
    node.append(bar);
  }
  // The same world once more, with what has come since: its settings and seed into the order form.
  if (job.state === "done" || job.state === "failed") {
    action("Neu bauen", async () => orderAgain(job.params));
  }
  if (planned) {
    action(maps.has(key) ? "Karte schließen" : "Karte", async () => {
      if (maps.has(key)) maps.delete(key); else await openMap(key, job.id);
      await refresh();
    });
  }
  // Deleting takes the world and all it made off the disk: the button asks once more before it does.
  if (job.state !== "running") {
    const del = confirmed("Löschen", "Wirklich löschen?", "delete", async () => {
      await invoke("api", { target, method: "DELETE", path: `/jobs/${job.id}`, body: null });
      maps.delete(key);
      node.remove();
      await refresh();
    }, "ghost");
    // After the other actions, once they are all in.
    queueMicrotask(() => actions.append(del));
  }
  // The links asked for, kept across the card's redrawing.
  if (linkPanels.has(`${target}/${job.id}`)) node.querySelector(".job-actions").before(linkPanels.get(`${target}/${job.id}`));
  // The server log, live while the job runs.
  if (job.state !== "waiting") {
    const logKey = `${target}/${job.id}`;
    const b = document.createElement("button");
    b.className = "ghost";
    b.textContent = logPanels.has(logKey) ? "Log schließen" : "Log";
    b.addEventListener("click", () => {
      toggleLog(logKey, job.id);
      b.textContent = logPanels.has(logKey) ? "Log schließen" : "Log";
      if (logPanels.has(logKey)) node.querySelector(".job-actions").before(logPanels.get(logKey).wrap);
    });
    actions.append(b);
    if (logPanels.has(logKey)) node.querySelector(".job-actions").before(logPanels.get(logKey).wrap);
  }
  // The map above the question about it.
  if (maps.has(key)) node.insertBefore(maps.get(key).wrap, node.querySelector(".review-bar"));
  if (job.state === "done") {
    const save = async (file, name) => {
      const key = `${target}/${job.id}/${file}`;
      const label = LABELS[file] || file;
      fetches.set(key, { job: job.id, label, text: "wird vorbereitet …" });
      showFetches();
      try {
        const where = await invoke("download", { target, id: job.id, file, name });
        if (where) fetches.set(key, { job: job.id, label, text: where, until: Date.now() + 120000 });
        else fetches.delete(key);
      } catch (e) {
        // Stopped by hand: no failure, it goes again after a while.
        if (String(e) === "abgebrochen") fetches.set(key, { job: job.id, label, text: "Nichts gespeichert.", cancelled: true, until: Date.now() + 15000 });
        else fetches.set(key, { job: job.id, label, text: String(e), failed: true, until: Date.now() + 300000 });
      }
      showFetches();
    };
    action("Welt speichern", () => save("world.zip", `${job.params.name}.zip`), "ok");
    action("Mods speichern", () => save("mods.zip", `${job.params.name}-mods.zip`));
    // Packed on the first request, which takes a minute for a large world.
    action("Modrinth-Pack", () => save("modpack.mrpack", `${job.params.name}.mrpack`));
    // The mods alone as a pack, for players joining a server that has the world: a few MB instead of GB.
    action("Pack ohne Welt", () => save("modpack-mods.mrpack", `${job.params.name}-mods.mrpack`));
    action("Server-Zip", () => save("server.zip", `${job.params.name}-server.zip`));
    action("Download-Links", () => toggleLinks(job, node), "ghost");
  }
  return node;
}

/** Skeletons of job cards while a computer is asked for the first time: the shape of what comes, shimmering. */
function showLoading() {
  const name = target === "local" ? "diesem Rechner" : target;
  const bar = (cls) => {
    const el = document.createElement("div");
    el.className = `bone ${cls}`;
    return el;
  };
  const cards = [0, 1].map(() => {
    const card = document.createElement("li");
    card.className = "job card skeleton";
    const head = document.createElement("div");
    head.className = "job-head";
    const text = document.createElement("div");
    text.append(bar("title"), bar("line"));
    head.append(text, bar("badge"));
    const steps = document.createElement("div");
    steps.className = "bone-steps";
    for (let i = 0; i < 8; i++) steps.append(bar("step"));
    const actions = document.createElement("div");
    actions.className = "bone-actions";
    actions.append(bar("button"), bar("button"));
    card.append(head, steps, actions);
    return card;
  });
  $("#jobs").replaceChildren(...cards);
  $("#jobs-empty").hidden = true;
  $("#jobs-note").textContent = `Verbinde mit ${name} …`;
  $("#target-state").className = "dot pending";
}

async function refresh() {
  // An answer for a computer no longer chosen is dropped: the list shows only the one chosen now.
  const asked = target;
  await checkTarget();
  if (asked !== target) return;
  const list = $("#jobs");
  if (!reachable) {
    list.replaceChildren();
    $("#jobs-empty").hidden = true;
    return;
  }
  try {
    const jobs = await invoke("api", { target, method: "GET", path: "/jobs", body: null });
    if (asked !== target) return;
    list.replaceChildren(...jobs.map(renderJob));
    if (fetches.size) showFetches();
    $("#jobs-empty").hidden = jobs.length > 0;
    const running = jobs.filter((j) => j.state === "running").length;
    const waiting = jobs.filter((j) => j.state === "waiting").length;
    const review = jobs.filter((j) => j.state === "review").length;
    const parts = [running && `${running} läuft`, waiting && `${waiting} wartet`, review && `${review} zur Freigabe`].filter(Boolean);
    $("#jobs-note").textContent = parts.join(", ");
  } catch (e) {
    $("#jobs-note").textContent = String(e);
  }
}

// ---- settings ------------------------------------------------------------------------------------------------

function remoteRow(remote = { name: "", url: "", token: "" }) {
  const row = document.createElement("div");
  row.className = "remote";
  for (const [key, placeholder, type] of [["name", "Name", "text"], ["url", "https://server:7878", "url"], ["token", "Token", "password"]]) {
    const input = document.createElement("input");
    input.name = key;
    input.placeholder = placeholder;
    input.type = type;
    input.value = remote[key] || "";
    row.append(input);
  }
  const remove = document.createElement("button");
  remove.type = "button";
  remove.className = "ghost danger";
  remove.textContent = "Entfernen";
  remove.addEventListener("click", () => row.remove());
  row.append(remove);
  return row;
}

function openSettings() {
  const form = $("#settings-form");
  for (const [key, value] of Object.entries(config.local)) {
    if (form.elements[key]) form.elements[key].value = value;
  }
  $("#remotes").replaceChildren(...config.remotes.map(remoteRow));
  $("#settings-error").hidden = true;
  renderUpdateState();
  $("#settings").showModal();
}

async function saveSettings(event) {
  event.preventDefault();
  const form = $("#settings-form");
  const local = { ...config.local };
  for (const key of Object.keys(local)) {
    if (!form.elements[key]) continue;
    local[key] = typeof local[key] === "number" ? Number(form.elements[key].value) : form.elements[key].value.trim();
  }
  const remotes = [...document.querySelectorAll("#remotes .remote")]
    .map((row) => ({
      name: row.querySelector("[name=name]").value.trim(),
      url: row.querySelector("[name=url]").value.trim(),
      token: row.querySelector("[name=token]").value,
    }))
    .filter((r) => r.name && r.url);
  const names = remotes.map((r) => r.name);
  if (names.includes("local") || new Set(names).size !== names.length) {
    const error = $("#settings-error");
    error.textContent = "Jeder Server braucht einen eigenen Namen (nicht „local“).";
    error.hidden = false;
    return;
  }
  config = { local, remotes };
  try {
    await invoke("config_set", { config });
  } catch (e) {
    $("#settings-error").textContent = String(e);
    $("#settings-error").hidden = false;
    return;
  }
  $("#settings").close();
  fillTargets();
  await refresh();
}

// ---- adding a server -----------------------------------------------------------------------------------------

const INSTALL_URL = "https://raw.githubusercontent.com/Phyroks/railworld/main/railworld/install.sh";
const IMAGE = "ghcr.io/phyroks/railworld:latest";
const DOCKER_UPDATE_URL = "https://raw.githubusercontent.com/Phyroks/railworld/main/railworld/docker/update.sh";

function newToken() {
  const bytes = crypto.getRandomValues(new Uint8Array(24));
  return [...bytes].map((b) => b.toString(16).padStart(2, "0")).join("");
}

/** The two commands, with the token the form holds. */
function fillCommands() {
  const token = $("#add-server-form [name=token]").value.trim() || "<token>";
  $("#cmd-script").textContent = `curl -fsSL ${INSTALL_URL} | sudo sh -s -- --token ${token}`;
  $("#cmd-docker").textContent =
    `docker run -d --name railworld --restart unless-stopped -p 7878:7878 -e RAILWORLD_TOKEN=${token} -v railworld:/data ${IMAGE}`;
}

function openAddServer() {
  const form = $("#add-server-form");
  form.reset();
  form.elements.token.value = newToken();
  $("#probe-result").textContent = "";
  $("#probe-result").className = "hint";
  $("#add-server-error").hidden = true;
  fillCommands();
  $("#add-server").showModal();
}

async function probeServer() {
  const form = $("#add-server-form");
  const result = $("#probe-result");
  result.className = "hint";
  result.textContent = "prüfe …";
  try {
    const health = await invoke("probe", { url: form.elements.url.value.trim(), token: form.elements.token.value.trim() });
    result.className = "hint ok";
    result.textContent = `Erreichbar: Minecraft ${health.minecraft} mit NeoForge ${health.neoforge}.`;
    return true;
  } catch (e) {
    result.textContent = `Nicht erreichbar: ${e}`;
    return false;
  }
}

async function addServer(event) {
  event.preventDefault();
  const form = $("#add-server-form");
  const error = $("#add-server-error");
  const remote = { name: form.elements.name.value.trim(), url: form.elements.url.value.trim(), token: form.elements.token.value.trim() };
  error.hidden = true;
  if (!remote.name || !remote.url) {
    error.textContent = "Name und Adresse fehlen noch.";
    error.hidden = false;
    return;
  }
  if (remote.name === "local" || config.remotes.some((r) => r.name === remote.name)) {
    error.textContent = "Diesen Namen gibt es schon.";
    error.hidden = false;
    return;
  }
  if (!(await probeServer()) && !confirmUnreachable()) return;
  config = { ...config, remotes: [...config.remotes, remote] };
  await invoke("config_set", { config });
  $("#add-server").close();
  if ($("#settings").open) $("#remotes").replaceChildren(...config.remotes.map(remoteRow));
  target = remote.name;
  fillTargets();
  await refresh();
}

// Saving a server that does not answer yet is fine (it may still be installing); the form says so once.
let warnedUnreachable = false;
function confirmUnreachable() {
  if (warnedUnreachable) return true;
  warnedUnreachable = true;
  const error = $("#add-server-error");
  error.textContent = "Der Server antwortet noch nicht. Nochmal „Hinzufügen“ speichert ihn trotzdem.";
  error.hidden = false;
  return false;
}

// ---- updates -------------------------------------------------------------------------------------------------

let about = null;
let appNotice = null;
let serverNotice = null;
/**
 * How far an update is: null, or {phase: "download", done, total} while it loads, {phase: "install"} while it is put
 * in place. Kept here, not on the button: the notices are drawn anew with every look at the server.
 */
let updating = null;
/** Whether a search for a new version runs, started by hand. */
let searching = false;

function dateOf(seconds) {
  return seconds ? new Date(seconds * 1000).toLocaleDateString("de-DE") : "unbekannt";
}

/** Compares the server's railworld with the one this app brings: older is to be updated, newer means the app is. */
function checkServerVersion(health) {
  if (!about) return;
  const built = health.built || 0;
  const remote = config.remotes.find((r) => r.name === target);
  if (built < about.service_built) {
    if (target === "local") {
      serverNotice = {
        title: "Der Dienst auf diesem Rechner ist älter als die App",
        text: "Ein Dienst einer früheren App-Version läuft noch. Die App einmal beenden und neu starten.",
        commands: [],
      };
    } else {
      serverNotice = {
        title: `„${target}“ läuft mit einer älteren railworld (Stand ${dateOf(built)}, die App bringt ${dateOf(about.service_built)} mit)`,
        text: "Auf dem Server ausführen: der erste Befehl, wenn er mit dem Install-Script eingerichtet wurde, der zweite bei Docker (er übernimmt Port, Token und Volume vom laufenden Container). Welten bleiben erhalten.",
        commands: [`curl -fsSL ${INSTALL_URL} | sudo sh`, `curl -fsSL ${DOCKER_UPDATE_URL} | sh`],
      };
    }
  } else if (built > about.service_built + 60 && target !== "local") {
    // The app's own update, once found, is offered in its notice; until then a search can be started from here.
    serverNotice = {
      title: `„${target}“ ist neuer als diese App`,
      text: appNotice?.update
        ? "Aufträge laufen trotzdem; für neue Einstellungen die App aktualisieren (oben)."
        : `Aufträge laufen trotzdem; für neue Einstellungen die App aktualisieren.${lastSearch ? ` ${lastSearch}` : ""}`,
      commands: [],
      button: appNotice?.update ? null : { label: "Nach Update suchen", run: () => searchUpdate() },
    };
  } else {
    serverNotice = null;
  }
  renderNotices();
}

/**
 * Asks GitHub for the newest release of the app; a newer one gets a notice with its download.
 *
 * @returns whether there is a newer version
 */
async function checkAppVersion() {
  // A signed update for this system: installed from within the app.
  const version = await invoke("update_check").catch(() => null);
  if (version) {
    appNotice = {
      title: `Railworld Studio ${version} ist da`,
      text: "Die App lädt die neue Version von GitHub, installiert sie und startet neu. Aufträge auf Servern laufen weiter; ein Auftrag auf diesem Rechner wird abgebrochen.",
      commands: [],
      update: true,
      button: { label: "Aktualisieren", run: installUpdate },
    };
    renderNotices();
    return true;
  }
  const release = await invoke("latest_release").catch(() => null);
  if (!release || !about) return false;
  const released = Math.floor(new Date(release.date).getTime() / 1000);
  if (released > about.studio_built + 60 && !release.commit.startsWith(about.commit)) {
    appNotice = {
      title: "Eine neue Version von Railworld Studio ist da",
      text: `Stand ${dateOf(released)}, diese App ist vom ${dateOf(about.studio_built)}. Herunterladen, installieren, die App neu starten.`,
      commands: [],
      button: { label: "Herunterladen", url: release.url },
    };
    renderNotices();
    return true;
  }
  return false;
}

/**
 * Looks for a new version now, started by hand (from the settings or the notice that a server is newer). Says so if
 * there is none: right after a server was updated, the app's own build may still be running on GitHub.
 */
async function searchUpdate() {
  if (searching || updating) return;
  searching = true;
  renderUpdateState();
  const found = await checkAppVersion().catch(() => false);
  searching = false;
  if (!found) {
    lastSearch = `Keine neuere Version gefunden (gesucht ${new Date().toLocaleTimeString("de-DE", { hour: "2-digit", minute: "2-digit" })}). Nach einem Update des Servers wird die App auf GitHub noch ein paar Minuten gebaut.`;
  } else {
    lastSearch = "Eine neuere Version ist da: siehe Hinweis im Hauptfenster.";
    if (serverNotice && appNotice?.update) {
      serverNotice.button = null;
      serverNotice.text = "Aufträge laufen trotzdem; für neue Einstellungen die App aktualisieren (oben).";
    }
  }
  if (serverNotice && !appNotice?.update && !found) {
    serverNotice.text = `Aufträge laufen trotzdem; für neue Einstellungen die App aktualisieren. ${lastSearch}`;
  }
  renderUpdateState();
}

/** What the last search by hand found; shown in the settings. */
let lastSearch = "";

async function installUpdate() {
  if (updating) return;
  updating = { phase: "download", done: 0, total: null };
  renderUpdateState();
  try {
    await invoke("update_install");
  } catch (e) {
    updating = null;
    appNotice.text = `Das Update ging nicht: ${e}`;
    renderUpdateState();
  }
}

/** The label of a notice's button while a search or an update runs; its own label otherwise. */
function buttonLabel(button) {
  if (button.run === installUpdate && updating) {
    if (updating.phase === "install") return "Wird installiert …";
    if (updating.total) return `Wird geladen … ${Math.floor((100 * updating.done) / updating.total)} %`;
    return `Wird geladen … ${(updating.done / 1e6).toFixed(0)} MB`;
  }
  if (button.run === installUpdate || !searching || !button.run) return button.label;
  return "Suche …";
}

/** Draws the notices and the update part of the settings anew. */
function renderUpdateState() {
  renderNotices();
  const status = $("#update-status");
  if (!status) return;
  const button = $("#search-update");
  button.disabled = searching || !!updating;
  button.textContent = searching ? "Suche …" : "Nach Updates suchen";
  status.textContent = updating ? "Das Update wird installiert; die App startet danach neu." : lastSearch;
  $("#app-version").textContent = about ? `Version ${about.version}, Stand ${dateOf(about.studio_built)}` : "";
}

function renderNotices() {
  const box = $("#notices");
  box.replaceChildren(...[appNotice, serverNotice].filter(Boolean).map((n) => {
    const el = document.createElement("div");
    el.className = "notice";
    const head = document.createElement("div");
    head.className = "head";
    const title = document.createElement("p");
    title.textContent = n.title;
    head.append(title);
    if (n.button) {
      const b = document.createElement("button");
      b.className = "ok";
      b.textContent = buttonLabel(n.button);
      b.disabled = !!(n.button.run && (updating || searching));
      b.addEventListener("click", () => (n.button.run ? n.button.run(b) : invoke("open_url", { url: n.button.url })));
      head.append(b);
    }
    const text = document.createElement("p");
    text.className = "text";
    text.textContent = n.text;
    el.append(head, text);
    for (const command of n.commands) {
      const row = document.createElement("div");
      row.className = "command";
      const code = document.createElement("code");
      code.textContent = command;
      const copy = document.createElement("button");
      copy.className = "ghost";
      copy.textContent = "Kopieren";
      copy.addEventListener("click", async () => {
        await navigator.clipboard.writeText(command).catch(() => getSelection().selectAllChildren(code));
        copy.textContent = "Kopiert";
        setTimeout(() => { copy.textContent = "Kopieren"; }, 1500);
      });
      row.append(code, copy);
      el.append(row);
    }
    return el;
  }));
}

// ---- start ---------------------------------------------------------------------------------------------------

async function init() {
  config = await invoke("config_get");
  about = await invoke("about").catch(() => null);
  // The update's progress, while it loads and is put in place.
  window.__TAURI__.event.listen("update-progress", (event) => {
    updating = event.payload;
    renderUpdateState();
  });
  checkAppVersion();
  // An app left open for days learns of new versions too.
  setInterval(checkAppVersion, 6 * 3600 * 1000);
  fillTargets();
  updateRanges();
  $("#order").addEventListener("input", updateRanges);
  $("#order").addEventListener("submit", order);
  $("#target").addEventListener("change", async (e) => {
    target = e.target.value;
    showLoading();
    await refresh();
  });
  $("#local-start").addEventListener("click", startLocal);
  $("#open-settings").addEventListener("click", openSettings);
  $("#search-update").addEventListener("click", searchUpdate);
  $("#save-settings").addEventListener("click", saveSettings);
  $("#add-remote").addEventListener("click", openAddServer);
  $("#add-server-form [name=token]").addEventListener("input", fillCommands);
  $("#new-token").addEventListener("click", () => { $("#add-server-form [name=token]").value = newToken(); fillCommands(); });
  $("#probe").addEventListener("click", probeServer);
  $("#add-server-save").addEventListener("click", addServer);
  for (const tab of document.querySelectorAll(".tab")) {
    tab.addEventListener("click", () => {
      for (const t of document.querySelectorAll(".tab")) t.classList.toggle("active", t === tab);
      for (const body of document.querySelectorAll(".tab-body")) body.hidden = body.dataset.tab !== tab.dataset.tab;
    });
  }
  for (const button of document.querySelectorAll("[data-copy]")) {
    button.addEventListener("click", async () => {
      const text = $(`#${button.dataset.copy}`).textContent;
      try {
        await navigator.clipboard.writeText(text);
      } catch {
        // Where the page may not write the clipboard, the command is selected for copying by hand.
        getSelection().selectAllChildren($(`#${button.dataset.copy}`));
      }
      button.textContent = "Kopiert";
      setTimeout(() => { button.textContent = "Kopieren"; }, 1500);
    });
  }
  for (const button of document.querySelectorAll("[data-pick]")) {
    button.addEventListener("click", async () => {
      const picked = await invoke("pick", { folder: button.dataset.folder === "1" });
      if (picked) $(`#settings-form [name=${button.dataset.pick}]`).value = picked;
    });
  }
  showLoading();
  if (!config.local.mods) {
    openSettings();
  } else {
    await invoke("local_start").catch(() => {});
  }
  await refresh();
  setInterval(refresh, POLL_MS);
}

init();
