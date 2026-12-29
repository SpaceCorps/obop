// Self-hostable, cookieless browser client. No URL, referrer or persistent identifier.
(() => {
  const script = document.currentScript;
  const source = script?.dataset.source;
  if (!source || !/^[a-zA-Z0-9_-]+$/.test(source)) return;
  const endpoint = new URL("/hooks/observe/" + source, script.dataset.endpoint || script.src);
  function send(kind, name, value, tags = {}) {
    void fetch(endpoint, {
      method: "POST",
      mode: "cors",
      credentials: "omit",
      referrerPolicy: "no-referrer",
      keepalive: true,
      body: JSON.stringify({ kind, name, value, tags }),
    }).catch(() => {});
  }
  window.obopObserve = {
    event: (name, tags) => send("event", name, undefined, tags),
    increment: (name, tags, amount = 1) => send("counter", name, amount, tags),
    gauge: (name, value, tags) => send("gauge", name, value, tags),
    histogram: (name, value, tags) => send("histogram", name, value, tags),
  };
  if (script.dataset.auto !== "false") window.obopObserve.event("page_view");
})();
