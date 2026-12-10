"use strict";
const $ = (s, r = document) => r.querySelector(s);
const FILTERS = [["all", "All parts"], ["downloading", "Downloading"], ["queued", "Queued"], ["completed", "Completed"], ["extracted", "Extracted"], ["failed", "Failed"], ["warning", "Warnings"]];

const fmtBytes = (n) => n < 1024 ? `${n} B` : n < 1048576 ? `${(n / 1024).toFixed(1)} KB`
  : n < 1073741824 ? `${(n / 1048576).toFixed(1)} MB` : `${(n / 1073741824).toFixed(2)} GB`;
const fmtTime = (s) => { if (!(s > 0) || s > 604800) return "--:--"; s = Math.floor(s);
  const h = Math.floor(s / 3600), m = Math.floor(s % 3600 / 60), sec = s % 60;
  return h ? `${h}h ${String(m).padStart(2, "0")}m ${String(sec).padStart(2, "0")}s` : `${m}m ${String(sec).padStart(2, "0")}s`; };
const esc = (t) => String(t).replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" }[c]));

const ui = {
  api: null, settings: {}, auto: "Auto", ver: -1, logSince: 0, sel: null, filter: "all", tab: "overview",
  pinned: false, followed: null, rows: [], last: null, connKey: "", filtersBuilt: false,
  files: { ver: 0, rows: [], view: [] },
};

/* ------------------------------------------------------------- filters */
function buildFilters() {
  $("#filters").innerHTML = FILTERS.map(([k, t]) =>
    `<button class="filter${k === ui.filter ? " on" : ""}${k === "warning" ? " warn" : ""}" data-f="${k}" type="button"><span>${t}</span><em data-c="${k}">0</em></button>`).join("");
  $("#filters").onclick = (e) => {
    const b = e.target.closest(".filter"); if (!b) return;
    ui.filter = b.dataset.f;
    document.querySelectorAll(".filter").forEach((x) => x.classList.toggle("on", x === b));
    applyFilter(); $("#list").scrollTop = 0;
  };
}

const inFilter = (kind) => ui.filter === "all" || kind === ui.filter || (ui.filter === "extracted" && kind === "extracting");

function applyFilter() {
  ui.rows.forEach((r) => { r.el.hidden = !inFilter(r.kind); });
}

/* ---------------------------------------------------------------- rows */
function buildRows(names) {
  ui.rows = names.map((n, i) => {
    const el = document.createElement("div");
    el.className = "row queued"; el.dataset.i = i;
    el.innerHTML = `<span class="name" title="${esc(n)}">${esc(n)}</span><span class="size"></span>
      <div class="bar"><i></i><span>0%</span></div><span class="status">Queued</span>`;
    return { el, kind: "queued", name: el.children[0], size: el.children[1], fill: el.querySelector(".bar i"),
      pct: el.querySelector(".bar span"), status: el.children[3], key: "" };
  });
  const box = $("#rows"); box.replaceChildren(...ui.rows.map((r) => r.el));
  $("#empty").classList.toggle("hidden", names.length > 0);
  ui.sel = null; ui.followed = null; ui.pinned = false; ui.connKey = "";
  applyFilter();
}

$("#rows").addEventListener("click", (e) => {
  const row = e.target.closest(".row"); if (!row) return;
  ui.sel = Number(row.dataset.i); tick(true);
});
$("#list").addEventListener("wheel", () => { ui.pinned = true; }, { passive: true });
$("#list").addEventListener("pointerdown", (e) => { if (e.offsetX > $("#list").clientWidth) ui.pinned = true; });

function updateRows(s) {
  s.jobs.forEach(([size, done, kind, status, , override], i) => {
    const r = ui.rows[i]; if (!r) return;
    const frac = override != null ? override : size ? Math.min(1, done / size) : 0;
    const key = `${size}|${frac.toFixed(4)}|${kind}|${status}|${i === s.active}`;
    if (r.key === key) return;
    r.key = key;
    if (r.kind !== kind) { r.el.classList.remove(r.kind); r.el.classList.add(kind); r.kind = kind; r.el.hidden = !inFilter(kind); }
    r.size.textContent = size ? fmtBytes(size) : "";
    r.fill.style.width = `${(frac * 100).toFixed(1)}%`;
    r.pct.textContent = `${Math.floor(frac * 100)}%`;
    r.status.textContent = status;
    r.el.classList.toggle("gone", status.includes("archive deleted"));
    r.el.classList.toggle("sel", i === s.active);
  });
  if (ui.sel === null && s.active !== ui.followed && s.jobs.length) {
    ui.followed = s.active;
    if (!ui.pinned && ui.rows[s.active]) ui.rows[s.active].el.scrollIntoView({ block: "nearest" });
  }
}

/* --------------------------------------------------------------- panes */
function showTab(name) {
  ui.tab = name; ui.connKey = "";
  document.querySelectorAll(".tab").forEach((t) => t.classList.toggle("on", t.dataset.tab === name));
  document.querySelectorAll(".pane").forEach((p) => p.classList.toggle("hidden", p.id !== `pane-${name}`));
  const user = Number(ui.settings.panel_height) || 0;
  if (!user) document.documentElement.style.setProperty("--panel-h", name === "overview" ? "232px" : "330px");
  if (ui.last) renderConnections(ui.last);
}
document.querySelectorAll(".tab").forEach((t) => t.addEventListener("click", () => showTab(t.dataset.tab)));

function renderConnections(s) {
  if (ui.tab !== "connections" || !s.conn) return;
  const c = s.conn, size = c.size;
  const key = JSON.stringify([c.index, c.name, c.done, c.status, c.segs]);
  if (key === ui.connKey) return; ui.connKey = key;
  $("#cn-name").textContent = `Connections on ${c.name}`;
  $("#cn-size").textContent = size ? `${fmtBytes(c.done)} / ${fmtBytes(size)}` : "";
  $("#chopped").innerHTML = size ? c.segs.map(([a, p, e]) => {
    const l = a / size * 100, w = Math.max(0, p - a) / size * 100;
    return `<i style="left:${l}%;width:${w}%"></i><b style="left:${l}%"></b>` + (p < e ? `<u style="left:calc(${p / size * 100}% - 1px)"></u>` : "");
  }).join("") : "";
  $("#conn-body").innerHTML = c.segs.map(([a, p, e, active], i) => {
    const info = p >= e ? "Finished" : active ? "Receiving data" : c.status === "Downloading" ? "Waiting for a connection" : c.status;
    return `<tr><td>${i + 1}</td><td>${fmtBytes(p - a)}</td><td>${(a / 1048576).toFixed(0)} to ${(e / 1048576).toFixed(0)} MB</td><td class="${p >= e || !active ? "dim" : ""}">${info}</td></tr>`;
  }).join("");
}

function renderAlert(a) {
  const box = $("#alert");
  box.classList.toggle("hidden", !a);
  if (!a) return;
  const shown = a.files.slice(0, 3).map(esc).join(", ") + (a.files.length > 3 ? ` and ${a.files.length - 3} more` : "");
  const archivesGone = a.kind === "extract" && a.can_fix === false;
  const redo = archivesGone ? "press Recheck" : a.kind === "extract" ? "extract again" : "resume to download them again";
  $("#alert-title").textContent = a.message;
  $("#alert-detail").textContent = `${shown}. Restore them from Protection history, or add the game folder to your antivirus exclusions, then ${redo}.`;
  $("#alert-fix").textContent = archivesGone ? "Recheck" : a.kind === "extract" ? "Extract again" : "Resume";
  ui.alertKind = archivesGone ? "recheck" : a.kind;
}

/* ----------------------------------------------------- extracted files */
const ROW_H = 24;
async function loadFiles() {
  ui.files.rows = await ui.api.get_files();
  renderFiles();
}
function renderFiles() {
  const f = ui.files, q = $("#files-search").value.trim().toLowerCase(), only = $("#files-only").checked;
  f.view = f.rows.filter((r) => (!only || !r[2]) && (!q || r[0].toLowerCase().includes(q)));
  $("#vspacer").style.height = `${f.view.length * ROW_H}px`;
  const total = f.rows.length, missing = f.rows.filter((r) => !r[2]).length, size = f.rows.reduce((a, r) => a + r[1], 0);
  const sum = $("#files-summary");
  sum.className = `files-summary ${total ? (missing ? "bad" : "ok") : ""}`;
  sum.innerHTML = !total ? "Nothing extracted yet."
    : missing ? `<b>${missing} of ${total} files were removed after extraction</b> (${fmtBytes(size)} extracted). They are listed first.`
    : `<b>All ${total} files are present</b> (${fmtBytes(size)} extracted).`;
  $("#files-only-wrap").classList.toggle("hidden", !missing);
  $("#vlist").scrollTop = Math.min($("#vlist").scrollTop, Math.max(0, f.view.length * ROW_H - $("#vlist").clientHeight));
  paintFiles();
}
function paintFiles() {
  const box = $("#vlist"), view = ui.files.view;
  const first = Math.max(0, Math.floor(box.scrollTop / ROW_H) - 8), count = Math.ceil(box.clientHeight / ROW_H) + 16;
  $("#vspacer").innerHTML = view.slice(first, first + count).map(([p, size, ok], i) =>
    `<div class="frow${ok ? "" : " miss"}" style="top:${(first + i) * ROW_H}px"><span class="fname" title="${esc(p)}">${esc(p)}</span><span class="fsize">${fmtBytes(size)}</span><span class="fstat">${ok ? "Present" : "Removed after extraction"}</span></div>`).join("");
}

function appendLog(entries) {
  if (!entries.length) return;
  const box = $("#log"), pane = $("#pane-activity");
  const stick = pane.scrollHeight - pane.scrollTop - pane.clientHeight < 40;
  box.insertAdjacentHTML("beforeend", entries.map((e) =>
    `<div><time>${e.t}</time><span class="${e.l}">${esc(e.m)}</span></div>`).join(""));
  if (stick) pane.scrollTop = pane.scrollHeight;
}

/* -------------------------------------------------------------- render */
function render(s) {
  ui.last = s;
  if (s.names) { ui.ver = s.ver; buildRows(s.names); }
  if (!ui.rows.length && s.jobs.length) { buildRows(Array.from({ length: s.jobs.length }, (_, i) => `part ${i + 1}`)); }
  updateRows(s);
  document.querySelectorAll("[data-c]").forEach((e) => { e.textContent = s.counts[e.dataset.c] ?? 0; });

  const o = s.overall, busy = s.state === "downloading" || s.state === "extracting";
  const main = $("#btn-main");
  const paused = s.state === "idle" && s.jobs.length > 0 && !s.extracted && s.counts.completed + s.counts.extracted < s.counts.all;
  const finished = s.state === "idle" && s.extracted;
  main.textContent = s.state === "downloading" ? "Pause" : s.state === "extracting" ? "Stop"
    : s.state === "analysing" ? "Reading page" : finished ? "New download" : paused ? "Resume" : "Download";
  main.classList.toggle("stop", s.state === "extracting");
  main.classList.toggle("primary", !busy);
  main.disabled = s.state === "analysing" || s.state === "deleting";
  $("#btn-extract").disabled = s.state !== "idle";
  $("#btn-new").disabled = s.state !== "idle" || (!s.jobs.length && !$("#link").value.trim());
  $("#btn-delete").disabled = !s.can_delete || s.state === "deleting";
  $("#delete-label").textContent = busy ? "Cancel and delete" : "Delete files";

  const speed = o.speed > 1024 ? `${fmtBytes(o.speed)}/s` : "--";
  $("#overall-fill").style.width = `${o.pct}%`;
  $("#ov-pct").textContent = `${Math.floor(o.pct)}%`;
  $("#ov-title").textContent = s.title || "No download yet";
  $("#st-down").textContent = fmtBytes(o.done);
  const measuring = !o.exact && o.parts_total > 0;
  $("#ov-sizes").textContent = o.total ? `${fmtBytes(o.done)} of ${measuring ? "~" : ""}${fmtBytes(o.total)}${measuring ? ` (measuring sizes ${o.sizes_known}/${o.parts_total})` : ""}` : "Nothing to download";
  const bar = $("#ov-bar");
  bar.setAttribute("aria-valuenow", Math.floor(o.pct));
  $("#ov-bar-fill").style.width = `${o.pct}%`;
  bar.classList.toggle("extracting", s.state === "extracting");
  bar.classList.toggle("done", s.state === "idle" && o.pct >= 99.95 && o.parts_total > 0);
  $("#st-speed").textContent = speed;
  $("#st-eta").textContent = fmtTime(o.eta);
  $("#st-parts").textContent = `${o.parts_done} / ${o.parts_total}`;
  $("#st-conns").textContent = o.conns;
  $("#st-mirror").textContent = o.mirror;
  $("#sb-speed b").textContent = speed;
  $("#sb-parts").innerHTML = `Parts&nbsp; ${o.parts_done} / ${o.parts_total}`;
  $("#sb-conns").innerHTML = `Connections&nbsp; ${o.conns}`;
  const msg = $("#status-msg"), [text, kind] = s.status;
  msg.textContent = s.state === "extracting" && s.extract_text ? `Extracting ${s.extract_text}` : text;
  msg.className = `msg ${kind}`;

  renderAlert(s.alert);
  // Extraction finished cleanly and the game has an installer: offer to start it, once per extraction.
  if (s.setup && s.files && ui.setupOfferedFor !== `${s.setup}#${s.files.ver}`) {
    ui.setupOfferedFor = `${s.setup}#${s.files.ver}`;
    offerSetup(s);
  }
  if (s.files && s.files.ver !== ui.files.ver) {
    ui.files.ver = s.files.ver;
    loadFiles();
    // The moment an extraction finishes, show what it produced (and which files are missing).
    if (s.files.total > 0 && s.state === "idle" && ui.tab !== "files") showTab("files");
  }
  renderConnections(s);
  appendLog(s.log); ui.logSince = s.log_total;
}

let polling = false;
async function tick(once) {
  if (polling && !once) return;
  polling = true;
  try { render(await ui.api.state(ui.logSince, ui.sel, ui.ver)); } catch (e) { /* backend busy or closing */ }
  polling = false;
}

/* ----------------------------------------------------------- dialogs */
function openDialog(html, opts = {}) {
  $("#dialog").innerHTML = html; $("#modal").classList.remove("hidden");
  $("#modal").classList.toggle("center", !!opts.center);
  const first = $("#dialog button"); if (first) first.focus();
}
function closeDialog() { $("#modal").classList.add("hidden"); $("#dialog").innerHTML = ""; }
$("#modal").addEventListener("mousedown", (e) => { if (e.target.id === "modal") closeDialog(); });
document.addEventListener("keydown", (e) => { if (e.key === "Escape" && !$("#modal").classList.contains("hidden")) closeDialog(); });

function selectHtml(id, values, current) {
  return `<div class="select"><select id="${id}">${values.map((v) => `<option${String(v) === String(current) ? " selected" : ""}>${esc(v)}</option>`).join("")}</select>
    <svg class="ic"><use href="#i-chevron"/></svg></div>`;
}
function openSettings() {
  const s = ui.settings, mirrors = (ui.last && ui.last.mirrors) || [ui.auto, "FileKeeper", "Pixeldrain"];
  openDialog(`<h2>Settings</h2>
    <div class="row2"><div><div class="t">Mirror</div><div class="h">Where the files are fetched from</div></div>${selectHtml("s-mirror", mirrors, s.mirror)}</div>
    <div class="row2"><div><div class="t">Connections per file</div><div class="h">More is faster, up to what the host allows</div></div>${selectHtml("s-conns", [1, 2, 4, 8, 12, 16], s.connections)}</div>
    <div class="row2"><div><div class="t">Files at once</div><div class="h">How many parts download side by side</div></div>${selectHtml("s-files", [1, 2, 3, 4], s.files)}</div>
    <div class="row2"><div><div class="t">Extract when finished</div><div class="h">Unpack everything after the last part lands</div></div><button class="switch" id="s-extract" role="switch" aria-checked="${!!s.extract}" aria-label="Extract when finished"></button></div>
    <div class="row2"><div><div class="t">Delete archives after extracting</div><div class="h">Free the disk space once the game is unpacked</div></div><button class="switch" id="s-delete" role="switch" aria-checked="${!!s.delete_archives}" aria-label="Delete archives after extracting"></button></div>
    <div class="actions"><button class="btn primary" id="s-done" type="button">Done</button></div>`);
  const save = () => {
    ui.settings = { ...ui.settings, mirror: $("#s-mirror").value, connections: +$("#s-conns").value, files: +$("#s-files").value,
      extract: $("#s-extract").getAttribute("aria-checked") === "true", delete_archives: $("#s-delete").getAttribute("aria-checked") === "true" };
    ui.api.save_settings(ui.settings);
  };
  ["#s-mirror", "#s-conns", "#s-files"].forEach((id) => $(id).addEventListener("change", save));
  ["#s-extract", "#s-delete"].forEach((id) => $(id).addEventListener("click", (e) => {
    e.currentTarget.setAttribute("aria-checked", e.currentTarget.getAttribute("aria-checked") !== "true"); save();
  }));
  $("#s-done").addEventListener("click", () => { save(); closeDialog(); });
}

/* ------------------------------------------------------------ about */
function updateHtml(u) {
  if (!u) return `<span>Not checked yet.</span>`;
  if (u.status === "checking") return `<span>Checking GitHub for a newer version...</span>`;
  if (u.status === "current") return `<span>You have the latest version (${esc(u.current)}).</span>`;
  if (u.status === "error") return `<span>Could not check for updates: ${esc(u.message)}.</span>`;
  const notes = u.notes ? `<span class="notes">${esc(u.notes.slice(0, 1200))}</span>` : "";
  return `<div><b>Version ${esc(u.latest)} is available</b> (you have ${esc(u.current)}).
    <button class="linkbtn" data-open="${esc(u.installer || u.url)}" type="button">${u.installer ? "Download the installer" : "Open the release page"}</button>${notes}</div>`;
}
function updateClass(u) { return !u ? "" : u.status === "current" ? "ok" : u.status === "available" ? "new" : u.status === "error" ? "err" : ""; }
function showUpdatePill(u) {
  const pill = $("#btn-update");
  pill.classList.toggle("hidden", !(u && u.status === "available"));
  if (u && u.status === "available") pill.textContent = `Update ${u.latest} available`;
}
async function runUpdateCheck() {
  ui.update = { status: "checking" };
  paintUpdateBox();
  ui.update = await ui.api.check_updates();
  paintUpdateBox();
  showUpdatePill(ui.update);
}
function paintUpdateBox() {
  const box = $("#update-box"); if (!box) return;
  box.className = `update-box ${updateClass(ui.update)}`;
  box.innerHTML = updateHtml(ui.update);
}
async function openAbout() {
  const info = ui.info || (ui.info = await ui.api.app_info());
  openDialog(`<div class="about-head"><img src="logo.png" width="48" height="48" alt=""><div><h2>${esc(info.name)}</h2><div class="ver">Version ${esc(info.version)}</div></div></div>
    <div class="about-body">
      <p>Paste a FitGirl Repacks link and it downloads every part with many connections at once, checks that each file is real, and unpacks the game when the last part lands.</p>
      <p>Built with Rust and Tauri. Archives are unpacked with ${info.has_7z ? "the bundled" : "an installed"} 7-Zip (GNU LGPL, with the unRAR licence restriction).</p>
      <p><button class="linkbtn" data-open="${esc(info.url)}" type="button">Project page</button> &nbsp; <button class="linkbtn" data-open="${esc(info.url)}/releases" type="button">All releases</button></p>
    </div>
    <div class="update-box" id="update-box"></div>
    <div class="actions"><button class="btn" id="a-check" type="button">Check for updates</button><button class="btn primary" id="a-close" type="button">Close</button></div>`);
  paintUpdateBox();
  $("#a-check").addEventListener("click", runUpdateCheck);
  $("#a-close").addEventListener("click", closeDialog);
  $("#dialog").addEventListener("click", (e) => { const b = e.target.closest("[data-open]"); if (b) ui.api.open_project_page(b.dataset.open); });
}

async function offerSetup(s) {
  await ui.api.bring_to_front();
  openDialog(`<h2>Ready to install</h2>
    <div class="msg">${esc(s.title || "The game")} is downloaded and unpacked. Run setup.exe to install it.
    Windows will ask for permission, because the installer needs administrator rights.</div>
    <div class="actions"><button class="btn" id="s-later" type="button">Later</button><button class="btn" id="s-folder" type="button">Open folder</button><button class="btn primary" id="s-run" type="button">Run setup.exe</button></div>`, { center: true });
  $("#s-later").addEventListener("click", closeDialog);
  $("#s-folder").addEventListener("click", () => { ui.api.open_folder(); closeDialog(); });
  $("#s-run").addEventListener("click", async () => {
    const ok = await ui.api.run_setup();
    if (ok) closeDialog(); else $("#dialog .msg").insertAdjacentHTML("beforeend", "<br><b style='color:var(--amber)'>setup.exe could not be started.</b>");
  });
  $("#s-run").focus();
}

async function confirmDelete() {
  const info = await ui.api.delete_info();
  if (info.error) return;
  openDialog(`<h2>Delete this download?</h2>
    <div class="msg">${info.running ? "The download will be cancelled first.<br><br>" : ""}This permanently deletes the folder and everything in it:
    <code>${esc(info.path)}</code>${info.files} files, ${esc(info.size)}. There is no undo.</div>
    <div class="actions"><button class="btn" id="d-cancel" type="button">Keep files</button><button class="btn danger" id="d-ok" type="button">Delete</button></div>`);
  $("#d-cancel").addEventListener("click", closeDialog);
  $("#d-ok").addEventListener("click", async () => { closeDialog(); await ui.api.delete_files(); tick(true); });
}

/* ---------------------------------------------------------------- init */
function setupSplitter() {
  const sp = $("#splitter"), panel = $("#panel"), content = $("#content");
  const clamp = (h) => Math.max(150, Math.min(h, content.clientHeight - 190));
  const apply = (h) => document.documentElement.style.setProperty("--panel-h", `${clamp(h)}px`);
  if (Number(ui.settings.panel_height) > 0) apply(Number(ui.settings.panel_height));
  let startY = 0, startH = 0;
  sp.addEventListener("pointerdown", (e) => {
    startY = e.clientY; startH = panel.offsetHeight; sp.setPointerCapture(e.pointerId); sp.classList.add("drag");
  });
  sp.addEventListener("pointermove", (e) => { if (sp.hasPointerCapture(e.pointerId)) apply(startH + (startY - e.clientY)); });
  sp.addEventListener("pointerup", (e) => {
    sp.releasePointerCapture(e.pointerId); sp.classList.remove("drag");
    ui.settings.panel_height = panel.offsetHeight; ui.api.save_settings({ panel_height: ui.settings.panel_height });
  });
  sp.addEventListener("dblclick", () => {
    ui.settings.panel_height = 0; ui.api.save_settings({ panel_height: 0 });
    document.documentElement.style.setProperty("--panel-h", ui.tab === "overview" ? "232px" : "330px");
  });
  window.addEventListener("resize", () => { if (Number(ui.settings.panel_height) > 0) apply(panel.offsetHeight); });
}

async function init() {
  const call = (cmd, args) => window.__TAURI__.core.invoke(cmd, args);
  ui.api = {
    bootstrap: () => call("bootstrap"),
    state: (logSince, sel, ver) => call("get_state", { logSince, sel, ver }),
    start: (text) => call("start", { text }),
    stop: () => call("stop"),
    paste: () => call("paste"),
    browse: () => call("browse"),
    open_folder: () => call("open_folder"),
    extract_now: () => call("extract_now"),
    new_download: () => call("new_download"),
    open_security: () => call("open_security"),
    app_info: () => call("app_info"),
    run_setup: () => call("run_setup"),
    bring_to_front: () => call("bring_to_front"),
    check_updates: () => call("check_updates"),
    open_project_page: (url) => call("open_project_page", { url }),
    get_files: () => call("get_files"),
    recheck_files: () => call("recheck_files"),
    clear_alert: () => call("clear_alert"),
    delete_info: () => call("delete_info"),
    delete_files: () => call("delete_files"),
    save_settings: (data) => call("save_settings", { data }),
  };
  const boot = await ui.api.bootstrap();
  ui.settings = boot.settings; ui.auto = boot.auto;
  $("#dest-path").textContent = ui.settings.dest;
  buildFilters(); setupSplitter();

  const link = $("#link");
  const fit = () => {
    const lines = link.value.split(/\r?\n/).length, shown = Math.min(6, Math.max(1, lines));
    link.style.height = `${shown * 18 + 16}px`;
    link.style.overflowY = lines > 6 ? "auto" : "hidden";
    const n = (link.value.match(/https?:\/\/\S+/g) || []).length, badge = $("#link-count");
    badge.textContent = `${n} links`; badge.classList.toggle("hidden", n < 2);
  };
  link.addEventListener("input", fit);
  link.addEventListener("keydown", (e) => { if (e.key === "Enter" && e.shiftKey) setTimeout(fit, 0); });
  const submit = async () => {
    if (ui.last && ui.last.state === "idle" && ui.last.extracted) { await ui.api.new_download(); link.value = ""; fit(); link.focus(); tick(true); return; }
    if (ui.last && (ui.last.state === "downloading" || ui.last.state === "extracting")) ui.api.stop();
    else ui.api.start(link.value);
    setTimeout(() => tick(true), 60);
  };
  $("#btn-main").addEventListener("click", submit);
  link.addEventListener("keydown", (e) => { if (e.key === "Enter" && !e.shiftKey) { e.preventDefault(); submit(); } });
  $("#btn-paste").addEventListener("click", async () => { const t = await ui.api.paste(); if (t) { link.value = t; link.focus(); fit(); } });
  $("#btn-open").addEventListener("click", () => ui.api.open_folder());
  $("#alert-security").addEventListener("click", () => ui.api.open_security());
  $("#files-search").addEventListener("input", renderFiles);
  $("#files-only").addEventListener("change", renderFiles);
  $("#vlist").addEventListener("scroll", () => requestAnimationFrame(paintFiles), { passive: true });
  window.addEventListener("resize", paintFiles);
  const recheck = async () => { if (await ui.api.recheck_files()) tick(true); };
  $("#files-recheck").addEventListener("click", recheck);
  setInterval(() => { if (ui.tab === "files" && ui.last && ui.last.state === "idle" && ui.files.rows.length) recheck(); }, 10000);
  $("#alert-dismiss").addEventListener("click", async () => { await ui.api.clear_alert(); tick(true); });
  $("#alert-fix").addEventListener("click", async () => {
    if (ui.alertKind === "recheck") { await ui.api.recheck_files(); tick(true); return; }
    await ui.api.clear_alert();
    if (ui.alertKind === "extract") ui.api.extract_now(); else ui.api.start("");
    setTimeout(() => tick(true), 60);
  });
  $("#btn-new").addEventListener("click", async () => {
    await ui.api.new_download(); link.value = ""; fit(); link.focus(); tick(true);
  });
  $("#btn-extract").addEventListener("click", () => { ui.api.extract_now(); setTimeout(() => tick(true), 60); });
  $("#btn-delete").addEventListener("click", confirmDelete);
  $("#btn-settings").addEventListener("click", openSettings);
  $("#btn-about").addEventListener("click", openAbout);
  $("#btn-update").addEventListener("click", openAbout);
  // Quiet check at launch: a badge appears only when a newer version exists; failures stay silent here.
  setTimeout(async () => { try { ui.update = await ui.api.check_updates(); showUpdatePill(ui.update); } catch (e) { /* offline */ } }, 2500);
  $("#btn-folder").addEventListener("click", async () => { const p = await ui.api.browse(); if (p) { ui.settings.dest = p; $("#dest-path").textContent = p; } });
  document.addEventListener("contextmenu", (e) => { if (!e.target.closest("#link, .log, .path, code")) e.preventDefault(); });

  await tick(true);
  setInterval(tick, 500);
}
document.addEventListener("DOMContentLoaded", init);
