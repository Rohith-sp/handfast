// Runs in a world of its own in the page. Scripts of the page cannot see or
// change what is kept here, only the elements themselves.
(() => {
  if (globalThis.handfast) return;
  const numbers = new WeakMap();
  const elements = new Map();
  // A field stays secret after a "show password" button.
  const secret = new WeakSet();
  const USABLE = [
    "a[href]", "button", "input", "select", "textarea", "summary",
    ...["button", "link", "checkbox", "radio", "tab", "menuitem", "option", "switch",
      "combobox", "textbox", "searchbox"].map((role) => `[role=${role}]`),
    "[contenteditable='']", "[contenteditable=true]",
  ].join(",");
  const SKIPPED = new Set(["SCRIPT", "STYLE", "NOSCRIPT", "TEMPLATE", "HEAD", "SVG", "CANVAS"]);
  const PLAIN = new Set(["checkbox", "radio", "button", "submit", "reset", "image", "file"]);
  const PICKED = new Set(["date", "time", "month", "week", "datetime-local", "color", "range"]);

  const tidy = (text, most) => {
    const short = (text || "").replace(/\s+/g, " ").trim();
    return short.length > most ? `${short.slice(0, most)}…` : short;
  };
  const visible = (element) =>
    element.checkVisibility({ visibilityProperty: true, contentVisibilityAuto: false });
  const type = (element) => {
    if (element instanceof HTMLInputElement) {
      if (element.type === "password") secret.add(element);
      return secret.has(element) ? "password" : element.type;
    }
    if (element instanceof HTMLTextAreaElement) return "textarea";
    if (element instanceof HTMLSelectElement) return "select";
    return element.isContentEditable ? "text" : "";
  };
  const role = (element) => {
    const given = element.getAttribute("role");
    if (given) return tidy(given, 30);
    const kind = type(element);
    if (kind === "select") return "list";
    if (["checkbox", "radio", "file"].includes(kind)) return kind;
    if (PLAIN.has(kind)) return "button";
    if (kind) return "field";
    return element.tagName === "A" ? "link" : "button";
  };
  // The text of a label without the field that can be inside it.
  const caption = (label) => {
    const copy = label.cloneNode(true);
    for (const field of copy.querySelectorAll("input, select, textarea, button")) field.remove();
    return copy.textContent;
  };
  const name = (element) => {
    const kind = type(element);
    const root = element.getRootNode();
    const by = (element.getAttribute("aria-labelledby") || "").split(/\s+/)
      .map((id) => id && root.getElementById?.(id)?.textContent).filter(Boolean).join(" ");
    const labels = [...(element.labels || [])].map(caption).join(" ");
    const own = ["submit", "button", "reset"].includes(kind)
      ? element.value || kind
      : kind ? "" : element.innerText;
    // What is shown comes with what the page tells screen readers, because
    // the two can differ.
    const parts = [by || element.getAttribute("aria-label"), labels, own]
      .map((part) => tidy(part, 150)).filter(Boolean);
    const all = [...new Set(parts)];
    if (all.length) return all.join(" / ");
    const image = element.querySelector?.("img[alt], [aria-label], title");
    return tidy(
      element.getAttribute("alt") || image?.getAttribute("alt") ||
        image?.getAttribute("aria-label") || image?.textContent || element.title ||
        element.getAttribute("placeholder") || element.getAttribute("name"),
      150,
    );
  };
  const describe = (element) => {
    const kind = type(element);
    const field = kind
      ? tidy([kind, element.getAttribute("autocomplete"), element.getAttribute("name"),
        element.id, element.getAttribute("placeholder"), kind === "password" ? "" : name(element),
      ].filter(Boolean).join(" "), 400)
      : "";
    const goes = element instanceof HTMLAnchorElement && element.href &&
      !element.getAttribute("href").trim().startsWith("#") &&
      !/^\s*javascript:/i.test(element.href);
    return {
      page: location.href,
      role: role(element),
      name: name(element),
      field,
      link: goes ? element.href : null,
    };
  };
  const sensitive = (element) =>
    type(element) === "password" ||
    /one-time-code|\bcc-|passw|passcode|\b(otp|totp|cvc|cvv|csc|pin)\b/i
      .test(describe(element).field.replace(/_/g, " "));
  const state = (element) => {
    const kind = type(element);
    const notes = [];
    if (kind === "checkbox" || kind === "radio") notes.push(element.checked ? "on" : "off");
    else if (kind === "select") {
      notes.push(`chosen ${JSON.stringify(tidy(element.selectedOptions[0]?.label, 100))}`);
      const options = [...element.options].slice(0, 40).map((option) => tidy(option.label, 60));
      notes.push(`of ${JSON.stringify(options)}`);
      if (element.options.length > 40) notes.push(`and ${element.options.length - 40} more`);
    } else if (kind && !PLAIN.has(kind)) {
      const value = "value" in element ? element.value : element.innerText;
      if (value) notes.push(sensitive(element) ? "filled in" : `has ${JSON.stringify(tidy(value, 300))}`);
      if (kind === "password") notes.push("password, off limits");
    }
    for (const about of ["checked", "selected", "expanded"]) {
      const value = element.getAttribute(`aria-${about}`);
      if (value) notes.push(`${about}: ${tidy(value, 10)}`);
    }
    if (element.disabled || element.getAttribute("aria-disabled") === "true") notes.push("disabled");
    return notes.length ? ` (${notes.join(", ")})` : "";
  };

  const read = (first) => {
    let next = first;
    const lines = [];
    let line = "";
    const seen = [];
    const end = () => {
      const text = line.replace(/\s+/g, " ").trim();
      // Not the marks of lists and tables without anything in them.
      if (/[^\s|#-]/.test(text)) lines.push(text);
      line = "";
    };
    const walk = (node, shown) => {
      if (lines.length > 20000) return;
      if (node.nodeType === Node.TEXT_NODE) {
        if (shown) line += node.data;
        return;
      }
      if (node.nodeType !== Node.ELEMENT_NODE || SKIPPED.has(node.tagName.toUpperCase())) return;
      const style = getComputedStyle(node);
      if (style.display === "none") return;
      if (node.tagName === "IFRAME" || node.tagName === "FRAME") {
        if (visible(node)) line += ` (a frame that handfast cannot read: ${tidy(node.src, 100)}) `;
        return;
      }
      if (node.tagName === "BR") return end();
      const apart = !/^(inline|contents)/.test(style.display) && style.display !== "table-cell";
      if (apart) end();
      if (node.matches(USABLE) && node.type !== "hidden") {
        // Inputs behind a drawn check box are often transparent, not hidden.
        if (visible(node)) {
          if (!numbers.has(node)) {
            numbers.set(node, next);
            elements.set(next, new WeakRef(node));
            next += 1;
          }
          const about = describe(node);
          seen.push([numbers.get(node), about]);
          // The first line has the address of the page, so its start is known.
          // This is only shown. What is approved is always the whole address.
          const short = about.link?.startsWith(`${location.origin}/`)
            ? about.link.slice(location.origin.length) : about.link;
          const link = about.link ? ` to ${tidy(short, 200)}` : "";
          line += ` [${numbers.get(node)} ${about.role} ${JSON.stringify(about.name)}${link}${state(node)}] `;
        }
        if (apart) end();
        return;
      }
      // Something inside can be visible again.
      const showing = style.visibility === "visible";
      if (/^H[1-6]$/.test(node.tagName)) line += `${"#".repeat(+node.tagName[1])} `;
      if (node.tagName === "LI") line += "- ";
      if (node.tagName === "IMG" && showing && node.alt.trim()) line += ` (image: ${tidy(node.alt, 150)}) `;
      const children = node.tagName === "SLOT" && node.assignedNodes().length
        ? node.assignedNodes()
        : (node.shadowRoot || node).childNodes;
      for (const child of children) walk(child, showing);
      if (style.display === "table-cell") line += " | ";
      if (apart) end();
    };
    if (document.body) walk(document.body, true);
    end();
    return {
      page: location.href, title: tidy(document.title, 200), lines, elements: seen, next,
    };
  };

  const find = (number) => {
    const element = elements.get(number)?.deref();
    return element?.isConnected ? element : null;
  };
  const same = (element, expected) => {
    const now = describe(element);
    return ["page", "role", "name", "field", "link"].every((key) => now[key] === expected[key]);
  };
  // The element, if it is still what the user or the policy allowed.
  const check = (number, expected) => {
    const element = find(number);
    if (!element) return [null, "It is not on the page any more."];
    if (!same(element, expected)) return [null, "It has changed since it was read."];
    if (element.disabled) return [null, "It is disabled."];
    return [element, null];
  };
  const top = (x, y) => {
    let hit = document.elementFromPoint(x, y);
    while (hit?.shadowRoot) {
      const inner = hit.shadowRoot.elementFromPoint(x, y);
      if (!inner || inner === hit) break;
      hit = inner;
    }
    return hit;
  };
  const within = (hit, element) => {
    for (let node = hit; node; node = node.parentNode || node.host) {
      if (node === element) return true;
    }
    return false;
  };
  // Where a click reaches the element and nothing that lies over it.
  const place = (number, expected, scroll) => {
    const [element, problem] = check(number, expected);
    if (problem) return { problem };
    if (scroll) element.scrollIntoView({ block: "center", inline: "center", behavior: "instant" });
    for (const target of [element, ...(element.labels || [])]) {
      for (const box of target.getClientRects()) {
        const x = (Math.max(box.left, 0) + Math.min(box.right, innerWidth)) / 2;
        const y = (Math.max(box.top, 0) + Math.min(box.bottom, innerHeight)) / 2;
        if (box.width < 1 || box.height < 1) continue;
        const hit = top(x, y);
        if (hit && within(hit, target)) return { x, y };
      }
    }
    return { problem: "Something lies over it, or it is not visible." };
  };
  const changed = (element) => {
    element.dispatchEvent(new Event("input", { bubbles: true, composed: true }));
    element.dispatchEvent(new Event("change", { bubbles: true }));
  };
  const focused = (element) => element.getRootNode().activeElement === element;
  const focus = (number, expected, select) => {
    const [element, problem] = check(number, expected);
    if (problem) return { problem };
    element.scrollIntoView({ block: "center", behavior: "instant" });
    element.focus();
    if (!focused(element)) return { problem: "It does not take the focus." };
    if (select) {
      if (!element.isContentEditable && !element.select) return { problem: "It is not a text field." };
      if (element.readOnly) return { problem: "It is read-only." };
      if (element.isContentEditable) getSelection().selectAllChildren(element);
      else element.select();
    }
    return {};
  };
  const type_in = (number, expected, text) => {
    const [element, problem] = check(number, expected);
    if (problem) return { problem };
    if (PLAIN.has(type(element))) return { problem: "It is not a text field." };
    if (!PICKED.has(type(element))) {
      const result = focus(number, expected, true);
      if (!result.problem && !text) document.execCommand("delete");
      return { ...result, insert: !!text };
    }
    element.value = text;
    if (element.value !== text) return { problem: `It did not take this. It has ${element.value}.` };
    changed(element);
    return {};
  };
  const choose = (number, expected, label) => {
    const [element, problem] = check(number, expected);
    if (problem) return { problem };
    if (!(element instanceof HTMLSelectElement)) return { problem: "It is not a list. Click it." };
    const options = [...element.options].filter((option) => tidy(option.label, 60) === label);
    if (options.length !== 1) return { problem: "It does not have exactly one such option." };
    if (options[0].disabled) return { problem: "This option is disabled." };
    if (!element.multiple) element.selectedIndex = options[0].index;
    else options[0].selected = true;
    changed(element);
    return {};
  };
  // Waits until the page has not changed for a moment, but not for long.
  const settle = (quiet, most) => new Promise((resolve) => {
    let timer;
    const done = () => {
      observer.disconnect();
      clearTimeout(timer);
      clearTimeout(limit);
      resolve(document.readyState);
    };
    const observer = new MutationObserver(() => {
      clearTimeout(timer);
      timer = setTimeout(done, quiet);
    });
    const limit = setTimeout(done, most);
    timer = setTimeout(done, quiet);
    observer.observe(document, { subtree: true, childList: true, characterData: true, attributes: true });
  });
  const scroll = () => {
    scrollTo({ top: document.documentElement.scrollHeight, behavior: "instant" });
    return {};
  };
  globalThis.handfast = { read, place, focus, type: type_in, choose, settle, scroll };
})();
