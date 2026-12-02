import { describe, expect, test } from "vitest";
import {
  currentTeachingWeek,
  effectiveCurrentWeek,
  MAX_TEACHING_WEEK,
} from "./courseWeeks";

describe("effectiveCurrentWeek", () => {
  test("advances on Monday 00:00 in Asia/Shanghai regardless of host timezone", () => {
    // 2026-11-29 23:59:59+08:00 is Sunday night (Week 13)
    const anchor = "2026-11-29T15:59:59Z";
    const stillSunday = Date.parse("2026-11-29T15:59:59.900Z");
    const mondayAfterMidnight = Date.parse("2026-11-29T16:00:01Z");

    expect(effectiveCurrentWeek(13, anchor, stillSunday)).toBe(13);
    expect(effectiveCurrentWeek(13, anchor, mondayAfterMidnight)).toBe(14);
  });

  test("handles timezone-less school timestamps and multiple elapsed weeks", () => {
    const anchor = "2026-10-19 09:30:00"; // Monday in week 7
    const threeWeeksLaterWednesday = Date.parse("2026-11-11T10:00:00+08:00");

    expect(effectiveCurrentWeek(7, anchor, threeWeeksLaterWednesday)).toBe(10);
  });

  test("caps at MAX_TEACHING_WEEK and ignores backwards clock skew", () => {
    const anchor = "2026-10-19T00:00:00Z";
    const beforeAnchor = Date.parse("2026-10-18T12:00:00Z");
    const farFuture = Date.parse("2027-06-01T00:00:00Z");

    expect(effectiveCurrentWeek(12, anchor, beforeAnchor)).toBe(12);
    expect(effectiveCurrentWeek(12, anchor, farFuture)).toBe(
      MAX_TEACHING_WEEK,
    );
  });

  test("falls back safely when anchor is missing or invalid", () => {
    const now = Date.parse("2026-12-02T09:00:00+08:00");

    expect(effectiveCurrentWeek(14, undefined, now)).toBe(14);
    expect(effectiveCurrentWeek(14, "invalid-date", now)).toBe(14);
    expect(effectiveCurrentWeek(0, undefined, now)).toBe(1);
  });
});

describe("currentTeachingWeek", () => {
  test("prefers syncedAt.currentWeek over lastSync", () => {
    const now = Date.parse("2026-12-02T09:00:00+08:00"); // Week after 2026-11-29
    const data = {
      currentWeek: 13,
      lastSync: "2026-12-01T09:00:00+08:00",
      syncedAt: {
        currentWeek: "2026-11-28T12:00:00+08:00",
      },
    };

    expect(currentTeachingWeek(data, now)).toBe(14);
  });

  test("keeps demo account week static", () => {
    const now = Date.parse("2026-12-02T09:00:00+08:00");
    const data = {
      currentWeek: 7,
      lastSync: "2026-09-01T09:00:00+08:00",
    };

    expect(currentTeachingWeek(data, now, true)).toBe(7);
  });
});
