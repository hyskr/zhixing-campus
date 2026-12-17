import { beforeEach, expect, it, vi } from "vitest";
import { invoke, isTauri } from "@tauri-apps/api/core";
import {
  availableUploads,
  canReuseUpload,
  checkUploadUrls,
  isSubmittedForHomework,
  markUploadsSubmitted,
  type UploadUrlStatus,
} from "./learning";
import type { Account, UploadedFile } from "./types";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn(), isTauri: vi.fn() }));
const account: Account = {
  id: "10001",
  name: "测试",
  studentId: "10001",
  department: "学院",
  identity: "学生",
  demo: false,
  color: "blue",
};
const record = (id: string): UploadedFile => ({
  id,
  name: id,
  url: "https://files.bjtu.edu.cn/" + id,
  size: 1,
  visitName: id,
  uploadedAt: "",
});
const call = vi.mocked(invoke);
beforeEach(() => {
  call.mockReset();
  vi.mocked(isTauri).mockReturnValue(true);
});

it("同账号批量去重并仅检查未缓存的地址，复用时重新检查", async () => {
  const file = record("cache");
  const next = record("next");
  call.mockResolvedValueOnce({ [file.url]: "valid" });
  await checkUploadUrls(account, [file.url, file.url]);
  expect(call).toHaveBeenLastCalledWith("check_upload_urls", {
    username: account.id,
    urls: [file.url],
  });
  call.mockResolvedValueOnce({ [next.url]: "unknown" });
  await expect(checkUploadUrls(account, [file.url, next.url])).resolves.toEqual(
    {
      [file.url]: "valid",
      [next.url]: "unknown",
    },
  );
  expect(call).toHaveBeenLastCalledWith("check_upload_urls", {
    username: account.id,
    urls: [next.url],
  });
  call.mockResolvedValueOnce({ [file.url]: "expired" });
  expect(await canReuseUpload(account, file)).toBe(false);
  expect((await checkUploadUrls(account, [file.url]))[file.url]).toBe(
    "expired",
  );
  expect(call).toHaveBeenCalledTimes(3);
  call.mockRejectedValueOnce(new Error("offline"));
  expect(await canReuseUpload(account, next)).toBe(true);
});

it("后台检查迟到时保留手动刷新的结果", async () => {
  const url = record("overlap").url;
  let finish!: (value: Record<string, UploadUrlStatus>) => void;
  call.mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        finish = resolve;
      }),
  );
  const first = checkUploadUrls(account, [url]);
  const second = checkUploadUrls(account, [url]);
  call.mockResolvedValueOnce({ [url]: "expired" });
  await checkUploadUrls(account, [url], { fresh: true });
  finish({ [url]: "valid" });
  await expect(Promise.all([first, second])).resolves.toEqual([
    { [url]: "expired" },
    { [url]: "expired" },
  ]);
  expect(call).toHaveBeenCalledTimes(2);
});

it("演示与浏览器预览直接放行，真实账号分别验证", async () => {
  const url = record("accounts").url;
  expect(await checkUploadUrls({ ...account, demo: true }, [url])).toEqual({
    [url]: "valid",
  });
  vi.mocked(isTauri).mockReturnValue(false);
  expect(await checkUploadUrls(account, [url])).toEqual({ [url]: "valid" });
  expect(call).not.toHaveBeenCalled();
  vi.mocked(isTauri).mockReturnValue(true);
  call
    .mockResolvedValueOnce({ [url]: "expired" })
    .mockResolvedValueOnce({ [url]: "valid" });
  expect(await checkUploadUrls(account, [url])).toEqual({ [url]: "expired" });
  expect(await checkUploadUrls({ ...account, id: "20002" }, [url])).toEqual({
    [url]: "valid",
  });
});

it("清理记录和附件勾选只移除明确失效的文件", () => {
  const [ok, gone, unknown, unchecked] = [
    "ok",
    "gone",
    "unknown",
    "unchecked",
  ].map(record);
  expect(
    availableUploads([ok, gone, unknown, unchecked], {
      [ok.url]: "valid",
      [gone.url]: "expired",
      [unknown.url]: "unknown",
    }),
  ).toEqual([ok, unknown, unchecked]);
});

it("提交记录按账号与 visitName 标记，去重且允许用于其他作业", () => {
  const id = "submit";
  const key = `zhixing.uploads.${id}`;
  const file = record("file");
  const alias = { ...file, id: "alias" };
  const data = new Map([[key, JSON.stringify([file, alias, record("other")])]]);
  const events = new EventTarget();
  const listener = vi.fn();
  events.addEventListener(`uploads:${id}`, listener);
  vi.stubGlobal("window", events);
  vi.stubGlobal("localStorage", {
    getItem: (name: string) => data.get(name),
    setItem: (name: string, value: string) => data.set(name, value),
  });
  try {
    expect(isSubmittedForHomework(file, "h1")).toBe(false);
    markUploadsSubmitted(id, [file.visitName, file.visitName], "h1");
    markUploadsSubmitted(id, [file.visitName], "h1");
    const [first, second, other] = JSON.parse(data.get(key)!);
    expect(listener).toHaveBeenCalledTimes(1);
    expect(first.submittedHomeworkIds).toEqual(["h1"]);
    expect(isSubmittedForHomework(second, "h1")).toBe(true);
    expect(isSubmittedForHomework(first, "h2")).toBe(false);
    expect(isSubmittedForHomework(first)).toBe(false);
    expect(isSubmittedForHomework(other, "h1")).toBe(false);
    markUploadsSubmitted(id, [file.visitName], "h2");
    markUploadsSubmitted("other-account", [file.visitName], "h3");
    expect(JSON.parse(data.get(key)!)[0].submittedHomeworkIds).toEqual(["h1", "h2"]);
    expect(data.size).toBe(1);
  } finally {
    vi.unstubAllGlobals();
  }
});
