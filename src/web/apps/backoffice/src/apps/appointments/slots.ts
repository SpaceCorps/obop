// The slots of a day for one resource: every 30 minutes from 08:00 to 18:00, wider when a booking
// lies outside those hours; a slot is free when an appointment of `length` minutes starting there
// ends by midnight and, at every moment of it, fewer bookings than the resource's capacity run (the
// count the server makes, engine/model_rules.rs). On today's date a slot that has already begun is
// past.
import { clockText } from "../../inputs/display.ts";
export const APPOINTMENT = "appointments_appointment";
export const STEP = 30;
const OPEN = 8 * 60;
const CLOSE = 18 * 60;

export type Booking = { id: string; title: string; start: number; end: number };
/**
 * `free`: a booking of the chosen length fits there. `short`: the half hour itself is free, but the
 * chosen length runs into a booking (or past midnight). `booked`: another booking covers it.
 * `past`: the day is today and the slot began before the current minute.
 */
export type Slot = { start: number; free: boolean; kind: "free" | "short" | "booked" | "past" };

/** Whether `b` overlaps the time from `start` to `end` (touching ends do not overlap). */
export const overlaps = (b: Booking, start: number, end: number): boolean =>
  b.start < end && start < Math.max(b.end, b.start + 1);

/** The most bookings that run at one moment from `start` to `end`. */
export function mostAtOnce(taken: readonly Booking[], start: number, end: number): number {
  const points = taken
    .filter((b) => overlaps(b, start, end))
    .flatMap((b) => [
      [Math.max(b.start, start), 1],
      [Math.min(Math.max(b.end, b.start + 1), end), -1],
    ]) as [number, number][];
  // At one minute a booking that ends is counted off before one that begins.
  points.sort((a, b) => a[0] - b[0] || a[1] - b[1]);
  let now = 0;
  let most = 0;
  for (const [, d] of points) most = Math.max(most, (now += d));
  return most;
}

/**
 * `now`: the current minute of the day when the day shown is today (see `minuteIn`); slots that
 * start before it are past and cannot be chosen. Leave it out for any other day. `capacity`: how
 * many bookings the resource takes at once.
 */
export function freeSlots(
  taken: readonly Booking[],
  length: number,
  now?: number,
  capacity = 1,
): Slot[] {
  // An appointment may be shorter than a slot; without a length it takes a whole one.
  const len = length <= 0 ? STEP : length;
  let from = OPEN;
  let to = CLOSE;
  for (const b of taken) {
    from = Math.min(from, Math.floor(b.start / STEP) * STEP);
    to = Math.max(to, Math.ceil(b.end / STEP) * STEP);
  }
  to = Math.min(to, 1440);
  const out: Slot[] = [];
  for (let s = from; s + STEP <= to; s += STEP) {
    if (now !== undefined && s < now) {
      out.push({ start: s, free: false, kind: "past" });
      continue;
    }
    const free = s + len <= 1440 && mostAtOnce(taken, s, s + len) < capacity;
    const booked = mostAtOnce(taken, s, s + STEP) >= capacity;
    out.push({ start: s, free, kind: free ? "free" : booked ? "booked" : "short" });
  }
  return out;
}

/** The current minute of the day (0 to 1439) in `zone`; the browser's own where the zone is unknown. */
export function minuteIn(zone: string, now = new Date()): number {
  try {
    const p = new Intl.DateTimeFormat("en-GB", {
      timeZone: zone,
      hour: "2-digit",
      minute: "2-digit",
      hourCycle: "h23",
    }).formatToParts(now);
    const h = Number(p.find((x) => x.type === "hour")?.value);
    const m = Number(p.find((x) => x.type === "minute")?.value);
    if (Number.isInteger(h) && Number.isInteger(m)) return (h % 24) * 60 + m;
  } catch {
    /* an unknown zone */
  }
  return now.getHours() * 60 + now.getMinutes();
}

/**
 * A time of day on the 24-hour clock (`10:30`), the one the Start and End inputs show and every
 * list writes (`clockText`), so the slots and the inputs of the form read alike (S5).
 */
export const slotTime = (minutes: number): string => clockText(minutes);
