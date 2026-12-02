import { beforeEach, describe, expect, test, vi } from "vitest";

const { invokeMock } = vi.hoisted(() => ({
  invokeMock: vi.fn(),
}));

vi.mock("@tauri-apps/api/core", () => ({
  invoke: invokeMock,
  isTauri: () => false,
}));

import {
  copyHomeworkDetail,
  formatHomeworkCopy,
  getPreferredCopyFormat,
  HOMEWORK_COPY_FORMAT_STORAGE_KEY,
  setPreferredCopyFormat,
} from "./homeworkCopy";

function installMemoryLocalStorage() {
  const store = new Map<string, string>();
  Object.defineProperty(globalThis, "localStorage", {
    configurable: true,
    value: {
      getItem: (key: string) => store.get(key) ?? null,
      setItem: (key: string, value: string) => {
        store.set(key, value);
      },
      removeItem: (key: string) => {
        store.delete(key);
      },
      clear: () => {
        store.clear();
      },
    },
  });
}

describe("formatHomeworkCopy", () => {
  const sampleHtml = `
    <div class="WordSection" style="color: #fff; background: #111;">
      <h2>实验要求</h2>
      <p>请阅读 <a href="download?id=42">指导书</a> 并完成 <strong>第 1 部分</strong> 与 <em>第 2 部分</em>。</p>
      <ul>
        <li>验证 0 &lt; x &lt; 10</li>
        <li>提交 <code>report.pdf</code><br/>截止前勿忘</li>
      </ul>
      <table>
        <tr><th>项目</th><th>分值</th></tr>
        <tr><td>实验</td><td>60</td></tr>
      </table>
      <script>alert("xss")</script>
      <style>.danger { display: none; }</style>
      <p>危险链接：<a href="javascript:alert(1)">点击</a></p>
    </div>
  `;

  const attachments = [
    { name: "实验模板.docx", url: "/ve/download?file=1" },
    { name: "离线说明.txt" },
  ];

  test("formats clean Markdown with normalized relative URLs and stripped XSS", () => {
    const result = formatHomeworkCopy(
      {
        course: "操作系统",
        title: "第一次实验",
        contentHtml: sampleHtml,
        attachments,
      },
      "markdown",
    );

    expect(result.text).toContain("# 第一次实验");
    expect(result.text).toContain("课程：操作系统");
    expect(result.text).toContain("## 实验要求");
    expect(result.text).toContain(
      "[指导书](http://123.121.147.7:88/ve/download?id=42)",
    );
    expect(result.text).toContain("**第 1 部分**");
    expect(result.text).toContain("*第 2 部分*");
    expect(result.text).toContain("- 验证 0 < x < 10");
    expect(result.text).toContain("| 项目 | 分值 |");
    expect(result.text).toContain("| 实验 | 60 |");
    expect(result.text).toContain(
      "- [实验模板.docx](http://123.121.147.7:88/ve/download?file=1)",
    );
    expect(result.text).toContain("- 离线说明.txt");
    expect(result.text).not.toContain("alert");
    expect(result.text).not.toContain(".danger");
    expect(result.text).not.toContain("javascript:");
  });

  test("formats plain text with readable links and attachment list", () => {
    const result = formatHomeworkCopy(
      {
        course: "操作系统",
        title: "第一次实验",
        contentHtml: sampleHtml,
        attachments,
      },
      "text",
    );

    expect(result.text).toContain("第一次实验\n\n课程：操作系统");
    expect(result.text).toContain(
      "指导书 (http://123.121.147.7:88/ve/download?id=42)",
    );
    expect(result.text).toContain("- 验证 0 < x < 10");
    expect(result.text).toContain(
      "附件：\n- 实验模板.docx (http://123.121.147.7:88/ve/download?file=1)\n- 离线说明.txt",
    );
    expect(result.text).not.toContain("<script");
  });

  test("formats sanitized HTML without inline styles, scripts, or unsafe hrefs", () => {
    const result = formatHomeworkCopy(
      {
        title: "HTML <安全> 标题",
        contentHtml: sampleHtml,
        attachments: [{ name: "指导.pdf", url: "https://example.edu/guide.pdf" }],
      },
      "html",
    );

    expect(result.text).toContain("<h1>HTML &lt;安全&gt; 标题</h1>");
    expect(result.text).toContain(
      '<a href="http://123.121.147.7:88/ve/download?id=42">指导书</a>',
    );
    expect(result.text).toContain(
      '<h2>附件</h2><ul><li><a href="https://example.edu/guide.pdf">指导.pdf</a></li></ul>',
    );
    expect(result.text).not.toContain("style=");
    expect(result.text).not.toContain("WordSection");
    expect(result.text).not.toContain("<script");
    expect(result.text).not.toContain("javascript:");
  });

  test("formats rich mode with both HTML payload and plain text fallback", () => {
    const result = formatHomeworkCopy(
      {
        title: "实验二",
        contentHtml: "<p>第一行<br/>第二行</p>",
      },
      "rich",
    );

    expect(result.html).toContain("<h1>实验二</h1>");
    expect(result.html).toContain("<p>第一行<br />第二行</p>");
    expect(result.text).toBe("实验二\n\n第一行\n第二行");
  });

  test("preserves line breaks for plain text contentHtml without tags", () => {
    const result = formatHomeworkCopy(
      {
        title: "纯文本作业",
        contentHtml: "第一段第一行\n第一段第二行\n\n第二段",
      },
      "markdown",
    );

    expect(result.text).toBe(
      "# 纯文本作业\n\n第一段第一行\n第一段第二行\n\n第二段",
    );
  });

  test("keeps math comparisons like 0 < x < 5 intact", () => {
    const result = formatHomeworkCopy(
      {
        title: "高数作业",
        contentHtml: "<p>已知 0 < x < 5，求极值</p>",
      },
      "text",
    );

    expect(result.text).toContain("已知 0 < x < 5，求极值");
  });
});

describe("copy format preferences and clipboard fallback", () => {
  beforeEach(() => {
    installMemoryLocalStorage();
    invokeMock.mockReset();
  });

  test("reads default markdown and persists selected format", () => {
    expect(getPreferredCopyFormat()).toBe("markdown");
    setPreferredCopyFormat("rich");
    expect(localStorage.getItem(HOMEWORK_COPY_FORMAT_STORAGE_KEY)).toBe("rich");
    expect(getPreferredCopyFormat()).toBe("rich");

    localStorage.setItem(HOMEWORK_COPY_FORMAT_STORAGE_KEY, "unknown");
    expect(getPreferredCopyFormat()).toBe("markdown");
  });

  test("falls back to plain text when ClipboardItem rich write is unavailable", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(globalThis, "navigator", {
      configurable: true,
      value: {
        clipboard: { writeText },
      },
    });

    const outcome = await copyHomeworkDetail(
      {
        title: "实验三",
        contentHtml: "<p>内容</p>",
      },
      "rich",
    );

    expect(outcome).toEqual({ format: "rich", usedFallbackText: true });
    expect(writeText).toHaveBeenCalledWith("实验三\n\n内容");
  });
});
