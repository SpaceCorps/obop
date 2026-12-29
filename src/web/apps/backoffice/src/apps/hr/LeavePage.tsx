// Time off: the generic page, except that a new leave request starts on the employee record of the
// person signed in (`hr_employee.user`), so an employee filing their own leave on a phone does not
// have to find themselves in a list of names. The server decides whose request it is
// (`requested_by` is filled from the employee's user); this only saves the search.
import { useEffect, useState } from "react";
import { search } from "../../api.ts";
import { useData } from "../../data.tsx";
import type { ModelPageProps } from "../../extensions.ts";
import { ModelPage } from "../../ModelPage.tsx";
import { EMPLOYEE } from "./links.ts";

/**
 * Who the person signed in is among the employees. "none": no employee has their login. "hidden":
 * the server does not tell this person (no access to the employees or to the field). "failed": no
 * answer, which says nothing about them.
 */
export type MyEmployee =
  | { is: "one"; id: string }
  | { is: "none" | "hidden" }
  | { is: "failed"; error: string };

const cache = new Map<string, Promise<MyEmployee>>();

/** The signed-in user name, as the shell knows it (set by the registration of the app). */
let signedInUser = "";
export function setSignedInUser(user: string): void {
  signedInUser = user;
}

/**
 * The one employee whose `user` is the person signed in. An employee that was found is asked for
 * once per session and user. Any other answer is shared by who asks at the same time and then
 * forgotten: the connection may come back, and HR may link the person during the day.
 */
export function myEmployee(token: string): Promise<MyEmployee> {
  const user = signedInUser;
  if (!user || !token) return Promise.resolve({ is: "hidden" });
  const key = `${token.slice(-8)}:${user}`;
  let p = cache.get(key);
  if (!p) {
    p = search(token, EMPLOYEE, {
      filter: [{ field: "user", op: "eq", value: user }],
      limit: 2,
    }).then((r): MyEmployee => {
      if (!("error" in r) && r.rows.length === 1) return { is: "one", id: r.rows[0]!.id };
      cache.delete(key);
      if (!("error" in r)) return { is: "none" };
      const refused = r.status === 400 || r.status === 403 || r.status === 404;
      return refused ? { is: "hidden" } : { is: "failed", error: r.error };
    });
    cache.set(key, p);
  }
  return p;
}

/** Whether the leave model has an employee to start on (a package before 0.4.0 has no `user`). */
const hasUserField = (p: ModelPageProps) =>
  p.app.module.models.some((m) => m.name === EMPLOYEE && m.fields.some((f) => f.name === "user"));

export function LeavePage(p: ModelPageProps) {
  const { token, mutations } = useData();
  const [me, setMe] = useState({ token: "", id: "" });
  const linked = hasUserField(p);
  useEffect(() => {
    let live = true;
    if (linked)
      void myEmployee(token).then((r) => live && r.is === "one" && setMe({ token, id: r.id }));
    return () => {
      live = false;
    };
    // Asked again with everything else on the page, such as when a lost connection is back.
  }, [token, linked, mutations]);
  // The generic page asks for its starting values each time it opens a new record, under the values
  // it was given (a day picked in the calendar keeps its dates): a new request starts on the
  // person's own employee record.
  const mine = me.token === token && me.id;
  return <ModelPage {...p} takeNewDefaults={() => (mine ? { employee_id: mine } : null)} />;
}
