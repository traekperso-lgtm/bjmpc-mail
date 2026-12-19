/* BJMPC Mail — interface. Aucune dépendance : JavaScript natif + API Tauri. */
"use strict";

const T = window.__TAURI__;
const invoke = T.core.invoke;
const listen = T.event.listen;
const dlg = T.dialog;

// ---------------------------------------------------------------- utilitaires
const $ = (s, root = document) => root.querySelector(s);
const $$ = (s, root = document) => [...root.querySelectorAll(s)];
const esc = (s) => String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
const icon = (name, cls = "") => `<svg class="i ${cls}"><use href="#i-${name}"/></svg>`;
const AVATARS = ["#8764B8", "#0F6CBD", "#107C41", "#CA5010", "#C4314B", "#8A6A00", "#00727C", "#5B5FC7"];

function avatarColor(s) {
  let h = 0;
  for (const c of String(s)) h = (h * 31 + c.charCodeAt(0)) | 0;
  return AVATARS[Math.abs(h) % AVATARS.length];
}
function initials(name, addr) {
  const src = (name || addr || "?").replace(/["']/g, "").trim();
  const parts = src.split(/[\s.@_-]+/).filter(Boolean);
  return ((parts[0]?.[0] || "?") + (parts[1]?.[0] || "")).toUpperCase();
}
function fmtTime(ts) {
  if (!ts) return "";
  const d = new Date(ts * 1000), now = new Date();
  if (d.toDateString() === now.toDateString()) return d.toLocaleTimeString("fr-FR", { hour: "2-digit", minute: "2-digit" });
  const y = new Date(now); y.setDate(now.getDate() - 1);
  if (d.toDateString() === y.toDateString()) return "Hier";
  if (now - d < 6 * 86400e3) return d.toLocaleDateString("fr-FR", { weekday: "short" }).replace(".", "").replace(/^./, (c) => c.toUpperCase()) + ".";
  if (d.getFullYear() === now.getFullYear()) return d.toLocaleDateString("fr-FR", { day: "numeric", month: "short" });
  return d.toLocaleDateString("fr-FR", { day: "2-digit", month: "2-digit", year: "numeric" });
}
const fmtFull = (ts) => (ts ? new Date(ts * 1000).toLocaleString("fr-FR", { weekday: "short", day: "numeric", month: "short", year: "numeric", hour: "2-digit", minute: "2-digit" }) : "");
const fmtHM = (d = new Date()) => d.toLocaleTimeString("fr-FR", { hour: "2-digit", minute: "2-digit" });
function fmtSize(n) {
  if (n < 1024) return `${n} o`;
  if (n < 1024 * 1024) return `${Math.round(n / 1024)} Ko`;
  return `${(n / 1024 / 1024).toFixed(1).replace(".", ",")} Mo`;
}
function debounce(fn, ms) {
  let t;
  return (...a) => { clearTimeout(t); t = setTimeout(() => fn(...a), ms); };
}
let toastTimer;
function toast(msg, ms = 3500) {
  let el = $(".toast");
  if (!el) { el = document.createElement("div"); el.className = "toast"; el.setAttribute("role", "status"); document.body.append(el); }
  el.textContent = msg;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => el.remove(), ms);
}
async function api(cmd, args = {}, { quiet = false } = {}) {
  try {
    return await invoke(cmd, args);
  } catch (e) {
    if (!quiet) toast(String(e), 7000);
    throw e;
  }
}

// ---------------------------------------------------------------- état
const S = {
  settings: null,
  accounts: [],
  folders: {},          // accountId -> FolderInfo[]
  view: "mail",
  sel: { kind: "unified" },
  filter: "all",
  search: "",
  messages: [],
  limit: 200,
  current: null,        // MessageDetail
  remoteFor: null,      // id du message dont on affiche les images distantes
  sync: { running: false, text: "", errors: {} },
  lastSync: null,
};
const accById = (id) => S.accounts.find((a) => a.id === id);

// ---------------------------------------------------------------- thème
function applyTheme() {
  const t = S.settings.theme;
  const dark = t === "dark" || (t === "system" && matchMedia("(prefers-color-scheme: dark)").matches);
  document.documentElement.dataset.theme = dark ? "dark" : "light";
  document.documentElement.style.setProperty("--accent", S.settings.accent || "#0F6CBD");
  if (!dark) document.documentElement.style.setProperty("--accent-text", S.settings.accent || "#0F6CBD");
  else document.documentElement.style.removeProperty("--accent-text");
  $("#btn-theme").innerHTML = icon(dark ? "sun" : "moon");
  $("#btn-theme").setAttribute("aria-label", dark ? "Passer au thème clair" : "Passer au thème sombre");
}
matchMedia("(prefers-color-scheme: dark)").addEventListener("change", () => S.settings && applyTheme());
async function saveSettings(patch) {
  const next = { ...S.settings, ...patch };
  await api("update_settings", { settings: next });
  S.settings = next;
  applyTheme();
  renderStatus();
}

// ---------------------------------------------------------------- chargement
async function loadState() {
  const st = await api("get_state");
  S.settings = st.settings;
  S.accounts = st.accounts;
  S.version = st.version;
  applyTheme();
  renderStatus();
}
async function loadFolders() {
  const entries = await Promise.all(S.accounts.map(async (a) => [a.id, await api("folders", { accountId: a.id }, { quiet: true }).catch(() => [])]));
  S.folders = Object.fromEntries(entries);
  renderFolders();
}

function currentQuery() {
  const q = { limit: S.limit, unread_only: S.filter === "unread", attachments_only: S.filter === "att" };
  if (S.search.trim()) return { ...q, search: S.search.trim(), whole_archive: true };
  switch (S.sel.kind) {
    case "unified": return { ...q, unified_inbox: true };
    case "unread": return { ...q, unified_inbox: true, unread_only: true };
    case "archive": return { ...q, whole_archive: true };
    case "trash": return { ...q, local_trash: true };
    case "folder": return { ...q, folder_id: S.sel.id };
    default: return q;
  }
}
function listTitle() {
  if (S.search.trim()) return "Résultats";
  switch (S.sel.kind) {
    case "unified": return "Boîte unifiée";
    case "unread": return "Non lus";
    case "archive": return "Archive locale";
    case "trash": return "Corbeille locale";
    case "drafts": return "Brouillons locaux";
    case "folder": {
      const f = (S.folders[S.sel.accountId] || []).find((x) => x.id === S.sel.id);
      return f ? f.name : "Dossier";
    }
  }
  return "";
}
let listRequest = 0, readerRequest = 0;
async function loadMessages({ keepSelection = true } = {}) {
  const request = ++listRequest;
  $("#list-title").textContent = listTitle();
  if (!keepSelection) {
    ++readerRequest;
    S.current = null;
    S.messages = [];
    $("#msgs").innerHTML = "";
    $("#list-count").textContent = "";
    renderReader();
  }
  if (S.sel.kind === "drafts" && !S.search.trim()) {
    S.messages = [];
    return renderDrafts(request);
  }
  const messages = await api("list_messages", { query: currentQuery() }, { quiet: true }).catch(() => []);
  if (request !== listRequest) return;
  S.messages = messages;
  renderList();
}

// ---------------------------------------------------------------- volet dossiers
function folderBtn(f, kind, label, count, extra = "") {
  const on = S.sel.kind === kind && (kind !== "folder" || S.sel.id === f?.id);
  return `<button class="folder ${on ? "on" : ""} ${count ? "unread" : ""} ${extra}" data-kind="${kind}" ${f ? `data-id="${f.id}" data-acc="${esc(f.account_id)}"` : ""}>
    <span class="n">${esc(label)}</span><span class="c">${count || ""}</span></button>`;
}
function renderFolders() {
  const el = $("#folders");
  const unread = Object.values(S.folders).flat().filter((f) => f.role === "inbox").reduce((n, f) => n + f.unread, 0);
  let h = `<button class="primary block" id="btn-new">${icon("pen", "s")}Nouveau message</button>`;
  h += folderBtn(null, "unified", "Boîte de réception unifiée", unread);
  h += folderBtn(null, "unread", "Non lus", unread);
  h += folderBtn(null, "drafts", "Brouillons locaux", 0);
  h += folderBtn(null, "archive", "Archive locale (hors ligne)", 0);
  h += folderBtn(null, "trash", "Corbeille locale", 0);
  if (!S.accounts.length) {
    h += `<p class="empty-acc">Aucun compte pour l’instant.<br><button class="secondary" id="btn-first-acc" style="margin-top:10px">Ajouter un compte</button></p>`;
  }
  for (const a of S.accounts) {
    const err = S.sync.errors[a.id];
    h += `<div class="acc-head" title="${esc(err || a.email)}">
      <span class="dot" style="background:${esc(a.color)}"></span>
      <span class="n">${esc(a.email)}</span>
      <span class="proto" ${err ? 'style="color:var(--danger)"' : ""}>${err ? "ERREUR" : esc(a.protocol)}</span>
      <button class="icon-btn" data-sync-acc="${esc(a.id)}" title="Synchroniser ce compte" aria-label="Synchroniser ${esc(a.email)}">${icon("sync", "s")}</button>
    </div>`;
    const fs = S.folders[a.id] || [];
    if (!fs.length) h += `<p class="empty-acc" style="margin:4px 10px 0 26px">${err ? "Synchronisation en échec." : "Première synchronisation à venir…"}</p>`;
    for (const f of fs) h += folderBtn(f, "folder", f.name, f.role === "trash" || f.role === "junk" || f.role === "sent" || f.role === "drafts" ? 0 : f.unread, "sub");
  }
  el.innerHTML = h;
}
$("#folders").addEventListener("click", (e) => {
  const b = e.target.closest("button");
  if (!b) return;
  if (b.id === "btn-new") return openCompose({});
  if (b.id === "btn-first-acc") return openAddAccount();
  if (b.dataset.syncAcc) return startSync(b.dataset.syncAcc);
  if (b.dataset.kind) {
    S.sel = b.dataset.kind === "folder" ? { kind: "folder", id: Number(b.dataset.id), accountId: b.dataset.acc } : { kind: b.dataset.kind };
    S.search = ""; $("#search").value = "";
    S.limit = 200;
    renderFolders();
    loadMessages({ keepSelection: false });
  }
});

// ---------------------------------------------------------------- liste
function renderList() {
  const el = $("#msgs");
  const n = S.messages.length;
  $("#list-count").textContent = n >= S.limit ? `${n}+ messages` : `${n} message${n > 1 ? "s" : ""}`;
  if (!n) {
    el.innerHTML = `<p class="list-empty">${S.search ? "Aucun message ne correspond à cette recherche." : S.accounts.length ? "Aucun message ici." : "Ajoutez un compte pour commencer : vos messages seront copiés dans l’archive locale."}</p>`;
    return;
  }
  let h = "";
  for (const m of S.messages) {
    const a = accById(m.account_id);
    const name = m.from_name || m.from_addr || "(inconnu)";
    h += `<button class="msg ${m.seen ? "" : "unread"} ${S.current?.id === m.id ? "on" : ""}" data-id="${m.id}">
      <span class="avatar" style="background:${avatarColor(m.from_addr || name)}">${esc(initials(m.from_name, m.from_addr))}</span>
      <span class="col">
        <span class="line"><span class="ell from">${esc(name)}</span><span class="time">${fmtTime(m.date)}</span></span>
        <span class="line"><span class="ell subj">${esc(m.subject)}</span>${m.has_attachments ? `<span title="Pièce jointe">${icon("clip", "s")}</span>` : ""}${m.on_server ? "" : `<span class="gone" title="Supprimé du serveur — conservé dans l’archive locale">${icon("disk", "s")}</span>`}</span>
        <span class="line"><span class="ell prev">${esc(m.snippet)}</span><span class="adot" style="background:${esc(a?.color || "#888")}" title="${esc(a?.email || "")}"></span></span>
      </span></button>`;
  }
  if (n >= S.limit) h += `<button class="secondary more" id="btn-more">Afficher plus</button>`;
  el.innerHTML = h;
}
$("#msgs").addEventListener("click", (e) => {
  const b = e.target.closest("button");
  if (!b) return;
  if (b.id === "btn-more") { S.limit += 200; return loadMessages(); }
  if (b.dataset.draft) return openDraft(Number(b.dataset.draft));
  if (b.dataset.id) openMessage(Number(b.dataset.id));
});
$$(".pill").forEach((p) => p.addEventListener("click", () => {
  S.filter = p.dataset.filter;
  $$(".pill").forEach((x) => { x.classList.toggle("on", x === p); x.setAttribute("aria-selected", x === p); });
  loadMessages();
}));
$("#search").addEventListener("input", debounce((e) => { S.search = e.target.value; S.limit = 200; loadMessages(); }, 250));

async function renderDrafts(request) {
  const drafts = await api("drafts", {}, { quiet: true }).catch(() => []);
  if (request !== listRequest) return;
  $("#list-count").textContent = `${drafts.length} brouillon${drafts.length > 1 ? "s" : ""}`;
  $("#msgs").innerHTML = drafts.length
    ? drafts.map((d) => `<button class="msg" data-draft="${d.id}">
        <span class="avatar" style="background:var(--chip);color:var(--text2)">${icon("pen", "s")}</span>
        <span class="col"><span class="line"><span class="ell from">${esc(d.data.to || "(sans destinataire)")}</span><span class="time">${fmtTime(d.updated)}</span></span>
        <span class="line"><span class="ell subj">${esc(d.data.subject || "(sans objet)")}</span></span>
        <span class="line"><span class="ell prev">${esc((d.data.body || "").slice(0, 160))}</span></span></span></button>`).join("")
    : `<p class="list-empty">Aucun brouillon. Les messages en cours de rédaction sont enregistrés ici automatiquement.</p>`;
}

// ---------------------------------------------------------------- lecture
async function openMessage(id) {
  const request = ++readerRequest;
  const d = await api("get_message", { id });
  if (request !== readerRequest) return;
  S.current = d;
  $$(".msg").forEach((x) => x.classList.toggle("on", Number(x.dataset.id) === id));
  renderReader();
  if (!d.seen) {
    d.seen = true;
    const m = S.messages.find((x) => x.id === id);
    if (m) m.seen = true;
    renderList();
    api("set_seen", { id, seen: true }, { quiet: true }).catch((e) => toast(`Lu en local ; serveur : ${e}`, 6000)).finally(loadFolders);
  }
}

function emailDoc(html, remote, dark) {
  const csp = `default-src 'none'; img-src data: ${remote ? "https: http:" : ""}; style-src 'unsafe-inline'; font-src data:;`;
  return `<!doctype html><html><head><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="${csp}">
  <style>html,body{margin:0;padding:${dark ? "16px 20px" : "0"};background:#fff;color:#1b1b1b;font-family:"Segoe UI",system-ui,sans-serif;font-size:14px;line-height:1.5;word-wrap:break-word}img{max-width:100%;height:auto}a{color:#0F6CBD}</style>
  </head><body>${html}</body></html>`;
}

function renderReader() {
  const el = $("#reader");
  const d = S.current;
  if (!d) {
    el.innerHTML = `<div class="placeholder">${icon("mail")}<div>Sélectionnez un message pour le lire.</div></div>`;
    return;
  }
  const a = accById(d.account_id);
  const inTrash = S.sel.kind === "trash";
  const remote = S.remoteFor === d.id || S.settings.remote_images;
  const hasRemote = d.html && /<img[^>]+src\s*=\s*["']?\s*https?:/i.test(d.html);
  el.innerHTML = `
    <div class="toolbar" role="toolbar" aria-label="Actions">
      <button class="ghost" data-act="reply">${icon("reply", "s")}Répondre</button>
      <button class="ghost" data-act="replyall">${icon("replyall", "s")}Répondre à tous</button>
      <button class="ghost" data-act="forward">${icon("fwd", "s")}Transférer</button>
      <span class="sep"></span>
      <button class="ghost" data-act="unread">${icon("unread", "s")}Non lu</button>
      ${inTrash ? `<button class="ghost" data-act="restore">${icon("restore", "s")}Restaurer</button>` : `<button class="ghost danger" data-act="delete">${icon("trash", "s")}Supprimer</button>`}
      <span style="flex:1"></span>
      <button class="icon-btn" data-act="reveal" title="Afficher le fichier .eml dans l’archive" aria-label="Afficher le fichier .eml dans l’archive">${icon("file", "s")}</button>
    </div>
    <div class="read-scroll">
      <h2>${esc(d.subject)}</h2>
      <div class="who">
        <span class="avatar big" style="background:${avatarColor(d.from_addr || d.from_name)}">${esc(initials(d.from_name, d.from_addr))}</span>
        <div class="meta">
          <span><b>${esc(d.from_name || d.from_addr)}</b> <span class="addr">&lt;${esc(d.from_addr)}&gt;</span></span>
          <span class="small">À : ${esc(d.to_text || a?.email || "")}${d.cc_text ? ` · Cc : ${esc(d.cc_text)}` : ""}</span>
          <span class="small">${esc(fmtFull(d.date))} · ${esc(d.folder_name)} · ${esc(a?.email || "")}</span>
        </div>
        ${d.on_server
          ? `<span class="badge ok" title="${esc(d.path)}">${icon("disk", "s")}Copie locale · ${esc(a?.protocol || "")}</span>`
          : `<span class="badge warn" title="${esc(d.path)}">${icon("disk", "s")}Supprimé du serveur · conservé en local</span>`}
      </div>
      ${hasRemote && !remote ? `<div class="notice">${icon("image", "s")}<span style="flex:1">Les images distantes sont bloquées pour protéger votre vie privée.</span><button class="ghost" data-act="images">Afficher les images</button></div>` : ""}
      ${d.html ? `<iframe class="html" sandbox="allow-same-origin" title="Contenu du message"></iframe>` : `<div class="plain">${esc(d.text || "")}</div>`}
      ${d.attachments.length ? `<div class="atts">${d.attachments.map((x) => `
        <div class="att"><span class="ico">${icon(x.mime.startsWith("image/") ? "image" : "clip", "s")}</span>
          <span class="t"><b title="${esc(x.name)}">${esc(x.name)}</b><span>${fmtSize(x.size)} · dans l’archive locale</span></span>
          <button class="icon-btn" data-open-att="${x.index}" title="Ouvrir" aria-label="Ouvrir ${esc(x.name)}">${icon("open", "s")}</button>
          <button class="icon-btn" data-save-att="${x.index}" title="Enregistrer sous…" aria-label="Enregistrer ${esc(x.name)}">${icon("down", "s")}</button>
        </div>`).join("")}</div>` : ""}
    </div>`;
  const fr = $("iframe.html", el);
  if (fr) {
    fr.addEventListener("load", () => {
      const doc = fr.contentDocument;
      if (!doc) return;
      const fit = () => { fr.style.height = Math.max(200, doc.documentElement.scrollHeight + 8) + "px"; };
      fit();
      $$("img", doc).forEach((img) => img.addEventListener("load", fit));
      doc.addEventListener("click", (e) => {
        const link = e.target.closest("a[href]");
        if (!link) return;
        e.preventDefault();
        const href = link.getAttribute("href");
        if (/^(https?:|mailto:)/i.test(href)) {
          if (href.toLowerCase().startsWith("mailto:")) openCompose({ to: decodeURIComponent(href.slice(7).split("?")[0]) });
          else api("open_url", { url: href });
        }
      });
    });
    fr.srcdoc = emailDoc(d.html, remote, document.documentElement.dataset.theme === "dark");
  }
}

$("#reader").addEventListener("click", async (e) => {
  const b = e.target.closest("button");
  const d = S.current;
  if (!b || !d) return;
  const act = b.dataset.act;
  if (act === "reply" || act === "replyall" || act === "forward") return openCompose(composeFrom(d, act));
  if (act === "images") { S.remoteFor = d.id; return renderReader(); }
  if (act === "reveal") return api("reveal_message_file", { id: d.id });
  if (act === "unread") {
    await api("set_seen", { id: d.id, seen: false }).catch(() => {});
    S.current = null; renderReader(); await loadMessages(); loadFolders();
    return;
  }
  if (act === "delete") return deleteCurrent();
  if (act === "restore") {
    await api("restore_message", { id: d.id });
    toast("Message restauré dans son dossier (copie locale).");
    S.current = null; renderReader(); loadMessages(); loadFolders();
    return;
  }
  if (b.dataset.openAtt) return api("open_attachment", { id: d.id, index: Number(b.dataset.openAtt) });
  if (b.dataset.saveAtt) {
    const att = d.attachments[Number(b.dataset.saveAtt)];
    const dest = await dlg.save({ defaultPath: att.name, title: "Enregistrer la pièce jointe" });
    if (dest) { await api("save_attachment", { id: d.id, index: att.index, dest }); toast("Pièce jointe enregistrée."); }
  }
});

async function deleteCurrent() {
  const d = S.current;
  if (!d || S.sel.kind === "trash") return;
  const idx = S.messages.findIndex((m) => m.id === d.id);
  if (idx < 0) {
    toast("Ce message ne figure plus dans la liste. Sélectionnez-le à nouveau avant de le supprimer.");
    return;
  }
  ++readerRequest;
  ++listRequest;
  S.messages.splice(idx, 1);
  const next = S.messages[idx] || S.messages[idx - 1];
  S.current = null;
  renderList();
  if (next) openMessage(next.id); else renderReader();
  try {
    await api("delete_message", { id: d.id }, { quiet: true });
    toast("Supprimé — le message reste dans l’archive locale (Corbeille locale).");
  } catch (e) {
    toast(`Retiré en local ; serveur : ${e}`, 7000);
  }
  loadFolders();
}

// ---------------------------------------------------------------- rédaction
function stripRe(s) { return String(s || "").replace(/^\s*((re|tr|fwd?|aw)\s*:\s*)+/i, ""); }
function quote(text) { return String(text || "").split(/\r?\n/).map((l) => "> " + l).join("\n"); }
function ownAddresses() { return new Set(S.accounts.map((a) => a.email.toLowerCase())); }

function composeFrom(d, mode) {
  const acc = accById(d.account_id);
  const sig = acc?.signature ? `\n\n${acc.signature}` : "";
  const sender = d.from_name ? `${d.from_name} <${d.from_addr}>` : d.from_addr;
  if (mode === "forward") {
    return {
      accountId: d.account_id,
      subject: "Tr : " + stripRe(d.subject),
      body: `${sig}\n\n---------- Message transféré ----------\nDe : ${sender}\nDate : ${fmtFull(d.date)}\nObjet : ${d.subject}\nÀ : ${d.to_text}\n\n${d.text || ""}`,
      forwardOf: d.id,
      forwardAtts: d.attachments.map((a) => a.name),
    };
  }
  let to = d.reply_to || sender;
  let cc = "";
  if (mode === "replyall") {
    const mine = ownAddresses();
    const others = [d.to_text, d.cc_text].join(", ").split(/,\s*/).filter((x) => x && ![...mine].some((m) => x.toLowerCase().includes(m)) && !(d.from_addr && x.includes(d.from_addr)));
    cc = others.join(", ");
  }
  const mid = d.message_id ? `<${d.message_id}>` : "";
  return {
    accountId: d.account_id,
    to, cc,
    subject: "Re : " + stripRe(d.subject),
    body: `${sig}\n\nLe ${fmtFull(d.date)}, ${sender} a écrit :\n${quote(d.text)}`,
    inReplyTo: mid,
    references: `${d.references || ""} ${mid}`.trim(),
  };
}

function overlay(html, cls) {
  const root = $("#overlay-root");
  root.innerHTML = `<div class="overlay"><div class="dialog ${cls}" role="dialog" aria-modal="true">${html}</div></div>`;
  return $(".dialog", root);
}
function closeOverlay() { $("#overlay-root").innerHTML = ""; }

async function openDraft(id) {
  const d = (await api("drafts")).find((x) => x.id === id);
  if (d) openCompose({ ...d.data, draftId: id });
}

function openCompose(init) {
  if (!S.accounts.length) { toast("Ajoutez d’abord un compte."); return openAddAccount(); }
  const c = {
    accountId: init.accountId && accById(init.accountId) ? init.accountId : (S.sel.accountId || S.accounts[0].id),
    to: init.to || "", cc: init.cc || "", bcc: init.bcc || "",
    subject: init.subject || "", body: init.body ?? "",
    inReplyTo: init.inReplyTo || "", references: init.references || "",
    attachments: init.attachments || [], forwardOf: init.forwardOf ?? null, forwardAtts: init.forwardAtts || [],
    draftId: init.draftId || null,
  };
  if (init.body === undefined) {
    const acc = accById(c.accountId);
    if (acc?.signature) c.body = `\n\n${acc.signature}`;
  }
  const showCc = !!(c.cc || c.bcc);
  const box = overlay(`
    <div class="dlg-head"><span class="t">Nouveau message</span>
      <button class="icon-btn" data-c="close" aria-label="Fermer">${icon("x", "s")}</button></div>
    <div class="dlg-body">
      <div class="toolbar">
        <button class="primary" data-c="send">${icon("send", "s")}Envoyer</button>
        <button class="ghost" data-c="attach">${icon("clip", "s")}Joindre</button>
        <span style="flex:1"></span>
        <span class="info" id="c-info" style="font-size:12px;color:var(--text2)"></span>
      </div>
      <div class="hrow"><label for="c-from">De</label>
        <select id="c-from">${S.accounts.map((a) => `<option value="${esc(a.id)}" ${a.id === c.accountId ? "selected" : ""}>${esc(a.display_name)} &lt;${esc(a.email)}&gt; — via ${esc(protoLong(a))}</option>`).join("")}</select></div>
      <div class="hrow"><label for="c-to">À</label><input id="c-to" list="dl-contacts" value="${esc(c.to)}" autocomplete="off">
        <button class="link" data-c="cc" ${showCc ? 'style="display:none"' : ""}>Cc · Cci</button></div>
      <div class="hrow cc-row" ${showCc ? "" : 'style="display:none"'}><label for="c-cc">Cc</label><input id="c-cc" list="dl-contacts" value="${esc(c.cc)}" autocomplete="off"></div>
      <div class="hrow cc-row" ${showCc ? "" : 'style="display:none"'}><label for="c-bcc">Cci</label><input id="c-bcc" list="dl-contacts" value="${esc(c.bcc)}" autocomplete="off"></div>
      <div class="hrow"><label for="c-subj">Objet</label><input id="c-subj" class="subject" value="${esc(c.subject)}"></div>
      <textarea id="c-body" class="body" aria-label="Message">${esc(c.body)}</textarea>
      <div class="chips" id="c-atts"></div>
      <datalist id="dl-contacts"></datalist>
      <div class="compose-foot"><span class="info">${icon("disk", "s")}Une copie du message envoyé est gardée dans l’archive locale (.eml).</span></div>
    </div>`, "compose");

  const renderAtts = () => {
    $("#c-atts", box).innerHTML =
      c.forwardAtts.map((n) => `<span class="chip">${icon("clip", "s")}${esc(n)} <em style="color:var(--text2)">(original)</em></span>`).join("") +
      c.attachments.map((p, i) => `<span class="chip">${icon("clip", "s")}${esc(p.split(/[\\/]/).pop())}<button data-rm="${i}" aria-label="Retirer">${icon("x", "s")}</button></span>`).join("");
  };
  renderAtts();
  const read = () => {
    c.accountId = $("#c-from", box).value;
    c.to = $("#c-to", box).value; c.cc = $("#c-cc", box).value; c.bcc = $("#c-bcc", box).value;
    c.subject = $("#c-subj", box).value; c.body = $("#c-body", box).value;
  };
  const isEmpty = () => !c.cc.trim() && !c.bcc.trim() && !c.attachments.length && !c.forwardAtts.length && !c.to.trim() && !c.subject.trim() && !c.body.replace(accById(c.accountId)?.signature || "", "").trim();
  const draftData = () => ({ accountId: c.accountId, to: c.to, cc: c.cc, bcc: c.bcc, subject: c.subject, body: c.body, inReplyTo: c.inReplyTo, references: c.references, attachments: c.attachments, forwardOf: c.forwardOf, forwardAtts: c.forwardAtts });
  let timer, busy = false, pending = Promise.resolve();
  const persist = () => {
    const data = structuredClone(draftData());
    const job = pending.then(async () => {
      c.draftId = await api("save_draft", { id: c.draftId, data }, { quiet: true });
    });
    pending = job.catch(() => {}); // La sauvegarde suivante peut réessayer.
    return job;
  };
  const setBusy = (value) => {
    busy = box.inert = value;
    clearTimeout(timer);
  };
  const saveDraft = () => {
    if (busy) return;
    clearTimeout(timer);
    timer = setTimeout(async () => {
      read();
      if (isEmpty()) return;
      const info = $("#c-info", box);
      try {
        await persist();
        if (info) info.textContent = `Brouillon enregistré localement à ${fmtHM()}`;
      } catch {
        if (info) info.textContent = "Échec de la sauvegarde locale.";
      }
    }, 2000);
  };
  box.addEventListener("input", saveDraft);

  const suggest = debounce(async (input) => {
    const parts = input.value.split(/,\s*/);
    const term = parts.pop().trim();
    if (term.length < 2) return;
    const list = await api("contacts", { search: term }, { quiet: true }).catch(() => []);
    const prefix = parts.length ? parts.join(", ") + ", " : "";
    $("#dl-contacts", box).innerHTML = list.slice(0, 12).flatMap((ct) => ct.emails.map((em) => `<option value="${esc(prefix + (ct.name && ct.name !== em ? `${ct.name} <${em}>` : em))}">`)).join("");
  }, 200);
  ["#c-to", "#c-cc", "#c-bcc"].forEach((s) => $(s, box).addEventListener("input", (e) => suggest(e.target)));

  box.addEventListener("click", async (e) => {
    const b = e.target.closest("button");
    if (!b || busy) return;
    if (b.dataset.rm) { c.attachments.splice(Number(b.dataset.rm), 1); renderAtts(); saveDraft(); return; }
    switch (b.dataset.c) {
      case "close": {
        read();
        setBusy(true);
        const save = !isEmpty();
        try {
          if (save) await persist();
          else await pending;
        } catch {
          setBusy(false);
          toast("Enregistrement impossible. Le brouillon reste ouvert.", 7000);
          return;
        }
        closeOverlay();
        if (save) toast("Brouillon conservé dans « Brouillons locaux ».");
        if (S.sel.kind === "drafts") loadMessages();
        break;
      }
      case "cc":
        $$(".cc-row", box).forEach((r) => (r.style.display = "")); b.style.display = "none"; break;
      case "attach": {
        const picked = await dlg.open({ multiple: true, title: "Joindre des fichiers" });
        if (picked) { c.attachments.push(...(Array.isArray(picked) ? picked : [picked])); renderAtts(); saveDraft(); }
        break;
      }
      case "send": {
        read();
        if (!c.to.trim() && !c.cc.trim() && !c.bcc.trim()) { toast("Indiquez au moins un destinataire."); $("#c-to", box).focus(); return; }
        setBusy(true);
        await pending;
        b.disabled = true; b.innerHTML = `${icon("send", "s")}Envoi…`;
        try {
          await api("send", { outgoing: {
            account_id: c.accountId, to: c.to, cc: c.cc, bcc: c.bcc, subject: c.subject, body: c.body,
            in_reply_to: c.inReplyTo, references: c.references,
            attachments: c.attachments.map((path) => ({ path })), forward_of: c.forwardOf,
          } });
          const removed = !c.draftId || await api("delete_draft", { id: c.draftId }, { quiet: true })
            .then(() => true, () => false);
          closeOverlay();
          toast(removed ? "Message envoyé." : "Message envoyé. Le brouillon local reste à supprimer.");
          loadFolders(); loadMessages();
        } catch {
          setBusy(false); saveDraft();
          b.disabled = false; b.innerHTML = `${icon("send", "s")}Envoyer`;
        }
        break;
      }
    }
  });
  setTimeout(() => (c.to ? $("#c-body", box) : $("#c-to", box)).focus(), 30);
  const ta = $("#c-body", box);
  if (init.inReplyTo || init.forwardOf) { ta.setSelectionRange(0, 0); ta.scrollTop = 0; }
}

function protoLong(a) {
  return { IMAP: "IMAP / SMTP", POP3: "POP3 / SMTP", GRAPH: "Microsoft Graph", OAUTH2: "Gmail OAuth2" }[a.protocol] || a.protocol;
}

// ---------------------------------------------------------------- synchronisation
function startSync(accountId = null) {
  if (!S.accounts.length) return toast("Aucun compte à synchroniser.");
  S.sync.running = true;
  S.sync.text = "Synchronisation…";
  renderSync();
  invoke("sync_now", { accountId });
}
function renderSync() {
  const el = $("#sync-status");
  const errs = Object.entries(S.sync.errors);
  el.classList.toggle("err", !S.sync.running && errs.length > 0);
  el.classList.toggle("spin", S.sync.running);
  if (S.sync.running) {
    el.innerHTML = `${icon("sync", "s")}<span>${esc(S.sync.text)}</span>`;
  } else if (errs.length) {
    el.innerHTML = `<span>⚠ Erreur de synchronisation (${errs.length})</span>`;
    el.title = errs.map(([id, m]) => `${accById(id)?.email || id} : ${m}`).join("\n\n");
  } else {
    el.title = "";
    el.innerHTML = S.lastSync ? `${icon("sync", "s")}<span>Synchronisé à ${fmtHM(S.lastSync)}</span>` : "";
  }
}
$("#sync-status").addEventListener("click", () => {
  const errs = Object.entries(S.sync.errors);
  if (!errs.length || S.sync.running) return;
  dlg.message(errs.map(([id, m]) => `${accById(id)?.email || id}\n${m}`).join("\n\n"), { title: "Erreurs de synchronisation", kind: "error" });
});
$("#btn-sync").addEventListener("click", () => startSync());

const refreshDuringSync = debounce(() => { loadFolders(); if (S.view === "mail") loadMessages(); }, 1500);
listen("sync-progress", (ev) => {
  const p = ev.payload;
  if (p.status === "running") {
    S.sync.running = true;
    S.sync.text = `${p.account}${p.folder ? " · " + p.folder : ""}${p.total ? ` · ${p.done}/${p.total}` : p.done ? ` · ${p.done}` : ""}`;
    if (p.done) refreshDuringSync();
  } else if (p.status === "error") {
    S.sync.errors[p.account_id] = p.message;
  } else {
    delete S.sync.errors[p.account_id];
  }
  renderSync();
});
listen("sync-finished", () => {
  S.sync.running = false;
  S.lastSync = new Date();
  renderSync();
  loadFolders();
  if (S.view === "mail") loadMessages();
  if (S.view === "agenda") renderAgenda();
});

// ---------------------------------------------------------------- vues
function setView(v) {
  if (v === "archive") {
    v = "mail";
    S.sel = { kind: "archive" };
    loadMessages({ keepSelection: false });
    renderFolders();
  }
  S.view = v;
  $$(".rail-btn").forEach((b) => b.classList.toggle("on", b.dataset.view === (S.sel.kind === "archive" && v === "mail" ? "archive" : v)));
  $("#mail-view").style.display = v === "mail" ? "contents" : "none";
  $("#page").style.display = v === "mail" ? "none" : "";
  if (v === "agenda") renderAgenda();
  if (v === "contacts") renderContacts();
  if (v === "settings") renderSettings();
}
$$(".rail-btn").forEach((b) => b.addEventListener("click", () => setView(b.dataset.view)));
$("#btn-theme").addEventListener("click", () => saveSettings({ theme: document.documentElement.dataset.theme === "dark" ? "light" : "dark" }));

function renderStatus() {
  $("#st-archive span").textContent = `Archive locale : ${S.settings.archive_dir}`;
  $("#st-accounts").textContent = `${S.accounts.length} compte${S.accounts.length > 1 ? "s" : ""} connecté${S.accounts.length > 1 ? "s" : ""}`;
}
$("#st-archive").addEventListener("click", () => api("open_archive_folder"));

// ---------------------------------------------------------------- agenda
async function renderAgenda() {
  const page = $("#page");
  const now = Math.floor(Date.now() / 1000);
  const evs = await api("events", { from: now - 7 * 86400, to: now + 120 * 86400 }, { quiet: true }).catch(() => []);
  const hasGoogle = S.accounts.some((a) => a.protocol === "OAUTH2");
  let h = `<h1>Agenda</h1><p class="lead">Agenda Google copié en local (7 jours passés, 4 mois à venir) — consultable hors ligne.</p>`;
  if (!evs.length) {
    h += `<p class="lead">${hasGoogle ? "Aucun événement sur cette période, ou première synchronisation pas encore terminée." : "Ajoutez un compte Gmail pour récupérer votre agenda Google."}</p>`;
  }
  const byDay = new Map();
  for (const e of evs) {
    const key = new Date(e.start * 1000).toDateString();
    if (!byDay.has(key)) byDay.set(key, []);
    byDay.get(key).push(e);
  }
  const today = new Date().toDateString();
  for (const [key, list] of byDay) {
    const d = new Date(key);
    h += `<div class="day"><h3 class="${key === today ? "today" : ""}">${key === today ? "Aujourd’hui — " : ""}${esc(d.toLocaleDateString("fr-FR", { weekday: "long", day: "numeric", month: "long", year: "numeric" }))}</h3>`;
    for (const e of list) {
      const a = accById(e.account_id);
      const when = e.all_day ? "Toute la journée" : `${fmtHM(new Date(e.start * 1000))} – ${fmtHM(new Date(e.end * 1000))}`;
      h += `<div class="event"><span class="bar" style="background:${esc(a?.color || "var(--accent)")}"></span><span class="when">${esc(when)}</span>
        <span class="what"><b>${esc(e.title)}</b>${e.location ? `<span>${esc(e.location)}</span>` : ""}${e.description ? `<span>${esc(e.description.slice(0, 300))}</span>` : ""}</span></div>`;
    }
    h += `</div>`;
  }
  page.innerHTML = h;
}

// ---------------------------------------------------------------- contacts
async function renderContacts(term = "") {
  const page = $("#page");
  if (!$("#ct-search", page)) {
    page.innerHTML = `<h1>Contacts</h1><p class="lead">Contacts Google copiés en local, complétés par les expéditeurs trouvés dans votre archive.</p>
      <input id="ct-search" class="field" type="search" placeholder="Rechercher un contact" style="width:100%;max-width:420px;margin-bottom:14px" aria-label="Rechercher un contact">
      <div class="card-list" id="ct-list"></div>`;
    $("#ct-search", page).addEventListener("input", debounce((e) => renderContacts(e.target.value), 200));
    $("#ct-list", page).addEventListener("click", (e) => {
      const b = e.target.closest("button[data-mail]");
      if (b) openCompose({ to: b.dataset.mail });
    });
  }
  const list = await api("contacts", { search: term }, { quiet: true }).catch(() => []);
  $("#ct-list", page).innerHTML = list.length
    ? list.slice(0, 300).map((c) => `<div class="row-item">
        <span class="avatar" style="background:${avatarColor(c.emails[0] || c.name)}">${esc(initials(c.name, c.emails[0]))}</span>
        <span class="txt"><b>${esc(c.name || c.emails[0] || "")}</b><span>${esc([...c.emails, ...c.phones].join(" · "))}</span></span>
        ${c.emails[0] ? `<button class="secondary" data-mail="${esc(c.name ? `${c.name} <${c.emails[0]}>` : c.emails[0])}">Écrire</button>` : ""}
      </div>`).join("")
    : `<div class="row-item"><span class="txt"><span>${term ? "Aucun contact trouvé." : "Aucun contact Google pour l’instant. Tapez un nom pour chercher aussi dans les expéditeurs de l’archive."}</span></span></div>`;
}

// ---------------------------------------------------------------- paramètres
function renderSettings() {
  const st = S.settings;
  const page = $("#page");
  const tog = (key, on) => `<button class="toggle" data-toggle="${key}" aria-pressed="${on}"><span class="sr">${on ? "Activé" : "Désactivé"}</span></button>`;
  page.innerHTML = `
    <h1>Paramètres</h1>
    <h2>Comptes</h2>
    <div class="card-list">
      ${S.accounts.map((a) => `<div class="row-item">
        <span class="acc-tile" style="background:${esc(a.color)}">${esc(a.email[0]?.toUpperCase() || "?")}</span>
        <span class="txt"><b>${esc(a.email)}</b><span>${esc(a.display_name)} · ${esc(protoLong(a))}${S.sync.errors[a.id] ? ` · <span style="color:var(--danger)">${esc(S.sync.errors[a.id])}</span>` : ""}</span></span>
        <span class="proto">${esc(a.protocol)}</span>
        ${a.protocol === "GRAPH" || a.protocol === "OAUTH2" ? `<button class="secondary" data-reconnect="${esc(a.id)}">Reconnecter</button>` : ""}
        <button class="secondary" data-edit="${esc(a.id)}">Modifier</button>
        <button class="secondary danger" data-remove="${esc(a.id)}">Supprimer</button>
      </div>`).join("")}
      <div class="row-item"><span class="txt"><b>Ajouter un compte</b><span>Outlook.fr, Gmail, IMAP ou POP3</span></span><button class="primary" data-add>${icon("plus", "s")}Ajouter un compte</button></div>
    </div>

    <h2>Stockage local</h2>
    <p class="lead">Chaque message et chaque pièce jointe est copié sur ce PC, quel que soit le protocole du compte, au format .eml (lisible par Thunderbird, Outlook ou un éditeur de texte). Un message supprimé du serveur reste dans l’archive.</p>
    <div class="card-list">
      <div class="row-item"><span class="txt"><b>Dossier de l’archive</b><span class="mono">${esc(st.archive_dir)}</span></span>
        <button class="secondary" data-open-archive>Ouvrir</button><button class="secondary" data-change-archive>Changer…</button></div>
    </div>

    <h2>Synchronisation</h2>
    <div class="card-list">
      <div class="row-item"><span class="txt"><b>Synchronisation automatique</b><span>Relève de tous les comptes en arrière-plan</span></span>
        <select class="field" data-interval>${[[0, "Manuelle"], [5, "Toutes les 5 min"], [15, "Toutes les 15 min"], [30, "Toutes les 30 min"], [60, "Toutes les heures"]].map(([v, l]) => `<option value="${v}" ${st.sync_interval_min === v ? "selected" : ""}>${l}</option>`).join("")}</select></div>
    </div>

    <h2>Apparence et confidentialité</h2>
    <div class="card-list">
      <div class="row-item"><span class="txt"><b>Thème</b></span>
        <div class="seg" role="radiogroup" aria-label="Thème">${[["system", "Système"], ["light", "Clair"], ["dark", "Sombre"]].map(([v, l]) => `<button role="radio" aria-checked="${st.theme === v}" class="${st.theme === v ? "on" : ""}" data-theme-set="${v}">${l}</button>`).join("")}</div></div>
      <div class="row-item"><span class="txt"><b>Couleur d’accent</b></span>
        <div style="display:flex;gap:8px">${["#0F6CBD", "#5B5FC7", "#107C41", "#C239B3", "#CA5010"].map((c) => `<button data-accent="${c}" aria-label="Accent ${c}" style="width:28px;height:28px;border-radius:50%;border:2px solid ${st.accent === c ? "var(--text)" : "transparent"};background:${c}"></button>`).join("")}</div></div>
      <div class="row-item"><span class="txt"><b>Charger les images distantes</b><span>Désactivé : les images hébergées sur Internet ne sont affichées qu’à la demande (anti-pistage)</span></span>${tog("remote_images", st.remote_images)}</div>
    </div>

    <h2>Applications OAuth (Outlook.fr et Gmail)</h2>
    <p class="lead">Microsoft et Google exigent que chaque logiciel de messagerie soit enregistré. Créez gratuitement votre application (pas à pas dans le README), puis collez ses identifiants ici. Ils restent sur ce PC.</p>
    <div class="card-list"><div class="dlg-pad">
      <label class="fld"><span>Microsoft — ID d’application (client)</span><input class="field mono" data-oauth="microsoft_client_id" value="${esc(st.oauth.microsoft_client_id)}" placeholder="00000000-0000-0000-0000-000000000000"></label>
      <div class="grid2">
        <label class="fld"><span>Google — ID client</span><input class="field mono" data-oauth="google_client_id" value="${esc(st.oauth.google_client_id)}" placeholder="xxxx.apps.googleusercontent.com"></label>
        <label class="fld"><span>Google — Code secret du client</span><input class="field mono" type="password" data-oauth="google_client_secret" value="${esc(st.oauth.google_client_secret)}"></label>
      </div>
      <div class="dlg-actions"><button class="primary" data-save-oauth>Enregistrer</button></div>
    </div></div>

    <h2>À propos</h2>
    <p class="lead">BJMPC Mail ${esc(S.version || "")} — BJMPC Informatique. Configuration : mots de passe et jetons dans le coffre sécurisé du système (Gestionnaire d’identification Windows / Secret Service).</p>`;
}

$("#page").addEventListener("click", async (e) => {
  const b = e.target.closest("button");
  if (!b || S.view !== "settings") return;
  const d = b.dataset;
  if ("add" in d) return openAddAccount();
  if (d.edit) return openEditAccount(accById(d.edit));
  if (d.reconnect) {
    const a = accById(d.reconnect);
    return oauthConnect(a.protocol === "GRAPH" ? "microsoft" : "google", a.email, a.display_name);
  }
  if (d.remove) {
    const a = accById(d.remove);
    if (!(await dlg.ask(`Retirer le compte ${a.email} de BJMPC Mail ?`, { title: "Supprimer le compte", kind: "warning", okLabel: "Retirer", cancelLabel: "Annuler" }))) return;
    const wipe = await dlg.ask(`Effacer aussi sa copie locale (fichiers .eml de ${a.email}) ?\n\n« Conserver » garde l’archive sur le disque.`, { title: "Archive locale", kind: "warning", okLabel: "Effacer l’archive", cancelLabel: "Conserver" });
    await api("remove_account", { id: a.id, deleteLocal: wipe });
    await reloadAll();
    toast("Compte retiré.");
    return renderSettings();
  }
  if ("openArchive" in d) return api("open_archive_folder");
  if ("changeArchive" in d) {
    const dir = await dlg.open({ directory: true, title: "Dossier de l’archive locale" });
    if (!dir) return;
    if (!(await dlg.ask(`Utiliser ${dir} comme archive ?\n\nLes fichiers de l’archive actuelle ne sont pas déplacés : copiez-les d’abord dans ce dossier si vous voulez les garder.`, { title: "Changer de dossier", kind: "info" }))) return;
    await saveSettings({ archive_dir: dir });
    await reloadAll();
    return renderSettings();
  }
  if (d.themeSet) { await saveSettings({ theme: d.themeSet }); return renderSettings(); }
  if (d.accent) { await saveSettings({ accent: d.accent }); return renderSettings(); }
  if (d.toggle) { await saveSettings({ [d.toggle]: b.getAttribute("aria-pressed") !== "true" }); return renderSettings(); }
  if ("saveOauth" in d) {
    const oauth = { ...S.settings.oauth };
    $$("[data-oauth]").forEach((i) => (oauth[i.dataset.oauth] = i.value.trim()));
    await saveSettings({ oauth });
    toast("Identifiants OAuth enregistrés.");
  }
});
$("#page").addEventListener("change", (e) => {
  if (e.target.matches("[data-interval]")) saveSettings({ sync_interval_min: Number(e.target.value) });
});

// ---------------------------------------------------------------- comptes
const PRESETS = {
  "free.fr": ["imap.free.fr", "smtp.free.fr"],
  "orange.fr": ["imap.orange.fr", "smtp.orange.fr"],
  "wanadoo.fr": ["imap.orange.fr", "smtp.orange.fr"],
  "laposte.net": ["imap.laposte.net", "smtp.laposte.net"],
  "sfr.fr": ["imap.sfr.fr", "smtp.sfr.fr"],
  "neuf.fr": ["imap.sfr.fr", "smtp.sfr.fr"],
  "alliancehumaine.org": ["box.alliancehumaine.org", "box.alliancehumaine.org"],
};
const OAUTH_DOMAINS = { microsoft: /@(outlook|hotmail|live|msn)\./i, google: /@(gmail|googlemail)\./i };

function guessServers(email, kind) {
  const domain = (email.split("@")[1] || "").toLowerCase();
  const [inc, out] = PRESETS[domain] || [`${kind === "pop3" ? "pop" : "imap"}.${domain}`, `smtp.${domain}`];
  const incoming = kind === "pop3" ? inc.replace(/^imap\./, "pop.") : inc;
  return { incoming, outgoing: out };
}

function serverFields(prefix, label, conf) {
  return `<div class="fld"><span>${label}</span><div class="srv">
    <input class="field" data-f="${prefix}_host" value="${esc(conf.host)}" placeholder="serveur" aria-label="${label} — serveur">
    <input class="field" data-f="${prefix}_port" value="${esc(conf.port)}" inputmode="numeric" aria-label="${label} — port">
    <select class="field" data-f="${prefix}_security" aria-label="${label} — chiffrement">
      <option value="tls" ${conf.security === "tls" ? "selected" : ""}>SSL/TLS</option>
      <option value="starttls" ${conf.security === "starttls" ? "selected" : ""}>STARTTLS</option>
    </select></div></div>`;
}

function openAddAccount() {
  const box = overlay(`
    <div class="dlg-head"><span class="t">Ajouter un compte</span><button class="icon-btn" data-x aria-label="Fermer">${icon("x", "s")}</button></div>
    <div class="dlg-body"><div class="dlg-pad">
      <p class="lead" style="margin:0">Quel type de compte ? Dans tous les cas, les messages sont copiés dans l’archive locale.</p>
      <div class="tiles">
        <button class="tile" data-kind="microsoft"><span class="acc-tile" style="background:#0F6CBD">O</span><span><b>Outlook.fr / Hotmail / Microsoft 365</b><span>Connexion Microsoft (Graph)</span></span></button>
        <button class="tile" data-kind="google"><span class="acc-tile" style="background:#C4314B">G</span><span><b>Gmail</b><span>Courrier, agenda et contacts Google</span></span></button>
        <button class="tile" data-kind="imap"><span class="acc-tile" style="background:#107C41">I</span><span><b>IMAP / SMTP</b><span>Hébergeur, FAI, Mail-in-a-Box…</span></span></button>
        <button class="tile" data-kind="pop3"><span class="acc-tile" style="background:#8A6A00">P</span><span><b>POP3 / SMTP</b><span>Ancien compte, relève simple</span></span></button>
      </div>
    </div></div>`, "small");
  box.addEventListener("click", (e) => {
    const b = e.target.closest("button");
    if (!b) return;
    if ("x" in b.dataset) return closeOverlay();
    const k = b.dataset.kind;
    if (k === "microsoft" || k === "google") return openOAuthForm(k);
    if (k) return openPasswordForm(k);
  });
}

function openOAuthForm(provider) {
  const ms = provider === "microsoft";
  const missing = ms ? !S.settings.oauth.microsoft_client_id : !S.settings.oauth.google_client_id || !S.settings.oauth.google_client_secret;
  const box = overlay(`
    <div class="dlg-head"><span class="t">${ms ? "Compte Microsoft (Outlook.fr)" : "Compte Gmail"}</span><button class="icon-btn" data-x aria-label="Fermer">${icon("x", "s")}</button></div>
    <div class="dlg-body"><div class="dlg-pad">
      ${missing ? `<div class="err-box">Il manque les identifiants de votre application ${ms ? "Microsoft" : "Google"}. Renseignez-les dans Paramètres › Applications OAuth (procédure dans le README), puis revenez ici.</div>` : ""}
      <label class="fld"><span>Adresse e-mail</span><input class="field" id="o-email" placeholder="${ms ? "vous@outlook.fr" : "vous@gmail.com"}"></label>
      <label class="fld"><span>Nom affiché (facultatif)</span><input class="field" id="o-name" placeholder="Ben — BJMPC Informatique"></label>
      <p class="lead" style="margin:0">Votre navigateur va s’ouvrir sur la page de connexion ${ms ? "Microsoft" : "Google"}. BJMPC Mail ne voit jamais votre mot de passe.</p>
      <div id="o-err"></div>
      <div class="dlg-actions"><button class="secondary" data-back>Retour</button>
        ${missing ? `<button class="primary" data-settings>Ouvrir les paramètres</button>` : `<button class="primary" data-go>Se connecter avec ${ms ? "Microsoft" : "Google"}</button>`}</div>
    </div></div>`, "small");
  box.addEventListener("click", async (e) => {
    const b = e.target.closest("button");
    if (!b) return;
    if ("x" in b.dataset) return closeOverlay();
    if ("back" in b.dataset) return openAddAccount();
    if ("settings" in b.dataset) { closeOverlay(); return setView("settings"); }
    if ("go" in b.dataset) {
      b.disabled = true; b.textContent = "Terminez la connexion dans le navigateur…";
      $("#o-err", box).innerHTML = "";
      try {
        await oauthConnect(provider, $("#o-email", box).value.trim(), $("#o-name", box).value.trim(), true);
      } catch (err) {
        $("#o-err", box).innerHTML = `<div class="err-box">${esc(err)}</div>`;
        b.disabled = false; b.textContent = `Réessayer`;
      }
    }
  });
}

async function oauthConnect(provider, loginHint, displayName, fromDialog = false) {
  if (!fromDialog) toast("Terminez la connexion dans votre navigateur…", 8000);
  const acc = await invoke("add_oauth_account", { provider, loginHint, displayName }).catch((e) => {
    if (!fromDialog) toast(String(e), 8000);
    throw e;
  });
  closeOverlay();
  await reloadAll();
  toast(`${acc.email} connecté. Première synchronisation en cours…`);
  startSync(acc.id);
  if (S.view === "settings") renderSettings();
}

function openPasswordForm(kind, existing = null) {
  const pop = kind === "pop3";
  const k = existing?.kind || {};
  const inc = existing ? (pop ? k.pop : k.imap) : { host: "", port: pop ? 995 : 993, security: "tls" };
  const out = existing ? k.smtp : { host: "", port: 465, security: "tls" };
  const box = overlay(`
    <div class="dlg-head"><span class="t">${existing ? "Modifier " + esc(existing.email) : pop ? "Compte POP3" : "Compte IMAP"}</span><button class="icon-btn" data-x aria-label="Fermer">${icon("x", "s")}</button></div>
    <div class="dlg-body"><div class="dlg-pad">
      <div class="grid2">
        <label class="fld"><span>Adresse e-mail</span><input class="field" data-f="email" value="${esc(existing?.email || "")}" ${existing ? "disabled" : ""} placeholder="contact@domaine.fr"></label>
        <label class="fld"><span>Nom affiché</span><input class="field" data-f="display_name" value="${esc(existing?.display_name || "")}" placeholder="Ben — BJMPC Informatique"></label>
        <label class="fld"><span>Identifiant</span><input class="field" data-f="username" value="${esc(k.username || "")}" placeholder="souvent l’adresse e-mail"></label>
        <label class="fld"><span>Mot de passe${existing ? " (laisser vide = inchangé)" : ""}</span><input class="field" type="password" data-f="password"></label>
      </div>
      ${serverFields("in", pop ? "Réception (POP3)" : "Réception (IMAP)", inc)}
      ${serverFields("out", "Envoi (SMTP)", out)}
      ${pop ? `<label class="fld"><span>Laisser les messages sur le serveur</span><select class="field" data-f="leave">
          ${[["", "Indéfiniment"], ["7", "7 jours après relève"], ["14", "14 jours après relève"], ["30", "30 jours après relève"], ["0", "Supprimer dès la relève"]].map(([v, l]) => `<option value="${v}" ${String(k.leave_on_server_days ?? "") === v ? "selected" : ""}>${l}</option>`).join("")}
        </select></label>` : ""}
      <label class="check"><input type="checkbox" data-f="invalid" ${inc.allow_invalid_certs ? "checked" : ""}> Accepter un certificat auto-signé (serveur maison uniquement)</label>
      <label class="fld"><span>Signature</span><textarea class="field" data-f="signature" rows="3" style="height:auto;padding:8px 10px">${esc(existing?.signature || "")}</textarea></label>
      <div id="p-err"></div>
      <div class="dlg-actions">${existing ? "" : `<button class="secondary" data-back>Retour</button>`}<button class="primary" data-go>${existing ? "Enregistrer" : "Tester et ajouter"}</button></div>
    </div></div>`, "small");
  const f = (n) => $(`[data-f="${n}"]`, box);
  if (!existing) {
    f("email").addEventListener("change", () => {
      const email = f("email").value.trim();
      for (const [prov, re] of Object.entries(OAUTH_DOMAINS)) {
        if (re.test(email)) $("#p-err", box).innerHTML = `<div class="err-box">Pour ${prov === "microsoft" ? "Outlook/Hotmail" : "Gmail"}, utilisez plutôt la connexion ${prov === "microsoft" ? "Microsoft" : "Google"} : les mots de passe classiques y sont refusés.</div>`;
      }
      if (!f("username").value) f("username").value = email;
      const g = guessServers(email, kind);
      if (!f("in_host").value) f("in_host").value = g.incoming;
      if (!f("out_host").value) f("out_host").value = g.outgoing;
    });
  }
  box.addEventListener("click", async (e) => {
    const b = e.target.closest("button");
    if (!b) return;
    if ("x" in b.dataset) return closeOverlay();
    if ("back" in b.dataset) return openAddAccount();
    if (!("go" in b.dataset)) return;
    const invalid = f("invalid").checked;
    const conf = (p) => ({ host: f(`${p}_host`).value.trim(), port: Number(f(`${p}_port`).value), security: f(`${p}_security`).value, allow_invalid_certs: invalid });
    const email = existing ? existing.email : f("email").value.trim();
    const username = f("username").value.trim() || email;
    const leave = pop ? f("leave").value : "";
    const kindObj = pop
      ? { type: "pop3", pop: conf("in"), smtp: conf("out"), username, leave_on_server_days: leave === "" ? null : Number(leave) }
      : { type: "imap", imap: conf("in"), smtp: conf("out"), username };
    const account = { id: existing?.id || "", email, display_name: f("display_name").value.trim() || email, color: existing?.color || "", signature: f("signature").value, kind: kindObj };
    const password = f("password").value;
    if (!email.includes("@")) return ($("#p-err", box).innerHTML = `<div class="err-box">Adresse e-mail invalide.</div>`);
    if (!existing && !password) return ($("#p-err", box).innerHTML = `<div class="err-box">Mot de passe requis.</div>`);
    b.disabled = true; b.textContent = existing ? "Enregistrement…" : "Test de la connexion…";
    $("#p-err", box).innerHTML = "";
    try {
      if (existing) {
        await invoke("update_account", { account, password: password || null });
        closeOverlay(); await reloadAll(); toast("Compte modifié.");
        if (S.view === "settings") renderSettings();
      } else {
        const acc = await invoke("add_password_account", { account, password, test: true });
        closeOverlay(); await reloadAll();
        toast(`${acc.email} ajouté. Première synchronisation en cours…`);
        startSync(acc.id);
        if (S.view === "settings") renderSettings();
      }
    } catch (err) {
      $("#p-err", box).innerHTML = `<div class="err-box">${esc(err)}</div>`;
      b.disabled = false; b.textContent = existing ? "Enregistrer" : "Tester et ajouter";
    }
  });
}

function openEditAccount(a) {
  if (a.kind.type === "imap" || a.kind.type === "pop3") return openPasswordForm(a.kind.type, a);
  const box = overlay(`
    <div class="dlg-head"><span class="t">Modifier ${esc(a.email)}</span><button class="icon-btn" data-x aria-label="Fermer">${icon("x", "s")}</button></div>
    <div class="dlg-body"><div class="dlg-pad">
      <label class="fld"><span>Nom affiché</span><input class="field" id="e-name" value="${esc(a.display_name)}"></label>
      <label class="fld"><span>Signature</span><textarea class="field" id="e-sig" rows="4" style="height:auto;padding:8px 10px">${esc(a.signature)}</textarea></label>
      <div class="dlg-actions"><button class="primary" data-go>Enregistrer</button></div>
    </div></div>`, "small");
  box.addEventListener("click", async (e) => {
    const b = e.target.closest("button");
    if (!b) return;
    if ("x" in b.dataset) return closeOverlay();
    if ("go" in b.dataset) {
      const { protocol, ...account } = a;
      await api("update_account", { account: { ...account, display_name: $("#e-name", box).value.trim() || a.email, signature: $("#e-sig", box).value }, password: null });
      closeOverlay(); await reloadAll(); renderSettings(); toast("Compte modifié.");
    }
  });
}

// ---------------------------------------------------------------- clavier
document.addEventListener("keydown", (e) => {
  const typing = e.target.closest("input, textarea, select, [contenteditable]");
  if (e.key === "Escape" && $("#overlay-root").innerHTML) {
    const close = $('#overlay-root [data-c="close"], #overlay-root [data-x]');
    if (close) close.click();
    return;
  }
  if (typing || $("#overlay-root").innerHTML || S.view !== "mail") return;
  if (e.key === "Delete" && S.current) { e.preventDefault(); deleteCurrent(); }
  else if (e.key === "n" && !e.ctrlKey) { e.preventDefault(); openCompose({}); }
  else if (e.key === "r" && S.current && !e.ctrlKey) { e.preventDefault(); openCompose(composeFrom(S.current, e.shiftKey ? "replyall" : "reply")); }
  else if ((e.key === "ArrowDown" || e.key === "ArrowUp") && S.messages.length) {
    e.preventDefault();
    const i = S.messages.findIndex((m) => m.id === S.current?.id);
    const next = S.messages[Math.max(0, Math.min(S.messages.length - 1, i + (e.key === "ArrowDown" ? 1 : -1)))];
    if (next) { openMessage(next.id); $(`.msg[data-id="${next.id}"]`)?.scrollIntoView({ block: "nearest" }); }
  } else if (e.key === "F5" || (e.ctrlKey && e.key === "m")) { e.preventDefault(); startSync(); }
});

// ---------------------------------------------------------------- démarrage
async function reloadAll() {
  await loadState();
  await loadFolders();
  await loadMessages();
}
(async () => {
  await reloadAll();
  renderReader();
  renderSync();
  const st = await invoke("get_state");
  if (st.syncing) { S.sync.running = true; renderSync(); }
  if (!S.accounts.length) openAddAccount();
})();
