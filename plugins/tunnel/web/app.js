"use strict";

(function () {
  const api = window.openidea;

  /**
   * Shorthand for `document.getElementById`.
   */
  const byId = (id) => document.getElementById(id);

  const els = {
    forwardOpen: byId("forward-open"),
    stopAll: byId("stop-all"),
    summary: byId("summary"),
    form: byId("forward-form"),
    target: byId("target"),
    provider: byId("provider"),
    submit: byId("forward-submit"),
    cancel: byId("forward-cancel"),
    error: byId("add-error"),
    note: byId("provider-note"),
    detected: byId("detected"),
    chips: byId("detected-chips"),
    unavailable: byId("unavailable"),
    empty: byId("empty"),
    emptyForward: byId("empty-forward"),
    tableWrap: byId("table-wrap"),
    rows: byId("rows"),
  };

  const STATUS_TEXT = { starting: "Starting", live: "Live", failed: "Failed", stopped: "Stopped" };

  /**
   * Project root this page shows: taken from every `state` with `window: true` (posted to
   * this window alone). Until it is known, and for other roots, messages are ignored.
   */
  let project = null;

  /**
   * Whether a `state` for this project has arrived (the empty state waits for it).
   */
  let received = false;

  /**
   * Latest state from the plugin.
   */
  let state = { tunnels: [], providers: [], lastProvider: null, detected: [] };

  /**
   * Id of the selected tunnel row, kept across state updates.
   */
  let selectedId = null;

  /**
   * True while an `add` request waits for its `add-result`.
   */
  let pendingAdd = false;

  /**
   * Fingerprint of the rendered provider options, to rebuild the select only on change.
   */
  let providersKey = "";

  /**
   * Sends a JSON message to the plugin's code.
   */
  function send(message) {
    if (api && typeof api.postMessage === "function") {
      api.postMessage(JSON.stringify(message));
    }
  }

  /**
   * Creates an element. Text goes through `textContent`, never HTML.
   */
  function el(tag, props, children) {
    const node = document.createElement(tag);
    for (const [key, value] of Object.entries(props || {})) {
      if (key === "text") {
        node.textContent = value;
      } else if (key === "class") {
        node.className = value;
      } else if (key === "dataset") {
        Object.assign(node.dataset, value);
      } else {
        node.setAttribute(key, value);
      }
    }
    node.append(...(children || []));
    return node;
  }

  /**
   * Creates a button whose focus survives re-rendering through `focusKey`.
   */
  function button(label, focusKey, onClick, extraClass) {
    const node = el("button", { type: "button", text: label, dataset: { focusKey } });
    if (extraClass) {
      node.className = extraClass;
    }
    node.addEventListener("click", onClick);
    return node;
  }

  /**
   * Whether a tunnel is starting or live (can be stopped).
   */
  function isActive(tunnel) {
    return tunnel.status === "starting" || tunnel.status === "live";
  }

  /**
   * Parses a message from the plugin; returns null for anything that is not a JSON object.
   */
  function parse(data) {
    if (data && typeof data === "object") {
      return data;
    }
    if (typeof data !== "string") {
      return null;
    }
    try {
      const value = JSON.parse(data);
      return value && typeof value === "object" ? value : null;
    } catch (_error) {
      return null;
    }
  }

  /**
   * Handles `state` and `add-result` messages for this page's project.
   */
  function onMessage(data) {
    const message = parse(data);
    if (!message || typeof message.project !== "string") {
      return;
    }
    if (message.op === "state") {
      if (message.window === true) {
        if (project !== null && message.project !== project) {
          forgetProject();
        }
        project = message.project;
      } else if (message.project !== project) {
        // Not addressed to this window: only an update of the project it shows counts.
        return;
      }
      received = true;
      state = {
        tunnels: Array.isArray(message.tunnels) ? message.tunnels : [],
        providers: Array.isArray(message.providers) ? message.providers : [],
        lastProvider: typeof message.lastProvider === "string" ? message.lastProvider : null,
        detected: validDetected(message.detected),
      };
      render();
    } else if (message.op === "add-result") {
      // A reply nobody waits for (form cancelled meanwhile) must not touch a newer form.
      if (message.project !== project || !pendingAdd) {
        return;
      }
      pendingAdd = false;
      if (message.error == null) {
        closeForm();
      } else {
        els.error.textContent = String(message.error);
        renderFormButtons();
        els.target.focus();
        els.target.select();
      }
    }
  }

  /**
   * Keeps well-formed listening ports: integer port 1..65535 and a string process name.
   */
  function validDetected(list) {
    if (!Array.isArray(list)) {
      return [];
    }
    return list.filter(
      (item) =>
        item && Number.isInteger(item.port) && item.port >= 1 && item.port <= 65535 && typeof item.process === "string",
    );
  }

  /**
   * Drops what belonged to the previous project when the window shows another one: its
   * selection and an `add` whose reply will never be for this page.
   */
  function forgetProject() {
    selectedId = null;
    pendingAdd = false;
    els.error.textContent = "";
  }

  /**
   * Renders everything from `state`, restoring focus to the same control afterwards.
   */
  function render() {
    const active = document.activeElement;
    const focusKey = active && active.dataset ? active.dataset.focusKey : undefined;

    renderToolbar();
    renderProviders();
    renderChips();
    renderTable();

    if (!focusKey) {
      return;
    }
    const target = document.querySelector(`[data-focus-key="${CSS.escape(focusKey)}"]`);
    if (target) {
      target.focus();
    } else if (focusKey.startsWith("chip:")) {
      // The focused chip's port is gone: keep focus in the form.
      els.target.focus();
    } else if (focusKey.startsWith("row:") || focusKey.startsWith("act:")) {
      // The focused control is gone (row removed or action changed): keep focus in the table.
      const row = (selectedId && rowById(selectedId)) || els.rows.querySelector("tr");
      (row || els.forwardOpen).focus();
    }
  }

  /**
   * Updates the summary and the Stop All button.
   */
  function renderToolbar() {
    const live = state.tunnels.filter((tunnel) => tunnel.status === "live").length;
    els.summary.textContent = `${live} live · ${state.tunnels.length} forwarded`;
    const disabled = !state.tunnels.some(isActive);
    if (disabled && document.activeElement === els.stopAll) {
      els.forwardOpen.focus();
    }
    els.stopAll.disabled = disabled;
  }

  /**
   * Providers that can be chosen in the form.
   */
  function availableProviders() {
    return state.providers.filter((provider) => provider.available);
  }

  /**
   * Updates the provider select, note and unavailable provider list.
   */
  function renderProviders() {
    const available = availableProviders();
    const key = JSON.stringify(available.map((provider) => [provider.id, provider.name]));
    if (key !== providersKey) {
      const previous = els.provider.value;
      els.provider.replaceChildren(
        ...available.map((provider) => el("option", { value: String(provider.id), text: String(provider.name) })),
      );
      const ids = available.map((provider) => String(provider.id));
      if (ids.includes(previous)) {
        els.provider.value = previous;
      } else if (ids.includes(state.lastProvider)) {
        els.provider.value = state.lastProvider;
      }
      providersKey = key;
    }
    els.provider.disabled = available.length === 0;
    renderNote();
    renderUnavailable();
    renderFormButtons();
  }

  /**
   * Shows the chosen provider's note.
   */
  function renderNote() {
    const chosen = state.providers.find((provider) => String(provider.id) === els.provider.value);
    els.note.textContent = chosen && chosen.note ? String(chosen.note) : "";
  }

  /**
   * Lists unavailable providers with their reason and fix buttons.
   */
  function renderUnavailable() {
    const items = state.providers
      .filter((provider) => !provider.available)
      .map((provider) => {
        const name = String(provider.name);
        const fixes = Array.isArray(provider.fixes) ? provider.fixes : [];
        const actions = fixes
          .filter((fix) => fix === "permissions" || fix === "install")
          .map((fix) =>
            button(
              fix === "permissions" ? "Open Permissions" : `Install ${name} CLI`,
              `fix:${provider.id}:${fix}`,
              () => send({ op: "fix", provider: provider.id, fix }),
              "link-button",
            ),
          );
        const reason = provider.reason ? `${name}: ${provider.reason}` : `${name} is unavailable.`;
        return el("li", null, [el("span", { text: reason }), ...actions]);
      });
    els.unavailable.replaceChildren(...items);
  }

  /**
   * Renders the "Listening now" chips; only while the form is open and the list is not empty.
   */
  function renderChips() {
    const chips = els.form.hidden ? [] : state.detected.map(renderChip);
    els.detected.hidden = chips.length === 0;
    els.chips.replaceChildren(...chips);
  }

  /**
   * Creates one chip: a button that fills the target field with the port.
   */
  function renderChip(item) {
    const port = String(item.port);
    const chip = el(
      "button",
      {
        type: "button",
        class: "chip",
        title: `Forward port ${port} (${item.process})`,
        dataset: { focusKey: `chip:${port}` },
      },
      [el("span", { class: "mono", text: port }), el("span", { class: "chip-process", text: item.process })],
    );
    chip.addEventListener("click", () => {
      els.target.value = port;
      els.error.textContent = "";
      els.target.focus();
    });
    return chip;
  }

  /**
   * Disables Forward while a request is pending or no provider is available.
   */
  function renderFormButtons() {
    els.submit.disabled = pendingAdd || availableProviders().length === 0;
  }

  /**
   * The table row of a tunnel id, if rendered.
   */
  function rowById(id) {
    return els.rows.querySelector(`tr[data-id="${CSS.escape(id)}"]`);
  }

  /**
   * Renders the table or the empty state.
   */
  function renderTable() {
    const tunnels = state.tunnels;
    if (selectedId && !tunnels.some((tunnel) => tunnel.id === selectedId)) {
      selectedId = null;
    }
    els.empty.hidden = !received || tunnels.length > 0;
    els.tableWrap.hidden = tunnels.length === 0;
    els.rows.replaceChildren(...tunnels.map(renderRow));
  }

  /**
   * Creates a grid cell.
   */
  function cell(props, children) {
    return el("td", { role: "gridcell", ...props }, children);
  }

  /**
   * Renders one tunnel row.
   */
  function renderRow(tunnel) {
    const id = String(tunnel.id);
    const live = tunnel.status === "live" && typeof tunnel.url === "string";
    const row = el("tr", {
      role: "row",
      tabindex: "0",
      "aria-selected": String(id === selectedId),
      dataset: { id, focusKey: `row:${id}` },
    });

    let address;
    if (live && /^https?:\/\//i.test(tunnel.url)) {
      const link = el("a", { href: tunnel.url, class: "mono", text: tunnel.url, dataset: { focusKey: `act:${id}:link` } });
      link.addEventListener("click", (event) => {
        event.preventDefault();
        send({ op: "open", id });
      });
      link.addEventListener("auxclick", (event) => event.preventDefault());
      address = cell(null, [link]);
    } else if (live) {
      address = cell({ class: "mono", text: tunnel.url });
    } else {
      const reason = tunnel.reason == null ? "" : String(tunnel.reason);
      address = cell(null, [el("span", { class: "reason", title: reason, text: reason })]);
    }

    const status = String(tunnel.status);
    const statusCell = cell(null, [
      el("span", { class: `status status-${status}` }, [
        el("span", { class: "dot", "aria-hidden": "true" }),
        el("span", { text: STATUS_TEXT[status] || status }),
      ]),
    ]);

    const actions = [];
    if (live) {
      actions.push(button("Copy", `act:${id}:copy`, () => send({ op: "copy", id })));
    }
    if (isActive(tunnel)) {
      actions.push(button("Stop", `act:${id}:stop`, () => send({ op: "stop", id })));
    }
    if (tunnel.status === "stopped") {
      actions.push(button("Start", `act:${id}:start`, () => send({ op: "start", id })));
    }
    if (tunnel.status === "failed") {
      actions.push(button("Retry", `act:${id}:start`, () => send({ op: "start", id })));
    }
    actions.push(button("Remove", `act:${id}:remove`, () => send({ op: "remove", id })));

    row.append(
      cell({ text: String(tunnel.name) }),
      cell({ class: "mono", text: String(tunnel.target) }),
      address,
      cell({ text: String(tunnel.providerName || tunnel.provider) }),
      cell({ text: String(tunnel.visibility || "") }),
      statusCell,
      cell({ class: "actions" }, actions),
    );
    return row;
  }

  /**
   * Selects a row by tunnel id.
   */
  function select(id) {
    selectedId = id;
    for (const row of els.rows.querySelectorAll("tr")) {
      row.setAttribute("aria-selected", String(row.dataset.id === id));
    }
  }

  /**
   * Asks the plugin to open a tunnel's URL when it is live.
   */
  function openIfLive(id) {
    const tunnel = state.tunnels.find((candidate) => candidate.id === id);
    if (tunnel && tunnel.status === "live") {
      send({ op: "open", id });
    }
  }

  /**
   * The tunnel row an event happened in.
   */
  function rowOf(event) {
    const row = event.target.closest("tr[data-id]");
    return row && els.rows.contains(row) ? row : null;
  }

  els.rows.addEventListener("click", (event) => {
    const row = rowOf(event);
    if (row) {
      select(row.dataset.id);
    }
  });

  els.rows.addEventListener("dblclick", (event) => {
    const row = rowOf(event);
    if (row && !event.target.closest("button, a")) {
      openIfLive(row.dataset.id);
    }
  });

  els.rows.addEventListener("keydown", (event) => {
    const row = rowOf(event);
    if (!row || event.target !== row) {
      return;
    }
    if (event.key === "Enter") {
      event.preventDefault();
      openIfLive(row.dataset.id);
    } else if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      const next = event.key === "ArrowDown" ? row.nextElementSibling : row.previousElementSibling;
      if (next) {
        event.preventDefault();
        select(next.dataset.id);
        next.focus();
      }
    }
  });

  /**
   * Shows the Forward a Port form and refreshes the provider list.
   */
  function openForm() {
    els.form.hidden = false;
    els.error.textContent = "";
    send({ op: "snapshot" });
    send({ op: "detect" });
    renderChips();
    els.target.focus();
    els.target.select();
  }

  /**
   * Hides and resets the form.
   */
  function closeForm() {
    const hadFocus = els.form.contains(document.activeElement);
    els.form.hidden = true;
    renderChips();
    els.error.textContent = "";
    els.target.value = "";
    pendingAdd = false;
    renderFormButtons();
    if (hadFocus) {
      els.forwardOpen.focus();
    }
  }

  els.forwardOpen.addEventListener("click", openForm);
  els.emptyForward.addEventListener("click", openForm);
  els.cancel.addEventListener("click", closeForm);
  els.provider.addEventListener("change", renderNote);
  els.stopAll.addEventListener("click", () => send({ op: "stop-all" }));

  els.form.addEventListener("submit", (event) => {
    event.preventDefault();
    const target = els.target.value.trim();
    if (!target) {
      els.error.textContent = "Enter a port or URL.";
      els.target.focus();
      return;
    }
    if (pendingAdd || !els.provider.value) {
      return;
    }
    els.error.textContent = "";
    pendingAdd = true;
    renderFormButtons();
    send({ op: "add", target, provider: els.provider.value });
  });

  els.form.addEventListener("keydown", (event) => {
    if (event.key === "Escape") {
      event.preventDefault();
      closeForm();
    }
  });

  if (api && typeof api.onMessage === "function") {
    api.onMessage(onMessage);
  }
  render();
  send({ op: "snapshot" });
})();
