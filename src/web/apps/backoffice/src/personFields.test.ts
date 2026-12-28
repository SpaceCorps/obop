// The person fields of a model hold a login (U240): a project's manager counts in Mine, and tasks
// group by their assignee, who is named.
import { describe, expect, it } from "vite-plus/test";
import type { FieldMeta, ModelMeta } from "./api.ts";
import { plainText, registerPeople } from "./format.ts";
import { fillTemplate, holdsLogin, registerOwnFields } from "./presentation.ts";
import { groupable, groupLabel, orderKeys, type Lookup } from "./query.ts";
import { quickFilters } from "./quickFilters.ts";

const f = (name: string, kind: FieldMeta["kind"]): FieldMeta => ({
  name,
  kind,
  description: "",
  class: "none",
  personal_data: false,
  required: false,
});
const model = (name: string, fields: FieldMeta[]): ModelMeta => ({
  name,
  description: "",
  can_create: true,
  can_update: true,
  can_delete: true,
  fields,
  actions: [],
});
const lk: Lookup = { refText: (_, id) => id, refIds: () => [] };

describe("a person field", () => {
  const assignee = f("assignee", "text");

  it("can be grouped by, and its logins are named", () => {
    expect(groupable([f("title", "text"), assignee]).map((x) => x.name)).toEqual(["assignee"]);
    registerPeople((login) => (login === "klara.brandt" ? "Klara Brandt" : undefined));
    expect(groupLabel(assignee, "klara.brandt", lk)).toBe("Klara Brandt");
    expect(groupLabel(assignee, "Somebody typed", lk)).toBe("Somebody typed");
    // By the names shown, not by the logins.
    registerPeople((login) => (login === "a.z" ? "Zoe Abel" : undefined));
    expect(orderKeys(assignee, ["a.z", "bo"], lk)).toEqual(["bo", "a.z"]);
    registerPeople(() => undefined);
  });

  it("is the project manager, for Mine", () => {
    const project = model("projects_project", [f("name", "text"), f("project_manager", "text")]);
    const mine = quickFilters(project, "tom").find((q) => q.key === "mine");
    expect(mine?.filter).toEqual([{ field: "project_manager", op: "eq", value: "tom" }]);
  });
});

describe("a field that holds a login (U235)", () => {
  const author: FieldMeta = { ...f("author_name", "text"), default: "$user" };
  const agent: FieldMeta = f("agent_login", "text");
  const note = model("note", [f("title", "text"), author, agent]);
  note.access = { own: "agent_login" };
  registerOwnFields([note]);

  it("is named in titles, groups and cells; an export keeps the login", () => {
    registerPeople((login) => (login === "klara.brandt" ? "Klara Brandt" : undefined));
    const row = { id: "n1", title: "Call", author_name: "klara.brandt", agent_login: "nobody" };
    expect(fillTemplate(note, row, "{title} · {author_name} · {agent_login}")).toBe(
      "Call · Klara Brandt · nobody",
    );
    expect(groupLabel(author, "klara.brandt", lk)).toBe("Klara Brandt");
    expect(plainText(author, "klara.brandt", lk.refText)).toBe("klara.brandt");
    expect([author, agent, f("title", "text"), f("user", "text")].map(holdsLogin)).toEqual([
      true,
      true,
      false,
      false,
    ]);
    registerPeople(() => undefined);
  });
});

describe("a login the server stamps (U235)", () => {
  it("is named too, and a setting that only ends in _by is not", () => {
    const stamped = ["submitted_by", "verified_by", "changed_by", "reviewed_by"];
    expect(stamped.map((n) => holdsLogin(f(n, "text")))).toEqual([true, true, true, true]);
    expect(holdsLogin(f("group_by", "text"))).toBe(false);
  });
});
