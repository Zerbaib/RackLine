// Rackline — interface graphique.
// Toute la logique métier est côté Rust (commandes Tauri) ; ce fichier
// gère seulement l'affichage et les interactions.
"use strict";

const invoke = (cmd, args) => window.__TAURI__.core.invoke(cmd, args);
const $ = (id) => document.getElementById(id);
const esc = (s) => String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
const KINDS = ["linux", "proxmox", "routeros", "ios", "swos"];

const state = {
  status: null,
  tree: { roots: [], uncategorized: [] },
  collapsed: new Set(JSON.parse(localStorage.getItem("collapsed") || "[]")),
  selected: null, // { type: "host" | "cat", id }
  filter: "",
  tabs: [],
  active: null,
  split: false,
  nextTab: 1,
  sessionTabs: new Map(), // id de session SSH → onglet
  metrics: new Map(), // id d'hôte → { at, data } | { at, error } | { loading }
  marked: new Set(), // hôtes cochés pour une commande groupée
  lastCommand: "",
  poste: null,
};

// ---------- utilitaires ----------

function message(text, error = false) {
  const m = $("sb-message");
  m.textContent = text;
  m.style.color = error ? "var(--bad)" : "var(--muted)";
  clearTimeout(message.t);
  message.t = setTimeout(() => (m.textContent = ""), 6000);
}

async function call(cmd, args) {
  try {
    return await invoke(cmd, args);
  } catch (e) {
    if (String(e).includes("verrouillé")) showLock();
    throw e;
  }
}

function allHosts(node) {
  let v = [...node.hosts];
  node.children.forEach((c) => (v = v.concat(allHosts(c))));
  return v;
}

function categoryPaths() {
  const out = [{ id: null, path: "/ (racine)" }];
  const walk = (n, prefix) => {
    const p = prefix ? `${prefix}/${n.category.name}` : n.category.name;
    out.push({ id: n.category.id, path: p });
    n.children.forEach((c) => walk(c, p));
  };
  state.tree.roots.forEach((r) => walk(r, ""));
  return out;
}

function findHost(id) {
  const all = state.tree.roots.flatMap(allHosts).concat(state.tree.uncategorized);
  return all.find((h) => h.id === id);
}

function matches(h) {
  const q = state.filter.toLowerCase();
  return !q || [h.name, h.address, h.kind, h.notes].some((v) => String(v).toLowerCase().includes(q));
}

// ---------- écrans ----------

function showLock() {
  $("lock-screen").hidden = false;
  $("lock-db").textContent = state.status ? `Base ${state.status.database}` : "";
  $("unlock-password").value = "";
  setTimeout(() => $("unlock-password").focus(), 50);
}

// Pastille du tunnel : direct, en attente, ou actif avec l'âge de la
// dernière poignée de main.
function tunnelText(s) {
  if (!s.tunnel_enabled) return { text: "direct (tunnel désactivé)", dot: "", title: "Connexion directe à MariaDB et aux hôtes" };
  if (!s.tunnel_mounted) return { text: `wg ${s.tunnel_address} · au déverrouillage`, dot: " warn", title: "Le tunnel sera monté au prochain déverrouillage" };
  if (!s.tunnel_up) return { text: `wg ${s.tunnel_address} · sans poignée de main`, dot: " warn", title: "Le pair WireGuard ne répond pas" };
  const h = s.tunnel_handshake;
  const age = h < 60 ? `${h} s` : `${Math.floor(h / 60)} min`;
  return { text: `wg ${s.tunnel_address} · poignée il y a ${age}`, dot: " ok", title: "Tunnel WireGuard actif" };
}

async function refreshStatus() {
  const s = await invoke("status");
  state.status = s;
  $("setup-screen").hidden = s.configured;
  if (s.configured && !s.unlocked) showLock();
  const t = tunnelText(s);
  $("tunnel-text").textContent = t.text;
  $("tunnel-pill").title = t.title;
  $("tunnel-pill").querySelector(".dot").className = "dot" + t.dot;
  if (!state.link || state.link.link.state === "online") $("db-text").textContent = `MariaDB ${s.database}`;
  $("sb-tunnel").textContent = `tunnel : ${s.tunnel_up ? "actif" : s.tunnel_enabled ? "activé" : "direct"}`;
  $("sb-hosts").textContent = `${s.hosts} hôte${s.hosts > 1 ? "s" : ""}`;
  $("statut-pill").hidden = !s.unlocked || !s.public_hosts;
  $("statut-text").textContent = `statut : ${s.public_hosts} public${s.public_hosts > 1 ? "s" : ""}`;
  return s;
}

async function reload() {
  try {
    state.tree = await call("tree");
  } catch (e) {
    if (state.link?.link?.state !== "expired") throw e;
    state.tree = { roots: [], uncategorized: [] };
    renderTree();
    $("tree").innerHTML = `<div class="tree-empty">Liste des hôtes indisponible :<br>base hors ligne et cache expiré.</div>`;
    await refreshStatus();
    return;
  }
  renderTree();
  renderBulk();
  $("sb-sync").textContent = `synchro : ${new Date().toLocaleTimeString("fr-FR")}`;
  await refreshStatus();
  if (state.selected?.type === "host") selectHost(state.selected.id, false);
}

// ---------- arbre ----------

function renderTree() {
  const el = $("tree");
  el.innerHTML = "";
  const searching = state.filter.trim() !== "";
  const addNode = (html, cls, depth, onClick, data) => {
    const d = document.createElement("div");
    d.className = "node " + cls;
    d.style.paddingLeft = `${10 + depth * 16}px`;
    d.innerHTML = html;
    d.onclick = onClick;
    Object.assign(d.dataset, data);
    el.appendChild(d);
    return d;
  };
  const hostNode = (h, depth) => {
    const sel = state.selected?.type === "host" && state.selected.id === h.id;
    const d = addNode(
      `<input type="checkbox" class="mark" title="Cocher pour une commande groupée" ${state.marked.has(h.id) ? "checked" : ""}><span class="dot ${hostDot(h.id)}"></span><span class="name">${esc(h.name)}</span><span class="addr">${esc(h.address)}</span>`,
      "host" + (sel ? " selected" : ""), depth, (e) => {
        if (e.target.classList.contains("mark")) markHosts([h.id], e.target.checked);
        else selectHost(h.id);
      }, { host: h.id });
    d.draggable = true;
    d.ondragstart = (e) => e.dataTransfer.setData("text/host", String(h.id));
    d.ondblclick = () => openTab(h);
  };
  const walk = (n, depth) => {
    const hosts = allHosts(n).filter(matches);
    if (searching && hosts.length === 0) return;
    const collapsed = !searching && state.collapsed.has(n.category.id);
    const sel = state.selected?.type === "cat" && state.selected.id === n.category.id;
    const all = hosts.length > 0 && hosts.every((h) => state.marked.has(h.id));
    const d = addNode(
      `<input type="checkbox" class="mark" title="Cocher toute la catégorie" ${all ? "checked" : ""}><span class="caret">${collapsed ? "▸" : "▾"}</span><span class="name">${esc(n.category.name)}</span><span class="count">${hosts.length}</span>`,
      "cat" + (sel ? " selected" : ""), depth, (e) => {
        if (e.target.classList.contains("mark")) markHosts(hosts.map((h) => h.id), e.target.checked);
        else if (e.target.classList.contains("caret")) toggle(n.category.id);
        else selectCategory(n.category.id);
      }, { cat: n.category.id });
    d.ondblclick = () => toggle(n.category.id);
    d.ondragover = (e) => { e.preventDefault(); d.classList.add("drop"); };
    d.ondragleave = () => d.classList.remove("drop");
    d.ondrop = async (e) => {
      d.classList.remove("drop");
      const id = Number(e.dataTransfer.getData("text/host"));
      if (id) { await call("move_host", { id, categoryId: n.category.id }); await reload(); }
    };
    if (collapsed) return;
    n.children.forEach((c) => walk(c, depth + 1));
    n.hosts.filter(matches).forEach((h) => hostNode(h, depth + 1));
  };
  state.tree.roots.forEach((r) => walk(r, 0));
  const free = state.tree.uncategorized.filter(matches);
  if (free.length) {
    const s = document.createElement("div");
    s.className = "tree-section";
    s.textContent = "Sans catégorie";
    el.appendChild(s);
    free.forEach((h) => hostNode(h, 0));
  }
  if (!el.children.length) {
    el.innerHTML = `<div class="muted center" style="margin-top:30px">${searching ? "Aucun résultat" : "Aucun hôte.<br>Commencez par « + Hôte »."}</div>`;
  }
}

/** Coche ou décoche des hôtes pour une commande groupée. */
function markHosts(ids, on) {
  ids.forEach((id) => (on ? state.marked.add(id) : state.marked.delete(id)));
  renderBulk();
  renderTree();
}

function renderBulk() {
  // Hôtes supprimés entre-temps : on les oublie.
  const known = new Set([...state.tree.roots.flatMap(allHosts), ...state.tree.uncategorized].map((h) => h.id));
  [...state.marked].forEach((id) => { if (!known.has(id)) state.marked.delete(id); });
  const n = state.marked.size;
  $("bulk").hidden = n === 0;
  $("bulk-count").textContent = `${n} machine${n > 1 ? "s" : ""} cochée${n > 1 ? "s" : ""}`;
}

function toggle(id) {
  if (state.collapsed.has(id)) state.collapsed.delete(id); else state.collapsed.add(id);
  localStorage.setItem("collapsed", JSON.stringify([...state.collapsed]));
  renderTree();
}

// ---------- métriques des hôtes ----------

const METRICS_TTL = 60000;
const hostDot = (id) => { const m = state.metrics.get(id); return m?.data ? "ok" : m?.error ? "bad" : ""; };

async function loadMetrics(id, force = false) {
  const cur = state.metrics.get(id);
  if (cur?.loading || (!force && cur && Date.now() - cur.at < METRICS_TTL)) return;
  state.metrics.set(id, { loading: true, at: Date.now() });
  if (state.selected?.type === "host" && state.selected.id === id) renderMetrics(id);
  let entry;
  try { entry = { at: Date.now(), data: await invoke("host_metrics", { hostId: id }) }; }
  catch (e) { entry = { at: Date.now(), error: String(e) }; }
  state.metrics.set(id, entry);
  renderTree();
  if (state.selected?.type === "host" && state.selected.id === id) renderMetrics(id);
}

function renderMetrics(id) {
  const m = state.metrics.get(id);
  const d = m?.data;
  const dash = (v) => v ?? "—";
  $("d-model").textContent = dash(d?.model);
  $("d-version").textContent = dash(d?.version);
  $("d-uptime").textContent = d?.uptime != null ? fmtUptime(d.uptime) : "—";
  const meter = (key, used, total, text) => {
    const p = used != null && total ? pct(used, total) : null;
    if (p != null) bar($(`m-${key}`), p); else $(`m-${key}`).style.width = "0";
    $(`v-${key}`).textContent = text ?? (p != null ? `${Math.round(p)} %` : "—");
  };
  meter("cpu", d?.cpu, d?.cpu != null ? 100 : null);
  meter("ram", d?.mem_used, d?.mem_total);
  meter("disk", d?.disk_used, d?.disk_total);
  $("d-temp").textContent = d?.temp != null ? `${Math.round(d.temp)} °C` : "—";
  $("d-ifaces").textContent = d?.interfaces?.length ? d.interfaces.join(" · ") : "—";
  $("d-mstate").textContent = m?.loading ? "Relevé sans agent en cours (SSH)…"
    : m?.error ? `Relevé impossible : ${m.error}`
    : m ? `Relevé à ${new Date(m.at).toLocaleTimeString("fr-FR")}` : "";
  $("d-mstate").classList.toggle("danger-text", !!m?.error);
  $("d-dot").className = `dot big ${hostDot(id)}`;
}

// ---------- ce poste ----------

const pct = (used, total) => (total ? (used * 100) / total : 0);
const color = (p) => (p > 85 ? "var(--bad)" : p > 60 ? "var(--warn)" : "var(--ok)");
function fmtBytes(b) {
  const units = ["o", "Ko", "Mo", "Go", "To", "Po"];
  let v = b, i = 0;
  while (v >= 1024 && i < units.length - 1) { v /= 1024; i++; }
  return i === 0 || v >= 100 ? `${Math.round(v)} ${units[i]}` : `${v.toFixed(1).replace(".", ",")} ${units[i]}`;
}
const fmtRate = (b) => `${fmtBytes(b)}/s`;
function fmtUptime(s) {
  const d = Math.floor(s / 86400), h = Math.floor((s % 86400) / 3600), m = Math.floor((s % 3600) / 60);
  return d ? `${d} j ${h} h` : h ? `${h} h ${m} min` : `${m} min`;
}
const bar = (el, p) => { el.style.width = `${Math.min(100, p)}%`; el.style.background = color(p); };

async function refreshPoste() {
  let p;
  try { p = await invoke("poste"); } catch { return; }
  state.poste = p;
  const ram = pct(p.mem_used, p.mem_total);
  const disk = Math.max(0, ...p.disks.map((d) => pct(d.used, d.total)));
  const temp = p.cpu_temp != null ? ` · ${Math.round(p.cpu_temp)} °C` : "";
  $("poste-pill").hidden = false;
  $("poste-text").innerHTML = `⌂ ${esc(p.hostname)} · CPU <b>${Math.round(p.cpu)} %</b> · RAM <b>${Math.round(ram)} %</b>${temp}`;
  $("sb-poste").textContent = `⌂ ${p.hostname} CPU ${Math.round(p.cpu)} % · RAM ${Math.round(ram)} %`;
  $("poste-card").hidden = false;
  $("pc-name").textContent = `⌂ Ce poste — ${p.hostname}`;
  $("pc-os").textContent = p.os.split(" (")[0];
  bar($("pc-cpu"), p.cpu); $("pc-cpu-v").textContent = `${Math.round(p.cpu)} %`;
  bar($("pc-ram"), ram); $("pc-ram-v").textContent = `${Math.round(ram)} %`;
  bar($("pc-disk"), disk); $("pc-disk-v").textContent = `${Math.round(disk)} %`;
  if (state.selected?.type === "poste") renderPoste();
}

function renderPoste() {
  const p = state.poste;
  if (!p) return;
  $("p-name").textContent = `⌂ ${p.hostname}`;
  $("p-os").textContent = p.os;
  $("p-kernel").textContent = p.kernel || "—";
  $("p-cpu-model").textContent = `${p.cpu_model} · ${p.cores} c / ${p.threads} t`;
  $("p-uptime").textContent = fmtUptime(p.uptime);
  $("p-load").textContent = p.load ? p.load.map((l) => l.toFixed(2).replace(".", ",")).join(" · ") : "— (Windows)";
  $("p-cpu-title").textContent = `CPU — ${Math.round(p.cpu)} %`;
  $("p-cores").style.gridTemplateColumns = `repeat(${Math.min(16, Math.max(1, p.cpu_threads.length))}, 1fr)`;
  $("p-cores").innerHTML = p.cpu_threads.map((c, i) => `<div class="core" title="thread ${i} : ${Math.round(c)} %"><i style="height:${Math.min(100, c)}%"></i></div>`).join("");
  bar($("p-ram"), pct(p.mem_used, p.mem_total));
  $("p-ram-v").textContent = `${fmtBytes(p.mem_used)}/${fmtBytes(p.mem_total)}`;
  bar($("p-swap"), pct(p.swap_used, p.swap_total));
  $("p-swap-v").textContent = p.swap_total ? `${fmtBytes(p.swap_used)}/${fmtBytes(p.swap_total)}` : "—";
  $("p-disks").innerHTML = p.disks.map((d) => {
    const v = pct(d.used, d.total);
    return `<tr><td title="${esc(d.mount)}">${esc(d.mount)}</td><td><div class="bar"><i style="width:${v}%;background:${color(v)}"></i></div></td><td class="r">${fmtBytes(d.used)}/${fmtBytes(d.total)}</td></tr>`;
  }).join("") || `<tr><td class="muted" colspan="3">—</td></tr>`;
  $("p-net").innerHTML = p.net.map((n) => `<tr><td title="${esc(n.name)}">${esc(n.name)}</td><td class="r">↓ ${fmtRate(n.rx)}</td><td class="r">↑ ${fmtRate(n.tx)}</td></tr>`).join("")
    || `<tr><td class="muted" colspan="3">—</td></tr>`;
  const sensors = p.sensors.map((s) => `<dt>${esc(s.label)}</dt><dd>${esc(s.value)}</dd>`);
  if (p.power_watts != null) sensors.push(`<dt>Conso</dt><dd>${Math.round(p.power_watts)} W (RAPL)</dd>`);
  $("p-sensors").innerHTML = sensors.join("") || `<dt>—</dt><dd class="muted">aucun capteur lisible</dd>`;
}

function showPanel(which) {
  $("poste-detail").hidden = which !== "poste";
  $("detail").hidden = which !== "host";
  $("detail-empty").hidden = which !== "empty";
  $("poste-card").classList.toggle("selected", which === "poste");
}

function selectPoste() {
  state.selected = { type: "poste" };
  renderTree();
  showPanel("poste");
  renderPoste();
}

function selectCategory(id) {
  state.selected = { type: "cat", id };
  showPanel("empty");
  renderTree();
}

async function selectHost(id, rerender = true) {
  state.selected = { type: "host", id };
  if (rerender) renderTree();
  const d = await call("host_detail", { id });
  showPanel("host");
  $("d-name").textContent = d.host.name;
  $("d-path").textContent = d.category_path || "Sans catégorie";
  $("d-kind").textContent = d.host.kind;
  $("d-addr").textContent = `${d.host.address}:${d.host.port}`;
  const access = [d.credential, d.ssh_key && `clé ${d.ssh_key}`].filter(Boolean).join(" · ");
  $("d-access").textContent = access || "—";
  $("d-fp").textContent = d.fingerprints.join("\n") || "jamais connecté";
  $("d-forget").hidden = d.fingerprints.length === 0;
  renderMetrics(id);
  loadMetrics(id);
  $("d-notes").textContent = d.host.notes || "—";
}

// ---------- onglets et terminaux ----------

function openTab(host) {
  const id = state.nextTab++;
  const el = document.createElement("div");
  el.className = "term";
  $("sessions").appendChild(el);
  $("welcome").hidden = true;
  const term = new Terminal({
    fontFamily: '"JetBrains Mono", "DejaVu Sans Mono", monospace',
    fontSize: 13,
    cursorBlink: true,
    theme: { background: "#12161c", foreground: "#d8dee9", cursor: "#5ec8e6" },
  });
  const fit = new FitAddon.FitAddon();
  term.loadAddon(fit);
  term.open(el);
  const tab = { id, host, term, fit, el, session: null, state: "connecting" };
  state.tabs.push(tab);
  // Vue divisée : un clic dans un cadre lui donne le focus.
  el.addEventListener("mousedown", () => { if (state.active !== id) activate(id); });
  // Raccourcis de l'appli gardés hors du shell.
  term.attachCustomKeyEventHandler((ev) => !(ev.type === "keydown" &&
    ((ev.ctrlKey && ev.shiftKey && /^[kl]$/i.test(ev.key)) || (ev.altKey && /^[1-9]$/.test(ev.key)))));
  term.onData((data) => { if (tab.session && tab.state === "open") invoke("ssh_write", { id: tab.session, data }); });
  term.onResize(({ cols, rows }) => { if (tab.session && tab.state === "open") invoke("ssh_resize", { id: tab.session, cols, rows }); });
  activate(id);
  connect(tab);
}

/** Ouvre (ou rouvre) la session SSH d'un onglet. */
async function connect(tab) {
  const { term, host } = tab;
  tab.state = "connecting";
  renderTabs();
  term.writeln(`\x1b[36mRackline\x1b[0m — connexion à ${host.name} (${host.address}:${host.port})…`);
  tab.fit.fit();
  try {
    const o = await invoke("ssh_open", { hostId: host.id, cols: term.cols, rows: term.rows });
    tab.session = o.id;
    tab.state = "open";
    state.sessionTabs.set(o.id, tab);
    if (o.new_fingerprint) {
      term.writeln(`\x1b[33mPremière connexion : empreinte enregistrée (${o.new_fingerprint}).\x1b[0m`);
    }
  } catch (err) {
    tab.state = "error";
    term.writeln(`\x1b[31m${err}\x1b[0m`);
    if (String(err).includes("empreinte SSH changée")) {
      term.writeln("\x1b[90mSi l'hôte a été réinstallé : bouton « Oublier l'empreinte » dans sa fiche, puis Entrée.\x1b[0m");
    } else {
      term.writeln("\x1b[90mEntrée pour réessayer.\x1b[0m");
    }
    const retry = term.onKey(({ domEvent }) => {
      if (domEvent.key === "Enter") { retry.dispose(); connect(tab); }
    });
  }
  renderTabs();
  if (state.selected?.type === "host" && state.selected.id === host.id) selectHost(host.id, false);
}

function activate(id) {
  state.active = id;
  const idx = state.tabs.findIndex((t) => t.id === id);
  state.tabs.forEach((t, i) => {
    const visible = state.split ? i === idx || i === (idx + 1) % state.tabs.length : t.id === id;
    t.el.hidden = !visible;
    t.el.classList.toggle("focused", t.id === id);
  });
  renderTabs();
  requestAnimationFrame(() => state.tabs.forEach((t) => !t.el.hidden && t.fit?.fit()));
  state.tabs.find((t) => t.id === id)?.term?.focus();
}

function closeTab(id) {
  const i = state.tabs.findIndex((t) => t.id === id);
  if (i < 0) return;
  const [t] = state.tabs.splice(i, 1);
  if (t.batch) invoke("batch_close", { id: t.batch });
  else if (t.sftp) invoke("sftp_close", { id: t.sftp });
  else if (t.session) { invoke("ssh_close", { id: t.session }); state.sessionTabs.delete(t.session); }
  t.term?.dispose();
  t.el.remove();
  if (state.tabs.length) activate(state.tabs[Math.max(0, i - 1)].id);
  else { state.active = null; $("welcome").hidden = false; renderTabs(); }
}

function renderTabs() {
  const list = $("tab-list");
  list.innerHTML = "";
  state.tabs.forEach((t, i) => {
    const d = document.createElement("div");
    d.className = "tab" + (t.id === state.active ? " active" : "");
    const dot = { open: "ok", connecting: "warn", error: "bad", closed: "" }[t.state] ?? "";
    d.innerHTML = `<span class="num">${i + 1}</span><span class="dot ${dot}"></span>${t.kind === "sftp" ? "⇅ " : ""}${esc(t.host.name)}<span class="close" title="Fermer">✕</span>`;
    d.onclick = (e) => (e.target.classList.contains("close") ? closeTab(t.id) : activate(t.id));
    list.appendChild(d);
  });
  const n = state.tabs.filter((t) => t.state === "open" && !t.kind).length;
  $("sb-sessions").textContent = `${n} session${n > 1 ? "s" : ""}`;
  $("btn-split").classList.toggle("on", state.split);
  $("sessions").classList.toggle("split", state.split && state.tabs.length > 1);
}

// ---------- Commandes groupées ----------

const PARALLEL = [1, 2, 4, 8, 16];
const TIMEOUTS = [[30, "30 s"], [60, "1 min"], [300, "5 min"], [600, "10 min"], [1800, "30 min"]];

/** Formulaire de lancement sur les hôtes cochés. */
function batchForm() {
  const ids = [...state.marked];
  if (!ids.length) { message("Cochez d'abord des hôtes ou une catégorie."); return; }
  const names = ids.map((id) => findHost(id)?.name).filter(Boolean);
  const shown = names.slice(0, 6).join(", ") + (names.length > 6 ? "…" : "");
  modal(`⚡ Lancer une commande sur ${ids.length} machine${ids.length > 1 ? "s" : ""}`, `
    <form class="grid2">
      <label class="span2">Commande<input name="command" value="${esc(state.lastCommand)}" placeholder="apt update" class="mono-input"></label>
      <label>En parallèle<select name="parallel">${PARALLEL.map((n) => `<option ${n === 4 ? "selected" : ""}>${n}</option>`).join("")}</select></label>
      <label>Délai max<select name="timeout">${TIMEOUTS.map(([v, l]) => `<option value="${v}" ${v === 600 ? "selected" : ""}>${l}</option>`).join("")}</select></label>
      <div class="span2 muted">Cibles : ${esc(shown)} · utilisateur de chaque fiche</div>
    </form>`, async (f) => {
    const command = String(f.get("command") || "").trim();
    if (!command) throw new Error("commande vide");
    state.lastCommand = command;
    const args = { hostIds: ids, command, parallel: Number(f.get("parallel")), timeout: Number(f.get("timeout")) };
    const launch = async () => openBatch(await call("batch_start", args), command, ids.length);
    if (await call("batch_needs_confirmation", { command })) {
      setTimeout(() => confirmBox(`Lancer « ${command} » sur ${ids.length} machine(s) ? Cette commande peut les modifier.`, launch), 0);
    } else {
      await launch();
    }
  }, "Lancer");
}

/** Onglet de résultats d'une commande groupée. */
function openBatch(batchId, command, count) {
  const id = state.nextTab++;
  const el = document.createElement("div");
  el.className = "term batch";
  $("sessions").appendChild(el);
  $("welcome").hidden = true;
  const short = command.length > 24 ? command.slice(0, 24) + "…" : command;
  const tab = { id, kind: "batch", batch: batchId, el, state: "connecting", selected: null,
    host: { name: `⚡ ${short} — ${count} machine${count > 1 ? "s" : ""}` } };
  state.tabs.push(tab);
  el.addEventListener("mousedown", () => { if (state.active !== id) activate(id); });
  activate(id);
  pollBatch(tab);
}

async function pollBatch(tab) {
  if (!state.tabs.includes(tab)) return;
  let v;
  try {
    v = await invoke("batch_state", { id: tab.batch, selected: tab.selected });
  } catch (err) {
    tab.el.innerHTML = `<div class="files-msg bad">${esc(err)}</div>`;
    return;
  }
  if (tab.selected === null && v.hosts.length) {
    tab.selected = v.hosts[0].id;
    v = await invoke("batch_state", { id: tab.batch, selected: tab.selected });
  }
  renderBatch(tab, v);
  const st = v.finished ? "open" : "connecting";
  if (st !== tab.state) { tab.state = st; renderTabs(); }
  if (!v.finished) setTimeout(() => pollBatch(tab), 600);
}

const BATCH_STATE = {
  queued: ["◌ en attente", ""], running: ["⏳ en cours", "warn"], ok: ["✓ terminé", "ok"],
  failed: ["✗ échec", "bad"], unreachable: ["⊘ injoignable", "bad"],
};

function renderBatch(tab, v) {
  const sel = v.hosts.find((h) => h.id === tab.selected);
  const rows = v.hosts.map((h) => {
    const [label, cls] = BATCH_STATE[h.state];
    const bad = h.state === "failed" || h.state === "unreachable";
    return `<tr data-id="${h.id}" class="${h.id === tab.selected ? "sel" : ""}"><td><b>${esc(h.name)}</b></td><td class="${cls}">${label}</td><td>${h.code ?? "—"}</td><td>${h.duration ?? "—"}</td><td class="${bad ? "bad" : "muted"}">${esc(h.last_line)}</td></tr>`;
  }).join("");
  let end = "";
  if (sel?.state === "ok") end = `\n<span class="ok">✓ code de sortie 0</span>`;
  else if (sel?.state === "failed") end = `\n<span class="bad">✗ code de sortie ${sel.code ?? "?"}</span>`;
  else if (sel?.state === "unreachable") end = `\n<span class="bad">⊘ ${esc(sel.last_line)}</span>`;
  const out = tab.el.querySelector(".batch-out");
  const atBottom = !out || out.scrollTop + out.clientHeight >= out.scrollHeight - 20;
  tab.el.innerHTML = `
    <div class="batch-head"><span class="muted">Commande</span><span class="cmd">${esc(v.command)}</span>
      <span class="muted">· utilisateur de chaque fiche · ${v.parallel} en parallèle · délai ${v.timeout}</span>
      <span class="spacer"></span>
      <button class="ghost" data-act="rerun" ${v.failed + v.unreachable ? "" : "disabled"}>↻ Relancer les échecs</button>
      <button class="ghost" data-act="save">⇩ Enregistrer les sorties</button></div>
    <div class="chips"><span class="chip ok">✓ ${v.ok} réussie(s)</span><span class="chip bad">✗ ${v.failed} échec(s)</span>
      <span class="chip bad">⊘ ${v.unreachable} injoignable(s)</span>
      <span class="chip ${v.finished ? "muted" : "warn"}">${v.finished ? `terminée en ${v.elapsed}` : `⏳ ${v.running} en cours, ${v.queued} en attente · ${v.elapsed}`}</span></div>
    <table class="batch-list"><tr><th>Machine</th><th>État</th><th>Code</th><th>Durée</th><th>Dernière ligne</th></tr>${rows}</table>
    <div class="muted">Sortie de <b style="color:var(--text)">${esc(sel?.name ?? "")}</b></div>
    <pre class="batch-out">${esc(sel?.output ?? "")}${end}</pre>`;
  const pre = tab.el.querySelector(".batch-out");
  if (atBottom) pre.scrollTop = pre.scrollHeight;
  tab.el.querySelectorAll("tr[data-id]").forEach((tr) => {
    tr.onclick = async () => {
      tab.selected = Number(tr.dataset.id);
      renderBatch(tab, await invoke("batch_state", { id: tab.batch, selected: tab.selected }));
    };
  });
  tab.el.querySelector('[data-act="save"]').onclick = async () => {
    try {
      message(`Sorties enregistrées dans ${await call("batch_save", { id: tab.batch })}.`);
    } catch (err) { message(String(err), true); }
  };
  tab.el.querySelector('[data-act="rerun"]').onclick = async () => {
    try {
      openBatch(await call("batch_rerun", { id: tab.batch }), v.command, v.failed + v.unreachable);
    } catch (err) { message(String(err), true); }
  };
}

// ---------- SFTP ----------

const fmtDate = (s) => (s ? new Date(s * 1000).toLocaleString("fr-FR", { dateStyle: "short", timeStyle: "short" }) : "—");
const modeText = (m) => (m == null ? "—" : [6, 3, 0].map((sh) => { const b = (m >> sh) & 7; return (b & 4 ? "r" : "-") + (b & 2 ? "w" : "-") + (b & 1 ? "x" : "-"); }).join(""));
const joinPath = (dir, name) => (dir.endsWith("/") ? dir + name : `${dir}/${name}`);
const parentPath = (p) => { const t = p.replace(/\/+$/, ""); const i = t.lastIndexOf("/"); return i <= 0 ? "/" : t.slice(0, i); };

/** Ouvre un onglet de transfert de fichiers sur l'hôte. */
async function openFiles(host) {
  const id = state.nextTab++;
  const el = document.createElement("div");
  el.className = "term files";
  el.innerHTML = `<div class="files-msg muted">Connexion SFTP à ${esc(host.name)}…</div>`;
  $("sessions").appendChild(el);
  $("welcome").hidden = true;
  const tab = { id, host, kind: "sftp", el, sftp: null, cwd: "", entries: [], state: "connecting" };
  state.tabs.push(tab);
  el.addEventListener("mousedown", () => { if (state.active !== id) activate(id); });
  activate(id);
  try {
    const o = await invoke("sftp_open", { hostId: host.id });
    Object.assign(tab, { sftp: o.id, cwd: o.home, state: "open" });
    if (o.new_fingerprint) message(`Première connexion : empreinte enregistrée (${o.new_fingerprint}).`);
    await listFiles(tab, o.home);
  } catch (err) {
    tab.state = "error";
    el.innerHTML = `<div class="files-msg bad">${esc(err)}</div>`;
  }
  renderTabs();
}

async function listFiles(tab, path) {
  try {
    tab.entries = await call("sftp_list", { id: tab.sftp, path });
    tab.cwd = path;
  } catch (err) {
    message(String(err), true);
  }
  renderFiles(tab);
}

function renderFiles(tab) {
  const rows = tab.entries.map((e, i) => `
    <tr data-i="${i}" class="${e.is_dir ? "dir" : ""}">
      <td class="name">${e.is_dir ? "▸" : e.is_link ? "↪" : "·"} ${esc(e.name)}${e.is_dir ? "/" : ""}</td>
      <td class="num">${e.is_dir ? "" : fmtBytes(e.size)}</td>
      <td class="mono muted">${modeText(e.mode)}</td>
      <td class="muted">${fmtDate(e.mtime)}</td>
      <td class="acts">${e.is_dir ? "" : `<button data-act="get" title="Récupérer">⤓</button>`}<button data-act="ren" title="Renommer">✎</button><button data-act="del" title="Supprimer">✕</button></td>
    </tr>`).join("");
  tab.el.innerHTML = `
    <div class="files-bar">
      <button data-act="up" title="Dossier parent">⬆</button>
      <span class="path mono">${esc(tab.cwd)}</span>
      <div class="spacer"></div>
      <button data-act="mkdir">+ Dossier</button>
      <label class="btn">⇪ Envoyer<input type="file" multiple hidden></label>
      <button data-act="refresh" title="Actualiser">↻</button>
    </div>
    <div class="files-scroll"><table class="files-list">
      <thead><tr><th>Nom</th><th class="num">Taille</th><th>Droits</th><th>Modifié</th><th></th></tr></thead>
      <tbody>${rows || `<tr><td colspan="5" class="muted">(dossier vide)</td></tr>`}</tbody>
    </table></div>
    <div class="files-hint muted">Double-clic : ouvrir un dossier ou récupérer un fichier · glissez des fichiers ici pour les envoyer</div>`;
  tab.el.querySelector("input[type=file]").onchange = (ev) => uploadFiles(tab, ev.target.files);
  tab.el.onclick = (ev) => {
    const act = ev.target.closest("[data-act]")?.dataset.act;
    const row = ev.target.closest("tr[data-i]");
    const e = row ? tab.entries[Number(row.dataset.i)] : null;
    tab.el.querySelectorAll("tr.sel").forEach((r) => r.classList.remove("sel"));
    row?.classList.add("sel");
    if (act) fileAction(tab, act, e);
  };
  tab.el.ondblclick = (ev) => {
    const row = ev.target.closest("tr[data-i]");
    if (!row || ev.target.closest("[data-act]")) return;
    const e = tab.entries[Number(row.dataset.i)];
    if (e.is_dir || e.is_link) listFiles(tab, joinPath(tab.cwd, e.name));
    else fileAction(tab, "get", e);
  };
  tab.el.ondragover = (ev) => { ev.preventDefault(); tab.el.classList.add("drop"); };
  tab.el.ondragleave = () => tab.el.classList.remove("drop");
  tab.el.ondrop = (ev) => { ev.preventDefault(); tab.el.classList.remove("drop"); uploadFiles(tab, ev.dataTransfer.files); };
}

async function fileAction(tab, act, e) {
  const path = e ? joinPath(tab.cwd, e.name) : null;
  if (act === "up") return listFiles(tab, parentPath(tab.cwd));
  if (act === "refresh") return listFiles(tab, tab.cwd);
  if (act === "get") {
    try { message(`Récupéré : ${await call("sftp_download", { id: tab.sftp, path })}`); } catch (err) { message(String(err), true); }
    return;
  }
  if (act === "mkdir") {
    return modal("Nouveau dossier", `<form><label>Nom<input name="name" required></label></form>`, async (f) => {
      await call("sftp_mkdir", { id: tab.sftp, path: joinPath(tab.cwd, f.get("name").trim()) });
      await listFiles(tab, tab.cwd);
    }, "Créer");
  }
  if (act === "ren") {
    return modal("Renommer", `<form><label>Nouveau nom<input name="name" value="${esc(e.name)}"></label></form>`, async (f) => {
      await call("sftp_rename", { id: tab.sftp, from: path, to: joinPath(tab.cwd, f.get("name").trim()) });
      await listFiles(tab, tab.cwd);
    }, "Renommer");
  }
  if (act === "del") {
    return confirmBox(`Supprimer ${e.name}${e.is_dir ? " (dossier vide)" : ""} sur ${tab.host.name} ?`, async () => {
      await call("sftp_remove", { id: tab.sftp, path, isDir: e.is_dir });
      await listFiles(tab, tab.cwd);
    });
  }
}

async function uploadFiles(tab, files) {
  for (const file of files) {
    try {
      const data = Array.from(new Uint8Array(await file.arrayBuffer()));
      await call("sftp_upload", { id: tab.sftp, dir: tab.cwd, name: file.name, data });
      message(`Envoyé : ${joinPath(tab.cwd, file.name)}`);
    } catch (err) {
      message(`${file.name} : ${err}`, true);
    }
  }
  await listFiles(tab, tab.cwd);
}

// ---------- modales ----------

function modal(title, html, onOk, okLabel = "Enregistrer") {
  $("modal-card").classList.remove("xwide");
  $("modal-title").textContent = title;
  $("modal-body").innerHTML = html;
  $("modal-error").textContent = "";
  $("modal-ok").textContent = okLabel;
  $("modal-ok").hidden = !onOk;
  $("modal").hidden = false;
  $("modal-ok").onclick = async () => {
    try {
      await onOk(new FormData($("modal-body").querySelector("form") || undefined));
      $("modal").hidden = true;
    } catch (e) {
      $("modal-error").textContent = String(e);
    }
  };
  setTimeout(() => $("modal-body").querySelector("input, select")?.focus(), 30);
}

const options = (items, selected) =>
  items.map((o) => `<option value="${o.id ?? ""}" ${String(o.id ?? "") === String(selected ?? "") ? "selected" : ""}>${esc(o.label)}</option>`).join("");
const num = (v) => (v === "" || v === null ? null : Number(v));

async function hostForm(existing) {
  const vault = await call("vault");
  const pub = existing ? (await call("host_detail", { id: existing.id })).public : null;
  const h = existing || {
    name: "", address: "", port: 22, kind: "linux", notes: "",
    category_id: state.selected?.type === "cat" ? state.selected.id : findHost(state.selected?.id)?.category_id ?? null,
  };
  const cats = categoryPaths().map((c) => ({ id: c.id, label: c.path }));
  const creds = [{ id: null, label: "—" }].concat(vault.credentials.map((c) => ({ id: c.id, label: `${c.name} (${c.username})` })));
  const keys = [{ id: null, label: "—" }].concat(vault.keys.map((k) => ({ id: k.id, label: `${k.name} (${k.key_type})` })));
  modal(existing ? `Modifier ${h.name}` : "Nouvel hôte", `
    <form class="grid2">
      <label>Nom<input name="name" value="${esc(h.name)}" required></label>
      <label>Type<select name="kind">${KINDS.map((k) => `<option ${k === h.kind ? "selected" : ""}>${k}</option>`).join("")}</select></label>
      <label>Adresse<input name="address" value="${esc(h.address)}" placeholder="192.168.88.1"></label>
      <label>Port<input name="port" type="number" value="${h.port}"></label>
      <label class="span2">Catégorie<select name="category_id">${options(cats, h.category_id)}</select></label>
      <label>Identifiant<select name="credential_id">${options(creds, h.credential_id)}</select></label>
      <label>Clé SSH<select name="ssh_key_id">${options(keys, h.ssh_key_id)}</select></label>
      <label class="span2">Notes<textarea name="notes" rows="3">${esc(h.notes)}</textarea></label>
      <label class="check span2"><input type="checkbox" name="public" ${pub ? "checked" : ""}> Page publique (page de statut)</label>
      <label>Nom public<input name="public_name" value="${esc(pub?.public_name ?? h.name)}"></label>
      <label>Groupe public<input name="public_group" value="${esc(pub?.public_group ?? "")}" placeholder="Infrastructure"></label>
    </form>`, async (f) => {
    const saved = await call("save_host", { form: {
      id: existing?.id ?? null, name: f.get("name"), address: f.get("address"), port: Number(f.get("port")),
      kind: f.get("kind"), category_id: num(f.get("category_id")), credential_id: num(f.get("credential_id")),
      ssh_key_id: num(f.get("ssh_key_id")), notes: f.get("notes"),
      public: f.get("public") === "on", public_name: f.get("public_name"), public_group: f.get("public_group"),
    } });
    state.selected = { type: "host", id: saved.id };
    await reload();
    message(`Hôte ${saved.name} enregistré.`);
  });
}

function categoryForm(existing) {
  const cats = categoryPaths().filter((c) => !existing || c.id !== existing.id).map((c) => ({ id: c.id, label: c.path }));
  const parent = existing ? existing.parent_id : state.selected?.type === "cat" ? state.selected.id : null;
  modal(existing ? "Catégorie" : "Nouvelle catégorie", `
    <form class="grid2">
      <label class="span2">Nom<input name="name" value="${esc(existing?.name || "")}"></label>
      <label class="span2">Parent<select name="parent">${options(cats, parent)}</select></label>
    </form>
    ${existing ? `<div class="actions"><button class="ghost" id="cat-up">▲ Monter</button><button class="ghost" id="cat-down">▼ Descendre</button><span class="spacer"></span><button class="ghost danger-text" id="cat-del">Supprimer</button></div>` : ""}`,
  async (f) => {
    if (existing) await call("update_category", { id: existing.id, name: f.get("name"), parentId: num(f.get("parent")) });
    else await call("create_category", { parentId: num(f.get("parent")), name: f.get("name") });
    await reload();
  });
  if (existing) {
    $("cat-up").onclick = async (e) => { e.preventDefault(); await call("shift_category", { id: existing.id, delta: -1 }); await reload(); };
    $("cat-down").onclick = async (e) => { e.preventDefault(); await call("shift_category", { id: existing.id, delta: 1 }); await reload(); };
    $("cat-del").onclick = (e) => { e.preventDefault(); confirmBox(`Supprimer ${existing.name} et ses sous-catégories ? Les hôtes restent, sans catégorie.`, async () => { await call("delete_category", { id: existing.id }); state.selected = null; await reload(); }); };
  }
}

// ---------- sauvegarde chiffrée ----------

/** Export et restauration d'une sauvegarde .rlbak, côte à côte. */
async function backupModal() {
  const info = await call("backup_info");
  const c = info.counts;
  const box = (name, label) => `<label><input type="checkbox" name="${name}" checked> ${label}</label>`;
  modal("Sauvegarde", `
    <div class="backup">
      <section>
        <h3>⇪ Exporter une sauvegarde</h3>
        <label>Fichier<input id="bk-out" value="${esc(info.default_path)}"></label>
        <div class="muted">Contenu</div>
        <div class="checks">
          ${box("hosts", `Hôtes et catégories (${c.hosts} / ${c.categories})`)}
          ${box("credentials", `Identifiants (${c.credentials})`)}
          ${box("ssh_keys", `Clés SSH (${c.ssh_keys})`)}
          ${box("known_hosts", `Empreintes connues (${c.known_hosts})`)}
          ${box("wg_profiles", `Profils WireGuard (${c.wg_profiles})`)}
        </div>
        <div class="grid2">
          <label>Mot de passe de la sauvegarde<input type="password" id="bk-pw1" autocomplete="new-password"></label>
          <label>Confirmer<input type="password" id="bk-pw2" autocomplete="new-password"></label>
        </div>
        <div class="info">🔒 Tout le fichier est chiffré avec ce mot de passe (Argon2id + XChaCha20-Poly1305). Il ne dépend ni de la base ni du mot de passe maître : il se restaure sur n'importe quelle installation.</div>
        <div class="bad-line" id="bk-out-msg"></div>
        <div class="row-end"><button id="bk-export">Exporter</button></div>
      </section>
      <section>
        <h3>⇩ Restaurer une sauvegarde</h3>
        <label>Fichier<input id="bk-in" placeholder="~/Téléchargements/rackline-sauvegarde-….rlbak"></label>
        <label>Mot de passe de la sauvegarde<input type="password" id="bk-pw"></label>
        <div id="bk-head"></div>
        <div class="muted">Mode</div>
        <div class="seg"><button id="bk-merge" class="on">Fusionner : ajouter ce qui manque</button><button id="bk-replace">Remplacer tout</button></div>
        <div class="info" id="bk-preview">Choisissez le fichier et son mot de passe pour voir son contenu.</div>
        <div class="row-end"><button id="bk-restore" disabled>Restaurer</button></div>
      </section>
    </div>`, null);
  $("modal-card").classList.add("xwide");
  $("modal-cancel").textContent = "Fermer";
  const q = (id) => $(id);
  let mode = "Merge";
  let ready = false;

  q("bk-export").onclick = async () => {
    const out = q("bk-out-msg");
    out.className = "bad-line";
    out.textContent = "";
    if (q("bk-pw1").value !== q("bk-pw2").value) { out.textContent = "Les deux mots de passe diffèrent."; return; }
    const checked = (n) => $("modal-body").querySelector(`input[name=${n}]`).checked;
    const contents = { hosts: checked("hosts"), credentials: checked("credentials"), ssh_keys: checked("ssh_keys"),
      known_hosts: checked("known_hosts"), wg_profiles: checked("wg_profiles") };
    q("bk-export").disabled = true;
    try {
      const summary = await call("backup_export", { path: q("bk-out").value, contents, password: q("bk-pw1").value });
      out.className = "ok-line";
      out.textContent = `✓ Sauvegarde enregistrée (${summary}).`;
      message(`Sauvegarde enregistrée : ${q("bk-out").value}`);
    } catch (e) {
      out.textContent = String(e);
    } finally {
      q("bk-export").disabled = false;
    }
  };

  const inspect = async () => {
    ready = false;
    q("bk-restore").disabled = true;
    if (!q("bk-in").value.trim() || !q("bk-pw").value) return;
    q("bk-head").innerHTML = `<span class="muted">Lecture…</span>`;
    try {
      const p = await call("backup_inspect", { path: q("bk-in").value, password: q("bk-pw").value, mode });
      q("bk-head").innerHTML = `<div class="ok-line">✓ Sauvegarde du ${esc(p.created)}, faite sur ${esc(p.origin)}</div><div class="info">${esc(p.contents)}</div>`;
      q("bk-preview").innerHTML = esc(p.preview).replace(/(\+ [^·]+)/g, '<span class="add">$1</span>');
      ready = true;
      q("bk-restore").disabled = false;
    } catch (e) {
      q("bk-head").innerHTML = `<div class="bad-line">${esc(e)}</div>`;
      q("bk-preview").textContent = "Choisissez le fichier et son mot de passe pour voir son contenu.";
    }
  };
  q("bk-in").onchange = inspect;
  q("bk-pw").onchange = inspect;
  q("bk-pw").onkeydown = (e) => { if (e.key === "Enter") { e.preventDefault(); inspect(); } };
  const setMode = (m) => {
    mode = m;
    q("bk-merge").classList.toggle("on", m === "Merge");
    q("bk-replace").classList.toggle("on", m === "Replace");
    inspect();
  };
  q("bk-merge").onclick = () => setMode("Merge");
  q("bk-replace").onclick = () => setMode("Replace");

  q("bk-restore").onclick = async () => {
    if (!ready) return;
    const run = async () => {
      const summary = await call("backup_restore", { path: q("bk-in").value, password: q("bk-pw").value, mode });
      await reload();
      message(`Restauration terminée : ${summary}.`);
    };
    if (mode === "Replace") {
      confirmBox("Remplacer tout ? Pour chaque sorte d'éléments présente dans la sauvegarde (hôtes et catégories, identifiants, clés…), l'existant est d'abord effacé.", run);
    } else {
      q("bk-restore").disabled = true;
      try {
        await run();
        $("modal").hidden = true;
        $("modal-cancel").textContent = "Annuler";
      } catch (e) {
        $("modal-error").textContent = String(e);
        q("bk-restore").disabled = false;
      }
    }
  };
}

function confirmBox(text, onYes) {
  modal("Confirmer", `<p>${esc(text)}</p>`, onYes, "Confirmer");
}

const IMPORT_PATHS = { "~/.ssh/config": "~/.ssh/config", mRemoteNG: "~/confCons.xml" };

/** Import d'hôtes depuis ~/.ssh/config ou un export mRemoteNG. */
function importForm() {
  const cats = categoryPaths().map((c) => ({ id: c.id, label: c.path }));
  const target = state.selected?.type === "cat" ? state.selected.id : "";
  modal("Importer des hôtes", `
    <form class="grid2">
      <label>Source<select name="source">${Object.keys(IMPORT_PATHS).map((k) => `<option>${k}</option>`).join("")}</select></label>
      <label>Catégorie cible<select name="cat">${options(cats, target)}</select></label>
      <label class="span2">Fichier<input name="path" value="~/.ssh/config"></label>
      <p class="span2 muted">Les mots de passe ne sont pas importés. Les dossiers mRemoteNG deviennent des sous-catégories, les hôtes déjà présents sont ignorés. Pour mRemoteNG : Fichier › Exporter, sans chiffrement complet.</p>
    </form>`, async (f) => {
    const r = await call("import_hosts", { source: f.get("source"), path: f.get("path"), categoryId: num(f.get("cat")) });
    await reload();
    let text = `${r.created.length} hôte(s) importé(s), ${r.skipped.length} ignoré(s), ${r.categories} catégorie(s) créée(s), ${r.keys} clé(s) SSH associée(s).`;
    if (r.without_credential.length) text += ` Identifiant à associer : ${r.without_credential.join(", ")}.`;
    message(text);
  }, "Importer");
  const sel = $("modal-body").querySelector("select[name=source]");
  const path = $("modal-body").querySelector("input[name=path]");
  sel.onchange = () => { if (Object.values(IMPORT_PATHS).includes(path.value)) path.value = IMPORT_PATHS[sel.value]; };
}

async function vaultModal() {
  const v = await call("vault");
  modal("Coffre", `
    <div class="section-title"><b>Identifiants</b><button class="ghost" id="v-add-cred">+ Identifiant</button></div>
    <div class="list">${v.credentials.map((c) => `<div class="row">🔑<span class="grow">${esc(c.name)} <span class="muted">— ${esc(c.username)} · ••••••</span></span><button class="ghost danger-text" data-cred="${c.id}">Supprimer</button></div>`).join("") || '<div class="muted">Aucun identifiant</div>'}</div>
    <div class="section-title"><b>Clés SSH</b><button class="ghost" id="v-add-key">+ Importer une clé</button></div>
    <div class="list">${v.keys.map((k) => `<div class="row">🗝<span class="grow">${esc(k.name)} <span class="muted">— ${esc(k.key_type)} · ${esc(k.public_key.slice(0, 38))}…</span></span><button class="ghost danger-text" data-key="${k.id}">Supprimer</button></div>`).join("") || '<div class="muted">Aucune clé</div>'}</div>
    <p class="muted">Les secrets sont chiffrés (XChaCha20-Poly1305) avant d'aller en base.</p>`, null);
  $("modal-cancel").textContent = "Fermer";
  $("v-add-cred").onclick = () => modal("Nouvel identifiant", `
    <form class="grid2">
      <label>Nom<input name="name" placeholder="admin-lan"></label>
      <label>Utilisateur<input name="username" placeholder="admin"></label>
      <label class="span2">Mot de passe<input name="password" type="password"></label>
    </form>`, async (f) => { await call("add_credential", { name: f.get("name"), username: f.get("username"), password: f.get("password") }); message("Identifiant enregistré (chiffré)."); vaultModal(); });
  $("v-add-key").onclick = () => modal("Importer une clé SSH", `
    <form class="grid2">
      <label class="span2">Nom<input name="name" placeholder="hugo-ed25519"></label>
      <label class="span2">Clé privée (chemin ou contenu OpenSSH)<textarea name="private" rows="4" placeholder="~/.ssh/id_ed25519"></textarea></label>
      <label class="span2">Clé publique (vide = fichier .pub)<input name="public"></label>
    </form>`, async (f) => { await call("import_key", { name: f.get("name"), privateKey: f.get("private"), publicKey: f.get("public") }); message("Clé importée (partie privée chiffrée)."); vaultModal(); });
  document.querySelectorAll("[data-cred]").forEach((b) => (b.onclick = async () => { await call("delete_credential", { id: Number(b.dataset.cred) }); vaultModal(); }));
  document.querySelectorAll("[data-key]").forEach((b) => (b.onclick = async () => { await call("delete_key", { id: Number(b.dataset.key) }); vaultModal(); }));
}

// Onglets des réglages : général (tunnel, verrouillage) et page de statut.
function settingsTabs(active) {
  return `<div class="tabs-line"><button class="tab-link ${active === "general" ? "on" : ""}" id="st-general">Général</button><button class="tab-link ${active === "statut" ? "on" : ""}" id="st-statut">Page de statut</button></div>`;
}

function bindSettingsTabs() {
  $("st-general").onclick = (e) => { e.preventDefault(); settingsModal(); };
  $("st-statut").onclick = (e) => { e.preventDefault(); statusModal(); };
}

const PROBE_KINDS = ["https", "http", "tcp", "ping"];

/** Réglages de la page de statut publique (rl status --serve). */
async function statusModal() {
  const v = await call("status_page");
  const s = v.settings;
  const intervals = [10, 30, 60, 120, 300, 600].map((x) => ({ id: x, label: `${x} s` }));
  const history = [30, 60, 90, 180, 365].map((x) => ({ id: x, label: `${x} jours` }));
  const incidents = [0, 5, 10, 20, 50].map((x) => ({ id: x, label: x ? `${x} derniers` : "aucun" }));
  const withValue = (list, val, fmt) => (list.some((o) => o.id === val) ? list : list.concat({ id: val, label: fmt(val) }));
  modal("Réglages", `
    ${settingsTabs("statut")}
    <form class="status-cols">
      <div>
        <label>Titre<input name="title" value="${esc(s.title)}"></label>
        <label>Sous-titre<input name="subtitle" value="${esc(s.subtitle)}"></label>
        <div class="grid2">
          <label>Relevé toutes les<select name="interval">${options(withValue(intervals, s.interval_s, (x) => `${x} s`), s.interval_s)}</select></label>
          <label>Historique<select name="history">${options(withValue(history, s.history_days, (x) => `${x} jours`), s.history_days)}</select></label>
          <label>Incidents affichés<select name="incidents">${options(withValue(incidents, s.incidents, (x) => `${x} derniers`), s.incidents)}</select></label>
          <label class="check"><input type="checkbox" name="latency" ${s.show_latency ? "checked" : ""}> Latence affichée</label>
        </div>
        <p class="note">Le service <b>rl status --serve</b> relit ces réglages dans la base sans redémarrer. Les adresses IP et noms internes ne sont jamais publiés : seuls le nom public et le groupe public le sont.</p>
      </div>
      <div>
        <div class="section-title"><b>Hôtes publics</b><span class="muted">${v.hosts.filter((h) => h.public).length} sur ${v.hosts.length}</span></div>
        <div class="list status-hosts">${v.hosts.map((h, i) => `
          <div class="row">
            <input type="checkbox" data-pub="${i}" ${h.public ? "checked" : ""} title="Publier">
            <span class="host-name">${esc(h.name)}</span>
            <input data-pname="${i}" value="${esc(h.public_name)}" placeholder="Nom public">
            <input data-pgroup="${i}" value="${esc(h.public_group)}" placeholder="Groupe public">
          </div>`).join("") || '<div class="muted">Aucun hôte</div>'}</div>
        <div class="section-title"><b>Sondes web</b><button class="ghost" id="p-add">+ Ajouter</button></div>
        <div class="list">${v.probes.map((p) => `
          <div class="row"><span class="dot ok"></span><span class="grow">${esc(p.name)} <span class="muted">— ${esc(p.target)}${p.expect_code ? ` · attend ${p.expect_code}` : ""}${p.keyword ? ` · « ${esc(p.keyword)} »` : ""}</span></span>
          <span class="muted">${esc(p.public_group || "Services")}</span>
          <button class="ghost" data-pedit="${p.id}">Modifier</button><button class="ghost danger-text" data-pdel="${p.id}">Supprimer</button></div>`).join("") || '<div class="muted">Aucune sonde</div>'}</div>
      </div>
    </form>`, async (f) => {
    const hosts = v.hosts.map((h, i) => ({
      id: h.id, name: h.name,
      public: document.querySelector(`[data-pub="${i}"]`).checked,
      public_name: document.querySelector(`[data-pname="${i}"]`).value.trim() || h.name,
      public_group: document.querySelector(`[data-pgroup="${i}"]`).value,
    }));
    await call("save_status_page", { settings: {
      title: f.get("title"), subtitle: f.get("subtitle"), interval_s: Number(f.get("interval")),
      history_days: Number(f.get("history")), incidents: Number(f.get("incidents")), show_latency: f.get("latency") === "on",
    }, hosts });
    await refreshStatus();
    message("Page de statut enregistrée.");
  });
  $("modal-card").classList.add("xwide");
  bindSettingsTabs();
  $("p-add").onclick = (e) => { e.preventDefault(); probeModal(null); };
  document.querySelectorAll("[data-pedit]").forEach((b) => (b.onclick = (e) => { e.preventDefault(); probeModal(v.probes.find((p) => p.id === Number(b.dataset.pedit))); }));
  document.querySelectorAll("[data-pdel]").forEach((b) => (b.onclick = (e) => {
    e.preventDefault();
    const p = v.probes.find((x) => x.id === Number(b.dataset.pdel));
    confirmBox(`Supprimer la sonde ${p.name} et son historique ?`, async () => { await call("delete_probe", { id: p.id }); statusModal(); });
  }));
}

/** Sonde web : https, http, tcp (hôte:port) ou ping. */
function probeModal(p) {
  modal(p ? `Sonde ${p.name}` : "Nouvelle sonde web", `
    <form class="grid2">
      <label>Nom public<input name="name" value="${esc(p?.name ?? "")}" placeholder="zerbaib.fr"></label>
      <label>Groupe public<input name="group" value="${esc(p?.public_group ?? "Sites web")}"></label>
      <label>Type<select name="kind">${PROBE_KINDS.map((k) => `<option ${k === (p?.kind ?? "https") ? "selected" : ""}>${k}</option>`).join("")}</select></label>
      <label>Délai max (s)<input name="timeout" type="number" value="${p?.timeout_s ?? 10}"></label>
      <label class="span2">Cible<input name="target" value="${esc(p?.target ?? "")}" placeholder="https://zerbaib.fr · mail.zerbaib.fr:587 · 1.1.1.1"></label>
      <label>Code HTTP attendu<input name="code" type="number" value="${p?.expect_code ?? ""}" placeholder="vide : 2xx ou 3xx"></label>
      <label>Mot-clé dans la réponse<input name="keyword" value="${esc(p?.keyword ?? "")}"></label>
    </form>`, async (f) => {
    await call("save_probe", { id: p?.id ?? null, probe: {
      name: f.get("name"), public_group: f.get("group"), kind: f.get("kind"), target: f.get("target"),
      expect_code: num(f.get("code")), keyword: f.get("keyword"), timeout_s: Number(f.get("timeout")),
    } });
    message("Sonde enregistrée.");
    setTimeout(statusModal, 0);
  });
}

async function settingsModal() {
  const s = await call("settings");
  const t = {
    address: s.tunnel_address, endpoint: s.endpoint, peer_public_key: s.peer_public_key,
    allowed_ips: s.allowed_ips, keepalive: s.keepalive, public_key: s.public_key,
  };
  modal("Réglages", `
    <form class="grid2">
      <label class="check span2"><input type="checkbox" name="tunnel_enabled" ${s.tunnel_enabled ? "checked" : ""}> Tunnel WireGuard intégré (sinon connexion directe)</label>
      ${tunnelFieldsHtml(t, s.has_private_key, s.has_preshared_key)}
      <label class="span2">Verrouillage après inactivité (minutes, 0 = jamais)<input name="lock" type="number" value="${s.lock_after_minutes}"></label>
    </form>`, async (f) => {
    const w = readTunnel(f, f.get("tunnel_enabled") === "on");
    await call("save_settings", { settings: {
      tunnel_enabled: w.enabled, tunnel_address: w.address,
      peer_public_key: w.peer_public_key, endpoint: w.endpoint, allowed_ips: w.allowed_ips,
      keepalive: w.keepalive, private_key: w.private_key, has_private_key: s.has_private_key,
      preshared_key: w.preshared_key, has_preshared_key: s.has_preshared_key,
      public_key: "", lock_after_minutes: Number(f.get("lock")),
    } });
    await refreshStatus();
    message("Réglages enregistrés (le tunnel s'applique au prochain déverrouillage).");
  });
  bindKeyGen($("modal-body"));
}

// ---------- événements ----------

$("modal-cancel").onclick = () => { $("modal").hidden = true; $("modal-cancel").textContent = "Annuler"; };

$("unlock-form").onsubmit = async (e) => {
  e.preventDefault();
  $("unlock-error").textContent = "";
  try {
    await invoke("unlock", { password: $("unlock-password").value });
    $("unlock-password").value = "";
    $("lock-screen").hidden = true;
    await reload();
  } catch (err) {
    $("unlock-error").textContent = String(err);
  }
};

// ---------- tunnel WireGuard sans la base ----------

// Champs du tunnel : premier lancement, écran de verrouillage, réglages.
function tunnelFieldsHtml(t, hasKey, hasPsk) {
  return `
    <div class="span2 wg-import-row"><button type="button" class="ghost wg-import">⇩ Importer un fichier .conf</button>
      <span class="muted">remplit les champs depuis le fichier WireGuard du pair</span>
      <input type="file" class="wg-import-file" accept=".conf,text/plain" hidden></div>
    <label>Adresse dans le tunnel<input name="wg_address" value="${esc(t.address)}" placeholder="10.66.0.3"></label>
    <label>Keepalive (s)<input name="wg_keepalive" type="number" value="${t.keepalive ?? 25}"></label>
    <label class="span2">Endpoint du pair (hôte:port)<input name="wg_endpoint" value="${esc(t.endpoint)}" placeholder="vpn.exemple.fr:51820"></label>
    <label class="span2">Clé publique du pair<input name="wg_peer" value="${esc(t.peer_public_key)}"></label>
    <label class="span2">AllowedIPs (seulement la base conseillé)<input name="wg_allowed" value="${esc(t.allowed_ips)}" placeholder="10.66.0.1/32"></label>
    <label class="span2">Clé privée de ce poste${hasKey ? " (vide = inchangée)" : ""}
      <span class="key-row"><input name="wg_private" type="password" placeholder="${hasKey ? "•••• enregistrée" : "coller la clé, ou générer"}"><button type="button" class="ghost wg-gen">Générer</button></span></label>
    <label class="span2">Clé pré-partagée (PresharedKey, optionnelle)${hasPsk ? " (vide = inchangée, « aucune » = retirer)" : ""}
      <input name="wg_psk" type="password" placeholder="${hasPsk ? "•••• enregistrée" : "seulement si le pair en donne une"}"></label>
    <div class="span2 wg-pub-box" ${t.public_key ? "" : "hidden"}><span class="muted">Clé publique à déclarer chez le pair :</span><div class="wg-pub">${esc(t.public_key || "")}</div></div>
    <div class="span2 wg-import-note muted" hidden></div>`;
}

function bindKeyGen(root) {
  root.querySelector(".wg-gen").onclick = async () => {
    const [priv, pub] = await invoke("wg_generate");
    root.querySelector("[name=wg_private]").value = priv;
    const box = root.querySelector(".wg-pub-box");
    box.hidden = false;
    box.querySelector(".wg-pub").textContent = pub;
  };
  // Import d'un .conf WireGuard : le fichier est lu ici, analysé côté Rust.
  const file = root.querySelector(".wg-import-file");
  root.querySelector(".wg-import").onclick = () => file.click();
  file.onchange = async () => {
    const note = root.querySelector(".wg-import-note");
    note.hidden = false;
    note.className = "span2 wg-import-note muted";
    try {
      const t = await invoke("wg_parse_conf", { text: await file.files[0].text() });
      const set = (n, v) => (root.querySelector(`[name=${n}]`).value = v);
      set("wg_address", t.address);
      set("wg_keepalive", t.keepalive);
      set("wg_endpoint", t.endpoint);
      set("wg_peer", t.peer_public_key);
      set("wg_allowed", t.allowed_ips);
      if (t.private_key) set("wg_private", t.private_key);
      if (t.preshared_key) set("wg_psk", t.preshared_key);
      const on = root.closest("form")?.querySelector("[name=wg], [name=wg_enabled], [name=tunnel_enabled]");
      if (on) on.checked = true;
      note.textContent = `Réglages lus dans ${file.files[0].name}${t.preshared_key ? ", clé pré-partagée comprise" : ""} : vérifiez puis enregistrez.`;
      note.classList.add("ok");
    } catch (err) {
      note.textContent = String(err);
      note.classList.add("bad");
    }
    file.value = "";
  };
}

function readTunnel(f, enabled) {
  return {
    enabled,
    address: f.get("wg_address") || "",
    peer_public_key: f.get("wg_peer") || "",
    endpoint: f.get("wg_endpoint") || "",
    allowed_ips: f.get("wg_allowed") || "",
    keepalive: Number(f.get("wg_keepalive") || 0),
    private_key: f.get("wg_private") || "",
    preshared_key: f.get("wg_psk") || "",
  };
}

$("setup-wg-fields").innerHTML = tunnelFieldsHtml({ address: "", endpoint: "", peer_public_key: "", allowed_ips: "", keepalive: 25 }, false, false);
bindKeyGen($("setup-wg-fields"));
$("setup-wg").onchange = (e) => ($("setup-wg-fields").hidden = !e.target.checked);

function setupFormValue() {
  const f = new FormData($("setup-form"));
  return {
    host: f.get("host"), port: Number(f.get("port")), user: f.get("user"), name: f.get("name"),
    db_password: f.get("db_password"), master: f.get("master"),
    tunnel: $("setup-wg").checked ? readTunnel(f, true) : null,
  };
}

$("setup-test").onclick = async () => {
  const r = $("setup-test-result");
  r.className = "muted";
  r.textContent = "Essai en cours…";
  try {
    r.textContent = await invoke("setup_test", { form: setupFormValue() });
    r.className = "ok";
  } catch (err) {
    r.textContent = String(err);
    r.className = "bad";
  }
};

$("btn-lock-tunnel").onclick = async () => {
  const password = $("unlock-password").value;
  $("unlock-error").textContent = "";
  if (!password) {
    $("unlock-error").textContent = "Tapez d'abord le mot de passe maître.";
    return;
  }
  let t;
  try {
    t = await invoke("local_tunnel", { password });
  } catch (err) {
    $("unlock-error").textContent = String(err).includes("incorrect") ? "Mot de passe incorrect" : String(err);
    return;
  }
  modal("Réglages du tunnel", `<form>
      <p class="muted small-hint">Coffre local ouvert avec le mot de passe maître. La base n'est pas nécessaire.</p>
      <label class="check"><input type="checkbox" name="wg_enabled" ${t.tunnel.enabled ? "checked" : ""}> Tunnel WireGuard activé</label>
      <div class="grid2">${tunnelFieldsHtml({ ...t.tunnel, public_key: t.public_key }, t.has_private_key, t.has_preshared_key)}</div>
    </form>`, async (f) => {
    await invoke("save_local_tunnel", { password, tunnel: readTunnel(f, f.get("wg_enabled") === "on") });
    $("unlock-password").value = "";
    $("lock-screen").hidden = true;
    await reload();
    refreshPoste();
  }, "Enregistrer et déverrouiller");
  bindKeyGen($("modal-body"));
};

$("setup-form").onsubmit = async (e) => {
  e.preventDefault();
  const f = new FormData(e.target);
  $("setup-error").textContent = "";
  if (!f.get("master") || f.get("master") !== f.get("confirm")) {
    $("setup-error").textContent = "Les mots de passe maîtres sont vides ou différents.";
    return;
  }
  try {
    await invoke("setup", { form: setupFormValue() });
    $("setup-screen").hidden = true;
    await reload();
  } catch (err) {
    $("setup-error").textContent = String(err);
  }
};

async function lockNow() {
  await invoke("lock");
  showLock();
}

$("btn-lock").onclick = lockNow;
$("btn-add-host").onclick = () => hostForm(null);
$("btn-add-cat").onclick = () => categoryForm(null);
$("btn-import").onclick = () => importForm();
$("btn-vault").onclick = vaultModal;
$("btn-settings").onclick = settingsModal;
$("btn-backup").onclick = backupModal;
$("btn-new-tab").onclick = () => { const h = findHost(state.selected?.id); if (h) openTab(h); else message("Choisissez d'abord un hôte."); };
$("btn-split").onclick = () => { state.split = !state.split; if (state.active) activate(state.active); else renderTabs(); };
$("btn-batch").onclick = () => batchForm();
$("btn-unmark").onclick = () => { state.marked.clear(); renderBulk(); renderTree(); };
$("btn-sftp").onclick = () => { const h = findHost(state.selected?.id); if (h) openFiles(h); else message("Choisissez d'abord un hôte."); };
$("d-connect").onclick = () => { const h = findHost(state.selected?.id); if (h) openTab(h); };
$("d-refresh").onclick = () => { if (state.selected?.type === "host") loadMetrics(state.selected.id, true); };
$("d-forget").onclick = () => {
  const h = findHost(state.selected?.id);
  if (h) confirmBox(`Oublier l'empreinte de ${h.name} ? La prochaine connexion enregistrera la nouvelle clé.`, async () => {
    await call("forget_host_keys", { hostId: h.id });
    await selectHost(h.id, false);
    message("Empreinte oubliée.");
  });
};
$("d-edit").onclick = () => { const h = findHost(state.selected?.id); if (h) hostForm(h); };
$("d-delete").onclick = () => {
  const h = findHost(state.selected?.id);
  if (h) confirmBox(`Supprimer l'hôte ${h.name} (${h.address}) ?`, async () => {
    await call("delete_host", { id: h.id });
    state.selected = null;
    showPanel("empty");
    await reload();
  });
};
$("search").oninput = (e) => { state.filter = e.target.value; renderTree(); };
$("tree").ondblclick = (e) => {
  const n = e.target.closest(".node.cat");
  if (n && e.ctrlKey) {
    const c = categoryPaths().find((x) => x.id === Number(n.dataset.cat));
    if (c) categoryForm({ id: c.id, name: c.path.split("/").pop(), parent_id: null });
  }
};
$("tree").oncontextmenu = (e) => {
  const n = e.target.closest(".node.cat");
  if (!n) return;
  e.preventDefault();
  const id = Number(n.dataset.cat);
  const walk = (nodes) => { for (const x of nodes) { if (x.category.id === id) return x.category; const r = walk(x.children); if (r) return r; } };
  const c = walk(state.tree.roots);
  if (c) categoryForm(c);
};

document.addEventListener("keydown", (e) => {
  // Dans un terminal, Ctrl+K et Ctrl+L vont au shell : Ctrl+Maj+K / Ctrl+Maj+L.
  const inTerm = e.target?.closest?.(".term") && !e.shiftKey;
  if (inTerm && e.ctrlKey && !e.altKey) return;
  if (e.ctrlKey && e.key.toLowerCase() === "k") { e.preventDefault(); $("search").focus(); $("search").select(); }
  else if (e.ctrlKey && e.key.toLowerCase() === "l") { e.preventDefault(); lockNow(); }
  else if (e.altKey && /^[1-9]$/.test(e.key)) { const t = state.tabs[Number(e.key) - 1]; if (t) activate(t.id); }
  else if (e.key === "Escape" && !$("modal").hidden) { $("modal-cancel").click(); }
  else if (document.activeElement === $("tree") || document.activeElement === document.body) {
    const nodes = [...document.querySelectorAll("#tree .node")];
    const i = nodes.findIndex((n) => n.classList.contains("selected"));
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      const n = nodes[Math.min(nodes.length - 1, Math.max(0, i + (e.key === "ArrowDown" ? 1 : -1)))];
      n?.click();
    } else if (e.key === "Enter") {
      const h = findHost(state.selected?.id);
      if (h && state.selected.type === "host") openTab(h);
    }
  }
});
window.addEventListener("resize", () => state.tabs.forEach((t) => !t.el.hidden && t.fit?.fit()));

// ---------- mode hors ligne ----------

const hhmm = (t) => new Date(t * 1000).toLocaleTimeString("fr-FR", { hour: "2-digit", minute: "2-digit" });
function dur(s) {
  s = Math.max(0, Math.round(s));
  if (s < 60) return `${s} s`;
  if (s < 3600) return `${Math.floor(s / 60)} min`;
  return `${Math.floor(s / 3600)} h ${String(Math.floor((s % 3600) / 60)).padStart(2, "0")}`;
}
const LINK_ICON = { down: "⚠", expired: "✖", back: "✓" };
const LINK_TITLE = { down: "Base MariaDB injoignable", expired: "Cache expiré", back: "Base MariaDB de retour" };
const LINK_CLASS = { down: "warn", expired: "bad", back: "ok" };

function toast(a) {
  const d = document.createElement("div");
  d.className = `toast ${LINK_CLASS[a.kind]}`;
  d.innerHTML = `<b>${LINK_ICON[a.kind]} ${LINK_TITLE[a.kind]}</b><div>${hhmm(a.at)} · ${esc(a.message)}</div>`;
  $("toasts").appendChild(d);
  setTimeout(() => d.remove(), 10000);
}

function showJournal() {
  const j = [...(state.link?.journal || [])].reverse();
  modal("Journal de la base", j.length
    ? j.map((e) => `<div class="ev ${LINK_CLASS[e.kind]}"><span>${hhmm(e.at)}</span>${LINK_ICON[e.kind]} ${esc(e.message)}</div>`).join("")
      + `<p class="muted">Les sessions déjà ouvertes restent utilisables.</p>`
    : `<p class="muted">Aucune panne de la base depuis le déverrouillage.</p>`);
}

// Suivi de la base : pastille, bandeau, alertes. Le serveur reteste la
// base toutes les 30 s (cache valide) puis toutes les 5 min.
async function refreshLink(force = false) {
  if (refreshLink.busy) return;
  refreshLink.busy = true;
  let v;
  try {
    v = await invoke(force ? "link_retry" : "link");
  } catch {
    return;
  } finally {
    refreshLink.busy = false;
  }
  state.link = v;
  const st = v.link.state;
  const offline = st !== "online";
  document.body.classList.toggle("offline", offline);
  const pill = $("db-pill");
  pill.className = "pill" + (st === "cached" ? " warn" : st === "expired" ? " bad" : "");
  pill.querySelector(".dot").className = "dot " + (st === "cached" ? "warn" : st === "expired" ? "bad" : "ok");
  $("db-text").textContent = st === "cached"
    ? `MariaDB injoignable · cache encore ${dur(v.link.until - v.now)}`
    : st === "expired" ? "MariaDB hors ligne · cache expiré" : `MariaDB ${state.status?.database ?? ""}`;
  const b = $("banner");
  b.hidden = !offline;
  if (offline) {
    const next = v.next_probe ? `dans ${dur(v.next_probe - v.now)}` : "en cours";
    b.className = "banner " + (st === "cached" ? "warn" : "bad");
    b.innerHTML = (st === "cached"
      ? `⚠ <b>Base MariaDB injoignable depuis ${hhmm(v.link.since)}.</b> Rackline travaille sur son cache (copie chiffrée de ${hhmm(v.cache_taken)}) : connexions, SFTP et métriques marchent, les modifications sont bloquées.<span class="spacer"></span>Nouvel essai ${next}`
      : `✖ <b>Base MariaDB hors ligne depuis ${hhmm(v.link.since)} (${dur(v.now - v.link.since)}), cache expiré à ${hhmm(v.cache_taken + 1800)}.</b> Les sessions déjà ouvertes restent actives.<span class="spacer"></span>Prochain essai ${next} (toutes les 5 min)`)
      + ` <button class="ghost sm" id="btn-journal">Journal</button> <button class="ghost sm" id="btn-retry">↻ Réessayer</button>`;
    $("btn-retry").onclick = () => { message("Nouvel essai de connexion à la base…"); refreshLink(true); };
    $("btn-journal").onclick = showJournal;
  }
  for (const a of v.alerts) {
    toast(a);
    message(a.message, a.kind !== "back");
    if (a.kind !== "down" || st === "expired") await reload().catch(() => {});
  }
}

setInterval(() => {
  if ($("lock-screen").hidden && $("setup-screen").hidden) refreshLink();
}, 2000);

// Verrouillage automatique : le serveur verrouille après le délai, on vérifie
// régulièrement pour afficher l'écran de verrouillage.
setInterval(async () => {
  if (!$("lock-screen").hidden || !$("setup-screen").hidden) return;
  await refreshStatus();
}, 15000);

// Métriques de ce poste : toutes les 2 s, tant que le coffre est ouvert.
setInterval(() => {
  if ($("lock-screen").hidden && $("setup-screen").hidden) refreshPoste();
}, 2000);
$("poste-card").onclick = selectPoste;

// Métriques de l'hôte sélectionné : relevées de nouveau quand elles ont
// plus d'une minute.
setInterval(() => {
  if ($("lock-screen").hidden && state.selected?.type === "host") loadMetrics(state.selected.id);
}, 15000);

// Sortie des sessions SSH, poussée par le cœur Rust.
window.__TAURI__.event.listen("ssh-data", (e) => {
  state.sessionTabs.get(e.payload.id)?.term.write(new Uint8Array(e.payload.data));
});
window.__TAURI__.event.listen("ssh-closed", (e) => {
  const tab = state.sessionTabs.get(e.payload.id);
  if (!tab) return;
  state.sessionTabs.delete(e.payload.id);
  invoke("ssh_close", { id: e.payload.id });
  tab.session = null;
  tab.state = "closed";
  tab.term.writeln(`\r\n\x1b[90m[${e.payload.reason} — Entrée pour se reconnecter]\x1b[0m`);
  const again = tab.term.onKey(({ domEvent }) => {
    if (domEvent.key === "Enter") { again.dispose(); connect(tab); }
  });
  renderTabs();
});

(async () => {
  const s = await refreshStatus();
  if (s.configured && s.unlocked) { await reload(); refreshPoste(); }
})();
