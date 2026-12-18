"use strict";

(function () {
  const api = window.openidea;

  /**
   * Shorthand for `document.getElementById`.
   */
  const byId = (id) => document.getElementById(id);

  const els = {
    toolbar: document.querySelector(".toolbar"),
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
    suggestPopup: byId("suggest-popup"),
    suggest: byId("suggest"),
    suggestMore: byId("suggest-more"),
    unavailable: byId("unavailable"),
    list: byId("list"),
    empty: byId("empty"),
    emptyForward: byId("empty-forward"),
    emptyProviders: byId("empty-providers"),
    aboutOpen: byId("about-open"),
    about: byId("about"),
    aboutProviders: byId("about-providers"),
    aboutVisibilities: byId("about-visibilities"),
    table: byId("tunnels"),
    rows: byId("rows"),
  };

  /**
   * The inline editor of the expanded tunnel: one static table row moved under that tunnel's
   * row (never recreated), so focus and typed text survive re-rendering.
   */
  const editor = {
    row: byId("editor"),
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
    outputSection: byId("d-output-section"),
    outputEmpty: byId("d-output-empty"),
    output: byId("d-output"),
  };

  /**
   * The editor's text fields and their inline error lines, by update field.
   */
  const TEXT_FIELDS = {
    name: { input: editor.name, error: byId("d-name-error") },
    target: { input: editor.target, error: byId("d-target-error") },
  };

  /**
   * What a tunnel is: the empty state and the About popover both start with it.
   */
  const INTRO =
    "A tunnel gives a port on this machine, like your dev server on 5173, an HTTPS address others can open: a teammate, a webhook, your phone.";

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
   * Id of the tunnel the editor shows; its per-tunnel state below resets when it changes.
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
   * Whether the user asked for the port suggestions (focus or typing in the target field);
   * they show only while the form is open, the detect reply has come and some match.
   */
  let suggestOpen = false;

  /**
   * True from opening the form until the next `state` (the `detect` reply), so suggestions
   * from an older detection do not flash.
   */
  let detectPending = false;

  /**
   * Port of the active (highlighted) suggestion, null for none; kept by port so state
   * updates do not move it.
   */
  let activePort = null;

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
      detectPending = false;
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
        // The list would cover the error.
        closeSuggest();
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
    resetEditor();
  }

  /**
   * Renders everything from `state`, restoring focus to the same control afterwards.
   */
  function render() {
    const active = document.activeElement;
    const focusKey = active && active.dataset ? active.dataset.focusKey : undefined;
    const inEditor = editor.row.contains(active);
    const onStopAll = active === els.stopAll;
    const inToolbar = els.toolbar.contains(active);
    const expandedIndex = dataRows().indexOf(selectedId === null ? null : rowById(selectedId));

    renderToolbar();
    renderProviders();
    renderSuggest();
    renderTable();
    renderExplainers();
    renderEditor();

    if ((onStopAll && els.stopAll.disabled) || (inToolbar && els.toolbar.hidden)) {
      // Nothing left to stop, or the toolbar hid (no tunnels left): focus moves on once the
      // toolbar and the empty state are settled.
      forwardButton().focus();
      return;
    }
    if (inEditor && editor.row.hidden) {
      // The shown tunnel is gone (removed): keep focus in the table, on the row in its place.
      const rows = dataRows();
      (rows[Math.min(expandedIndex, rows.length - 1)] || forwardButton()).focus();
      return;
    }
    if (!focusKey) {
      return;
    }
    const target = document.querySelector(`[data-focus-key="${CSS.escape(focusKey)}"]`);
    if (target) {
      target.focus();
    } else if (focusKey.startsWith("row:") || focusKey.startsWith("act:")) {
      // The focused control is gone (row removed or action changed): keep focus in the table.
      const row = (selectedId && rowById(selectedId)) || dataRows()[0];
      (row || forwardButton()).focus();
    }
  }

  /**
   * A visible control to park focus on: the form's target field while the form is open,
   * else the toolbar's Forward a Port button, or the empty state's when there are no
   * tunnels (the toolbar and the empty state's hidden counterpart are not focusable).
   */
  function forwardButton() {
    if (!els.form.hidden) {
      return els.target;
    }
    return els.toolbar.hidden ? els.emptyForward : els.forwardOpen;
  }

  /**
   * Updates the summary and the Stop All button; the toolbar shows only with tunnels, the
   * empty state having its own Forward a Port button.
   */
  function renderToolbar() {
    els.toolbar.hidden = !received || state.tunnels.length === 0;
    const live = state.tunnels.filter((tunnel) => tunnel.status === "live").length;
    els.summary.textContent = `${live} live · ${state.tunnels.length} forwarded`;
    const disabled = !state.tunnels.some(isActive);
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
   * A listening port's folder label; "" when the folder is unknown.
   */
  function labelOf(item) {
    return typeof item.label === "string" ? item.label : "";
  }

  /**
   * The ports suggested for the target field's text, in the plugin's order: with no text,
   * those not hidden; else every port whose number starts with the text or whose process or
   * label contains it (case-insensitive). None while the list is closed or detection pends.
   */
  function shownSuggestions() {
    if (els.form.hidden || !suggestOpen || detectPending) {
      return [];
    }
    const query = els.target.value.trim().toLowerCase();
    if (!query) {
      return state.detected.filter((item) => !item.hidden);
    }
    return state.detected.filter(
      (item) =>
        String(item.port).startsWith(query) ||
        item.process.toLowerCase().includes(query) ||
        labelOf(item).toLowerCase().includes(query),
    );
  }

  /**
   * Element id of a port's suggestion.
   */
  function optionId(port) {
    return `suggest-${port}`;
  }

  /**
   * Creates one suggestion: port, process and folder label, then on the right a "this project"
   * pill and the uptime.
   */
  function suggestOption(item) {
    const port = String(item.port);
    const label = labelOf(item);
    const parts = [
      el("span", { class: "suggest-port mono", text: port }),
      el("span", { class: "suggest-process", text: item.process }),
    ];
    if (label) {
      parts.push(el("span", { class: "suggest-label", text: label, title: label }));
    }
    if (item.inProject === true) {
      parts.push(el("span", { class: "pill", text: "this project" }));
    }
    if (typeof item.uptime === "string" && item.uptime) {
      parts.push(el("span", { class: "suggest-uptime", text: `up ${item.uptime}` }));
    }
    return el("li", { id: optionId(item.port), role: "option", "aria-selected": "false", dataset: { port } }, parts);
  }

  /**
   * The options for `items` (in the plugin's order: this project's ports, then the others),
   * with a separator line between the two groups.
   */
  function suggestOptions(items) {
    const options = [];
    items.forEach((item, index) => {
      if (index > 0 && items[index - 1].inProject === true && item.inProject !== true) {
        options.push(el("li", { class: "suggest-separator", role: "none" }));
      }
      options.push(suggestOption(item));
    });
    return options;
  }

  /**
   * Shows the matching suggestions under the target field (options rebuilt only when they
   * change, so state updates keep the list's scroll and the active option), or hides them.
   */
  function renderSuggest() {
    const items = shownSuggestions();
    if (!items.some((item) => item.port === activePort)) {
      activePort = null;
    }
    const open = items.length > 0;
    const key = JSON.stringify(items);
    if (els.suggest.dataset.options !== key) {
      els.suggest.replaceChildren(...suggestOptions(items));
      els.suggest.dataset.options = key;
    }
    const hiddenCount = state.detected.filter((item) => item.hidden).length;
    const searchAll = !els.target.value.trim() && hiddenCount > 0;
    els.suggestMore.textContent = searchAll ? `Type to search all ${state.detected.length}` : "";
    els.suggestPopup.hidden = !open;
    els.target.setAttribute("aria-expanded", String(open));

    for (const option of els.suggest.querySelectorAll("[role=option]")) {
      option.setAttribute("aria-selected", String(Number(option.dataset.port) === activePort));
    }
    if (activePort === null) {
      els.target.removeAttribute("aria-activedescendant");
    } else {
      els.target.setAttribute("aria-activedescendant", optionId(activePort));
    }
    if (open) {
      placeSuggest();
    }
  }

  /**
   * Fits the suggestion popup into the window below the field, so it is never cut off.
   */
  function placeSuggest() {
    const field = els.target.getBoundingClientRect();
    const margin = 8;
    els.suggestPopup.style.maxHeight = `${Math.max(0, window.innerHeight - field.bottom - margin)}px`;
    els.suggestPopup.style.maxWidth = `${Math.max(0, window.innerWidth - field.left - margin)}px`;
  }

  /**
   * Opens or closes the suggestions; closing drops the active option.
   */
  function setSuggestOpen(open) {
    suggestOpen = open;
    if (!open) {
      activePort = null;
    }
    renderSuggest();
  }

  /**
   * Closes the suggestions.
   */
  function closeSuggest() {
    setSuggestOpen(false);
  }

  /**
   * Fills the target field with a suggested port and closes the list.
   */
  function pick(port) {
    els.target.value = String(port);
    els.error.textContent = "";
    closeSuggest();
  }

  /**
   * Moves the active suggestion by `step` (wrapping), opening the list first when closed.
   */
  function moveActive(step) {
    suggestOpen = true;
    const items = shownSuggestions();
    if (items.length === 0) {
      renderSuggest();
      return;
    }
    const index = items.findIndex((item) => item.port === activePort);
    const next = index < 0 ? (step > 0 ? 0 : items.length - 1) : (index + step + items.length) % items.length;
    activePort = items[next].port;
    renderSuggest();
    keepInView(byId(optionId(activePort)));
  }

  /**
   * Scrolls the list (only it: `scrollIntoView` would also scroll the IDE around this frame)
   * so an option shows.
   */
  function keepInView(option) {
    const list = els.suggest;
    if (option.offsetTop < list.scrollTop) {
      list.scrollTop = option.offsetTop;
    } else if (option.offsetTop + option.offsetHeight > list.scrollTop + list.clientHeight) {
      list.scrollTop = option.offsetTop + option.offsetHeight - list.clientHeight;
    }
  }

  /**
   * Target field keys while suggesting: arrows move, Enter on an active option picks it
   * (else the form submits), Escape closes an open list (the next one closes the form),
   * Tab closes.
   */
  function onTargetKeydown(event) {
    const listShown = !els.suggestPopup.hidden;
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      moveActive(event.key === "ArrowDown" ? 1 : -1);
    } else if (event.key === "Enter" && listShown && activePort !== null) {
      event.preventDefault();
      pick(activePort);
    } else if (event.key === "Escape" && listShown) {
      event.preventDefault();
      event.stopPropagation();
      closeSuggest();
    } else if (event.key === "Tab") {
      closeSuggest();
    }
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
   * The tunnel rows in table order (the editor row left out).
   */
  function dataRows() {
    return Array.from(els.rows.querySelectorAll("tr[data-id]"));
  }

  /**
   * Renders the table or the empty state. Rows are reconciled by tunnel id (reused, filled in
   * place, moved only when out of order) and the editor row sits right after the expanded
   * row, so the editor is never detached while it holds focus.
   */
  function renderTable() {
    const tunnels = state.tunnels;
    if (selectedId && !tunnels.some((tunnel) => tunnel.id === selectedId)) {
      selectedId = null;
    }
    els.empty.hidden = !received || tunnels.length > 0 || !els.form.hidden;
    els.table.hidden = tunnels.length === 0;

    const rows = tunnels.map((tunnel) => {
      const id = String(tunnel.id);
      const row = rowById(id) || el("tr", { role: "row", tabindex: "0", dataset: { id, focusKey: `row:${id}` } });
      fillRow(row, tunnel);
      return row;
    });
    for (const row of dataRows()) {
      if (!rows.includes(row)) {
        row.remove();
      }
    }
    const wanted = rows.flatMap((row) => (row.dataset.id === selectedId ? [row, editor.row] : [row]));
    wanted.forEach((node, index) => {
      const current = els.rows.children[index];
      if (current !== node) {
        els.rows.insertBefore(node, current || null);
      }
    });
  }

  /**
   * Creates a grid cell.
   */
  function cell(props, children) {
    return el("td", { role: "gridcell", ...props }, children);
  }

  /**
   * Creates an inline SVG icon (16 by 16 viewBox, drawn with `currentColor`) from
   * `[tag, attributes]` shapes.
   */
  function svgIcon(shapes, props) {
    const namespace = "http://www.w3.org/2000/svg";
    const svg = document.createElementNS(namespace, "svg");
    const attributes = {
      viewBox: "0 0 16 16",
      width: "14",
      height: "14",
      fill: "none",
      stroke: "currentColor",
      "stroke-width": "1.3",
      "stroke-linecap": "round",
      "stroke-linejoin": "round",
      ...props,
    };
    for (const [key, value] of Object.entries(attributes)) {
      svg.setAttribute(key, value);
    }
    for (const [tag, shapeAttributes] of shapes) {
      const shape = document.createElementNS(namespace, tag);
      for (const [key, value] of Object.entries(shapeAttributes)) {
        shape.setAttribute(key, value);
      }
      svg.append(shape);
    }
    return svg;
  }

  /**
   * Visibilities by `visibilityId`: name, who can open the link, and icon shapes.
   */
  const VISIBILITY_ICONS = {
    public: {
      name: "Public",
      meaning: "anyone with the link",
      shapes: [
        ["circle", { cx: "8", cy: "8", r: "6.25" }],
        ["ellipse", { cx: "8", cy: "8", rx: "2.75", ry: "6.25" }],
        ["path", { d: "M1.75 8h12.5" }],
      ],
    },
    private: {
      name: "Private",
      meaning: "only you",
      shapes: [
        ["rect", { x: "3.25", y: "7", width: "9.5", height: "6.75", rx: "1.25" }],
        ["path", { d: "M5.5 7V5a2.5 2.5 0 0 1 5 0v2" }],
      ],
    },
    tenant: {
      name: "Organization",
      meaning: "your organization",
      shapes: [
        ["circle", { cx: "6", cy: "5.5", r: "2.25" }],
        ["path", { d: "M2 13.75c0-2.2 1.8-4 4-4s4 1.8 4 4" }],
        ["circle", { cx: "11.5", cy: "6", r: "1.75" }],
        ["path", { d: "M11 9.75c1.9 0 3.25 1.6 3.25 3.5" }],
      ],
    },
    tailnet: {
      name: "Tailnet",
      meaning: "your tailnet devices",
      shapes: [
        ["circle", { cx: "8", cy: "3.5", r: "1.75" }],
        ["circle", { cx: "3.5", cy: "12", r: "1.75" }],
        ["circle", { cx: "12.5", cy: "12", r: "1.75" }],
        ["path", { d: "M7.2 5.1 4.3 10.4M8.8 5.1l2.9 5.3M5.25 12h5.5" }],
      ],
    },
  };

  /**
   * The Visibility cell: icon, then the label; the tooltip says who can open the link. An
   * unknown visibility shows just its label.
   */
  function visibilityCell(tunnel) {
    const icon = VISIBILITY_ICONS[tunnel.visibilityId];
    const label = el("span", { text: String(tunnel.visibility) });
    if (!icon) {
      return cell(null, [label]);
    }
    const svg = svgIcon(icon.shapes, { class: "visibility-icon", "aria-hidden": "true" });
    const meaning = el("span", { class: "visually-hidden", text: `: ${icon.meaning}` });
    return cell(null, [el("span", { class: "visibility", title: `${icon.name}: ${icon.meaning}` }, [svg, label, meaning])]);
  }

  /**
   * One provider's line, shared by the empty state's cards and the About popover: name and
   * summary, then (`withNote`) its note; an unavailable one is dimmed with its reason.
   */
  function providerItem(provider, withNote) {
    const name = String(provider.name);
    const lines = [el("strong", { text: name }), el("span", { text: String(provider.summary || "") })];
    if (withNote && provider.note) {
      lines.push(el("span", { class: "provider-note", text: String(provider.note) }));
    }
    if (!provider.available) {
      const reason = provider.reason ? String(provider.reason) : `${name} is unavailable.`;
      lines.push(el("span", { class: "provider-reason", text: reason }));
    }
    return el("li", { class: provider.available ? "provider" : "provider provider-unavailable" }, lines);
  }

  /**
   * Fills the provider cards of the empty state and the About popover's lists.
   */
  function renderExplainers() {
    els.emptyProviders.replaceChildren(...state.providers.map((provider) => providerItem(provider, true)));
    els.aboutProviders.replaceChildren(...state.providers.map((provider) => providerItem(provider, false)));
    // The About button shows only with tunnels; the empty state explains them otherwise.
    const hide = state.tunnels.length === 0;
    const hadFocus = document.activeElement === els.aboutOpen;
    els.aboutOpen.hidden = hide;
    if (hide) {
      closeAbout(false);
      if (hadFocus) {
        forwardButton().focus();
      }
    }
  }

  /**
   * Opens or closes the About popover; closing with `restoreFocus` puts focus back on its
   * button, and focus left inside a popover that closes goes there (or to the empty state).
   */
  function setAboutOpen(open, restoreFocus) {
    const hadFocus = els.about.contains(document.activeElement);
    els.about.hidden = !open;
    els.aboutOpen.setAttribute("aria-expanded", String(open));
    if (open) {
      els.about.focus();
    } else if (restoreFocus || hadFocus) {
      (els.aboutOpen.hidden ? forwardButton() : els.aboutOpen).focus();
    }
  }

  /**
   * Closes the About popover if it is open.
   */
  function closeAbout(restoreFocus) {
    if (!els.about.hidden) {
      setAboutOpen(false, restoreFocus);
    }
  }

  /**
   * The Forwarded address cell: the link, URL or failure reason.
   */
  function addressCell(tunnel, live) {
    const id = String(tunnel.id);
    let content;
    if (live && /^https?:\/\//i.test(tunnel.url)) {
      content = el("a", { href: tunnel.url, class: "mono", text: tunnel.url, dataset: { focusKey: `act:${id}:link` } });
      content.addEventListener("click", (event) => {
        event.preventDefault();
        send({ op: "open", id });
      });
      content.addEventListener("auxclick", (event) => event.preventDefault());
    } else if (live) {
      content = el("span", { class: "mono", text: tunnel.url });
    } else {
      const reason = tunnel.reason == null ? "" : String(tunnel.reason);
      content = el("span", { class: "reason", title: reason, text: reason });
    }
    return cell(null, [content]);
  }

  /**
   * The Name cell: expand chevron and name.
   */
  function nameCell(tunnel, expanded) {
    const name = String(tunnel.name);
    const chevron = el(
      "button",
      {
        type: "button",
        class: "chevron",
        tabindex: "-1",
        "aria-expanded": String(expanded),
        "aria-controls": "editor",
        "aria-label": `Edit ${name}`,
      },
      [svgIcon([["path", { d: "M6 3.5 10.5 8 6 12.5" }]], { "aria-hidden": "true", width: "12", height: "12" })],
    );
    return cell({ class: "name" }, [el("span", { class: "name-inner" }, [chevron, el("span", { text: name })])]);
  }

  /**
   * The run control of the first column: Stop (red) while starting or live, else Start or
   * Retry (green).
   */
  function runAction(tunnel) {
    const id = String(tunnel.id);
    if (isActive(tunnel)) {
      return button("Stop", `act:${id}:stop`, () => send({ op: "stop", id }), "danger");
    }
    const label = tunnel.status === "failed" ? "Retry" : "Start";
    return button(label, `act:${id}:start`, () => send({ op: "start", id }), "start");
  }

  /**
   * The row actions of the last column: Copy while live.
   */
  function rowActions(tunnel, live) {
    const id = String(tunnel.id);
    if (!live) {
      return [];
    }
    return [button("Copy", `act:${id}:copy`, () => send({ op: "copy", id }))];
  }

  /**
   * Fills one tunnel row in place with its current cells.
   */
  function fillRow(row, tunnel) {
    const expanded = String(tunnel.id) === selectedId;
    const live = tunnel.status === "live" && typeof tunnel.url === "string";
    const status = String(tunnel.status);
    row.setAttribute("aria-selected", String(expanded));
    row.replaceChildren(
      cell({ class: "run" }, [runAction(tunnel)]),
      nameCell(tunnel, expanded),
      cell({ class: "mono", text: String(tunnel.target) }),
      addressCell(tunnel, live),
      visibilityCell(tunnel),
      cell({ text: String(tunnel.providerName || tunnel.provider) }),
      cell(null, [
        el("span", { class: `status status-${status}` }, [
          el("span", { class: "dot", "aria-hidden": "true" }),
          el("span", { text: STATUS_TEXT[status] || status }),
        ]),
      ]),
      cell({ class: "actions" }, rowActions(tunnel, live)),
    );
  }

  /**
   * Expands a tunnel's row (null collapses), moving the editor under it and scrolling the
   * row and as much of its editor as fits into view.
   */
  function select(id) {
    selectedId = id;
    render();
    const row = id === null ? null : rowById(id);
    if (row) {
      reveal(row);
    }
  }

  /**
   * Scrolls the list (only it: `scrollIntoView` would also scroll the IDE around this frame)
   * so the expanded row shows below the sticky header with as much of its editor as fits.
   */
  function reveal(row) {
    const view = els.list.getBoundingClientRect();
    const top = view.top + els.table.tHead.offsetHeight;
    const rowTop = row.getBoundingClientRect().top;
    const editorBottom = editor.row.getBoundingClientRect().bottom;
    const delta = Math.min(Math.max(0, editorBottom - view.bottom), rowTop - top);
    els.list.scrollTop += delta;
  }

  /**
   * Expands a collapsed row or collapses the expanded one.
   */
  function toggle(id) {
    select(id === selectedId ? null : id);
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
   * Forgets the editor's per-tunnel state: typed text, errors, notice and pending updates.
   */
  function resetEditor() {
    shownId = null;
    dirty = { name: false, target: false };
    rejected = { name: null, target: null };
    pendingUpdates = [];
    shownOutput = null;
    for (const field of Object.values(TEXT_FIELDS)) {
      field.error.textContent = "";
    }
    editor.error.textContent = "";
    editor.notice.textContent = "";
  }

  /**
   * Shows the expanded tunnel in the editor, or hides the editor.
   */
  function renderEditor() {
    const tunnel = selectedTunnel();
    if (!tunnel) {
      if (shownId !== null) {
        resetEditor();
      }
      editor.row.hidden = true;
      return;
    }
    if (tunnel.id !== shownId) {
      resetEditor();
      shownId = tunnel.id;
    }
    editor.row.hidden = false;

    syncText("name", String(tunnel.name));
    syncText("target", String(tunnel.target));

    const current = String(tunnel.provider);
    const providers = state.providers
      .filter((provider) => provider.available || String(provider.id) === current)
      .map((provider) => [String(provider.id), String(provider.name)]);
    if (!providers.some(([id]) => id === current)) {
      providers.push([current, String(tunnel.providerName || current)]);
    }
    setOptions(editor.provider, providers, current, isPending("provider"));

    const provider = providerOf(tunnel);
    const visibilities = provider && Array.isArray(provider.visibilities) ? provider.visibilities.map(String) : [];
    const visibility = String(tunnel.visibility || "");
    if (visibility && !visibilities.includes(visibility)) {
      visibilities.push(visibility);
    }
    setOptions(
      editor.visibility,
      visibilities.map((value) => [value, value]),
      visibility,
      isPending("visibility"),
    );
    editor.visibility.disabled = visibilities.length <= 1;
    editor.note.textContent = provider && provider.note ? String(provider.note) : "";

    if (!isPending("keepUrl")) {
      editor.keepUrl.checked = tunnel.keepUrl === true;
    }
    editor.keepUrl.disabled = !(provider && provider.keepsUrl === true);
    if (!isPending("autoStart")) {
      editor.autoStart.checked = tunnel.autoStart === true;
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
    const out = editor.output;
    const atBottom = shownOutput === null || out.scrollTop + out.clientHeight >= out.scrollHeight - 4;
    editor.outputEmpty.hidden = lines.length > 0;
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
    editor.error.textContent = "";
    editor.notice.textContent = "";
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
   * Handles the reply to an `update`: an error stays next to its field, a notice in the editor.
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
      editor.error.textContent = error;
    }
    if (!error && message.notice != null) {
      editor.notice.textContent = String(message.notice);
    }
    // After an error the state is the tunnel's unchanged value; after a success it is
    // current only when a state came after the request (else the next state shows it, and
    // rendering now would flash the old value).
    if (error || stateSeq > request.seq) {
      renderEditor();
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
    // A second click of a double-click opens the URL (dblclick) and keeps the row as it is.
    if (!row || event.detail > 1) {
      return;
    }
    const control = event.target.closest("button, a, input, select");
    if (control && !control.classList.contains("chevron")) {
      return;
    }
    toggle(row.dataset.id);
    row.focus();
  });

  els.rows.addEventListener("dblclick", (event) => {
    const row = rowOf(event);
    if (row && !event.target.closest("button:not(.chevron), a")) {
      openIfLive(row.dataset.id);
    }
  });

  /**
   * Moves focus to the tunnel row above or below; the expansion follows when a row is expanded.
   */
  function moveFocus(row, step) {
    const rows = dataRows();
    const next = rows[rows.indexOf(row) + step];
    if (!next) {
      return;
    }
    if (selectedId !== null) {
      select(next.dataset.id);
    }
    next.focus();
  }

  /**
   * Row keys: Enter opens a live URL, Space toggles, ArrowRight expands, ArrowLeft collapses,
   * ArrowUp and ArrowDown move.
   */
  const ROW_KEYS = {
    Enter: (row) => openIfLive(row.dataset.id),
    " ": (row) => toggle(row.dataset.id),
    ArrowRight: (row) => {
      if (row.dataset.id !== selectedId) {
        select(row.dataset.id);
      }
    },
    ArrowLeft: (row) => {
      if (row.dataset.id === selectedId) {
        select(null);
      }
    },
    ArrowDown: (row) => moveFocus(row, 1),
    ArrowUp: (row) => moveFocus(row, -1),
  };

  els.rows.addEventListener("keydown", (event) => {
    const row = rowOf(event);
    const handler = ROW_KEYS[event.key];
    if (!row || event.target !== row || !handler) {
      return;
    }
    event.preventDefault();
    handler(row);
  });

  /**
   * Shows the Forward a Port form and refreshes the provider list.
   */
  function openForm() {
    els.form.hidden = false;
    els.error.textContent = "";
    render();
    detectPending = true;
    // Detect first: the first `state` after opening (which ends `detectPending`) then
    // carries fresh ports, not the ones found before.
    send({ op: "detect" });
    send({ op: "snapshot" });
    els.target.focus();
    els.target.select();
  }

  /**
   * Hides and resets the form.
   */
  function closeForm() {
    const hadFocus = els.form.contains(document.activeElement);
    els.form.hidden = true;
    closeSuggest();
    els.error.textContent = "";
    els.target.value = "";
    pendingAdd = false;
    renderFormButtons();
    render();
    if (hadFocus) {
      forwardButton().focus();
    }
  }

  for (const node of document.querySelectorAll(".intro")) {
    node.textContent = INTRO;
  }
  els.aboutVisibilities.replaceChildren(
    ...Object.values(VISIBILITY_ICONS).map((icon) =>
      el("li", null, [
        svgIcon(icon.shapes, { class: "visibility-icon", "aria-hidden": "true" }),
        el("strong", { text: icon.name }),
        el("span", { text: icon.meaning }),
      ]),
    ),
  );
  els.aboutOpen.addEventListener("click", () => setAboutOpen(els.about.hidden, true));
  els.about.addEventListener("keydown", (event) => {
    if (event.key === "Escape") {
      event.preventDefault();
      closeAbout(true);
    }
  });
  els.aboutOpen.addEventListener("keydown", (event) => {
    if (event.key === "Escape" && !els.about.hidden) {
      event.preventDefault();
      closeAbout(true);
    }
  });
  els.about.addEventListener("focusout", (event) => {
    // Tabbing away closes it; a press on its button toggles it there instead.
    const next = event.relatedTarget;
    if (next && !els.about.contains(next) && next !== els.aboutOpen) {
      closeAbout(false);
    }
  });
  document.addEventListener("pointerdown", (event) => {
    if (!els.about.contains(event.target) && !els.aboutOpen.contains(event.target)) {
      closeAbout(false);
    }
  });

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
  editor.provider.addEventListener("change", () => changeField("provider", editor.provider.value));
  editor.visibility.addEventListener("change", () => changeField("visibility", editor.visibility.value));
  editor.keepUrl.addEventListener("change", () => changeField("keepUrl", editor.keepUrl.checked));
  editor.autoStart.addEventListener("change", () => changeField("autoStart", editor.autoStart.checked));
  editor.outputSection.addEventListener("toggle", () => {
    // A closed section has no layout, so the view could not follow new lines meanwhile.
    if (editor.outputSection.open) {
      editor.output.scrollTop = editor.output.scrollHeight;
    }
  });
  editor.remove.addEventListener("click", () => {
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
      closeSuggest();
      return;
    }
    if (pendingAdd || !els.provider.value) {
      return;
    }
    els.error.textContent = "";
    closeSuggest();
    pendingAdd = true;
    renderFormButtons();
    send({ op: "add", target, provider: els.provider.value });
  });

  els.target.addEventListener("focus", () => setSuggestOpen(true));
  els.target.addEventListener("blur", closeSuggest);
  els.target.addEventListener("input", () => {
    activePort = null;
    setSuggestOpen(true);
  });
  els.target.addEventListener("keydown", onTargetKeydown);
  // Keeps focus in the field: a press on the list would blur it and close the list.
  els.suggestPopup.addEventListener("mousedown", (event) => event.preventDefault());
  els.suggest.addEventListener("click", (event) => {
    const option = event.target.closest("[role=option]");
    if (option) {
      pick(Number(option.dataset.port));
    }
  });
  window.addEventListener("resize", renderSuggest);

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
