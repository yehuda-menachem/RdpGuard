// RdpGuard desktop UI. Talks to the Rust side through two kinds of Tauri commands:
//   invoke("ipc", { req })           -> one protocol request to the service (named pipe)
//   invoke("service_status" | ...)   -> service lifecycle
// Request JSON:  {"cmd":"Open","args":{...}} / {"cmd":"Status"}   (serde tag="cmd", content="args")
// Response JSON: {"type":"Status","data":{...}} / {"type":"Ok"}    (serde tag="type", content="data")
"use strict";

(() => {
  const $ = (id) => document.getElementById(id);
  const tauri = window.__TAURI__;
  const I18N = window.I18N;

  // Display order: most restrictive first, "all addresses" last.
  const SCOPES = ["CloseRdp", "WhiteList", "LocalComputersAndWhiteList", "LocalComputers", "RemoteSystems"];
  const MAX_MINUTES = 365 * 1440;
  const PRESETS = [[15, "preset_15m"], [60, "preset_1h"], [240, "preset_4h"], [1440, "preset_1d"]];

  const S = {
    lang: localStorage.getItem("rdpguard.lang") === "en" ? "en" : "he",
    view: "home",
    gate: false,
    gateBusy: false,
    svc: null,            // { kind: "Running" | "Stopped" | "NotInstalled" | "Other" | "Unknown", detail }
    gateError: null,
    status: null,
    settings: null,
    lists: { white_list: [], always_on: [] },
    draft: null,          // working copies of both lists while editing
    dirty: { white_list: false, always_on: false },
    listTab: "white_list",
    listErrors: {},       // row index -> message, for the active tab
    sessions: null,
    sessionsError: null,
    bans: null,
    bansError: null,
    diag: null,
    diagError: null,
    logs: null,
    logsError: null,
    statusFailures: 0,
    busy: {},
  };

  // ---------------------------------------------------------------- helpers

  function t(key, ...args) {
    const dict = I18N[S.lang] || I18N.en;
    const s = dict[key] ?? I18N.en[key] ?? key;
    return s.replace(/\{(\d+)\}/g, (_, i) => (args[i] ?? "").toString());
  }

  // Tiny DOM builder. Text always goes through textContent, never innerHTML: session user names,
  // ban reasons and log lines come from outside and must not be interpreted as markup.
  function h(tag, attrs, ...kids) {
    const el = document.createElement(tag);
    for (const [k, v] of Object.entries(attrs || {})) {
      if (v == null || v === false) continue;
      if (k === "class") el.className = v;
      else if (k === "text") el.textContent = v;
      else if (k.startsWith("on") && typeof v === "function") el.addEventListener(k.slice(2), v);
      else if (typeof v === "boolean" || k === "value") el[k] = v;
      else el.setAttribute(k, v);
    }
    for (const kid of kids.flat()) {
      if (kid == null || kid === false) continue;
      el.append(kid instanceof Node ? kid : String(kid));
    }
    return el;
  }

  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  const errText = (e) => (typeof e === "string" ? e : e?.message || JSON.stringify(e));
  const clone = (v) => JSON.parse(JSON.stringify(v));
  const scopeName = (sc) => (sc ? t("scope_" + sc) : t("ind_unknown"));
  const locale = () => (S.lang === "he" ? "he-IL" : "en-GB");
  const fmtTime = (iso) => {
    const d = new Date(iso);
    return isNaN(d) ? String(iso ?? "") : d.toLocaleString(locale(), { dateStyle: "short", timeStyle: "short" });
  };

  // Mirrors rdpguard_core::validate::is_valid_ipv4: plain dotted quad only, no leading zeros
  // (Rust's Ipv4Addr parser rejects "01"), surrounding whitespace ignored.
  function isValidIpv4(s) {
    const parts = String(s ?? "").trim().split(".");
    return parts.length === 4 && parts.every((p) => /^(0|[1-9]\d{0,2})$/.test(p) && Number(p) <= 255);
  }

  // Mirrors rdpguard_core::validate::is_valid_local_range.
  function isValidLocalRange(s) {
    s = String(s ?? "").trim();
    if (!s || /[, *]/.test(s)) return false;
    const dash = s.indexOf("-");
    if (dash >= 0) return isValidIpv4(s.slice(0, dash)) && isValidIpv4(s.slice(dash + 1));
    const slash = s.indexOf("/");
    if (slash >= 0) {
      const ip = s.slice(0, slash);
      const suffix = s.slice(slash + 1);
      if (!isValidIpv4(ip)) return false;
      if (/^\+?\d+$/.test(suffix)) return Number(suffix) <= 32; // u8 prefix
      return isValidIpv4(suffix); // dotted mask
    }
    return isValidIpv4(s);
  }

  // ---------------------------------------------------------------- backend calls

  async function invoke(cmd, args) {
    if (!tauri?.core?.invoke) throw new Error(t("err_no_tauri"));
    try {
      return await tauri.core.invoke(cmd, args);
    } catch (e) {
      throw new Error(errText(e));
    }
  }

  async function rpc(cmd, args) {
    const req = args === undefined ? { cmd } : { cmd, args };
    const resp = await invoke("ipc", { req });
    if (resp?.type === "Error") throw new Error(resp.data);
    return resp;
  }

  function expect(resp, type) {
    if (resp?.type !== type) throw new Error(`unexpected reply from service: ${resp?.type}`);
    return resp.data;
  }

  async function serviceState() {
    const raw = await invoke("service_status");
    if (typeof raw === "string") return { kind: raw, detail: "" };
    if (raw && typeof raw === "object" && "Other" in raw) return { kind: "Other", detail: String(raw.Other) };
    return { kind: "Unknown", detail: "" };
  }

  async function loadSettings() {
    S.settings = expect(await rpc("GetSettings"), "Settings");
    setLang(S.settings.Language);
    return S.settings;
  }

  async function fetchLists() {
    const d = expect(await rpc("GetLists"), "Lists");
    S.lists = { white_list: d.white_list || [], always_on: d.always_on || [] };
    return S.lists;
  }

  /** Read-modify-write so fields this screen doesn't own are never clobbered. */
  async function patchSettings(mutate) {
    const s = expect(await rpc("GetSettings"), "Settings");
    mutate(s);
    await rpc("SetSettings", s);
    S.settings = s;
    return s;
  }

  // ---------------------------------------------------------------- feedback

  function toast(msg, kind = "ok", ms) {
    const el = h("div", { class: `toast ${kind}`, role: kind === "error" ? "alert" : "status", text: msg, title: t("dismiss") });
    el.addEventListener("click", () => el.remove());
    $("toasts").append(el);
    setTimeout(() => el.remove(), ms ?? (kind === "error" ? 9000 : 3500));
  }
  const fail = (e) => toast(errText(e), "error");

  function banner(kind, glyph, title, body) {
    return h("div", { class: `banner ${kind}` }, h("span", { class: "glyph", text: glyph }), h("div", null, h("b", { text: title }), body ? h("span", { text: body }) : null));
  }

  function setTopBanner(id, node) {
    const area = $("banner-area");
    const old = area.querySelector(`[data-banner="${id}"]`);
    if (!node) { old?.remove(); return; }
    node.dataset.banner = id;
    old ? old.replaceWith(node) : area.append(node);
  }

  // One dialog at a time; later requests queue behind the open one.
  let modalChain = Promise.resolve();
  function modal(opts) {
    const p = modalChain.then(() => openModal(opts));
    modalChain = p.catch(() => {});
    return p;
  }
  function openModal({ title, body, ok = t("continue"), cancel = t("cancel"), danger = false, check = null, alert = false }) {
    return new Promise((resolve) => {
      const dlg = $("modal");
      $("modal-title").textContent = title;
      $("modal-body").textContent = body || "";
      $("modal-ok").textContent = ok;
      $("modal-cancel").textContent = cancel;
      $("modal-cancel").hidden = alert;
      $("modal-check-wrap").hidden = !check;
      $("modal-check").checked = false;
      $("modal-check-text").textContent = check || "";
      dlg.classList.toggle("danger", danger);
      dlg.returnValue = "";
      dlg.addEventListener("close", () => resolve({ ok: dlg.returnValue === "ok", checked: $("modal-check").checked }), { once: true });
      dlg.showModal();
      // Destructive prompts start on "cancel" so a stray Enter doesn't confirm them.
      (danger && !alert ? $("modal-cancel") : $("modal-ok")).focus();
    });
  }

  /** Run an async UI action with its button disabled; errors become toasts. */
  async function guarded(btn, fn) {
    if (btn) btn.disabled = true;
    try {
      return await fn();
    } catch (e) {
      fail(e);
    } finally {
      if (btn) btn.disabled = false;
    }
  }

  // ---------------------------------------------------------------- language

  /** Switch language; re-renders only on an actual change unless `force`. */
  function setLang(lang, force = false) {
    const next = lang === "en" ? "en" : "he";
    const changed = next !== S.lang;
    S.lang = next;
    localStorage.setItem("rdpguard.lang", next);
    document.documentElement.lang = next;
    document.documentElement.dir = next === "he" ? "rtl" : "ltr";
    if (changed || force) rerenderAll();
  }

  function applyI18n() {
    document.querySelectorAll("[data-i18n]").forEach((el) => { el.textContent = t(el.dataset.i18n); });
    document.querySelectorAll("[data-i18n-ph]").forEach((el) => { el.placeholder = t(el.dataset.i18nPh); });
  }

  function rerenderAll() {
    applyI18n();
    buildScopeControls();
    buildPresets();
    renderSvcPill();
    if (S.gate) renderGate();
    renderStatus();
    if (S.draft) renderLists();
    if (S.sessions || S.sessionsError) renderSessions();
    if (S.bans || S.bansError) renderBans();
    if (S.diag || S.diagError) renderDiag();
    if (S.logs || S.logsError) renderLogs(false);
  }

  // ---------------------------------------------------------------- navigation

  const VIEWS = {
    home: () => pollStatus(),
    lists: enterLists,
    sessions: () => refreshSessions(false),
    bans: () => refreshBans(false),
    settings: enterSettings,
    diag: () => refreshDiag(),
    logs: () => refreshLogs(true),
  };

  const anyDirty = () => S.dirty.white_list || S.dirty.always_on;

  async function show(view) {
    if (S.gate) return;
    if (S.view === "lists" && view !== "lists" && anyDirty()) {
      const r = await modal({ title: t("discard_title"), body: t("discard_body"), ok: t("continue") });
      if (!r.ok) return;
      S.draft = null;
      S.dirty = { white_list: false, always_on: false };
    }
    S.view = view;
    document.querySelectorAll(".nav-item").forEach((b) => b.classList.toggle("active", b.dataset.view === view));
    document.querySelectorAll("main > .view").forEach((sec) => { sec.hidden = sec.id !== "view-" + view; });
    $("view-" + view)?.parentElement?.scrollTo?.(0, 0);
    try {
      await VIEWS[view]?.();
    } catch (e) {
      fail(e);
    }
  }

  // ---------------------------------------------------------------- service gate

  function renderSvcPill() {
    const pill = $("svc-pill");
    const st = S.svc;
    pill.classList.toggle("ok", st?.kind === "Running" && !S.gate);
    pill.classList.toggle("bad", !!st && st.kind !== "Running");
    let text = t("svc_Unknown");
    if (st?.kind === "Other") text = t("svc_Other", st.detail);
    else if (st && ["Running", "Stopped", "NotInstalled"].includes(st.kind)) text = t("svc_" + st.kind);
    $("svc-pill-text").textContent = text;
  }

  function enterGate(st, error) {
    S.gate = true;
    S.svc = st ?? S.svc;
    S.gateError = error ?? null;
    $("nav").classList.add("disabled");
    document.querySelectorAll("main > .view").forEach((sec) => { sec.hidden = sec.id !== "view-gate"; });
    renderSvcPill();
    renderGate();
  }

  function leaveGate() {
    const wasGate = S.gate;
    S.gate = false;
    $("nav").classList.remove("disabled");
    renderSvcPill();
    if (wasGate || $("view-" + S.view).hidden) show(S.view);
  }

  function renderGate() {
    const st = S.svc;
    let text;
    if (!st) text = t("gate_state_error", S.gateError || "?");
    else if (st.kind === "Running") text = t("gate_state_Running_unreachable");
    else if (st.kind === "Other") text = t("gate_state_Other", st.detail);
    else if (st.kind === "NotInstalled" || st.kind === "Stopped") text = t("gate_state_" + st.kind);
    else text = t("svc_Unknown");
    if (st && S.gateError) text += "\n" + S.gateError;
    $("gate-state").textContent = text;
    $("gate-start").hidden = !(st && (st.kind === "Stopped" || st.kind === "Other"));
    $("gate-install").classList.toggle("primary", !st || st.kind !== "Stopped");
    $("gate-start").classList.toggle("primary", st?.kind === "Stopped");
    for (const id of ["gate-install", "gate-start", "gate-retry"]) $(id).disabled = S.gateBusy;
  }

  async function checkService() {
    if (S.gateBusy) return;
    let st;
    try {
      st = await serviceState();
    } catch (e) {
      S.svc = null;
      enterGate(null, errText(e));
      return;
    }
    S.svc = st;
    renderSvcPill();
    if (st.kind !== "Running") {
      enterGate(st);
      return;
    }
    try {
      await loadSettings();
      S.status = expect(await rpc("Status"), "Status");
      S.statusFailures = 0;
      setTopBanner("conn", null);
      leaveGate();
      renderStatus();
    } catch (e) {
      enterGate(st, errText(e));
    }
  }

  async function gateAction(kind) {
    S.gateBusy = true;
    renderGate();
    $("gate-progress").hidden = false;
    $("gate-progress-text").textContent = t(kind === "install" ? "gate_installing" : "gate_starting");
    try {
      await invoke(kind === "install" ? "service_install" : "service_start");
      $("gate-progress-text").textContent = t("gate_waiting");
      const deadline = Date.now() + 15000;
      while (Date.now() < deadline) {
        try { await rpc("Status"); break; } catch { await sleep(700); }
      }
    } catch (e) {
      fail(e);
    } finally {
      S.gateBusy = false;
      $("gate-progress").hidden = true;
    }
    await checkService();
  }

  // ---------------------------------------------------------------- home: status

  async function pollStatus() {
    if (S.busy.status || S.gate) return;
    S.busy.status = true;
    try {
      S.status = expect(await rpc("Status"), "Status");
      S.statusFailures = 0;
      setTopBanner("conn", null);
      renderStatus();
    } catch (e) {
      S.statusFailures++;
      setTopBanner("conn", banner("danger", "⚠", t("error"), t("err_unreachable", errText(e))));
      if (S.statusFailures >= 3) {
        S.statusFailures = 0;
        try {
          const st = await serviceState();
          S.svc = st;
          if (st.kind !== "Running") { setTopBanner("conn", null); enterGate(st); }
        } catch (e2) {
          enterGate(null, errText(e2));
        }
      }
    } finally {
      S.busy.status = false;
    }
  }

  function effectiveScope(st) {
    const r = st.rdp || {};
    const win = activeWindow(st);
    if (win?.kind === "open") return win.scope;
    if (r.open_for_all === true) return "RemoteSystems";
    if (r.open_for_local_and_whitelist === true) return "LocalComputersAndWhiteList";
    if (r.open_for_local === true) return "LocalComputers";
    if (r.open_for_whitelist === true) return "WhiteList";
    return "CloseRdp";
  }

  /** The access window the main screen should count down, if any. */
  function activeWindow(st) {
    const task = st?.task;
    if (!task) return null;
    const now = Date.now();
    const next = task.NextTask;
    const endOf = (leg) => (leg ? (leg.IsRevertToDefault ? st.default_scope : leg.Action) : null);
    if (task.State === "Executed" && next && next.State === "InQueue" && Date.parse(next.Date) > now) {
      return { kind: "open", id: task.Id, scope: task.Action, target: Date.parse(next.Date), end: endOf(next) };
    }
    if (task.State === "InQueue" && Date.parse(task.Date) > now) {
      return {
        kind: "scheduled", id: task.Id,
        scope: task.IsRevertToDefault ? st.default_scope : task.Action,
        target: Date.parse(task.Date),
        until: next && next.State === "InQueue" ? Date.parse(next.Date) : null,
        end: endOf(next),
      };
    }
    return null;
  }

  function lamp(name, value, listEmpty = false, exposed = false) {
    let cls = "off", label = t("ind_off"), tip = null;
    if (value === true) { cls = "on"; label = t("ind_on"); }
    else if (value == null && listEmpty) { cls = "dim"; label = t("ind_empty"); }
    else if (value == null) { cls = "mixed"; label = t("ind_mixed"); tip = t("ind_mixed_tip"); }
    return h("div", { class: `lamp ${cls}${exposed ? " exposed" : ""}`, title: tip },
      h("span", { class: "lamp-name", text: name }),
      h("span", { class: "lamp-state" }, h("span", { class: "lamp-dot" }), label));
  }

  const chip = (label, value, alert = false) => h("span", { class: "chip" + (alert ? " alert" : "") }, label, h("b", { text: String(value) }));

  function renderStatus() {
    const st = S.status;
    if (!st) return;
    $("sidebar-version").textContent = st.version ? "v" + st.version : "";
    $("about-version").textContent = t("about_version", st.version || "?");
    const bansBadge = $("badge-bans");
    bansBadge.hidden = !(st.active_bans > 0);
    bansBadge.textContent = st.active_bans;

    const alerts = [];
    if (st.lockdown) alerts.push(banner("danger pulse", "⛔", t("lockdown_title"), t("lockdown_body")));
    if (st.error) alerts.push(banner("warn", "⚠", t("error"), t("status_error", st.error)));
    $("home-alerts").replaceChildren(...alerts);

    $("home-meta").replaceChildren(
      chip(t("meta_current"), st.lockdown ? t("lockdown_heading") : scopeName(effectiveScope(st)), st.lockdown),
      chip(t("meta_default"), scopeName(st.default_scope)),
      chip(t("meta_bans"), st.active_bans ?? 0, st.active_bans > 0),
    );

    const r = st.rdp || {};
    $("home-lamps").replaceChildren(
      lamp(t("lamp_role"), r.is_role_active),
      lamp(t("lamp_always_on"), r.open_for_always_on, !r.has_always_on),
      lamp(t("lamp_whitelist"), r.open_for_whitelist, !r.has_whitelist),
      lamp(t("lamp_local_wl"), r.open_for_local_and_whitelist),
      lamp(t("lamp_local"), r.open_for_local),
      lamp(t("lamp_all"), r.open_for_all, false, true),
    );
    // Native replaceChildren stringifies null ("null"), so pass only real nodes.
    $("home-port").replaceChildren(
      ...[
        h("span", { text: t("port", r.port ?? "?") }),
        r.port_fallback && h("span", { class: "warn-text", text: t("port_fallback", r.port ?? 3389) }),
      ].filter(Boolean),
    );

    renderWindow();
    updateSameDefaultHint();
  }

  function renderWindow() {
    const win = activeWindow(S.status);
    S.window = win;
    $("home-window").hidden = !win;
    $("home-form").hidden = !!win;
    if (!win) return;
    const card = $("home-window");
    card.classList.toggle("scheduled", win.kind === "scheduled");
    $("win-kicker").textContent = t(win.kind === "open" ? "win_open_kicker" : "win_sched_kicker");
    $("win-scope").textContent = scopeName(win.scope);
    let then = "";
    if (win.kind === "open" && win.end) then = t("win_then", scopeName(win.end));
    else if (win.kind === "scheduled" && win.until) then = t("win_then_window", fmtTime(new Date(win.until).toISOString()));
    $("win-then").textContent = then;
    $("win-skip").textContent = win.end ? t("win_apply_now", scopeName(win.end)) : t("win_skip_wait");
    // The service applies the END scope on skip and refuses to cancel an already-open window, so an
    // open window offers only "apply end state now" and a scheduled one only "cancel".
    $("win-skip").hidden = win.kind !== "open";
    $("win-cancel").hidden = win.kind === "open";
    renderCountdown();
  }

  function renderCountdown() {
    const win = S.window;
    if (!win || $("home-window").hidden) return;
    const ms = win.target - Date.now();
    if (ms <= 0) {
      $("win-countdown").textContent = "00:00:00";
      pollStatus();
      return;
    }
    const total = Math.ceil(ms / 1000);
    const d = Math.floor(total / 86400);
    const hh = Math.floor((total % 86400) / 3600);
    const mm = Math.floor((total % 3600) / 60);
    const ss = total % 60;
    const pad = (n) => String(n).padStart(2, "0");
    $("win-countdown").textContent = (d > 0 ? `${d}${t("d_short")} ` : "") + `${pad(hh)}:${pad(mm)}:${pad(ss)}`;
  }

  // ---------------------------------------------------------------- home: open form

  function buildScopeControls() {
    const current = selectedScope() || "WhiteList";
    $("open-scope").replaceChildren(...SCOPES.map((sc) =>
      h("label", { class: "scope-opt" + (sc === "RemoteSystems" ? " risky" : "") },
        h("input", { type: "radio", name: "open-scope", value: sc, checked: sc === current, onchange: updateSameDefaultHint }),
        h("span", { class: "box" }, h("b", { text: scopeName(sc) }), h("span", { text: t("scope_desc_" + sc) })))));

    const sel = $("set-default");
    const keep = sel.value || S.settings?.DefaultState || "CloseRdp";
    sel.replaceChildren(...SCOPES.map((sc) => h("option", { value: sc, text: scopeName(sc) })));
    sel.value = keep;
  }

  function buildPresets() {
    $("open-presets").replaceChildren(...PRESETS.map(([min, key]) =>
      h("button", {
        type: "button", text: t(key),
        onclick: () => {
          $("open-days").value = Math.floor(min / 1440);
          $("open-hours").value = Math.floor((min % 1440) / 60);
          $("open-minutes").value = min % 60;
        },
      })));
  }

  const selectedScope = () => document.querySelector('input[name="open-scope"]:checked')?.value;

  function updateSameDefaultHint() {
    const sc = selectedScope();
    $("open-same-default").hidden = !(S.status && sc && sc === S.status.default_scope);
  }

  function showFormError(id, msg) {
    const el = $(id);
    el.textContent = msg || "";
    el.hidden = !msg;
  }

  function readDuration() {
    const num = (id) => {
      const raw = $(id).value.trim();
      if (raw === "") return 0;
      const n = Number(raw);
      return Number.isInteger(n) && n >= 0 ? n : NaN;
    };
    const total = num("open-days") * 1440 + num("open-hours") * 60 + num("open-minutes");
    if (!Number.isFinite(total) || total < 1) return { error: t("err_min_duration") };
    if (total > MAX_MINUTES) return { error: t("err_max_duration") };
    return { minutes: total };
  }

  async function submitOpen(ev) {
    ev.preventDefault();
    showFormError("open-error", null);
    const scope = selectedScope();
    if (!scope) return;
    const dur = readDuration();
    if (dur.error) return showFormError("open-error", dur.error);

    let start = null;
    if ($("open-later").checked) {
      const v = $("open-start").value;
      if (!v) return showFormError("open-error", t("err_start_missing"));
      const d = new Date(v); // datetime-local is parsed as local time
      if (isNaN(d) || d.getTime() < Date.now() + 60_000) return showFormError("open-error", t("err_future"));
      start = d.toISOString(); // UTC
    }

    await guarded($("open-submit"), async () => {
      const settings = S.settings ?? (await loadSettings());

      if (scope === "RemoteSystems" && !settings.SuppressInternetWarning) {
        const r = await modal({ title: t("internet_warn_title"), body: t("internet_warn_body"), danger: true, check: t("dont_show") });
        if (!r.ok) return;
        if (r.checked) await patchSettings((s) => { s.SuppressInternetWarning = true; });
      }

      if (scope === "WhiteList" || scope === "CloseRdp") {
        const lists = await fetchLists();
        if (scope === "WhiteList" && lists.white_list.length === 0) {
          const r = await modal({ title: t("wl_empty_title"), body: t("wl_empty_body"), ok: t("go_to_lists"), cancel: t("cancel") });
          if (r.ok) { S.listTab = "white_list"; show("lists"); }
          return;
        }
        if (scope === "CloseRdp" && !lists.always_on.some((c) => c.IsOpen && isValidIpv4(c.Address))) {
          const r = await modal({ title: t("lockout_title"), body: t("lockout_body"), danger: true });
          if (!r.ok) return;
        }
      }

      await rpc("Open", { scope, minutes: dur.minutes, start });
      toast(t("opened_ok"));
      await pollStatus();
    });
  }

  async function skipCountdown() {
    const win = S.window;
    if (!win) return;
    const body = win.kind === "open" && win.end ? t("skip_confirm_body", scopeName(win.end)) : t("skip_wait_confirm_body");
    const r = await modal({ title: t("skip_confirm_title"), body, danger: win.kind === "open" });
    if (!r.ok) return;
    await guarded($("win-skip"), async () => {
      await rpc("SkipCountdown");
      toast(t("skip_ok"));
      await pollStatus();
    });
  }

  async function cancelWindow() {
    const win = S.window;
    if (!win) return;
    const r = await modal({ title: t("cancel_confirm_title"), body: t("cancel_confirm_body") });
    if (!r.ok) return;
    await guarded($("win-cancel"), async () => {
      await rpc("CancelTask", { id: win.id });
      toast(t("cancel_ok"));
      await pollStatus();
    });
  }

  async function lockdown() {
    const r = await modal({ title: t("lockdown_confirm_title"), body: t("lockdown_confirm_body"), ok: t("lockdown_btn"), danger: true });
    if (!r.ok) return;
    await guarded($("lockdown-btn"), async () => {
      await rpc("Lockdown");
      toast(t("lockdown_ok"), "warn");
      await pollStatus();
    });
  }

  // ---------------------------------------------------------------- lists

  async function enterLists() {
    if (!S.draft || !anyDirty()) await reloadLists();
    else renderLists();
  }

  async function reloadLists() {
    try {
      await fetchLists();
      S.draft = clone(S.lists);
      S.dirty = { white_list: false, always_on: false };
      S.listErrors = {};
    } catch (e) {
      S.draft ??= { white_list: [], always_on: [] };
      fail(e);
    }
    renderLists();
  }

  function markDirty() {
    S.dirty[S.listTab] = true;
    $("lists-dirty").hidden = false;
  }

  function renderLists() {
    if (!S.draft) return;
    const key = S.listTab;
    const ao = key === "always_on";
    const rows = S.draft[key];
    document.querySelectorAll("#lists-tabs .tab").forEach((b) => b.classList.toggle("active", b.dataset.list === key));
    $("lists-hint").textContent = t(ao ? "hint_always_on" : "hint_whitelist");
    $("lists-dirty").hidden = !S.dirty[key];

    if (!rows.length) {
      $("lists-table").replaceChildren(h("div", { class: "empty", text: t(ao ? "empty_always_on" : "empty_whitelist") }));
      return;
    }

    const body = h("tbody");
    rows.forEach((row, i) => {
      const addr = h("input", {
        type: "text", class: "mono", value: row.Address, spellcheck: "false", autocomplete: "off", dir: "ltr",
        placeholder: "203.0.113.7",
        oninput: (e) => {
          row.Address = e.target.value;
          e.target.classList.toggle("invalid", row.Address.trim() !== "" && !isValidIpv4(row.Address));
          markDirty();
        },
      });
      if (S.listErrors[i]) addr.classList.add("invalid");
      const name = h("input", { type: "text", value: row.Name, oninput: (e) => { row.Name = e.target.value; markDirty(); } });
      const tr = h("tr", null,
        h("td", null, addr),
        h("td", null, name),
        ao ? h("td", null, h("input", { type: "checkbox", checked: !!row.IsOpen, onchange: (e) => { row.IsOpen = e.target.checked; markDirty(); } })) : null,
        h("td", { class: "actions" }, h("button", {
          type: "button", class: "btn ghost small", text: t("remove"),
          onclick: () => { rows.splice(i, 1); S.listErrors = {}; markDirty(); renderLists(); },
        })));
      body.append(tr);
      if (S.listErrors[i]) body.append(h("tr", null, h("td", { class: "err", colspan: ao ? 4 : 3, text: S.listErrors[i] })));
    });

    $("lists-table").replaceChildren(h("div", { class: "table-wrap" }, h("table", null,
      h("thead", null, h("tr", null,
        h("th", { text: t("col_address") }),
        h("th", { text: t("col_name") }),
        ao ? h("th", { text: t("col_open") }) : null,
        h("th"))),
      body)));
  }

  function addListRow() {
    if (!S.draft) return;
    S.draft[S.listTab].push({ Address: "", Name: "", IsOpen: S.listTab === "always_on" });
    markDirty();
    renderLists();
    const inputs = $("lists-table").querySelectorAll("input.mono");
    inputs[inputs.length - 1]?.focus();
  }

  async function saveList() {
    if (!S.draft) return;
    const key = S.listTab;
    const ao = key === "always_on";
    const errors = {};
    const seen = new Set();
    const clean = [];
    S.draft[key].forEach((row, i) => {
      const Address = (row.Address || "").trim();
      const Name = (row.Name || "").trim();
      if (!Address && !Name) return; // blank row: drop silently
      if (!isValidIpv4(Address)) { errors[i] = t("err_invalid_ip"); return; }
      if (seen.has(Address)) { errors[i] = t("err_dup_ip"); return; }
      seen.add(Address);
      clean.push({ Address, Name, IsOpen: ao ? !!row.IsOpen : false });
    });
    S.listErrors = errors;
    if (Object.keys(errors).length) {
      renderLists();
      toast(Object.values(errors)[0], "error");
      return;
    }
    await guarded($("lists-save"), async () => {
      await rpc(ao ? "SetAlwaysOn" : "SetWhiteList", clean);
      S.lists[key] = clean;
      S.draft[key] = clone(clean);
      S.dirty[key] = false;
      renderLists();
      toast(t("lists_saved"));
      pollStatus();
    });
  }

  // ---------------------------------------------------------------- sessions

  async function refreshSessions(quiet) {
    if (S.busy.sessions) return;
    S.busy.sessions = true;
    try {
      S.sessions = expect(await rpc("Sessions"), "Sessions");
      S.sessionsError = null;
    } catch (e) {
      S.sessionsError = errText(e);
      if (!quiet) fail(e);
    } finally {
      S.busy.sessions = false;
    }
    renderSessions();
  }

  function renderSessions() {
    const host = $("sessions-body");
    const nodes = [];
    if (S.sessionsError) nodes.push(h("div", { class: "form-error", text: S.sessionsError }));
    // Listener stations and session 0 (services) can't be kicked and are noise here.
    const list = (S.sessions || []).filter((s) => s.state !== "Listen" && s.id !== 0);
    const active = list.filter((s) => s.state === "Active").length;
    $("badge-sessions").hidden = active === 0;
    $("badge-sessions").textContent = active;

    if (!S.sessions && !S.sessionsError) nodes.push(h("div", { class: "empty", text: t("loading") }));
    else if (!list.length) nodes.push(h("div", { class: "empty", text: t("no_sessions") }));
    else {
      const stateTag = (s) => h("span", { class: "tag " + (s === "Active" ? "ok" : s === "Disconnected" ? "warn" : ""), text: s });
      nodes.push(h("div", { class: "table-wrap" }, h("table", null,
        h("thead", null, h("tr", null, ...["col_id", "col_user", "col_client", "col_client_addr", "col_state", "col_station"].map((k) => h("th", { text: t(k) })), h("th"))),
        h("tbody", null, list.map((s) => {
          const who = s.user ? (s.domain ? `${s.domain}\\${s.user}` : s.user) : "—";
          return h("tr", null,
            h("td", { class: "mono", text: s.id }),
            h("td", { text: who }),
            h("td", { text: s.client_name || "—" }),
            h("td", { class: "mono", dir: "ltr", text: s.client_address || "—" }),
            h("td", null, stateTag(s.state)),
            h("td", { class: "mono", text: s.win_station || "—" }),
            h("td", { class: "actions" },
              h("button", { class: "btn small", text: t("disconnect"), onclick: (e) => kick(e.currentTarget, s, who, false) }),
              h("button", { class: "btn danger small", text: t("logoff"), onclick: (e) => kick(e.currentTarget, s, who, true) })));
        })))));
    }
    host.replaceChildren(...nodes);
  }

  async function kick(btn, s, who, logoff) {
    const r = await modal({
      title: t(logoff ? "kick_logoff_title" : "kick_disconnect_title"),
      body: t(logoff ? "kick_logoff_body" : "kick_disconnect_body", who === "—" ? `#${s.id}` : who),
      danger: logoff,
    });
    if (!r.ok) return;
    await guarded(btn, async () => {
      await rpc("Kick", { id: s.id, logoff });
      toast(t("kicked_ok"));
      await refreshSessions(true);
    });
  }

  // ---------------------------------------------------------------- bans

  async function refreshBans(quiet) {
    if (S.busy.bans) return;
    S.busy.bans = true;
    try {
      S.bans = expect(await rpc("Bans"), "Bans");
      S.bansError = null;
    } catch (e) {
      S.bansError = errText(e);
      if (!quiet) fail(e);
    } finally {
      S.busy.bans = false;
    }
    renderBans();
  }

  function renderBans() {
    const bfOff = S.settings && S.settings.BruteForce && !S.settings.BruteForce.enabled;
    $("bans-note").replaceChildren(...(bfOff ? [banner("info", "ℹ", t("bf_title"), t("bf_off_note"))] : []));

    const nodes = [];
    if (S.bansError) nodes.push(h("div", { class: "form-error", text: S.bansError }));
    const list = S.bans || [];
    if (!S.bans && !S.bansError) nodes.push(h("div", { class: "empty", text: t("loading") }));
    else if (!list.length) nodes.push(h("div", { class: "empty", text: t("no_bans") }));
    else {
      nodes.push(h("div", { class: "table-wrap" }, h("table", null,
        h("thead", null, h("tr", null, ...["col_ip", "col_reason", "col_failures", "col_banned_at", "col_until"].map((k) => h("th", { text: t(k) })), h("th"))),
        h("tbody", null, list.map((b) => h("tr", null,
          h("td", { class: "mono", dir: "ltr", text: b.ip }),
          h("td", { text: b.reason || "—" }),
          h("td", { text: b.failures }),
          h("td", { text: fmtTime(b.banned_at) }),
          h("td", null, b.until ? fmtTime(b.until) : h("span", { class: "tag bad", text: t("permanent") })),
          h("td", { class: "actions" }, h("button", { class: "btn small", text: t("unban"), onclick: (e) => unban(e.currentTarget, b.ip) }))))))));
    }
    $("bans-body").replaceChildren(...nodes);
  }

  async function unban(btn, ip) {
    await guarded(btn, async () => {
      await rpc("Unban", { ip });
      toast(t("unbanned_ok", ip));
      await refreshBans(true);
      pollStatus();
    });
  }

  async function submitBan(ev) {
    ev.preventDefault();
    const input = $("ban-ip");
    const ip = input.value.trim();
    if (!isValidIpv4(ip)) {
      input.classList.add("invalid");
      toast(t("err_invalid_ip"), "error");
      return;
    }
    input.classList.remove("invalid");
    await guarded(ev.submitter, async () => {
      await rpc("Ban", { ip });
      input.value = "";
      toast(t("banned_ok", ip));
      await refreshBans(true);
      pollStatus();
    });
  }

  // ---------------------------------------------------------------- settings

  async function enterSettings() {
    showFormError("set-error", null);
    $("set-outcome").hidden = true;
    const s = await loadSettings();
    fillSettings(s);
  }

  function fillSettings(s) {
    $("set-language").value = s.Language === "en" ? "en" : "he";
    $("set-range").value = s.LocalNetworkRange || "";
    $("set-range").classList.remove("invalid");
    $("set-default").value = s.DefaultState || "CloseRdp";
    $("set-suppress").checked = !!s.SuppressInternetWarning;
    const bf = s.BruteForce || {};
    $("bf-enabled").checked = !!bf.enabled;
    $("bf-threshold").value = bf.threshold ?? 5;
    $("bf-window").value = bf.window_minutes ?? 10;
    $("bf-ban").value = bf.ban_minutes ?? 60;
    const tg = s.Telegram || {};
    $("tg-enabled").checked = !!tg.enabled;
    $("tg-token").value = tg.bot_token || "";
    $("tg-chats").value = (tg.allowed_chat_ids || []).join(", ");
    $("tg-notify-sessions").checked = !!tg.notify_sessions;
    $("tg-notify-bans").checked = !!tg.notify_bans;
  }

  /** Overlay the form onto `base` (a fresh GetSettings) so unknown fields survive. */
  function readSettingsForm(base) {
    const s = clone(base);
    const int = (id, min) => {
      const raw = $(id).value.trim();
      const n = Number(raw);
      if (raw === "" || !Number.isInteger(n) || n < min || n > 4294967295) {
        throw new Error(t("err_number", $(id).closest(".field")?.querySelector(".label")?.textContent || id));
      }
      return n;
    };
    const range = $("set-range").value.trim();
    $("set-range").classList.toggle("invalid", !isValidLocalRange(range));
    if (!isValidLocalRange(range)) throw new Error(t("err_range"));

    const chatsRaw = $("tg-chats").value.split(/[\s,]+/).filter(Boolean);
    if (!chatsRaw.every((c) => /^-?\d+$/.test(c) && Number.isSafeInteger(Number(c)))) throw new Error(t("err_chat_ids"));
    const token = $("tg-token").value.trim();
    if ($("tg-enabled").checked && !token) throw new Error(t("err_tg_token"));

    s.Language = $("set-language").value;
    s.LocalNetworkRange = range;
    s.DefaultState = $("set-default").value;
    s.SuppressInternetWarning = $("set-suppress").checked;
    s.BruteForce = {
      ...(s.BruteForce || {}),
      enabled: $("bf-enabled").checked,
      threshold: int("bf-threshold", 1),
      window_minutes: int("bf-window", 1),
      ban_minutes: int("bf-ban", 0),
    };
    s.Telegram = {
      ...(s.Telegram || {}),
      enabled: $("tg-enabled").checked,
      bot_token: token,
      allowed_chat_ids: [...new Set(chatsRaw.map(Number))],
      notify_sessions: $("tg-notify-sessions").checked,
      notify_bans: $("tg-notify-bans").checked,
    };
    return s;
  }

  /** Validate, confirm risky choices, save. Resolves true when saved. */
  async function saveSettings() {
    showFormError("set-error", null);
    const base = expect(await rpc("GetSettings"), "Settings");
    let s;
    try {
      s = readSettingsForm(base);
    } catch (e) {
      showFormError("set-error", errText(e));
      return false;
    }
    if (s.DefaultState === "RemoteSystems" && base.DefaultState !== "RemoteSystems") {
      const r = await modal({ title: t("default_remote_title"), body: t("default_remote_body"), danger: true });
      if (!r.ok) return false;
    }
    await rpc("SetSettings", s);
    S.settings = s;
    setLang(s.Language);
    toast(t("settings_saved"));
    return true;
  }

  async function applyDefaultNow() {
    await guarded($("set-apply-default"), async () => {
      $("set-outcome").hidden = true;
      const target = $("set-default").value;
      if (target === "CloseRdp" || target === "WhiteList") {
        const lists = await fetchLists();
        if (target === "CloseRdp" && !lists.always_on.some((c) => c.IsOpen && isValidIpv4(c.Address))) {
          const r = await modal({ title: t("lockout_title"), body: t("default_close_body"), danger: true });
          if (!r.ok) return;
        }
        if (target === "WhiteList" && lists.white_list.length === 0) {
          const r = await modal({ title: t("wl_empty_title"), body: t("default_wl_empty_body") });
          if (!r.ok) return;
        }
      }
      if (!(await saveSettings())) return;
      const outcome = expect(await rpc("ApplyDefaultNow"), "ApplyDefault");
      const el = $("set-outcome");
      el.textContent = t("outcome_" + outcome);
      el.hidden = false;
      pollStatus();
    });
  }

  async function uninstallService() {
    const r = await modal({ title: t("svc_uninstall_title"), body: t("svc_uninstall_body"), ok: t("svc_uninstall"), danger: true });
    if (!r.ok) return;
    await guarded($("svc-uninstall"), async () => {
      await invoke("service_uninstall");
      toast(t("svc_uninstalled"), "warn");
      await checkService();
    });
  }

  // ---------------------------------------------------------------- diagnostics

  async function refreshDiag() {
    try {
      S.diag = expect(await rpc("Diagnostics"), "Diagnostics");
      S.diagError = null;
    } catch (e) {
      S.diagError = errText(e);
      fail(e);
    }
    renderDiag();
  }

  function tri(v, goodWhenTrue = true) {
    if (v == null) return h("span", { class: "tag warn", text: t("ind_unknown") });
    const good = v === goodWhenTrue;
    return h("span", { class: "tag " + (good ? "ok" : "bad"), text: t(v ? "yes" : "no") });
  }

  function openTag(v, listEmpty = false) {
    if (v === true) return h("span", { class: "tag ok", text: t("ind_on") });
    if (v === false) return h("span", { class: "tag", text: t("ind_off") });
    return h("span", { class: "tag warn", text: listEmpty ? t("ind_empty") : t("ind_mixed") });
  }

  function kv(pairs) {
    return h("dl", { class: "kv" }, pairs.filter(Boolean).flatMap(([k, v]) => [h("dt", { text: k }), h("dd", null, v)]));
  }

  function renderDiag() {
    const host = $("diag-body");
    if (S.diagError && !S.diag) {
      host.replaceChildren(h("div", { class: "card" }, h("div", { class: "form-error", text: S.diagError })));
      return;
    }
    const d = S.diag;
    if (!d) { host.replaceChildren(h("div", { class: "card empty", text: t("loading") })); return; }
    const r = d.state || {};
    const persisted = d.persisted_scope
      ? (SCOPES.includes(d.persisted_scope) ? `${scopeName(d.persisted_scope)} (${d.persisted_scope})` : d.persisted_scope)
      : t("none");

    const rules = d.rules || [];
    const rulesTable = rules.length
      ? h("div", { class: "table-wrap" }, h("table", null,
          h("thead", null, h("tr", null, ...["col_rule", "col_enabled", "col_protocol", "col_ports", "col_remote", "col_group"].map((k) => h("th", { text: t(k) })))),
          h("tbody", null, rules.map((ru) => h("tr", null,
            h("td", { class: "nowrap", text: ru.name }),
            h("td", null, tri(ru.enabled)),
            h("td", { text: ru.protocol }),
            h("td", { class: "mono", dir: "ltr", text: ru.local_ports }),
            h("td", { class: "mono wrap-any", dir: "ltr", text: ru.remote_addresses || "*" }),
            h("td", { dir: "ltr", text: ru.grouping || "—" }))))))
      : h("div", { class: "empty", text: t("no_rules") });

    host.replaceChildren(
      ...[d.error && banner("warn", "⚠", t("diag_error"), d.error),
        S.diagError && banner("danger", "⚠", t("error"), S.diagError)].filter(Boolean),
      h("div", { class: "grid2" },
        h("div", { class: "card" }, h("h2", { text: t("diag_summary") }), kv([
          [t("lamp_role"), tri(r.is_role_active)],
          [t("lamp_always_on"), openTag(r.open_for_always_on, !r.has_always_on)],
          [t("lamp_whitelist"), openTag(r.open_for_whitelist, !r.has_whitelist)],
          [t("lamp_local_wl"), openTag(r.open_for_local_and_whitelist)],
          [t("lamp_local"), openTag(r.open_for_local)],
          [t("lamp_all"), openTag(r.open_for_all)],
          [t("diag_persisted"), persisted],
          [t("diag_local_range"), h("span", { class: "mono", dir: "ltr", text: d.local_range || t("none") })],
        ])),
        h("div", { class: "card" }, h("h2", { text: t("diag_server") }), kv([
          [t("diag_rdp_enabled"), tri(d.rdp_enabled)],
          [t("diag_nla"), tri(d.nla_required)],
          [t("diag_port"), h("span", { class: "mono", text: String(r.port ?? "?") })],
          [t("diag_fallback"), tri(!!r.port_fallback, false)],
          [t("diag_port_listening"), tri(d.port_listening)],
        ]))),
      h("div", { class: "card" }, h("h2", { text: t("diag_rules") }), rulesTable),
    );
  }

  // ---------------------------------------------------------------- logs

  async function refreshLogs(scrollToEnd) {
    try {
      S.logs = expect(await rpc("Logs", { lines: 300 }), "Logs");
      S.logsError = null;
    } catch (e) {
      S.logsError = errText(e);
      fail(e);
    }
    renderLogs(scrollToEnd);
  }

  function renderLogs(scrollToEnd) {
    const box = $("logs-body");
    const q = $("logs-filter").value.trim().toLowerCase();
    const lines = (S.logs || []).filter((l) => !q || l.toLowerCase().includes(q));
    const nodes = [];
    if (S.logsError) nodes.push(h("div", { class: "logline lvl-ERROR", text: S.logsError }));
    if (!lines.length && !S.logsError) nodes.push(h("div", { class: "empty", text: S.logs ? t("logs_empty") : t("loading") }));
    for (const line of lines) {
      // "2026-12-17 13:43:00.123 [INFO] message"
      const m = /^(\S+ \S+) \[(\w+)\] ?(.*)$/s.exec(line);
      nodes.push(m
        ? h("div", { class: `logline lvl-${m[2]}` }, h("span", { class: "ts", text: m[1] + " " }), `[${m[2]}] ${m[3]}`)
        : h("div", { class: "logline", text: line }));
    }
    box.replaceChildren(...nodes);
    if (scrollToEnd) box.scrollTop = box.scrollHeight;
  }

  // ---------------------------------------------------------------- wiring

  function bind() {
    document.querySelectorAll(".nav-item").forEach((b) => b.addEventListener("click", () => show(b.dataset.view)));

    $("gate-install").addEventListener("click", () => gateAction("install"));
    $("gate-start").addEventListener("click", () => gateAction("start"));
    $("gate-retry").addEventListener("click", () => checkService());

    $("home-form").addEventListener("submit", submitOpen);
    $("open-later").addEventListener("change", (e) => {
      const input = $("open-start");
      input.hidden = !e.target.checked;
      if (e.target.checked && !input.value) {
        const d = new Date(Date.now() + 60 * 60_000);
        d.setSeconds(0, 0);
        const local = new Date(d.getTime() - d.getTimezoneOffset() * 60_000);
        input.value = local.toISOString().slice(0, 16);
      }
    });
    $("win-skip").addEventListener("click", skipCountdown);
    $("win-cancel").addEventListener("click", cancelWindow);
    $("lockdown-btn").addEventListener("click", lockdown);

    document.querySelectorAll("#lists-tabs .tab").forEach((b) => b.addEventListener("click", () => {
      S.listTab = b.dataset.list;
      S.listErrors = {};
      renderLists();
    }));
    $("lists-add").addEventListener("click", addListRow);
    $("lists-save").addEventListener("click", saveList);
    $("lists-reload").addEventListener("click", async () => {
      if (anyDirty()) {
        const r = await modal({ title: t("discard_title"), body: t("discard_body") });
        if (!r.ok) return;
      }
      await reloadLists();
    });

    $("ban-form").addEventListener("submit", submitBan);

    $("set-save").addEventListener("click", () => guarded($("set-save"), saveSettings));
    $("settings-form").addEventListener("submit", (e) => e.preventDefault());
    $("set-apply-default").addEventListener("click", applyDefaultNow);
    $("set-range").addEventListener("input", (e) => e.target.classList.toggle("invalid", !isValidLocalRange(e.target.value)));
    $("tg-show").addEventListener("click", (e) => {
      const input = $("tg-token");
      const reveal = input.type === "password";
      input.type = reveal ? "text" : "password";
      e.currentTarget.dataset.i18n = reveal ? "hide" : "show";
      e.currentTarget.textContent = t(e.currentTarget.dataset.i18n);
    });
    $("svc-uninstall").addEventListener("click", uninstallService);

    $("diag-refresh").addEventListener("click", (e) => guarded(e.currentTarget, refreshDiag));
    $("logs-refresh").addEventListener("click", (e) => guarded(e.currentTarget, () => refreshLogs(true)));
    $("logs-filter").addEventListener("input", () => renderLogs(false));

    document.addEventListener("visibilitychange", () => {
      if (!document.hidden && !S.gate) pollStatus();
    });

    // Last-resort net: anything that slips past local handlers still reaches the user.
    window.addEventListener("unhandledrejection", (e) => fail(e.reason));
    window.addEventListener("error", (e) => fail(e.message));
  }

  // One heartbeat drives every refresh; nothing polls while the window is hidden in the tray.
  let tick = 0;
  function heartbeat() {
    tick++;
    if (document.hidden) return;
    if (S.gate) {
      if (tick % 3 === 0) checkService();
      return;
    }
    if (S.view === "home") {
      renderCountdown();
      pollStatus();
    } else if (tick % 5 === 0) {
      pollStatus(); // keeps badges and the lockdown state fresh
    }
    if (S.view === "sessions" && tick % 3 === 0) refreshSessions(true);
    if (S.view === "bans" && tick % 5 === 0) refreshBans(true);
  }

  async function boot() {
    setLang(S.lang, true);
    bind();
    if (!tauri?.core?.invoke) {
      setTopBanner("tauri", banner("danger", "⚠", t("error"), t("err_no_tauri")));
      enterGate(null, t("err_no_tauri"));
      return;
    }
    await checkService();
    setInterval(heartbeat, 1000);
  }

  document.addEventListener("DOMContentLoaded", boot);
})();
