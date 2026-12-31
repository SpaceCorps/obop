// The site ships static HTML. With no script every app still links to its product page.
const picker = document.querySelector(".picker");
if (picker) {
  const links = [...picker.querySelectorAll("[data-sample]")];
  const dialog = picker.querySelector(".app-zoom");
  for (const button of picker.querySelectorAll(".enlarge")) {
    button.addEventListener("click", () => {
      const image = button.querySelector("img").cloneNode();
      dialog.querySelector("img")?.remove();
      image.loading = "eager";
      dialog.append(image);
      dialog.showModal();
      dialog.scrollTo(0, 0);
    });
  }
  dialog.addEventListener("click", (event) => {
    if (event.target === dialog) dialog.close();
  });
  const panels = [...picker.querySelectorAll("[data-example]")];
  function select(id) {
    for (const link of links) {
      link.setAttribute("role", "button");
      link.setAttribute("aria-controls", "examples");
      link.setAttribute("aria-pressed", String(link.dataset.sample === id));
    }
    for (const panel of panels) panel.hidden = panel.dataset.example !== id;
  }
  for (const link of links) {
    link.addEventListener("click", (event) => {
      if (event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
      event.preventDefault();
      select(link.dataset.sample);
      const stage = picker.querySelector("#examples");
      if (stage.getBoundingClientRect().top > innerHeight * 0.7)
        stage.scrollIntoView({ block: "start" });
    });
    link.addEventListener("keydown", (event) => {
      if (event.key === " ") {
        event.preventDefault();
        link.click();
      }
    });
  }
  function filter() {
    const current = links.find((link) => link.getAttribute("aria-pressed") === "true");
    if (!current?.getClientRects().length)
      select(links.find((link) => link.getClientRects().length)?.dataset.sample ?? "crm");
  }
  select("crm");
  picker.addEventListener("change", filter);
  window.addEventListener("pageshow", filter);
}

const chat = document.querySelector(".demo-chat");
if (chat) {
  const levels = [...document.querySelectorAll(".demo-levels button")];
  const reply = chat.querySelector("[data-reply]");
  const status = chat.querySelector(".demo-state small");
  const actions = chat.querySelector(".demo-actions");
  function update(index, choice) {
    const approved = choice === "approve";
    const answered = approved || choice === "decline";
    levels.forEach((button, i) => button.setAttribute("aria-pressed", String(index === i)));
    reply.textContent = answered
      ? approved
        ? "Thank you. The lead is in CRM."
        : "Nothing was changed."
      : levels[index].dataset.reply;
    status.textContent = answered
      ? approved
        ? "Added"
        : "Declined"
      : levels[index].dataset.status;
    actions.hidden = index !== 2;
    for (const button of actions.querySelectorAll("button")) {
      button.hidden = (button.dataset.choice === "reset") !== answered;
    }
    if (choice) actions.querySelector("button:not([hidden])").focus({ preventScroll: true });
  }
  levels.forEach((button, index) => {
    button.disabled = false;
    button.addEventListener("click", () => update(index));
  });
  for (const button of actions.querySelectorAll("button")) {
    button.addEventListener("click", () => update(2, button.dataset.choice));
  }
  document.querySelectorAll(".privacy-toggle button").forEach((button, _, buttons) => {
    button.addEventListener("click", () =>
      buttons.forEach((b) => b.setAttribute("aria-pressed", String(b === button))),
    );
  });
  document.querySelector(".front").classList.add("interactive");
}
