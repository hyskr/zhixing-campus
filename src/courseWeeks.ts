// https://github.com/HFDLYS/BJTUselfService/commit/6c6f856e90cb69670b91165b8d563840716a6bca
import { schoolTime } from "./schoolTime";
import type { CampusData } from "./types";

const DAY_MS = 86_400_000;
const BEIJING_OFFSET_MS = 8 * 60 * 60 * 1000;
export const MAX_TEACHING_WEEK = 30;

function beijingMondayIndex(timestamp: number): number {
  const beijingDay = Math.floor((timestamp + BEIJING_OFFSET_MS) / DAY_MS);
  return Math.floor((beijingDay + 3) / 7);
}

function clampTeachingWeek(week: number): number {
  if (!Number.isFinite(week)) return 1;
  return Math.min(MAX_TEACHING_WEEK, Math.max(1, Math.trunc(week)));
}

export function effectiveCurrentWeek(
  savedWeek: number,
  anchor?: string,
  now = Date.now(),
): number {
  const baseWeek = clampTeachingWeek(savedWeek);
  const anchorText = anchor?.trim();
  if (!anchorText || !Number.isFinite(now)) return baseWeek;
  const anchorMs = schoolTime(anchorText);
  if (!Number.isFinite(anchorMs)) return baseWeek;
  const elapsedWeeks = Math.max(
    0,
    beijingMondayIndex(now) - beijingMondayIndex(anchorMs),
  );
  return Math.min(MAX_TEACHING_WEEK, baseWeek + elapsedWeeks);
}

export function currentTeachingWeek(
  data: Pick<CampusData, "currentWeek" | "lastSync" | "syncedAt">,
  now = Date.now(),
  demo = false,
): number {
  if (demo) return clampTeachingWeek(data.currentWeek);
  return effectiveCurrentWeek(
    data.currentWeek,
    data.syncedAt?.currentWeek ?? data.lastSync,
    now,
  );
}

export function isInWeek(text: string, week: number) {
  const normalized = text
    .replace(/[\s第周]/g, "")
    .replace(/[，、]/g, ",")
    .replace(/（/g, "(")
    .replace(/）/g, ")")
    .replace(/[－—~～至]/g, "-");
  if (!/\d/.test(normalized)) return true;
  return normalized.split(",").some((part) => {
    const match = /^(\d+)(?:-(\d+))?(?:\(([单双])\)|([单双]))?$/.exec(part);
    if (!match) return false;
    const start = Number(match[1]),
      end = Number(match[2] ?? match[1]);
    const parity = match[3] ?? match[4];
    return (
      week >= start &&
      week <= end &&
      (!parity || week % 2 === (parity === "单" ? 1 : 0))
    );
  });
}
