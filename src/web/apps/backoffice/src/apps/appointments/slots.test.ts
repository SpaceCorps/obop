import { describe, expect, it } from "vite-plus/test";
import { freeSlots, minuteIn, mostAtOnce, overlaps } from "./slots.ts";

const b = (start: number, end: number) => ({ id: `${start}`, title: "", start, end });

describe("slots", () => {
  it("offers 08:00 to 17:30 on an empty day", () => {
    const s = freeSlots([], 30);
    expect(s[0]).toEqual({ start: 480, free: true, kind: "free" });
    expect(s.at(-1)).toEqual({ start: 1050, free: true, kind: "free" });
    expect(s).toHaveLength(20);
  });
  it("marks the slots a booking covers, with the length asked", () => {
    const s = freeSlots([b(600, 660)], 60);
    const free = (m: number) => s.find((x) => x.start === m)?.free;
    expect(free(540)).toBe(true); // 09:00 to 10:00 touches 10:00
    expect(free(570)).toBe(false);
    expect(free(600)).toBe(false);
    expect(free(630)).toBe(false);
    expect(free(660)).toBe(true);
  });
  it("tells a slot that is too short from a booked one", () => {
    const s = freeSlots([b(600, 660)], 60);
    const kind = (m: number) => s.find((x) => x.start === m)?.kind;
    expect(kind(570)).toBe("short"); // 09:30 is free, but an hour from there runs into 10:00
    expect(kind(600)).toBe("booked");
    expect(kind(630)).toBe("booked");
    expect(kind(540)).toBe("free");
  });
  it("checks an appointment under half an hour with its own length", () => {
    const at = (taken: ReturnType<typeof b>[], m: number, length: number, capacity = 1) =>
      freeSlots(taken, length, undefined, capacity).find((x) => x.start === m);
    const free = { free: true, kind: "free" };
    const booked = { free: false, kind: "booked" };
    const after = [b(615, 630)]; // 10:15 to 10:30
    expect(at(after, 600, 15)).toMatchObject(free);
    expect(at(after, 600, 20)).toMatchObject(booked);
    expect(at(after, 600, 30)).toMatchObject(booked);
    expect(at(after, 570, 30)).toMatchObject(free);
    expect(at(after, 570, 60)).toMatchObject({ free: false, kind: "short" });
    const before = [b(585, 600)]; // 09:45 to 10:00
    expect(at(before, 600, 15)).toMatchObject(free);
    expect(at(before, 570, 15)).toMatchObject(free);
    expect(at([b(600, 610)], 600, 15)).toMatchObject(booked);
    // A resource for two at once is full from 10:15 only.
    const two = [b(600, 630), { ...b(615, 630), id: "x" }];
    expect(at(two, 600, 15, 2)).toMatchObject(free);
    expect(at(two, 600, 30, 2)).toMatchObject(booked);
    expect(at(two, 600, 15, 1)).toMatchObject(booked);
    // The last slot of the day, 23:30.
    const late = [b(1425, 1440)];
    expect(at(late, 1410, 15)).toMatchObject(free);
    expect(at(late, 1410, 30)).toMatchObject(booked);
    expect(at([b(1380, 1410), b(1439, 1440)], 1410, 15)).toMatchObject(free);
  });
  it("takes half an hour when there is no length", () => {
    expect(freeSlots([b(615, 630)], 0)).toEqual(freeSlots([b(615, 630)], 30));
  });
  it("widens the day to a booking outside the hours", () => {
    const s = freeSlots([b(1200, 1260)], 30);
    expect(s.at(-1)!.start).toBe(1230);
  });
  it("treats an empty booking as one minute", () => {
    expect(overlaps(b(600, 600), 600, 630)).toBe(true);
    expect(overlaps(b(600, 660), 660, 690)).toBe(false);
  });
  it("marks the slots that began before now as past on today's date", () => {
    const s = freeSlots([b(1200, 1260)], 30, 19 * 60 + 55);
    const kind = (m: number) => s.find((x) => x.start === m)?.kind;
    expect(kind(480)).toBe("past");
    expect(s.find((x) => x.start === 480)?.free).toBe(false);
    expect(kind(1170)).toBe("past"); // 19:30 began at 19:30
    expect(kind(1200)).toBe("booked"); // 20:00 is still ahead
    expect(kind(1230)).toBe("booked");
    expect(s.filter((x) => x.free)).toHaveLength(0);
    const later = freeSlots([], 30, 600);
    expect(later.find((x) => x.start === 570)?.kind).toBe("past");
    expect(later.find((x) => x.start === 600)?.kind).toBe("free");
  });
  it("reads the minute of the day in the instance's zone", () => {
    const at = new Date("2026-11-16T18:55:00Z");
    expect(minuteIn("Europe/Berlin", at)).toBe(19 * 60 + 55);
    expect(minuteIn("UTC", at)).toBe(18 * 60 + 55);
  });
});

describe("a group resource (U172)", () => {
  const three = [b(600, 660), { ...b(600, 660), id: "x" }, { ...b(600, 660), id: "y" }];
  it("is booked only when the most at one moment reaches its capacity", () => {
    const kind = (all: typeof three, m: number) =>
      freeSlots(all, 30, undefined, 4).find((x) => x.start === m)?.kind;
    expect(kind(three, 600)).toBe("free");
    expect(kind([...three, { ...b(600, 630), id: "z" }], 600)).toBe("booked");
    expect(kind([...three, { ...b(600, 630), id: "z" }], 630)).toBe("free");
  });
  it("counts bookings that follow each other once", () => {
    const apart = [b(600, 615), b(615, 630)];
    expect(mostAtOnce(apart, 600, 630)).toBe(1);
    expect(freeSlots(apart, 30, undefined, 2).find((x) => x.start === 600)?.free).toBe(true);
    expect(mostAtOnce([...apart, b(600, 630)], 600, 630)).toBe(2);
  });
});
