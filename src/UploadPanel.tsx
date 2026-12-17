import FileActionsSheet from "./FileActionsSheet";
import { useCompactLayout } from "./platform";
import { useErrorState } from "./ui";
import { useFeedback } from "./ui";
import {
  FileUpload,
  createFileUploadItem,
  type FileUploadItem,
} from "@/components/motion/file-upload";
import { Checkbox } from "@/components/motion/checkbox";
// 参考来源：参考上传记录保存、链接复制及附件复用的功能组织；界面与存储由本项目实现。
// https://github.com/s1y4x1/BJTU-course-assistant/blob/3a7748fb558667b7d2e27ce4e502e1c350b5a553/modules/ve/uploader/saved-uploads.js
// https://github.com/s1y4x1/BJTU-course-assistant/blob/3a7748fb558667b7d2e27ce4e502e1c350b5a553/modules/ve/uploader/index.js
import {
  useEffect,
  useRef,
  useState,
  type Dispatch,
  type SetStateAction,
} from "react";
import { Button } from "@/components/motion/button";
import {
  Copy,
  Download,
  FileText,
  MoreVertical,
  LoaderCircle,
  Trash2,
  Upload,
} from "lucide-react";
import { useFilePreview } from "./FilePreview";
import type { Account, UploadedFile } from "./types";
import { usePreferences } from "./preferences";
import {
  availableUploads,
  canReuseUpload,
  checkUploadUrls,
  isSubmittedForHomework,
  copyLinks,
  downloadFiles,
  uploadFile,
  useUploads,
  useUploadStatuses,
} from "./learning";
import { formatBytes } from "./Downloads";
import { fullDate } from "./ui";
interface UploadPanelProps {
  account: Account;
  noteId?: string;
  selection?: UploadedFile[];
  onSelection?: Dispatch<SetStateAction<UploadedFile[]>>;
}

export default function UploadPanel(props: UploadPanelProps) {
  return <AccountUploads key={props.account.id} {...props} />;
}

function AccountUploads({
  account,
  noteId,
  selection,
  onSelection,
}: UploadPanelProps) {
  const compactLayout = useCompactLayout();
  const [moreFile, setMoreFile] = useState<UploadedFile | null>(null);
  const setMessage = useFeedback("success");
  const preview = useFilePreview();
  const { preferences } = usePreferences();
  const { files, update } = useUploads(account.id);
  const statuses = useUploadStatuses(account, files);
  const expiredCount = files.length - availableUploads(files, statuses).length;
  const mounted = useRef(true);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);
  useEffect(() => {
    if (
      onSelection &&
      selection?.some((file) => statuses[file.url] === "expired")
    ) {
      onSelection((current) => availableUploads(current, statuses));
      setMessage("该文件在学校服务器已失效，请重新上传", "error");
    }
  }, [selection, onSelection, statuses, setMessage]);
  const [queue, setQueue] = useState<FileUploadItem[]>([]);
  const [busy, setBusy] = useState(false),
    [error, setError] = useErrorState();
  async function upload(values: File[], added?: FileUploadItem[]) {
    if (busy || !values.length) return;
    const batch =
      added ?? values.map((file, index) => createFileUploadItem(file, index));
    if (!added) setQueue((current) => [...current, ...batch]);
    setQueue((current) =>
      current.map((item) =>
        batch.some((entry) => entry.id === item.id)
          ? { ...item, status: "queued", progress: 0, error: undefined }
          : item,
      ),
    );
    setBusy(true);
    setError("");
    let records = [...files];
    try {
      for (let i = 0; i < values.length; i++) {
        const file = values[i];
        setQueue((current) =>
          current.map((item) =>
            item.id === batch[i].id
              ? { ...item, status: "uploading", error: undefined }
              : item,
          ),
        );
        setMessage(`正在上传 ${i + 1}/${values.length} · ${file.name}`, "info");
        const known = preferences.reuseUploads
          ? records.find(
              (v) =>
                !isSubmittedForHomework(v, noteId) &&
                v.name === file.name &&
                v.size === file.size &&
                v.lastModified === file.lastModified,
            )
          : undefined;
        const reusable = known && (await canReuseUpload(account, known));
        if (!mounted.current) return;
        const reuse =
          reusable &&
          window.confirm(
            `“${file.name}”已有上传记录，是否直接复用？\n取消将重新上传。`,
          );
        const result = reuse ? known : await uploadFile(account, file, noteId);
        if (!reuse) {
          const addRecord = (current: UploadedFile[]) => [
            result,
            ...current.filter(
              (f) => f.id !== result.id && (reusable || f.id !== known?.id),
            ),
          ];
          records = update(addRecord, preferences.saveUploads);
          if (known?.url === result.url) {
            await checkUploadUrls(account, [result.url], { fresh: true });
          }
        }
        if (!mounted.current) return;
        onSelection?.((current) =>
          current.some((f) => f.id === result.id)
            ? current
            : [...current, result],
        );
        setQueue((current) =>
          current.map((item) =>
            item.id === batch[i].id
              ? { ...item, status: "success", progress: 100 }
              : item,
          ),
        );
      }
      setMessage(`已处理 ${values.length} 个文件`);
    } catch (e) {
      setQueue((current) =>
        current.map((item) =>
          batch.some((added) => added.id === item.id) &&
          item.status !== "success"
            ? { ...item, status: "error", error: String(e) }
            : item,
        ),
      );
      setError(String(e));
      setMessage("");
    } finally {
      setBusy(false);
    }
  }
  function paste(data: DataTransfer) {
    const values = Array.from(data.files);
    if (values.length) {
      void upload(values);
      return;
    }
    const text = data.getData("text/plain");
    if (text.trim())
      void upload([
        new File(
          [text],
          `粘贴文本-${new Date().toISOString().slice(0, 19).replace(/[:T]/g, "-")}.txt`,
          { type: "text/plain" },
        ),
      ]);
  }
  function toggle(file: UploadedFile, checked: boolean) {
    if (!onSelection || statuses[file.url] === "expired" || isSubmittedForHomework(file, noteId))
      return;
    onSelection((current) =>
      checked ? [...current, file] : current.filter((f) => f.id !== file.id),
    );
    if (checked) void checkUploadUrls(account, [file.url], { fresh: true });
  }
  async function action(fn: () => Promise<unknown>, success: string) {
    setError("");
    try {
      await fn();
      setMessage(success);
    } catch (e) {
      setError(String(e));
    }
  }
  function removeRecord(file: UploadedFile) {
    update(
      (current) => current.filter((f) => f.id !== file.id),
      preferences.saveUploads,
    );
    onSelection?.((current) => current.filter((f) => f.id !== file.id));
  }
  return (
    <div className="upload-area">
      <div
        className="upload-drop"
        tabIndex={0}
        role="group"
        aria-label={
          compactLayout ? "选择手机文件上传" : "文件上传，支持拖放与粘贴"
        }
        onPaste={(event) => {
          event.preventDefault();
          paste(event.clipboardData);
        }}
      >
        <FileUpload
          value={queue}
          onValueChange={setQueue}
          onFilesAdded={(items, files) => void upload(files, items)}
          onRetry={(item) => {
            if (item.file) void upload([item.file], [item]);
          }}
          disabled={busy}
          multiple
          title={compactLayout ? "添加文件" : "拖放文件，或选择文件"}
          description={
            compactLayout
              ? "使用系统文件选择器，可一次选择多个文件。"
              : "也可在此按 ⌘V / Ctrl+V 粘贴文件；粘贴文字会转为 TXT 上传。"
          }
          browseLabel="选择文件"
          className="campus-upload"
        />
      </div>
      {busy && <progress className="upload-wait" aria-label="正在上传文件" />}

      <div className="upload-record-heading">
        <h3>
          已上传文件 <span className="count-pill">{files.length}</span>
        </h3>
        {onSelection && <span>勾选作为本次作业附件</span>}
        {expiredCount > 0 && (
          <Button
            size="sm"
            variant="secondary"
            onClick={() =>
              update(
                (current) => availableUploads(current, statuses),
                preferences.saveUploads,
              )
            }
          >
            清理失效记录（{expiredCount}）
          </Button>
        )}
      </div>
      {!files.length && (
        <p className="quiet-empty">上传成功的文件会显示在这里。</p>
      )}
      <div className="upload-records">
        {files.map((file) => (
          <div
            className="uploaded-row"
            key={file.id}
            role="button"
            tabIndex={0}
            onClick={() => preview(file, account)}
            onKeyDown={(event) => {
              if (event.target !== event.currentTarget) return;
              if (event.key === "Enter" || event.key === " ") {
                event.preventDefault();
                preview(file, account);
              }
            }}
            onContextMenu={(event) => {
              if (compactLayout) {
                event.preventDefault();
                setMoreFile(file);
              }
            }}
          >
            {onSelection && (
              <span onClick={(event) => event.stopPropagation()}>
                <Checkbox
                  aria-label={`选择附件 ${file.name}`}
                  checked={!!selection?.some((f) => f.id === file.id)}
                  disabled={statuses[file.url] === "expired" || isSubmittedForHomework(file, noteId)}
                  onCheckedChange={(checked) => toggle(file, checked)}
                />
              </span>
            )}
            <FileText size={18} />
            <div className="file-row-info">
              <div className="upload-record-name">
                <strong>{file.name}</strong>
                {statuses[file.url] === "expired" && (
                  <span className="upload-status-expired">已失效</span>
                )}
              </div>
              <small>
                {isSubmittedForHomework(file, noteId)
                  ? "已用于本作业，请重新上传"
                  : `${formatBytes(file.size)} · ${fullDate(file.uploadedAt)}`}
              </small>
            </div>
            <Button
              size="sm"
              variant="secondary"
              onClick={(event) => {
                event.stopPropagation();
                preview(file, account);
              }}
            >
              查看
            </Button>
            {compactLayout ? (
              <Button
                size="icon"
                variant="ghost"
                className="mobile-file-more"
                aria-label={`文件操作 ${file.name}`}
                onClick={(event) => {
                  event.stopPropagation();
                  setMoreFile(file);
                }}
              >
                <MoreVertical size={19} />
              </Button>
            ) : (
              <>
                <Button
                  size="sm"
                  variant="ghost"
                  aria-label={`复制 ${file.name} 链接`}
                  onClick={(event) => {
                    event.stopPropagation();
                    void action(() => copyLinks(account, [file]), "链接已复制");
                  }}
                >
                  <Copy size={14} />
                </Button>
                <Button
                  size="sm"
                  variant="ghost"
                  aria-label={`下载 ${file.name}`}
                  onClick={(event) => {
                    event.stopPropagation();
                    void action(() => downloadFiles(account, [file]), "");
                  }}
                >
                  <Download size={14} />
                </Button>
                <Button
                  size="sm"
                  variant="ghost"
                  aria-label={`移除 ${file.name} 的本地记录`}
                  onClick={(event) => {
                    event.stopPropagation();
                    removeRecord(file);
                  }}
                >
                  <Trash2 size={14} />
                </Button>
              </>
            )}
          </div>
        ))}
      </div>
      {compactLayout && (
        <FileActionsSheet
          open={!!moreFile}
          title={moreFile?.name || "文件"}
          onClose={() => setMoreFile(null)}
          actions={
            moreFile
              ? [
                  {
                    id: "copy",
                    label: "复制链接",
                    icon: <Copy size={19} />,
                    run: () =>
                      action(
                        () => copyLinks(account, [moreFile]),
                        "链接已复制",
                      ),
                  },
                  {
                    id: "download",
                    label: "下载文件",
                    icon: <Download size={19} />,
                    run: () =>
                      action(() => downloadFiles(account, [moreFile]), ""),
                  },
                  {
                    id: "remove",
                    label: "移除本机上传记录",
                    icon: <Trash2 size={19} />,
                    run: () => removeRecord(moreFile),
                  },
                ]
              : []
          }
        />
      )}
    </div>
  );
}
