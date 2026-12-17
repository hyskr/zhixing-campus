import { useEffect, useRef, useState } from "react";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { Download, RefreshCw } from "lucide-react";
import { Button } from "@/components/motion/button";
import type { Account } from "./types";
import RichContent from "./RichContent";
import { queueDownloads } from "./downloadFeedback";
import { useErrorState } from "./ui";
import { withCampusSession } from "./service";

type NoticeAttachment = { url: string; name: string };
type Notice = {
  id?: string;
  title: string;
  author: string;
  date: string;
  content: string;
};

export default function CourseNotices({
  account,
  courseId,
  showGroup,
}: {
  account: Account;
  courseId: string;
  showGroup: boolean;
}) {
  const [rows, setRows] = useState<Notice[]>([]);
  const [error, setError] = useState("");
  const [revision, setRevision] = useState(0);
  useEffect(() => {
    setRows([]);
    setError("");
    if (account.demo || !isTauri()) return;
    let active = true;
    void withCampusSession(account.id, () =>
      invoke<Notice[]>("course_notices", { username: account.id, courseId }),
    )
      .then((items) => {
        if (active) setRows(items);
      })
      .catch((reason) => {
        if (active) setError(String(reason));
      });
    return () => {
      active = false;
    };
  }, [account.id, account.demo, courseId, revision]);

  if (error)
    return (
      <div className="course-notices-error" role="status">
        <span>课程通知读取失败 · {error}</span>
        <Button
          size="sm"
          variant="ghost"
          onClick={() => setRevision((n) => n + 1)}
        >
          <RefreshCw size={14} /> 重试
        </Button>
      </div>
    );
  if (!rows.length) return null;
  return (
    <NoticeList
      key={`${account.id}:${courseId}`}
      account={account}
      courseId={courseId}
      rows={rows}
      showGroup={showGroup}
    />
  );
}

function NoticeList({ account, courseId, rows, showGroup }: {
  account: Account;
  courseId: string;
  rows: Notice[];
  showGroup: boolean;
}) {
  const [expanded, setExpanded] = useState(false);
  const [attachments, setAttachments] = useState(new Map<string, NoticeAttachment>());
  const probes = useRef(new Map<string, Promise<NoticeAttachment | null>>());
  const [, setError] = useErrorState();

  useEffect(() => {
    if (!expanded || account.demo || !isTauri()) return;
    let active = true;
    const cache = probes.current;
    // 先接续折叠前的请求，再为尚未探测的通知分配空位。
    const ids = new Set(cache.keys());
    for (const row of rows) {
      const id = row.id?.trim();
      if (id) ids.add(id);
    }
    const queue = ids.values();
    async function probe() {
      for (const noticeId of queue) {
        if (!active) return;
        let request = cache.get(noticeId);
        if (!request) {
          request = withCampusSession(account.id, () =>
            invoke<NoticeAttachment | null>("course_notice_attachment", {
              username: account.id, courseId, noticeId,
            }),
          ).catch(() => {
            cache.delete(noticeId);
            return null;
          });
          cache.set(noticeId, request);
        }
        const file = await request;
        if (active && file) {
          setAttachments((current) =>
            current.get(noticeId) === file ? current : new Map(current).set(noticeId, file),
          );
        }
      }
    }
    for (let i = 0; i < Math.min(4, ids.size); i++) void probe();
    return () => {
      active = false;
    };
  }, [expanded, account.demo, account.id, courseId, rows]);

  async function download(file: NoticeAttachment) {
    try {
      await queueDownloads(account.id, [
        { ...file, id: crypto.randomUUID(), courseId, kind: "resource" },
      ]);
    } catch (reason) {
      setError(String(reason));
    }
  }

  return (
    <details
      className="course-notices"
      onToggle={(event) => setExpanded(event.currentTarget.open)}
    >
      <summary>
        课程通知{showGroup ? ` · 教学班 ${courseId}` : ""}（{rows.length}）
      </summary>
      {expanded &&
        rows.map((notice, index) => {
          const file = attachments.get(notice.id?.trim() ?? "");
          return (
            <article key={index}>
              <strong>{notice.title || "课程通知"}</strong>
              <small>
                {[notice.author, notice.date].filter(Boolean).join(" · ")}
              </small>
              <RichContent content={notice.content} account={account} />
              {file && (
                <Button
                  className="mt-2 max-w-full"
                  size="sm"
                  variant="secondary"
                  onClick={() => void download(file)}
                >
                  <Download size={14} />
                  <span className="truncate" title={file.name}>附件：{file.name}</span>
                </Button>
              )}
            </article>
          );
        })}
    </details>
  );
}
