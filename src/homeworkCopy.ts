import { copyText } from "./learning";

export type HomeworkCopyFormat = "markdown" | "rich" | "text" | "html";

export interface HomeworkCopyAttachment {
  name: string;
  url?: string;
}

export interface HomeworkCopyInput {
  course?: string;
  title: string;
  contentHtml: string;
  attachments?: HomeworkCopyAttachment[];
  baseUrl?: string;
}

export interface FormattedHomeworkCopy {
  format: HomeworkCopyFormat;
  text: string;
  html?: string;
}

export interface CopyHomeworkResult {
  format: HomeworkCopyFormat;
  usedFallbackText: boolean;
}

export const COURSE_PLATFORM_BASE_URL = "http://123.121.147.7:88/ve/";
export const HOMEWORK_COPY_FORMAT_STORAGE_KEY = "zhixing.homeworkCopyFormat";

export const HOMEWORK_COPY_FORMATS: {
  id: HomeworkCopyFormat;
  label: string;
  description: string;
}[] = [
  { id: "markdown", label: "Markdown", description: "适合笔记软件与大模型对话" },
  { id: "rich", label: "富文本", description: "保留干净排版，适合 Word 与邮件" },
  { id: "text", label: "纯文本", description: "仅保留清晰可读的文本与链接" },
  { id: "html", label: "HTML 源码", description: "输出干净无污染的 HTML 片段" },
];

type HtmlNode =
  | { type: "text"; value: string }
  | {
      type: "element";
      tag: string;
      attrs: Record<string, string>;
      children: HtmlNode[];
    };

const VOID_TAGS = new Set([
  "area",
  "base",
  "br",
  "col",
  "embed",
  "hr",
  "img",
  "input",
  "link",
  "meta",
  "param",
  "source",
  "track",
  "wbr",
]);

const DROP_CONTENT_TAGS = new Set([
  "embed",
  "iframe",
  "noscript",
  "object",
  "script",
  "style",
  "svg",
  "template",
]);

const BLOCK_TAGS = new Set([
  "address",
  "article",
  "aside",
  "blockquote",
  "dd",
  "div",
  "dl",
  "dt",
  "fieldset",
  "figcaption",
  "figure",
  "footer",
  "form",
  "h1",
  "h2",
  "h3",
  "h4",
  "h5",
  "h6",
  "header",
  "hr",
  "li",
  "main",
  "nav",
  "ol",
  "p",
  "pre",
  "section",
  "table",
  "ul",
]);

const ALLOWED_HTML_TAGS = new Set([
  "a",
  "b",
  "blockquote",
  "br",
  "code",
  "del",
  "div",
  "em",
  "h1",
  "h2",
  "h3",
  "h4",
  "h5",
  "h6",
  "hr",
  "i",
  "img",
  "li",
  "ol",
  "p",
  "pre",
  "s",
  "span",
  "strong",
  "sub",
  "sup",
  "table",
  "tbody",
  "td",
  "tfoot",
  "th",
  "thead",
  "tr",
  "u",
  "ul",
]);

const NAMED_ENTITIES: Record<string, string> = {
  amp: "&",
  apos: "'",
  copy: "©",
  gt: ">",
  hellip: "…",
  ldquo: "“",
  lsquo: "‘",
  lt: "<",
  mdash: "—",
  nbsp: " ",
  ndash: "–",
  quot: '"',
  rdquo: "”",
  reg: "®",
  rsquo: "’",
};

function isValidFormat(value: unknown): value is HomeworkCopyFormat {
  return (
    value === "markdown" ||
    value === "rich" ||
    value === "text" ||
    value === "html"
  );
}

export function getPreferredCopyFormat(): HomeworkCopyFormat {
  try {
    if (typeof localStorage === "undefined") return "markdown";
    const stored = localStorage.getItem(HOMEWORK_COPY_FORMAT_STORAGE_KEY);
    return isValidFormat(stored) ? stored : "markdown";
  } catch {
    return "markdown";
  }
}

export function setPreferredCopyFormat(format: HomeworkCopyFormat): void {
  try {
    if (typeof localStorage === "undefined") return;
    localStorage.setItem(HOMEWORK_COPY_FORMAT_STORAGE_KEY, format);
  } catch {
    // Ignore storage write errors in restricted WebViews or private mode.
  }
}

export function decodeHtmlEntities(text: string): string {
  return text.replace(
    /&(#x[0-9a-fA-F]+|#[0-9]+|[a-zA-Z]+);/g,
    (full, entity: string) => {
      if (entity.startsWith("#x") || entity.startsWith("#X")) {
        const code = Number.parseInt(entity.slice(2), 16);
        if (
          Number.isInteger(code) &&
          code > 0 &&
          code <= 0x10ffff &&
          (code < 0xd800 || code > 0xdfff)
        ) {
          return String.fromCodePoint(code);
        }
        return full;
      }
      if (entity.startsWith("#")) {
        const code = Number.parseInt(entity.slice(1), 10);
        if (
          Number.isInteger(code) &&
          code > 0 &&
          code <= 0x10ffff &&
          (code < 0xd800 || code > 0xdfff)
        ) {
          return String.fromCodePoint(code);
        }
        return full;
      }
      return NAMED_ENTITIES[entity.toLowerCase()] ?? full;
    },
  );
}

export function escapeHtml(text: string): string {
  return text
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;")
    .replaceAll("'", "&#39;");
}

export function safeCopyUrl(
  rawUrl?: string,
  baseUrl = COURSE_PLATFORM_BASE_URL,
): string {
  const trimmed = decodeHtmlEntities(rawUrl ?? "").trim();
  if (!trimmed || trimmed.startsWith("#")) return "";
  try {
    const resolved = new URL(trimmed, baseUrl);
    if (
      resolved.protocol === "http:" ||
      resolved.protocol === "https:" ||
      resolved.protocol === "mailto:"
    ) {
      return resolved.href;
    }
    return "";
  } catch {
    return "";
  }
}

function parseAttributes(rawAttrs: string): Record<string, string> {
  const attrs: Record<string, string> = {};
  const attrRegex =
    /([a-zA-Z0-9_:-]+)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'=<>`]+)))?/g;
  let match: RegExpExecArray | null;
  while ((match = attrRegex.exec(rawAttrs)) !== null) {
    const name = match[1].toLowerCase();
    const rawValue = match[2] ?? match[3] ?? match[4] ?? "";
    attrs[name] = decodeHtmlEntities(rawValue);
  }
  return attrs;
}

function findTagEnd(source: string, startAfterName: number): number {
  let quote: '"' | "'" | null = null;
  for (let i = startAfterName; i < source.length; i += 1) {
    const ch = source[i];
    if (quote) {
      if (ch === quote) quote = null;
      continue;
    }
    if (ch === '"' || ch === "'") {
      quote = ch;
    } else if (ch === ">") {
      return i;
    }
  }
  return -1;
}

function closeAutoTags(
  stack: { tag: string; children: HtmlNode[] }[],
  nextTag: string,
): void {
  const top = stack[stack.length - 1]?.tag;
  if (nextTag === "li") {
    for (let i = stack.length - 1; i >= 1; i -= 1) {
      if (stack[i].tag === "li") {
        stack.length = i;
        return;
      }
      if (stack[i].tag === "ul" || stack[i].tag === "ol") return;
    }
  }
  if (top === "p" && BLOCK_TAGS.has(nextTag)) {
    stack.pop();
    return;
  }
  if ((nextTag === "td" || nextTag === "th") && (top === "td" || top === "th")) {
    stack.pop();
    return;
  }
  if (nextTag === "tr") {
    for (let i = stack.length - 1; i >= 1; i -= 1) {
      if (stack[i].tag === "tr") {
        stack.length = i;
        return;
      }
      if (
        stack[i].tag === "table" ||
        stack[i].tag === "thead" ||
        stack[i].tag === "tbody" ||
        stack[i].tag === "tfoot"
      ) {
        return;
      }
    }
  }
}

function normalizePlainInput(raw: string): string {
  const normalized = raw.replace(/\r\n?/g, "\n").trim();
  if (!normalized) return "";
  if (/<\/?[a-zA-Z][^>]*>/.test(normalized)) return normalized;
  return normalized
    .split(/\n{2,}/)
    .map((para) => `<p>${escapeHtml(para).replaceAll("\n", "<br />")}</p>`)
    .join("");
}

export function parseHtmlFragment(rawInput: string): HtmlNode[] {
  const source = normalizePlainInput(rawInput);
  if (!source) return [];

  const rootChildren: HtmlNode[] = [];
  const stack: { tag: string; children: HtmlNode[] }[] = [
    { tag: "#root", children: rootChildren },
  ];

  const appendText = (value: string) => {
    if (!value) return;
    const current = stack[stack.length - 1].children;
    const prev = current[current.length - 1];
    if (prev && prev.type === "text") {
      prev.value += value;
    } else {
      current.push({ type: "text", value });
    }
  };

  let pos = 0;
  while (pos < source.length) {
    const nextLt = source.indexOf("<", pos);
    if (nextLt === -1) {
      appendText(decodeHtmlEntities(source.slice(pos)));
      break;
    }
    if (nextLt > pos) {
      appendText(decodeHtmlEntities(source.slice(pos, nextLt)));
    }

    if (source.startsWith("<!--", nextLt)) {
      const endComment = source.indexOf("-->", nextLt + 4);
      pos = endComment === -1 ? source.length : endComment + 3;
      continue;
    }
    if (source.startsWith("<![CDATA[", nextLt)) {
      const endCdata = source.indexOf("]]>", nextLt + 9);
      if (endCdata === -1) {
        appendText(source.slice(nextLt + 9));
        break;
      }
      appendText(source.slice(nextLt + 9, endCdata));
      pos = endCdata + 3;
      continue;
    }
    if (source.startsWith("<!", nextLt) || source.startsWith("<?", nextLt)) {
      const endSpecial = source.indexOf(">", nextLt + 2);
      pos = endSpecial === -1 ? source.length : endSpecial + 1;
      continue;
    }

    const closeMatch = /^<\/([a-zA-Z][a-zA-Z0-9:-]*)\s*>/.exec(
      source.slice(nextLt),
    );
    if (closeMatch) {
      const closeTag = closeMatch[1].toLowerCase();
      for (let i = stack.length - 1; i >= 1; i -= 1) {
        if (stack[i].tag === closeTag) {
          stack.length = i;
          break;
        }
      }
      pos = nextLt + closeMatch[0].length;
      continue;
    }

    const openMatch = /^<([a-zA-Z][a-zA-Z0-9:-]*)(?=[\s/>])/.exec(
      source.slice(nextLt),
    );
    if (!openMatch) {
      appendText("<");
      pos = nextLt + 1;
      continue;
    }

    const tagName = openMatch[1].toLowerCase();
    const tagEnd = findTagEnd(source, nextLt + 1 + openMatch[1].length);
    if (tagEnd === -1) {
      appendText("<");
      pos = nextLt + 1;
      continue;
    }

    let rawAttrs = source.slice(nextLt + 1 + openMatch[1].length, tagEnd);
    const selfClosing = rawAttrs.trimEnd().endsWith("/");
    if (selfClosing) {
      rawAttrs = rawAttrs.replace(/\/\s*$/, "");
    }

    if (DROP_CONTENT_TAGS.has(tagName)) {
      if (selfClosing || VOID_TAGS.has(tagName)) {
        pos = tagEnd + 1;
      } else {
        const closeRe = new RegExp(`</${tagName}\\s*>`, "i");
        const tailMatch = closeRe.exec(source.slice(tagEnd + 1));
        pos = tailMatch
          ? tagEnd + 1 + tailMatch.index + tailMatch[0].length
          : source.length;
      }
      continue;
    }

    const element: HtmlNode = {
      type: "element",
      tag: tagName,
      attrs: parseAttributes(rawAttrs),
      children: [],
    };
    closeAutoTags(stack, tagName);
    stack[stack.length - 1].children.push(element);
    if (!selfClosing && !VOID_TAGS.has(tagName)) {
      stack.push({ tag: tagName, children: element.children });
    }
    pos = tagEnd + 1;
  }

  return rootChildren;
}

function collapseInlineWhitespace(text: string): string {
  return text.replace(/[\t\r\n ]+/g, " ");
}

function extractRawText(nodes: HtmlNode[]): string {
  return nodes
    .map((node) =>
      node.type === "text" ? node.value : node.tag === "br" ? "\n" : extractRawText(node.children),
    )
    .join("");
}

function sanitizeNodes(nodes: HtmlNode[], baseUrl: string): HtmlNode[] {
  const result: HtmlNode[] = [];
  for (const node of nodes) {
    if (node.type === "text") {
      if (node.value) result.push(node);
      continue;
    }
    const { tag, attrs } = node;
    if (DROP_CONTENT_TAGS.has(tag)) continue;

    const cleanChildren = sanitizeNodes(node.children, baseUrl);
    if (!ALLOWED_HTML_TAGS.has(tag)) {
      result.push(...cleanChildren);
      continue;
    }

    if (tag === "a") {
      const href = safeCopyUrl(attrs.href, baseUrl);
      if (!href) {
        result.push(...cleanChildren);
        continue;
      }
      result.push({
        type: "element",
        tag: "a",
        attrs: { href },
        children: cleanChildren.length > 0 ? cleanChildren : [{ type: "text", value: href }],
      });
      continue;
    }

    if (tag === "img") {
      const src = safeCopyUrl(attrs.src, baseUrl);
      const alt = (attrs.alt ?? "").trim();
      if (!src) {
        if (alt) result.push({ type: "text", value: `[图片: ${alt}]` });
        continue;
      }
      result.push({
        type: "element",
        tag: "img",
        attrs: alt ? { src, alt } : { src },
        children: [],
      });
      continue;
    }

    const safeAttrs: Record<string, string> = {};
    if ((tag === "td" || tag === "th") && attrs.colspan) {
      const n = Number.parseInt(attrs.colspan, 10);
      if (n > 1) safeAttrs.colspan = String(n);
    }
    if ((tag === "td" || tag === "th") && attrs.rowspan) {
      const n = Number.parseInt(attrs.rowspan, 10);
      if (n > 1) safeAttrs.rowspan = String(n);
    }
    if (tag === "ol" && attrs.start) {
      const n = Number.parseInt(attrs.start, 10);
      if (Number.isFinite(n) && n !== 1) safeAttrs.start = String(n);
    }

    if (
      !VOID_TAGS.has(tag) &&
      cleanChildren.length === 0 &&
      tag !== "td" &&
      tag !== "th"
    ) {
      continue;
    }

    result.push({
      type: "element",
      tag,
      attrs: safeAttrs,
      children: cleanChildren,
    });
  }
  return result;
}

function serializeHtmlNodes(nodes: HtmlNode[]): string {
  return nodes
    .map((node) => {
      if (node.type === "text") return escapeHtml(node.value);
      const attrEntries = Object.entries(node.attrs).map(
        ([k, v]) => ` ${k}="${escapeHtml(v)}"`,
      );
      if (VOID_TAGS.has(node.tag)) {
        return `<${node.tag}${attrEntries.join("")} />`;
      }
      return `<${node.tag}${attrEntries.join("")}>${serializeHtmlNodes(node.children)}</${node.tag}>`;
    })
    .join("");
}

function collectTableRows(node: Extract<HtmlNode, { type: "element" }>): Extract<HtmlNode, { type: "element" }>[][] {
  const rows: Extract<HtmlNode, { type: "element" }>[][] = [];
  const visit = (cur: HtmlNode) => {
    if (cur.type !== "element") return;
    if (cur.tag === "tr") {
      const cells = cur.children.filter(
        (c): c is Extract<HtmlNode, { type: "element" }> =>
          c.type === "element" && (c.tag === "td" || c.tag === "th"),
      );
      if (cells.length > 0) rows.push(cells);
      return;
    }
    cur.children.forEach(visit);
  };
  visit(node);
  return rows;
}

function nodesToMarkdown(
  nodes: HtmlNode[],
  baseUrl: string,
  listDepth = 0,
): string {
  return nodes
    .map((node) => nodeToMarkdown(node, baseUrl, listDepth))
    .join("");
}

function wrapInline(prefix: string, suffix: string, content: string): string {
  const trimmed = content.trim();
  if (!trimmed) return "";
  const leading = /^\s/.test(content) ? " " : "";
  const trailing = /\s$/.test(content) ? " " : "";
  return `${leading}${prefix}${trimmed}${suffix}${trailing}`;
}

function nodeToMarkdown(
  node: HtmlNode,
  baseUrl: string,
  listDepth: number,
): string {
  if (node.type === "text") {
    return collapseInlineWhitespace(node.value);
  }

  const { tag, attrs, children } = node;
  if (DROP_CONTENT_TAGS.has(tag)) return "";

  if (tag === "br") return "\n";
  if (tag === "hr") return "\n\n---\n\n";

  if (/^h[1-6]$/.test(tag)) {
    const level = Number(tag[1]);
    const text = nodesToMarkdown(children, baseUrl, listDepth)
      .replace(/\s+/g, " ")
      .trim();
    return text ? `\n\n${"#".repeat(level)} ${text}\n\n` : "";
  }

  if (tag === "p" || tag === "div" || tag === "section" || tag === "article") {
    const inner = nodesToMarkdown(children, baseUrl, listDepth)
      .replace(/[ \t]+\n/g, "\n")
      .replace(/\n[ \t]+/g, "\n")
      .trim();
    return inner ? `\n\n${inner}\n\n` : "";
  }

  if (tag === "strong" || tag === "b") {
    return wrapInline("**", "**", nodesToMarkdown(children, baseUrl, listDepth));
  }
  if (tag === "em" || tag === "i") {
    return wrapInline("*", "*", nodesToMarkdown(children, baseUrl, listDepth));
  }
  if (tag === "s" || tag === "del") {
    return wrapInline("~~", "~~", nodesToMarkdown(children, baseUrl, listDepth));
  }

  if (tag === "pre") {
    const code = extractRawText(children).replace(/^\n+|\n+$/g, "");
    if (!code) return "";
    const fence = code.includes("```") ? "````" : "```";
    return `\n\n${fence}\n${code}\n${fence}\n\n`;
  }

  if (tag === "code") {
    const code = extractRawText(children).replace(/\s+/g, " ").trim();
    if (!code) return "";
    if (code.includes("`")) return `\`\` ${code} \`\``;
    return `\`${code}\``;
  }

  if (tag === "blockquote") {
    const inner = nodesToMarkdown(children, baseUrl, listDepth)
      .replace(/\n{3,}/g, "\n\n")
      .trim();
    if (!inner) return "";
    const quoted = inner
      .split("\n")
      .map((line) => (line.trim() ? `> ${line}` : ">"))
      .join("\n");
    return `\n\n${quoted}\n\n`;
  }

  if (tag === "a") {
    const href = safeCopyUrl(attrs.href, baseUrl);
    const label = nodesToMarkdown(children, baseUrl, listDepth)
      .replace(/\s+/g, " ")
      .trim();
    if (!href) return label;
    return `[${label || href}](${href})`;
  }

  if (tag === "img") {
    const src = safeCopyUrl(attrs.src, baseUrl);
    const alt = (attrs.alt ?? "").trim();
    if (!src) return alt ? `[图片: ${alt}]` : "";
    return `![${alt}](${src})`;
  }

  if (tag === "ul" || tag === "ol") {
    const start = tag === "ol" ? Math.max(1, Number.parseInt(attrs.start ?? "1", 10) || 1) : 1;
    let index = start;
    const lines: string[] = [];
    for (const child of children) {
      if (child.type !== "element" || child.tag !== "li") continue;
      const marker = tag === "ol" ? `${index}. ` : "- ";
      index += 1;
      const rawItem = nodesToMarkdown(child.children, baseUrl, listDepth + 1)
        .replace(/\n{3,}/g, "\n\n")
        .trim();
      if (!rawItem) continue;
      const indent = "  ".repeat(listDepth);
      const [firstLine, ...rest] = rawItem.split("\n");
      const formattedRest = rest
        .map((line) => (line.trim() ? `${indent}  ${line}` : ""))
        .join("\n");
      lines.push(
        formattedRest
          ? `${indent}${marker}${firstLine}\n${formattedRest}`
          : `${indent}${marker}${firstLine}`,
      );
    }
    return lines.length > 0 ? `\n\n${lines.join("\n")}\n\n` : "";
  }

  if (tag === "table") {
    const rows = collectTableRows(node);
    if (rows.length === 0) return "";
    const colCount = Math.max(...rows.map((r) => r.length));
    const renderRow = (cells: Extract<HtmlNode, { type: "element" }>[]) => {
      const padded = Array.from({ length: colCount }, (_, idx) => {
        const cell = cells[idx];
        if (!cell) return "";
        return nodesToMarkdown(cell.children, baseUrl, listDepth)
          .replace(/\s+/g, " ")
          .trim()
          .replaceAll("|", "\\|");
      });
      return `| ${padded.join(" | ")} |`;
    };
    const header = renderRow(rows[0]);
    const separator = `| ${Array.from({ length: colCount }, () => "---").join(" | ")} |`;
    const body = rows.slice(1).map(renderRow);
    return `\n\n${[header, separator, ...body].join("\n")}\n\n`;
  }

  return nodesToMarkdown(children, baseUrl, listDepth);
}

function nodesToPlainText(nodes: HtmlNode[], baseUrl: string): string {
  return nodes.map((n) => nodeToPlainText(n, baseUrl)).join("");
}

function nodeToPlainText(node: HtmlNode, baseUrl: string): string {
  if (node.type === "text") {
    return collapseInlineWhitespace(node.value);
  }
  const { tag, attrs, children } = node;
  if (DROP_CONTENT_TAGS.has(tag)) return "";
  if (tag === "br") return "\n";
  if (tag === "hr") return "\n\n---\n\n";

  if (tag === "pre") {
    const raw = extractRawText(children).replace(/^\n+|\n+$/g, "");
    return raw ? `\n\n${raw}\n\n` : "";
  }
  if (tag === "a") {
    const href = safeCopyUrl(attrs.href, baseUrl);
    const label = nodesToPlainText(children, baseUrl).replace(/\s+/g, " ").trim();
    if (!href) return label;
    if (!label || label === href) return href;
    return `${label} (${href})`;
  }
  if (tag === "img") {
    const src = safeCopyUrl(attrs.src, baseUrl);
    const alt = (attrs.alt ?? "").trim();
    if (!src) return alt ? `[图片: ${alt}]` : "";
    return alt ? `[图片: ${alt}] (${src})` : `[图片] (${src})`;
  }
  if (tag === "ul" || tag === "ol") {
    const start = tag === "ol" ? Math.max(1, Number.parseInt(attrs.start ?? "1", 10) || 1) : 1;
    let index = start;
    const lines: string[] = [];
    for (const child of children) {
      if (child.type !== "element" || child.tag !== "li") continue;
      const prefix = tag === "ol" ? `${index}. ` : "- ";
      index += 1;
      const itemText = nodesToPlainText(child.children, baseUrl)
        .replace(/[ \t]+\n/g, "\n")
        .replace(/\n{3,}/g, "\n\n")
        .trim();
      if (itemText) lines.push(`${prefix}${itemText}`);
    }
    return lines.length > 0 ? `\n\n${lines.join("\n")}\n\n` : "";
  }
  if (tag === "table") {
    const rows = collectTableRows(node);
    const lines = rows
      .map((row) =>
        row
          .map((cell) =>
            nodesToPlainText(cell.children, baseUrl).replace(/\s+/g, " ").trim(),
          )
          .join("\t"),
      )
      .filter((line) => line.trim().length > 0);
    return lines.length > 0 ? `\n\n${lines.join("\n")}\n\n` : "";
  }
  if (BLOCK_TAGS.has(tag)) {
    const inner = nodesToPlainText(children, baseUrl)
      .replace(/[ \t]+\n/g, "\n")
      .replace(/\n[ \t]+/g, "\n")
      .trim();
    return inner ? `\n\n${inner}\n\n` : "";
  }
  return nodesToPlainText(children, baseUrl);
}

function finalizeLines(raw: string): string {
  return raw
    .replace(/[ \t]+\n/g, "\n")
    .replace(/\n{3,}/g, "\n\n")
    .trim();
}

function resolveAttachments(
  attachments: HomeworkCopyAttachment[] | undefined,
  baseUrl: string,
): { name: string; url: string }[] {
  return (attachments ?? [])
    .map((item) => ({
      name: item.name.trim() || "未命名附件",
      url: safeCopyUrl(item.url, baseUrl),
    }))
    .filter((item) => item.name.length > 0);
}

export function formatHomeworkCopy(
  input: HomeworkCopyInput,
  format: HomeworkCopyFormat,
): FormattedHomeworkCopy {
  const baseUrl = input.baseUrl ?? COURSE_PLATFORM_BASE_URL;
  const title = input.title.trim() || "未命名作业";
  const course = input.course?.trim() ?? "";
  const parsed = parseHtmlFragment(input.contentHtml);
  const cleanNodes = sanitizeNodes(parsed, baseUrl);
  const attachments = resolveAttachments(input.attachments, baseUrl);

  if (format === "markdown") {
    const parts: string[] = [`# ${title}`];
    if (course) parts.push(`课程：${course}`);
    const body = finalizeLines(nodesToMarkdown(cleanNodes, baseUrl));
    if (body) parts.push(body);
    if (attachments.length > 0) {
      const list = attachments
        .map((a) => (a.url ? `- [${a.name}](${a.url})` : `- ${a.name}`))
        .join("\n");
      parts.push(`## 附件\n${list}`);
    }
    return { format, text: parts.join("\n\n") };
  }

  if (format === "text") {
    const parts: string[] = [title];
    if (course) parts.push(`课程：${course}`);
    const body = finalizeLines(nodesToPlainText(cleanNodes, baseUrl));
    if (body) parts.push(body);
    if (attachments.length > 0) {
      const list = attachments
        .map((a) => (a.url ? `- ${a.name} (${a.url})` : `- ${a.name}`))
        .join("\n");
      parts.push(`附件：\n${list}`);
    }
    return { format, text: parts.join("\n\n") };
  }

  const htmlBlocks: string[] = [`<h1>${escapeHtml(title)}</h1>`];
  if (course) {
    htmlBlocks.push(`<p><strong>课程：</strong>${escapeHtml(course)}</p>`);
  }
  const bodyHtml = serializeHtmlNodes(cleanNodes).trim();
  if (bodyHtml) htmlBlocks.push(bodyHtml);
  if (attachments.length > 0) {
    const items = attachments
      .map((a) =>
        a.url
          ? `<li><a href="${escapeHtml(a.url)}">${escapeHtml(a.name)}</a></li>`
          : `<li>${escapeHtml(a.name)}</li>`,
      )
      .join("");
    htmlBlocks.push(`<h2>附件</h2><ul>${items}</ul>`);
  }
  const cleanHtml = htmlBlocks.join("\n");

  if (format === "html") {
    return { format, text: cleanHtml };
  }

  const plainFallback = formatHomeworkCopy(input, "text").text;
  return {
    format,
    text: plainFallback,
    html: cleanHtml,
  };
}

export async function copyHomeworkDetail(
  input: HomeworkCopyInput,
  format: HomeworkCopyFormat,
): Promise<CopyHomeworkResult> {
  const payload = formatHomeworkCopy(input, format);
  if (
    format === "rich" &&
    payload.html &&
    typeof navigator !== "undefined" &&
    navigator.clipboard &&
    typeof navigator.clipboard.write === "function" &&
    typeof ClipboardItem !== "undefined" &&
    typeof Blob !== "undefined"
  ) {
    try {
      await navigator.clipboard.write([
        new ClipboardItem({
          "text/html": new Blob([payload.html], { type: "text/html" }),
          "text/plain": new Blob([payload.text], { type: "text/plain" }),
        }),
      ]);
      return { format, usedFallbackText: false };
    } catch {
      await copyText(payload.text);
      return { format, usedFallbackText: true };
    }
  }

  await copyText(payload.text);
  return {
    format,
    usedFallbackText: format === "rich",
  };
}
