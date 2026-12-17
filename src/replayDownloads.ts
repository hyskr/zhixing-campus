import type { DownloadItem, Replay, ReplayLink } from "./types";

export const REPLAY_VIEWS = [
  { value: "teacher", label: "教师视角" },
  { value: "courseware", label: "课件视角" },
  { value: "student", label: "学生视角" },
] as const;
export type ReplayView = (typeof REPLAY_VIEWS)[number]["value"];

function clean(value: string) {
  return value
    .replace(/[\x00-\x1f\x7f/\\:*?"<>|]/g, "_")
    .replace(/\s+/g, " ")
    .replace(/(?:\s*_\s*)+/g, "_")
    .trim()
    .replace(/^_+|_+$/g, "");
}

function time(value: string) {
  const match = /(?:^|[T ])([01]\d|2[0-3]):([0-5]\d)/.exec(value);
  return match && match[1] + match[2];
}

function replayName(replay: Replay) {
  const date = /^\d{4}-\d{2}-\d{2}/.exec(replay.startTime)?.[0];
  const title = replay.name.trim();
  const name = date
    ? title.startsWith(date) || !title ? date : `${date}_${title}`
    : title || "课程回放";
  const start = time(replay.startTime);
  const end = time(replay.endTime);
  const range = start && end && `${start}-${end}`;
  return clean([name, range, replay.teacher.trim()].filter(Boolean).join("_")) || "课程回放";
}

type ReplayOptions = { courseName: string } & (
  | { view: ReplayView; label?: string }
  | Pick<ReplayLink, "view" | "label">
);

export function buildReplayDownloadItems(
  replays: Replay[],
  { courseName, view, label }: ReplayOptions,
): DownloadItem[] {
  const playable = replays.filter((replay) => replay.videoId);
  const names = playable.map(replayName);
  const counts = new Map<string, number>();
  for (const name of names) counts.set(name, (counts.get(name) ?? 0) + 1);
  const used = new Set<string>();
  const viewLabel = clean(label || REPLAY_VIEWS.find((v) => v.value === view)?.label || view);
  const relativePath = playable.length > 1
    ? [courseName.trim(), "课程回放"].filter(Boolean)
    : [];

  return playable.map((replay, index) => {
    const name = names[index];
    const suffix = (counts.get(name) ?? 0) > 1
      ? "_" + (clean(replay.lessonId ?? "") || clean(replay.videoId) || index + 1)
      : "";
    const base = name + suffix;
    let unique = base;
    let number = 2;
    while (used.has(unique)) unique = `${base}_${number++}`;
    used.add(unique);
    return {
      id: crypto.randomUUID(),
      name: `${unique}-${viewLabel}.mp4`,
      courseId: replay.courseId,
      rpId: replay.videoId,
      teacherId: replay.teacherId,
      kind: "replay",
      view,
      relativePath,
    };
  });
}
