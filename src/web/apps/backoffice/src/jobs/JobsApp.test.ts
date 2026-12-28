// U041: the Jobs page says in one line whether background work runs on the answering server.
import { expect, it } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import { runningText } from "./JobsApp.tsx";

it("says whether background work runs, and how to set it up when it does not", async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  const on = { attached: true, scheduler: true, workers: true, handlers: true };
  expect(runningText(on)).toBe("Background work runs on this server.");
  expect(runningText({ ...on, attached: false, scheduler: false, workers: false })).toBe(
    "Background work is not set up here. Run obop migrate jobs once, then start the server with --roles http,jobs.",
  );
  // A web node beside a worker node: set up, but not all of it runs here.
  expect(runningText({ ...on, workers: false })).toContain("does not run all of it");
  // The stock build has no job handler: no roles make a worker run, and the line does not ask to.
  for (const roles of [on, { ...on, scheduler: false }]) {
    expect(runningText({ ...roles, workers: false, handlers: false })).toBe(
      "Background work is set up, but no app on this server has jobs to run, so a job put in a queue waits.",
    );
  }
});
