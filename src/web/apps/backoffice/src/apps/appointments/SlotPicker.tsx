// Appointments: the free times of the chosen resource on the chosen day, inside the booking form.
// It reads the day's other bookings of that resource (`appointments_appointment.search`, the call
// an agent makes for the same question) and shows the 30-minute slots from 08:00 to 18:00 (wider
// when a booking lies outside); a free slot fills Start and End, keeping the length already set.
// A resource for several at once (a group class) is full only at its capacity, and says how many
// places are left. When the times chosen are full it says who is there, before the form is saved.
// When the bookings or the capacity could not be read, no time is offered: it says so and offers to
// try again.
import { useEffect, useRef, useState } from "react";
import { Button, Icon, Notice, t } from "@obop/ui";
import { search } from "../../api.ts";
import { useData } from "../../data.tsx";
import type { RecordSectionProps } from "../../extensions.ts";
import { companyDay, companyMinute, formatDate, validDate } from "../../format.ts";
import { useFieldForm } from "../../inputs/form.ts";
import { serverMessage } from "../../serverMessage.ts";
import { APPOINTMENT, freeSlots, mostAtOnce, overlaps, slotTime, type Booking } from "./slots.ts";
import "./appointments.css";

const str = (v: unknown) => (typeof v === "string" ? v : "");
const minute = (v: unknown): number | null => {
  const n = typeof v === "number" ? v : typeof v === "string" && v.trim() ? Number(v) : NaN;
  return Number.isInteger(n) ? n : null;
};

export function SlotPicker(p: RecordSectionProps) {
  const d = useData();
  const form = useFieldForm();
  const resource = str(form?.peek("resource_id"));
  const day = str(form?.peek("day"));
  const start = minute(form?.peek("start_minute"));
  const end = minute(form?.peek("end_minute"));
  // Null until the bookings are read, and when that failed (`failed`, the server's words).
  const [taken, setTaken] = useState<Booking[] | null>(null);
  const [failed, setFailed] = useState<string | null>(null);
  const [capacity, setCapacity] = useState(1);
  const [tries, setTries] = useState(0);
  const heading = useRef<HTMLHeadingElement>(null);
  const self = p.row?.id ?? "";
  const ready = !!resource && validDate(day);

  useEffect(() => {
    if (!ready) return;
    let live = true;
    setTaken(null);
    setFailed(null);
    void Promise.all([
      // A missed appointment does not hold its place either (`ignore_states` of the server's rule).
      search(d.token, APPOINTMENT, {
        filter: [
          { field: "resource_id", op: "eq", value: resource },
          { field: "day", op: "eq", value: day },
          { field: "state", op: "ne", value: "cancelled" },
          { field: "state", op: "ne", value: "no_show" },
        ],
        limit: 500,
      }),
      search(d.token, "appointments_resource", {
        filter: [{ field: "id", op: "eq", value: resource }],
        limit: 1,
      }),
    ]).then(([r, of]) => {
      if (!live) return;
      if ("error" in r) return setFailed(r.error);
      if ("error" in of) return setFailed(of.error);
      const most = Number(of.rows[0]?.capacity ?? 1);
      setCapacity(most >= 1 ? Math.floor(most) : 1);
      setTaken(
        r.rows
          .filter((x) => x.id !== self)
          .map((x) => ({
            id: x.id,
            title: str(x.title),
            start: minute(x.start_minute) ?? 0,
            end: minute(x.end_minute) ?? 0,
          })),
      );
    });
    return () => {
      live = false;
    };
  }, [d.token, resource, day, self, ready, d.mutations, tries]);

  if (!form || !p.canEdit) return null;
  const locked = p.row && ["done", "cancelled", "no_show"].includes(str(p.row.state));
  if (locked) return null;

  const tryAgain = () => {
    // The button that was pressed goes away.
    heading.current?.focus();
    setTries((n) => n + 1);
  };
  const length = start !== null && end !== null && end > start ? end - start : 30;
  const chosen = start !== null && end !== null && end > start;
  const clash =
    taken && chosen && mostAtOnce(taken, start, end) >= capacity
      ? taken.filter((b) => overlaps(b, start, end))
      : [];
  const left = (from: number, to: number) =>
    t("{left} of {capacity} places left", {
      left: Math.max(0, capacity - mostAtOnce(taken ?? [], from, to)),
      capacity,
    });
  // On today's date (on the company's clock, as the calendar) the slots that have begun are past.
  const now = day === companyDay() ? companyMinute() : undefined;
  const slots = taken ? freeSlots(taken, length, now, capacity) : [];

  return (
    <section className="fsec ap-slots" aria-labelledby="ap-slots-head">
      <h3 className="fsec-head ap-slots-head" id="ap-slots-head" ref={heading} tabIndex={-1}>
        <Icon name="clock" size={16} />
        {t("Free times")}
      </h3>
      {!ready ? (
        <p className="hint">{t("Choose a resource and a day to see the free times.")}</p>
      ) : (
        <>
          {start !== null && end !== null && end <= start && (
            <p className="ap-warn" role="alert">
              <Icon name="warning" size={15} />
              {t("The end is not after the start.")}
            </p>
          )}
          {clash.map((b) => (
            <p key={b.id} className="ap-warn" role="alert">
              <Icon name="warning" size={15} />
              {t("Clashes with {title}, {from} to {to}", {
                title: b.title || t("another booking"),
                from: slotTime(b.start),
                to: slotTime(b.end),
              })}
            </p>
          ))}
          {failed !== null ? (
            <Notice
              tone="danger"
              title={t("Could not load records")}
              action={<Button onClick={tryAgain}>{t("Try again")}</Button>}
            >
              {serverMessage(failed)}
            </Notice>
          ) : (
            <p className="hint ap-slots-sub">
              {taken === null
                ? t("Loading")
                : !slots.some((s) => s.free) && slots.some((s) => s.kind === "past")
                  ? t("{resource} on {day}: no free time left today", {
                      resource: d.refText("appointments_resource", resource),
                      day: formatDate(day),
                    })
                  : t(
                      "{resource} on {day}: {count, plural, =0 {fully booked} one {# free slot} other {# free slots}}",
                      {
                        resource: d.refText("appointments_resource", resource),
                        day: formatDate(day),
                        count: slots.filter((s) => s.free).length,
                      },
                    )}
            </p>
          )}
          {taken !== null && chosen && capacity > 1 && (
            <p className="hint ap-slots-sub">{left(start, end)}</p>
          )}
          {taken !== null && (
            <div className="ap-slot-grid" role="group" aria-label={t("Free times")}>
              {slots.map((s) => {
                const picked = start === s.start && end === s.start + length;
                return (
                  <button
                    key={s.start}
                    type="button"
                    className={`ap-slot is-${s.kind}${picked ? " is-chosen" : ""}`}
                    disabled={!s.free || p.busy}
                    aria-pressed={picked}
                    title={
                      s.kind === "booked"
                        ? t("Booked")
                        : s.kind === "past"
                          ? t("Passed")
                          : s.kind === "short"
                            ? t("Free, but too short for {length} minutes", { length })
                            : capacity > 1
                              ? left(s.start, s.start + length)
                              : undefined
                    }
                    onClick={() =>
                      form.fill({
                        start_minute: String(s.start),
                        end_minute: String(s.start + length),
                      })
                    }
                  >
                    {slotTime(s.start)}
                  </button>
                );
              })}
            </div>
          )}
          {slots.some((s) => s.kind === "past") && (
            <p className="hint ap-slots-legend">{t("Earlier times today have passed.")}</p>
          )}
          {slots.some((s) => s.kind === "short") && (
            <p className="hint ap-slots-legend">
              {t(
                "Struck through: booked. Dashed: free, but too short for {length} minutes from there.",
                { length },
              )}
            </p>
          )}
        </>
      )}
    </section>
  );
}
