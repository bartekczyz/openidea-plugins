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

  /**
   * The details pane of the selected tunnel. Its controls are static, so focus and typed
   * text survive re-rendering.
   */
  const details = {
    pane: byId("details"),
    name: byId("d-name"),
    target: byId("d-target"),
    provider: byId("d-provider"),
    visibility: byId("d-visibility"),
    note: byId("d-note"),
    keepUrl: byId("d-keep-url"),
    autoStart: byId("d-auto-start"),
    error: byId("d-error"),
    notice: byId("d-notice"),
    remove: byId("d-remove"),
    outputEmpty: byId("d-output-empty"),
    output: byId("d-output"),
  };

  /**
   * The pane's text fields and their inline error lines, by update field.
   */
  const TEXT_FIELDS = {
    name: { input: details.name, error: byId("d-name-error") },
    target: { input: details.target, error: byId("d-target-error") },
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
   * Id of the tunnel the details pane shows; its per-tunnel state below resets when it changes.
   */
  let shownId = null;

  /**
   * Text fields whose input holds typed text the plugin has not accepted (kept on re-render).
   */
  let dirty = { name: false, target: false };

  /**
   * Text field values the plugin rejected, so blurring does not send them again.
   */
  let rejected = { name: null, target: null };

  /**
   * `update` requests waiting for their `update-result`, oldest first: `{ id, field, value, seq }`
   * (`seq`: `stateSeq` when it was sent).
   */
  let pendingUpdates = [];

  /**
   * Count of `state` messages applied, to tell whether one came after an update was sent.
   */
  let stateSeq = 0;

  /**
   * Output text last put into the output view; null forces a scroll to the bottom.
   */
  let shownOutput = null;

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
      stateSeq += 1;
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
    } else if (message.op === "update-result") {
      onUpdateResult(message);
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
    resetDetails();
  }

  /**
   * Renders everything from `state`, restoring focus to the same control afterwards.
   */
  function render() {
    const active = document.activeElement;
    const focusKey = active && active.dataset ? active.dataset.focusKey : undefined;
    const inDetails = details.pane.contains(active);

    renderToolbar();
    renderProviders();
    renderChips();
    renderTable();
    renderDetails();

    if (inDetails && details.pane.hidden) {
      // The shown tunnel is gone (removed): keep focus in the table.
      (els.rows.querySelector("tr") || els.forwardOpen).focus();
      return;
    }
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
    renderDetails();
  }

  /**
   * The selected tunnel, if it exists.
   */
  function selectedTunnel() {
    return state.tunnels.find((tunnel) => tunnel.id === selectedId) || null;
  }

  /**
   * The provider entry of a tunnel, if the plugin listed it.
   */
  function providerOf(tunnel) {
    return state.providers.find((provider) => String(provider.id) === String(tunnel.provider)) || null;
  }

  /**
   * Forgets the pane's per-tunnel state: typed text, errors, notice and pending updates.
   */
  function resetDetails() {
    shownId = null;
    dirty = { name: false, target: false };
    rejected = { name: null, target: null };
    pendingUpdates = [];
    shownOutput = null;
    for (const field of Object.values(TEXT_FIELDS)) {
      field.error.textContent = "";
    }
    details.error.textContent = "";
    details.notice.textContent = "";
  }

  /**
   * Shows the selected tunnel in the details pane, or hides the pane.
   */
  function renderDetails() {
    const tunnel = selectedTunnel();
    if (!tunnel) {
      if (shownId !== null) {
        resetDetails();
      }
      details.pane.hidden = true;
      return;
    }
    if (tunnel.id !== shownId) {
      resetDetails();
      shownId = tunnel.id;
    }
    details.pane.hidden = false;

    syncText("name", String(tunnel.name));
    syncText("target", String(tunnel.target));

    const current = String(tunnel.provider);
    const providers = state.providers
      .filter((provider) => provider.available || String(provider.id) === current)
      .map((provider) => [String(provider.id), String(provider.name)]);
    if (!providers.some(([id]) => id === current)) {
      providers.push([current, String(tunnel.providerName || current)]);
    }
    setOptions(details.provider, providers, current, isPending("provider"));

    const provider = providerOf(tunnel);
    const visibilities = provider && Array.isArray(provider.visibilities) ? provider.visibilities.map(String) : [];
    const visibility = String(tunnel.visibility || "");
    if (visibility && !visibilities.includes(visibility)) {
      visibilities.push(visibility);
    }
    setOptions(
      details.visibility,
      visibilities.map((value) => [value, value]),
      visibility,
      isPending("visibility"),
    );
    details.visibility.disabled = visibilities.length <= 1;
    details.note.textContent = provider && provider.note ? String(provider.note) : "";

    if (!isPending("keepUrl")) {
      details.keepUrl.checked = tunnel.keepUrl === true;
    }
    details.keepUrl.disabled = !(provider && provider.keepsUrl === true);
    if (!isPending("autoStart")) {
      details.autoStart.checked = tunnel.autoStart === true;
    }

    renderOutput(tunnel);
  }

  /**
   * Puts a tunnel's value into a text field unless it holds text the user typed or sent.
   */
  function syncText(field, value) {
    const input = TEXT_FIELDS[field].input;
    if (dirty[field] || isPending(field)) {
      return;
    }
    if (input.value !== value) {
      input.value = value;
    }
  }

  /**
   * Fills a select with `[value, label]` options (rebuilt only when they change) and picks
   * `value`, unless `keep` (a change of it is pending) and the chosen option still exists.
   */
  function setOptions(select, options, value, keep) {
    const chosen = select.value;
    const key = JSON.stringify(options);
    if (select.dataset.options !== key) {
      select.replaceChildren(...options.map(([optionValue, label]) => el("option", { value: optionValue, text: label })));
      select.dataset.options = key;
    }
    if (keep && options.some(([optionValue]) => optionValue === chosen)) {
      select.value = chosen;
    } else if (select.value !== value) {
      select.value = value;
    }
  }

  /**
   * Shows the output lines, staying at the bottom when the view was scrolled there.
   */
  function renderOutput(tunnel) {
    const lines = Array.isArray(tunnel.output) ? tunnel.output.map(String) : [];
    const text = lines.join("\n");
    const out = details.output;
    const atBottom = shownOutput === null || out.scrollTop + out.clientHeight >= out.scrollHeight - 4;
    details.outputEmpty.hidden = lines.length > 0;
    out.hidden = lines.length === 0;
    if (text === shownOutput) {
      return;
    }
    out.textContent = text;
    shownOutput = text;
    if (atBottom) {
      out.scrollTop = out.scrollHeight;
    }
  }

  /**
   * Whether an update of a field of the shown tunnel waits for its result.
   */
  function isPending(field) {
    return pendingUpdates.some((request) => request.id === shownId && request.field === field);
  }

  /**
   * Sends an update of one field of the shown tunnel.
   */
  function sendUpdate(field, value) {
    pendingUpdates.push({ id: shownId, field, value, seq: stateSeq });
    details.error.textContent = "";
    details.notice.textContent = "";
    send({ op: "update", id: shownId, [field]: value });
  }

  /**
   * Commits a text field (Enter or blur) unless its value is the current or a rejected one.
   */
  function commitText(field) {
    const tunnel = selectedTunnel();
    if (!tunnel || tunnel.id !== shownId) {
      return;
    }
    const { input, error } = TEXT_FIELDS[field];
    const value = input.value.trim();
    if (value === String(tunnel[field])) {
      dirty[field] = false;
      rejected[field] = null;
      error.textContent = "";
      input.value = value;
      return;
    }
    const waiting = pendingUpdates.some(
      (request) => request.id === shownId && request.field === field && request.value === value,
    );
    if (waiting || value === rejected[field]) {
      return;
    }
    sendUpdate(field, value);
  }

  /**
   * Puts the tunnel's value back into a text field (Esc) and drops its error.
   */
  function revertText(field) {
    const tunnel = selectedTunnel();
    if (!tunnel) {
      return;
    }
    const { input, error } = TEXT_FIELDS[field];
    dirty[field] = false;
    rejected[field] = null;
    error.textContent = "";
    input.value = String(tunnel[field]);
    input.select();
  }

  /**
   * Sends a changed select or checkbox value; nothing when it is the current one.
   */
  function changeField(field, value) {
    const tunnel = selectedTunnel();
    if (!tunnel || tunnel.id !== shownId) {
      return;
    }
    const current = typeof value === "boolean" ? tunnel[field] === true : String(tunnel[field]);
    if (value !== current) {
      sendUpdate(field, value);
    }
  }

  /**
   * Handles the reply to an `update`: an error stays next to its field, a notice in the pane.
   */
  function onUpdateResult(message) {
    if (message.project !== project) {
      return;
    }
    const index = pendingUpdates.findIndex((request) => request.id === message.id);
    if (index < 0 || message.id !== shownId) {
      return;
    }
    const [request] = pendingUpdates.splice(index, 1);
    const error = message.error == null ? null : String(message.error);
    const text = TEXT_FIELDS[request.field];
    if (text) {
      text.error.textContent = error || "";
      rejected[request.field] = error ? request.value : null;
      if (!error && text.input.value.trim() === request.value) {
        dirty[request.field] = false;
      }
    } else if (error) {
      details.error.textContent = error;
    }
    if (!error && message.notice != null) {
      details.notice.textContent = String(message.notice);
    }
    // After an error the state is the tunnel's unchanged value; after a success it is
    // current only when a state came after the request (else the next state shows it, and
    // rendering now would flash the old value).
    if (error || stateSeq > request.seq) {
      renderDetails();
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

  for (const [field, { input }] of Object.entries(TEXT_FIELDS)) {
    input.addEventListener("input", () => {
      dirty[field] = true;
    });
    input.addEventListener("blur", () => commitText(field));
    input.addEventListener("keydown", (event) => {
      if (event.key === "Enter") {
        event.preventDefault();
        commitText(field);
      } else if (event.key === "Escape") {
        event.preventDefault();
        revertText(field);
      }
    });
  }
  details.provider.addEventListener("change", () => changeField("provider", details.provider.value));
  details.visibility.addEventListener("change", () => changeField("visibility", details.visibility.value));
  details.keepUrl.addEventListener("change", () => changeField("keepUrl", details.keepUrl.checked));
  details.autoStart.addEventListener("change", () => changeField("autoStart", details.autoStart.checked));
  details.remove.addEventListener("click", () => {
    if (shownId !== null) {
      send({ op: "remove", id: shownId });
    }
  });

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
