import { expect, it } from "vitest";
import { buildReplayDownloadItems } from "./replayDownloads";
import type { Replay } from "./types";

const lesson: Replay = {
  id: "1", lessonId: "l1", videoId: "v", teacherId: "t", courseId: "c",
  name: "2026-11-11 16:20", teacher: "王公仆", room: "SY302", content: "",
  startTime: "2026-11-11 16:20:00", endTime: "2026-11-11T18:10:00",
};
const options = { courseName: "通信原理", view: "teacher" } as const;

it("同一时段共用视频的双师课节保留教师与下载标识", () => {
  const items = buildReplayDownloadItems([
    lesson,
    { ...lesson, id: "2", lessonId: "l2", teacher: "陆杨", teacherId: "t2" },
  ], options);
  expect(items.map((i) => i.name)).toEqual([
    "2026-11-11_1620-1810_王公仆-教师视角.mp4",
    "2026-11-11_1620-1810_陆杨-教师视角.mp4",
  ]);
  expect(items[1]).toMatchObject({
    courseId: "c", rpId: "v", teacherId: "t2", kind: "replay",
    relativePath: ["通信原理", "课程回放"], view: "teacher",
  });
  expect(items[0].id).not.toBe(items[1].id);
});

it("同日同师按课节、视频与序号去重，缺少课程名时只建回放目录", () => {
  const other = { ...lesson, lessonId: undefined };
  const items = buildReplayDownloadItems([lesson, other, other], {
    courseName: "  ", view: "courseware",
  });
  expect(items.map((item) => item.name)).toEqual(
    ["l1", "v", "v_2"].map((suffix) => `2026-11-11_1620-1810_王公仆_${suffix}-课件视角.mp4`),
  );
  expect(items[0].relativePath).toEqual(["课程回放"]);
});

it("先过滤未发布课节，再决定单节保存位置", () => {
  const pending = { ...lesson, videoId: "" };
  expect(buildReplayDownloadItems([pending], options)).toEqual([]);
  const [item] = buildReplayDownloadItems([lesson, pending], { ...options, view: "student" });
  expect(item.relativePath).toEqual([]);
  expect(item.name).toContain("学生视角.mp4");
});

it("保留自定义课节名，清理标题、教师与视角中的特殊字符", () => {
  const [item] = buildReplayDownloadItems([{
    ...lesson, name: '绪论 /\\:*?"<>|  \x01__  练习', teacher: " 王  老师 ",
  }], { ...options, label: "机位:一" });
  expect(item.name).toBe("2026-11-11_绪论_练习_1620-1810_王 老师-机位_一.mp4");
  const [undated] = buildReplayDownloadItems([{
    ...lesson, name: "复习课", startTime: "", teacher: "",
  }], options);
  expect(undated.name).toBe("复习课-教师视角.mp4");
});
