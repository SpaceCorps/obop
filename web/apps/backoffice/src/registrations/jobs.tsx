// The Jobs app draws its own overview (D100, J3): the queues with their counts and a pause or
// resume for each, the jobs that run now and the dead letters with a Revive button. The lists of
// queues, jobs and schedules are the generated pages of the same app.
import { JobsApp } from "../jobs/JobsApp.tsx";
import { registerAppPages } from "../extensions.ts";
import { OVERVIEW } from "../route.ts";

registerAppPages("jobs", {
  use: (ctx) =>
    ctx && (!ctx.route.model || ctx.route.model === OVERVIEW)
      ? { page: <JobsApp app={ctx.app} />, overview: true }
      : {},
});
