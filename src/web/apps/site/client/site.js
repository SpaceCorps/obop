// Progressive enhancement for the static site. Everything here is optional: every page reads and
// navigates without it. Plain script, no dependencies, no cookies (localStorage only).
(function () {
  "use strict";
  var doc = document;
  var root = doc.documentElement;

  function storage(op, key, value) {
    try {
      if (op === "get") return localStorage.getItem(key);
      if (op === "set") localStorage.setItem(key, value);
    } catch {
      /* storage can be blocked; the page works without it */
    }
    return null;
  }

  // Only one navigation panel is open at once. Escape returns to its trigger.
  var menus = doc.querySelectorAll(".site-header details");
  var dismiss = function (event) {
    menus.forEach(function (menu) {
      if (!menu.contains(event.target)) menu.open = false;
    });
  };
  doc.addEventListener("click", dismiss);
  doc.addEventListener("focusin", dismiss);
  doc.addEventListener("keydown", function (event) {
    if (event.key !== "Escape") return;
    menus.forEach(function (menu) {
      if (menu.open) {
        menu.open = false;
        menu.querySelector("summary").focus();
      }
    });
  });
  var filter = doc.querySelector("#industry-filter");
  if (filter) {
    filter.hidden = false;
    var search = filter.querySelector("input");
    var update = function () {
      var query = search.value.toLowerCase().trim();
      var count = 0;
      doc.querySelectorAll(".industry-directory section").forEach(function (section) {
        var matches = 0;
        var category = section.querySelector("h2").textContent;
        section.querySelectorAll("li").forEach(function (row) {
          row.hidden = !(category + " " + row.textContent + " " + row.dataset.apps)
            .toLowerCase()
            .includes(query);
          if (!row.hidden) matches++;
        });
        section.hidden = !matches;
        count += matches;
      });
      filter.querySelector("output").textContent = count
        ? count + (count === 1 ? " industry" : " industries")
        : "No results. Try another name or app.";
    };
    search.addEventListener("input", update);
    update();
  }

  // ---- Theme toggle ----
  var toggle = doc.querySelector(".theme-toggle");
  if (toggle) {
    toggle.hidden = false;
    toggle.addEventListener("click", function () {
      var current =
        root.getAttribute("data-theme") ||
        (matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light");
      var next = current === "dark" ? "light" : "dark";
      root.setAttribute("data-theme", next);
      storage("set", "obop-theme", next);
    });
  }

  // ---- A link to a heading inside a folded <details> (the "For developers" part of an app page)
  // opens the details and scrolls to the heading. Without this, a link to such an id lands on
  // nothing in browsers that do not open the details themselves. ----
  function openTarget() {
    var id = "";
    try {
      id = decodeURIComponent(location.hash.slice(1));
    } catch {
      return;
    }
    var target = id ? doc.getElementById(id) : null;
    if (!target) return;
    var opened = false;
    for (var el = target; el; el = el.parentElement) {
      if (el.tagName === "DETAILS" && !el.open) {
        el.open = true;
        opened = true;
      }
    }
    if (opened) target.scrollIntoView();
  }
  openTarget();
  addEventListener("hashchange", openTarget);

  // ---- Strings for the page language (copy buttons, language hint) ----
  var hints = {};
  var banner = doc.querySelector(".lang-banner");
  try {
    hints = banner ? JSON.parse(banner.getAttribute("data-hints") || "{}") : {};
  } catch {
    hints = {};
  }
  var pageLang = banner ? banner.getAttribute("data-page-lang") : "en";
  var strings = hints[pageLang] || {};

  // Docs are separate HTML documents. Restore only the navigation pane, never the article.
  const sidebar = doc.querySelector(".docs-side");
  if (sidebar) {
    const menu = doc.querySelector(".docs-menu");
    const drawer = menu.querySelector(".docs-menu-body");
    const key = "obop.docs.scroll." + pageLang;
    const restore = (pane) => {
      if (!pane.clientHeight) return;
      try {
        pane.scrollTop = Number(sessionStorage.getItem(key)) || 0;
      } catch {
        // With storage disabled the current article is still brought into view.
      }
      const active = pane.querySelector('[aria-current="page"]');
      if (!active) return;
      const link = active.getBoundingClientRect();
      const bounds = pane.getBoundingClientRect();
      if (link.top < bounds.top || link.bottom > bounds.bottom)
        pane.scrollTop += link.top - bounds.top - (pane.clientHeight - link.height) / 2;
    };
    const remember = (pane) => {
      if (!pane.clientHeight) return;
      try {
        sessionStorage.setItem(key, String(pane.scrollTop));
      } catch {
        // Private browsing may disable storage.
      }
    };
    restore(sidebar);
    menu.addEventListener("toggle", () => {
      if (menu.open) restore(drawer);
    });
    window.addEventListener("pagehide", () => remember(menu.open ? drawer : sidebar));
  }

  const markdown = doc.querySelector(".doc-markdown");
  if (markdown && navigator.clipboard?.writeText) {
    const button = markdown.querySelector("button");
    const label = button.querySelector("[aria-live]");
    const original = label.textContent;
    const link = markdown.querySelector("a");
    const article = async () => {
      const response = await fetch(link.href);
      if (!response.ok || response.headers.get("content-type")?.includes("text/html"))
        throw new Error("Markdown unavailable");
      return response.text();
    };
    button.addEventListener("click", async () => {
      button.disabled = true;
      try {
        // Safari requires the clipboard write to start during the click.
        if (window.ClipboardItem && navigator.clipboard.write) {
          const text = article().then((body) => new Blob([body], { type: "text/plain" }));
          await navigator.clipboard.write([new ClipboardItem({ "text/plain": text })]);
        } else {
          await navigator.clipboard.writeText(await article());
        }
        label.textContent = strings.copied || "Copied";
        setTimeout(() => {
          label.textContent = original;
          button.disabled = false;
        }, 1800);
      } catch {
        link.hidden = false;
        button.hidden = true;
        link.focus({ preventScroll: true });
      }
    });
    link.hidden = true;
    button.hidden = false;
  }

  // ---- Copy buttons on code blocks ----
  doc.querySelectorAll('div[class*="language-"] > button.copy').forEach(function (btn) {
    btn.setAttribute("aria-label", strings.copy || "Copy");
    btn.addEventListener("click", function () {
      var code = btn.parentElement && btn.parentElement.querySelector("pre code");
      if (!code || !navigator.clipboard) return;
      void navigator.clipboard.writeText(code.innerText).then(function () {
        btn.classList.add("copied");
        btn.setAttribute("aria-label", strings.copied || "Copied");
        setTimeout(function () {
          btn.classList.remove("copied");
          btn.setAttribute("aria-label", strings.copy || "Copy");
        }, 1800);
      });
    });
  });

  // The copy buttons show only once they are wired (the CSS hides them without this class), so a
  // script that fails to load never leaves a button that does nothing.
  root.classList.add("js-ready");

  // ---- Language hint: a dismissible bubble, never a redirect ----
  if (banner && storage("get", "obop-lang-dismissed") !== "1") {
    var prefs =
      navigator.languages && navigator.languages.length
        ? navigator.languages
        : [navigator.language];
    var target = null;
    for (var i = 0; i < prefs.length; i++) {
      var base = String(prefs[i] || "")
        .toLowerCase()
        .split("-")[0];
      if (base === pageLang) break;
      if (hints[base]) {
        target = base;
        break;
      }
    }
    if (target) {
      var alt = doc.querySelector('link[rel="alternate"][hreflang="' + target + '"]');
      var url = alt
        ? new URL(alt.getAttribute("href"), location.href).pathname
        : target === "en"
          ? "/"
          : "/" + target + "/";
      banner.querySelector(".lang-text").textContent = hints[target].text;
      var go = banner.querySelector(".lang-go");
      go.textContent = hints[target].go;
      go.setAttribute("href", url);
      go.setAttribute("hreflang", target);
      go.setAttribute("lang", target);
      var dismiss = banner.querySelector(".lang-dismiss");
      dismiss.textContent = hints[target].dismiss;
      dismiss.setAttribute("lang", target);
      banner.querySelector(".lang-text").setAttribute("lang", target);
      banner.hidden = false;
      var close = function () {
        banner.hidden = true;
        storage("set", "obop-lang-dismissed", "1");
      };
      dismiss.addEventListener("click", close);
      go.addEventListener("click", function () {
        storage("set", "obop-lang-dismissed", "1");
      });
    }
  }

  // ---- Search ----
  var forms = doc.querySelectorAll("form.search");
  if (!forms.length) return;
  var indexes = {};

  function loadIndex(locale) {
    if (!indexes[locale]) {
      indexes[locale] = fetch("/search/" + locale + ".json")
        .then(function (r) {
          return r.json();
        })
        .catch(function () {
          return [];
        });
    }
    return indexes[locale];
  }

  function find(index, query, limit) {
    var terms = query
      .toLowerCase()
      .split(/[^\p{L}\p{N}_.-]+/u)
      .filter(Boolean);
    if (!terms.length) return [];
    var hits = [];
    index.forEach(function (d) {
      var title = d[1].toLowerCase();
      var heads = d[3].toLowerCase();
      var text = d[2].toLowerCase();
      var score = 0;
      for (var i = 0; i < terms.length; i++) {
        var t = terms[i];
        var s = 0;
        if (title.indexOf(t) >= 0) s += 8;
        if (heads.indexOf(t) >= 0) s += 4;
        if (text.indexOf(t) >= 0) s += 1;
        if (!s) return;
        score += s;
      }
      hits.push({ d: d, score: score });
    });
    hits.sort(function (a, b) {
      return b.score - a.score;
    });
    return hits.slice(0, limit).map(function (h) {
      return h.d;
    });
  }

  function snippet(text, query) {
    var term = query.toLowerCase().split(/\s+/)[0] || "";
    var at = term ? text.toLowerCase().indexOf(term) : -1;
    var start = Math.max(0, at - 40);
    return (start > 0 ? "..." : "") + text.slice(start, start + 140) + "...";
  }

  function render(list, results, query, rich, empty) {
    results.textContent = "";
    if (!query) {
      results.hidden = true;
      return;
    }
    if (!list.length) {
      var li0 = doc.createElement("li");
      li0.className = "none";
      li0.textContent = empty;
      results.appendChild(li0);
    }
    list.forEach(function (d) {
      var li = doc.createElement("li");
      var a = doc.createElement("a");
      a.href = d[0];
      var strong = doc.createElement("strong");
      strong.textContent = d[1];
      a.appendChild(strong);
      if (rich) {
        var p = doc.createElement("span");
        p.textContent = snippet(d[2], query);
        a.appendChild(p);
      }
      li.appendChild(a);
      results.appendChild(li);
    });
    results.hidden = false;
  }

  forms.forEach(function (form) {
    var input = form.querySelector("input[name=q]");
    var results = form.querySelector(".search-results");
    var locale = form.getAttribute("data-locale") || "en";
    var empty = form.getAttribute("data-empty") || "No results.";
    if (!input || !results) return;
    input.addEventListener("focus", function () {
      loadIndex(locale);
    });
    input.addEventListener("input", function () {
      var q = input.value.trim();
      loadIndex(locale).then(function (idx) {
        render(find(idx, q, 7), results, q, false, empty);
      });
    });
    doc.addEventListener("click", function (e) {
      if (!form.contains(e.target)) results.hidden = true;
    });
    input.addEventListener("keydown", function (e) {
      if (e.key === "Escape") results.hidden = true;
    });
  });

  // The search page: results for ?q= with excerpts.
  var page = doc.getElementById("search-page-results");
  if (page) {
    var loc = page.getAttribute("data-locale") || "en";
    var params = new URLSearchParams(location.search);
    var big = doc.getElementById("q-page");
    var list = doc.createElement("ul");
    list.className = "search-list";
    page.appendChild(list);
    var run = function (q) {
      loadIndex(loc).then(function (idx) {
        render(find(idx, q, 30), list, q, true, page.getAttribute("data-empty") || "No results.");
        if (q && !list.children.length) list.hidden = false;
      });
    };
    if (big) {
      big.value = params.get("q") || "";
      big.addEventListener("input", function () {
        run(big.value.trim());
      });
    }
    if (params.get("q")) run(params.get("q").trim());
  }
  // The estimate never submits the selection. Server fees and one-time AI packs use
  // different currencies, so the two amounts stay separate.
  const pricing = doc.querySelector(".pricing .calculator");
  if (pricing) {
    const find = (selector) => pricing.querySelector(selector);
    const pace = find("[name=pace]");
    const rows = Array.from(pricing.querySelectorAll("tbody tr"));
    const packs = pricing.querySelectorAll(".pack");
    const balance = find(".balance");
    for (const row of rows) {
      row.addEventListener("click", (event) => {
        if (!event.target.closest("input,label")) row.querySelector("input").click();
      });
    }
    const updateEstimate = () => {
      const active = find("input[name=server]:checked")?.closest("tr");
      if (!active) return;
      const server = active.dataset;
      const staff = Number(server.team);
      const coverage = (tokens) => Math.floor(tokens / Number(pace.value));
      for (const row of rows) {
        row.classList.toggle("selected", row === active);
        row.querySelector(".included-users").textContent = coverage(Number(row.dataset.tokens));
      }
      find(".plan-name").textContent = server.name;
      find(".team-size").textContent = server.team;
      find(".traffic").textContent = server.visitors;
      let usd = 0;
      let extra = 0;
      for (const pack of packs) {
        const input = pack.querySelector("input");
        const tokens = Number(input.dataset.tokens);
        pack.querySelector(".pack-coverage span").textContent = coverage(tokens);
        if (input.checked) {
          usd += Number(input.dataset.usd);
          extra += tokens;
        }
      }
      const users = coverage(Number(server.tokens) + extra);
      find(".amount").textContent = server.price;
      find(".pack-price").hidden = !usd;
      find(".pack-price strong").textContent = "$" + usd;
      find(".base-tokens").textContent = server.tokens;
      find(".addon-cost").hidden = !extra;
      find(".addon-cost strong").textContent = "+" + extra;
      find(".total strong").textContent = "≈ " + users;
      balance.textContent =
        users >= staff ? balance.dataset.enough : balance.dataset.short + " · " + (staff - users);
    };
    for (const field of pricing.querySelectorAll("input,select")) field.disabled = false;
    pricing.addEventListener("input", updateEstimate);
    window.addEventListener("pageshow", updateEstimate);
    updateEstimate();
  }

  // Search across all archive pages. Without the index the ordinary pagination
  // still works. Reuse an existing card so the scoped styles stay intact.
  const archive = doc.querySelector(".page.archive");
  if (archive) {
    const lang = archive.dataset.locale;
    const list = archive.querySelector(".articles");
    const initial = Array.from(list.children);
    const count = archive.querySelector("h2 span");
    const originalCount = count.textContent;
    const field = archive.querySelector("input[type=search]");
    const more = archive.querySelector(".more");
    const pages = archive.querySelector("nav");
    const empty = archive.querySelector("[role=status]");
    const card = (post) => {
      const item = initial[0].cloneNode(true);
      item.classList.remove("feature");
      const preview = item.querySelector(".preview");
      preview.loading = "lazy";
      preview.hidden = !post.screenshot;
      if (post.screenshot) preview.src = post.screenshot;
      else preview.removeAttribute("src");
      item.querySelector(".meta strong")?.remove();
      item.querySelector("a").href = post.path;
      const date = item.querySelector("time");
      date.dateTime = post.date;
      date.textContent = post.date;
      item.querySelector(".meta span").hidden = !post.english;
      item.querySelector("h3").textContent = post.title;
      item.querySelector("h3").parentElement.lang = post.english ? "en" : lang;
      item.querySelector("p").textContent = post.description;
      return item;
    };
    fetch("/site/posts-" + lang + ".json")
      .then((r) => (r.ok ? r.json() : []))
      .then((posts) => {
        if (!posts.length || !initial.length) return;
        let matches = [];
        let shown = 0;
        const next = () => {
          list.append(...matches.slice(shown, shown + 7).map(card));
          shown = list.childElementCount;
          more.hidden = shown >= matches.length;
        };
        const search = () => {
          const words = field.value.trim().toLocaleLowerCase(lang).split(/\s+/).filter(Boolean);
          if (pages) pages.hidden = words.length > 0;
          if (!words.length) {
            count.textContent = originalCount;
            list.replaceChildren(...initial);
            empty.hidden = true;
            more.hidden = true;
            return;
          }
          matches = posts.filter((p) => {
            const text = [p.title, p.description, p.date, p.author]
              .join(" ")
              .toLocaleLowerCase(lang);
            return words.every((w) => text.includes(w));
          });
          count.textContent = matches.length;
          empty.hidden = matches.length > 0;
          list.replaceChildren();
          shown = 0;
          next();
        };
        field.addEventListener("input", search);
        more.querySelector("button").addEventListener("click", () => {
          const start = shown;
          next();
          list.children[start]?.querySelector("a").focus();
        });
        field.closest("label").hidden = false;
        search();
      })
      .catch(() => {
        /* The static archive remains available offline. */
      });
  }
})();
