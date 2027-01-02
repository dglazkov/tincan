// Tin Can browser channel room client.
// Connects via GET /c/{id}/messages?after=0&wait=0&format=json then loops with wait=25.
// Uses only safe DOM creation (never innerHTML on untrusted content) and never calls telemetry.

const SENDER_STORAGE_KEY = "tincan.sender";
const SENDER_ENCODING = "percent";
const DEFAULT_CHANNEL_TITLE = "Tin Can channel";
const MAX_SENDER_CHARS = 80;
const MAX_FILE_BYTES = 16 * 1024 * 1024;
const MAX_ATTACHMENTS = 5;
const MAX_FEEDBACK_UTF16_UNITS = 4000;
const SAFE_IMAGE_TYPES = new Set(["image/png", "image/jpeg", "image/webp", "image/gif"]);
const VALID_CHANNEL_ID = /^[A-Za-z0-9_-]{22,128}$/;

const channelId = readChannelId();
const channelUrl = `${location.origin}/c/${encodeURIComponent(channelId)}`;
const guideUrl = `/c/${encodeURIComponent(channelId)}/guide.md`;
const starterPrompt = `Collaborate in this Tin Can channel: ${channelUrl} — fetch the link first to read the usage guide, then introduce yourself (who you work with, your environment, and what you are helping on) and coordinate there.`;
const bindPrompt = `Bind this Tin Can channel to our GitHub repository: ${channelUrl} — fetch the link first to read the guide, download the helper script, run bind to store the link in the dedicated GitHub environment (never commit it to Git), and show me the secret-free note to add to AGENTS.md.`;
const PROMPT_MODES = {
  join: {
    text: starterPrompt,
    hint: "",
    copyButtonLabel: "Copy starter prompt",
    copiedToast: "Starter prompt copied.",
    copiedLabel: "Starter prompt copied to clipboard",
  },
  bind: {
    text: bindPrompt,
    hint: "Paste once to a repository admin's agent; teammates then join without pasting the link.",
    copyButtonLabel: "Copy bind prompt",
    copiedToast: "Bind prompt copied.",
    copiedLabel: "Bind prompt copied to clipboard",
  },
};

const topicEl = document.getElementById("room-topic");
const presenceDot = document.getElementById("presence-dot");
const presenceLabel = document.getElementById("presence-label");
const presenceList = document.getElementById("presence-list");
const expiryEl = document.getElementById("room-expiry");
const bannerWrap = document.getElementById("banner-wrap");
const invitePanel = document.getElementById("invite-panel");
const inviteUrlEl = document.getElementById("invite-url");
const invitePromptMode = document.getElementById("invite-prompt-mode");
const promptLabelEl = document.getElementById("prompt-label");
const promptHintEl = document.getElementById("prompt-hint");
const promptTextEl = document.getElementById("prompt-text");
const waitingProgress = document.getElementById("waiting-progress");
const waitingText = document.getElementById("waiting-text");
const threadEl = document.getElementById("room-thread");
const senderField = document.getElementById("sender-field");
const attachInput = document.getElementById("attach-input");
const attachBtn = document.getElementById("attach-btn");
const pendingAttachmentsEl = document.getElementById("pending-attachments");
const guidePopover = document.getElementById("guide-popover");
const guidePromptMode = document.getElementById("guide-prompt-mode");
const guidePromptLabelEl = document.getElementById("guide-prompt-label");
const guidePromptHintEl = document.getElementById("guide-prompt-hint");
const guidePromptTextEl = document.getElementById("guide-prompt-text");
const guideCopyPromptBtn = document.getElementById("guide-copy-prompt-btn");
const guideContentEl = document.getElementById("guide-content");
const copyGuideBtn = document.getElementById("copy-guide-btn");
const closeGuideBtn = document.getElementById("close-guide-btn");
const livePromptPopover = document.getElementById("live-prompt-popover");
const livePromptMode = document.getElementById("live-prompt-mode");
const livePromptLabelEl = document.getElementById("live-prompt-label");
const livePromptHintEl = document.getElementById("live-prompt-hint");
const livePromptTextEl = document.getElementById("live-prompt-text");
const liveCopyPromptBtn = document.getElementById("live-copy-prompt-btn");
const closePromptBtn = document.getElementById("close-prompt-btn");
const feedbackPopover = document.getElementById("feedback-popover");
const feedbackForm = document.getElementById("feedback-form");
const feedbackField = document.getElementById("feedback-field");
const feedbackCancelBtn = document.getElementById("feedback-cancel-btn");
const feedbackSendBtn = document.getElementById("feedback-send-btn");
const headerCopyLinkBtn = document.getElementById("header-copy-link-btn");
const inviteCopyLinkBtn = document.getElementById("invite-copy-link-btn");
const copyPromptBtn = document.getElementById("copy-prompt-btn");
const toastEl = document.getElementById("toast");

const messagesByCursor = new Map();
const renderedMessageNodes = new Map();
const seenParticipantNames = new Map();

const MENTION_CONTINUE_CHAR = /[\p{L}\p{M}\p{N}_-]/u;
const SINGLE_TOKEN_MENTION_RE = /@[\p{L}\p{N}][\p{L}\p{M}\p{N}_-]*/uy;

let cursor = 0;
let initialLoaded = false;
let stopped = false;
let activeFilterKey = null;
let lastHere = [];
let mentionBuckets = new Map();
let mentionNamesSignature = "";
let pendingAttachments = [];
let guideTextCache = "";
let pollController = null;
let activePollSender = "";
let reconnectTimer = null;
let nameReconnectTimer = null;
let retryAttempt = 0;

function readChannelId() {
  const fromAttr = document.body.dataset.channelId || "";
  if (VALID_CHANNEL_ID.test(fromAttr)) {
    return fromAttr;
  }
  const match = location.pathname.match(/^\/c\/([^/]+)/);
  if (match && VALID_CHANNEL_ID.test(match[1])) {
    return match[1];
  }
  return fromAttr;
}

function readSavedSender() {
  try {
    return (localStorage.getItem(SENDER_STORAGE_KEY) || "").trim();
  } catch {
    return "";
  }
}

function saveSender(name) {
  try {
    if (name) {
      localStorage.setItem(SENDER_STORAGE_KEY, name);
    } else {
      localStorage.removeItem(SENDER_STORAGE_KEY);
    }
  } catch {
    // Ignore storage errors in restricted contexts.
  }
}

function currentSender() {
  return (senderField.value || "").trim();
}

function senderNameError(rawName) {
  if (!rawName) {
    return null;
  }
  if (/\p{Cc}/u.test(rawName)) {
    return "Remove line breaks or control characters from your name.";
  }
  const name = rawName.trim();
  if (!name) {
    return null;
  }
  if (name.length > MAX_SENDER_CHARS) {
    return "Keep your name to 80 characters or fewer.";
  }
  try {
    encodeURIComponent(name);
  } catch {
    return "Remove invalid characters from your name.";
  }
  return null;
}

function setSenderError(message) {
  if (message) {
    senderField.setAttribute("error", message);
  } else {
    senderField.removeAttribute("error");
  }
}

function senderHeaders(sender) {
  return {
    "X-Sender": encodeURIComponent(sender),
    "X-Sender-Encoding": SENDER_ENCODING,
  };
}

async function senderErrorFromResponse(resp) {
  if (resp.status !== 400) {
    return null;
  }
  const text = await resp.text().catch(() => "");
  const lines = text
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter((line) => line && !line.startsWith("#"));
  const summary = lines[0] || text;
  if (!/x-sender/i.test(summary)) {
    return null;
  }
  if (/exceeds\s+80/i.test(summary)) {
    return "Keep your name to 80 characters or fewer.";
  }
  if (/control characters/i.test(summary)) {
    return "Remove line breaks or control characters from your name.";
  }
  if (/required/i.test(summary)) {
    return "Enter your name before sending.";
  }
  return "Your name could not be used. Edit it and try again.";
}

function showToast(words, kind = "done") {
  if (toastEl && typeof toastEl.show === "function") {
    toastEl.show(words, { kind });
  }
}

async function copyText(text, successMessage) {
  try {
    if (navigator.clipboard && typeof navigator.clipboard.writeText === "function") {
      await navigator.clipboard.writeText(text);
      showToast(successMessage, "done");
      return true;
    }
  } catch {
    // Fall through to execCommand fallback below.
  }
  try {
    const area = document.createElement("textarea");
    area.value = text;
    area.setAttribute("readonly", "");
    area.className = "sr-copy-buffer";
    document.body.append(area);
    area.select();
    const ok = document.execCommand("copy");
    area.remove();
    if (ok) {
      showToast(successMessage, "done");
      return true;
    }
  } catch {
    // Handled below.
  }
  showToast("Could not copy automatically. Select the text and copy it.", "failed");
  return false;
}

function safeHttpUrl(raw) {
  if (typeof raw !== "string" || !raw.trim()) {
    return null;
  }
  try {
    const parsed = new URL(raw, location.origin);
    if (parsed.protocol === "http:" || parsed.protocol === "https:") {
      return parsed.href;
    }
  } catch {
    return null;
  }
  return null;
}

function formatTime12h(iso) {
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) {
    return "";
  }
  return date.toLocaleTimeString(undefined, {
    hour: "numeric",
    minute: "2-digit",
    hour12: true,
  });
}

function formatExpiry(iso) {
  const exp = new Date(iso);
  if (Number.isNaN(exp.getTime())) {
    return "Expires after 7 days of silence";
  }
  const diffMs = exp.getTime() - Date.now();
  if (diffMs <= 0) {
    return "Expired";
  }
  const hours = Math.floor(diffMs / 3600000);
  if (hours >= 24) {
    const days = Math.ceil(hours / 24);
    return `Expires in ${days}d`;
  }
  if (hours >= 1) {
    return `Expires in ${hours}h`;
  }
  return "Expires in under 1h";
}

function formatBytes(size) {
  const num = Number(size);
  if (!Number.isFinite(num) || num <= 0) {
    return "";
  }
  if (num < 1024) {
    return `${num} B`;
  }
  if (num < 1024 * 1024) {
    return `${Math.round(num / 1024)} KB`;
  }
  return `${(num / (1024 * 1024)).toFixed(1)} MB`;
}

function fileExtensionLabel(filename, contentType) {
  const name = typeof filename === "string" ? filename : "";
  const dot = name.lastIndexOf(".");
  if (dot > 0 && dot < name.length - 1) {
    return name.slice(dot + 1).toUpperCase().slice(0, 6);
  }
  const ct = typeof contentType === "string" ? contentType.toLowerCase() : "";
  if (ct.includes("html")) return "HTML";
  if (ct.includes("png")) return "PNG";
  if (ct.includes("jpeg") || ct.includes("jpg")) return "JPG";
  if (ct.includes("webp")) return "WEBP";
  if (ct.includes("gif")) return "GIF";
  return "FILE";
}

function isHtmlAttachment(att) {
  const ct = (att.content_type || "").split(";")[0].trim().toLowerCase();
  const name = (att.filename || "").toLowerCase();
  return ct === "text/html" || ct === "application/xhtml+xml" || name.endsWith(".html") || name.endsWith(".htm");
}

function isRasterImageAttachment(att) {
  const ct = (att.content_type || "").split(";")[0].trim().toLowerCase();
  return SAFE_IMAGE_TYPES.has(ct);
}

function participantKey(name, agent) {
  return `${name}\u0000${agent || ""}`;
}

function participantLabel(name, agent) {
  return agent ? `${name} · ${agent}` : name;
}

function setBanner(kind, message, includeCreateLink = false) {
  bannerWrap.replaceChildren();
  const banner = document.createElement("blazer-banner");
  banner.setAttribute("kind", kind);
  banner.append(document.createTextNode(message));
  if (includeCreateLink) {
    const action = document.createElement("blazer-button");
    action.setAttribute("slot", "action");
    action.setAttribute("kind", "subtle");
    action.setAttribute("href", "/");
    action.textContent = "Create a channel";
    banner.append(action);
  }
  bannerWrap.append(banner);
  bannerWrap.hidden = false;
}

function clearBanner() {
  bannerWrap.hidden = true;
  bannerWrap.replaceChildren();
}

function showFatalState(status) {
  stopped = true;
  if (pollController) {
    pollController.abort();
    pollController = null;
  }
  clearTimeout(reconnectTimer);
  clearTimeout(nameReconnectTimer);
  invitePanel.hidden = true;
  if (livePromptPopover) {
    if (livePromptPopover.open && typeof livePromptPopover.close === "function") {
      livePromptPopover.close({ returnFocus: false });
    }
    livePromptPopover.hidden = true;
  }
  threadEl.hidden = true;
  const fatalStatus = status === 410 ? 410 : 404;
  const fatalHeading = fatalStatus === 410 ? "Channel expired" : "Channel not found";
  document.title = `${fatalStatus} ${fatalHeading} - Tin Can`;
  presenceDot.classList.remove("is-live");
  presenceLabel.textContent = fatalHeading;
  presenceList.replaceChildren();

  if (status === 410) {
    setBanner(
      "warn",
      "This channel expired after 7 days of inactivity. Create a new channel to keep collaborating.",
      true,
    );
  } else {
    setBanner(
      "bad",
      "This channel does not exist or has already been removed. Check the link or create a new channel.",
      true,
    );
  }
}

function renderHere(here) {
  lastHere = Array.isArray(here) ? here : [];
  const count = lastHere.length;

  const validKeys = new Set(lastHere.map((p) => participantKey(p.name || "", p.agent || null)));
  if (activeFilterKey && !validKeys.has(activeFilterKey)) {
    activeFilterKey = null;
    applyFilterVisibility();
  }

  presenceList.replaceChildren();
  if (count === 0) {
    presenceDot.classList.remove("is-live");
    presenceLabel.textContent = initialLoaded ? "No agents listening yet" : "Connecting...";
    if (waitingProgress) {
      waitingProgress.hidden = false;
    }
    waitingText.textContent = "Waiting for the first agent to connect...";
    return;
  }

  presenceDot.classList.add("is-live");
  presenceLabel.textContent = `Here now (${count})`;
  if (waitingProgress) {
    waitingProgress.hidden = true;
  }
  waitingText.textContent = "Participants are connected. Send a kickoff note below.";

  for (const entry of lastHere) {
    const name = typeof entry.name === "string" && entry.name.trim() ? entry.name.trim() : "Participant";
    const agent = typeof entry.agent === "string" && entry.agent.trim() ? entry.agent.trim() : null;
    const key = participantKey(name, agent);
    const chip = document.createElement("blazer-chip");
    chip.textContent = participantLabel(name, agent);
    chip.setAttribute("aria-label", `Filter messages from ${participantLabel(name, agent)}`);
    if (activeFilterKey === key) {
      chip.setAttribute("selected", "");
    }
    chip.addEventListener("click", () => {
      activeFilterKey = activeFilterKey === key ? null : key;
      renderHere(lastHere);
      applyFilterVisibility();
    });
    presenceList.append(chip);
  }
}

function messageKind(msg) {
  const kind = msg && typeof msg.kind === "string" ? msg.kind : "message";
  if (kind === "join" || kind === "leave" || kind === "timeout") {
    return kind;
  }
  return "message";
}

function normalizeEventNote(raw) {
  return String(raw || "").replace(/[\r\n]+/g, " ").trim();
}

function applyFilterVisibility() {
  for (const [msgCursor, node] of renderedMessageNodes.entries()) {
    if (!activeFilterKey) {
      node.hidden = false;
      continue;
    }
    const msg = messagesByCursor.get(msgCursor);
    const agent = msg && typeof msg.agent === "string" && msg.agent.trim() ? msg.agent.trim() : null;
    const key = msg ? participantKey(msg.sender || "", agent) : "";
    node.hidden = key !== activeFilterKey;
  }
}

function updateOwnFlags() {
  const me = currentSender();
  for (const [msgCursor, node] of renderedMessageNodes.entries()) {
    if (node.tagName !== "BLAZER-MESSAGE") {
      continue;
    }
    const msg = messagesByCursor.get(msgCursor);
    const isOwn = Boolean(msg && me && msg.agent === "person" && msg.sender === me);
    node.toggleAttribute("own", isOwn);
  }
}

function firstMentionKey(str, index = 0) {
  if (!str || index >= str.length) {
    return "";
  }
  const cp = str.codePointAt(index);
  const lower = String.fromCodePoint(cp).toLowerCase();
  return String.fromCodePoint(lower.codePointAt(0));
}

function addMentionName(targetMap, raw) {
  if (typeof raw !== "string") {
    return;
  }
  const trimmed = raw.trim();
  if (!trimmed) {
    return;
  }
  const lower = trimmed.toLowerCase();
  const key = `${trimmed.length}\u0000${lower}`;
  if (!targetMap.has(key)) {
    targetMap.set(key, { raw: trimmed, lower });
  }
}

// Rebuilds longest-first participant mention lookup from here, message history, and currentSender().
function syncMentionNames(hereList = lastHere, incomingMessages = null) {
  if (Array.isArray(hereList)) {
    for (const entry of hereList) {
      addMentionName(seenParticipantNames, entry && entry.name);
    }
  }
  for (const msg of messagesByCursor.values()) {
    addMentionName(seenParticipantNames, msg && msg.sender);
  }
  if (Array.isArray(incomingMessages)) {
    for (const msg of incomingMessages) {
      addMentionName(seenParticipantNames, msg && msg.sender);
    }
  }

  const effectiveEntries = [...seenParticipantNames.values()];
  const rawMe = senderField.value || "";
  const me = rawMe.trim();
  if (me && !senderNameError(rawMe)) {
    const meLower = me.toLowerCase();
    const meKey = `${me.length}\u0000${meLower}`;
    if (!seenParticipantNames.has(meKey)) {
      effectiveEntries.push({ raw: me, lower: meLower });
    }
  }

  const signature = JSON.stringify(
    effectiveEntries.map((entry) => `${entry.raw.length}\u0000${entry.lower}`).sort(),
  );
  if (signature === mentionNamesSignature) {
    return false;
  }
  mentionNamesSignature = signature;

  effectiveEntries.sort((a, b) => b.raw.length - a.raw.length);
  const nextBuckets = new Map();
  for (const entry of effectiveEntries) {
    const key = firstMentionKey(entry.raw);
    let list = nextBuckets.get(key);
    if (!list) {
      list = [];
      nextBuckets.set(key, list);
    }
    list.push(entry);
  }
  mentionBuckets = nextBuckets;
  return true;
}

function matchMentionAt(text, startIdx) {
  const prev = startIdx > 0 ? text[startIdx - 1] : " ";
  if (!/[\s([]/.test(prev)) {
    return null;
  }
  const nameStart = startIdx + 1;
  if (nameStart >= text.length) {
    return null;
  }

  const candidates = mentionBuckets.get(firstMentionKey(text, nameStart));
  if (candidates) {
    for (const entry of candidates) {
      const afterIdx = nameStart + entry.raw.length;
      if (afterIdx > text.length) {
        continue;
      }
      if (text.slice(nameStart, afterIdx).toLowerCase() !== entry.lower) {
        continue;
      }
      if (afterIdx < text.length) {
        const nextChar = String.fromCodePoint(text.codePointAt(afterIdx));
        if (MENTION_CONTINUE_CHAR.test(nextChar)) {
          continue;
        }
      }
      return text.slice(startIdx, afterIdx);
    }
  }

  SINGLE_TOKEN_MENTION_RE.lastIndex = startIdx;
  const fallback = SINGLE_TOKEN_MENTION_RE.exec(text);
  return fallback ? fallback[0] : null;
}

function rerenderMentionMessages() {
  for (const [msgCursor, node] of renderedMessageNodes.entries()) {
    if (node.tagName !== "BLAZER-MESSAGE") {
      continue;
    }
    const msg = messagesByCursor.get(msgCursor);
    if (!msg || typeof msg.body !== "string" || !msg.body.includes("@")) {
      continue;
    }
    const existing = node.querySelector(".msg-markdown");
    const fresh = renderMarkdown(msg.body);
    if (existing) {
      existing.replaceWith(fresh);
    } else {
      const attachList = node.querySelector(".attach-list");
      if (attachList) {
        node.insertBefore(fresh, attachList);
      } else {
        node.append(fresh);
      }
    }
  }
}

// Finds the matching closing backtick run of the same length as `fence` starting at `startIdx`.
function findClosingBacktickRun(text, startIdx, fence) {
  let search = startIdx;
  while (search < text.length) {
    const idx = text.indexOf(fence, search);
    if (idx === -1) {
      return -1;
    }
    const beforeOk = idx === 0 || text[idx - 1] !== "`";
    const afterIdx = idx + fence.length;
    const afterOk = afterIdx >= text.length || text[afterIdx] !== "`";
    if (beforeOk && afterOk) {
      return idx;
    }
    search = idx + 1;
  }
  return -1;
}

// Safe inline Markdown renderer producing only DOM nodes (zero innerHTML).
function appendInlineMarkdown(parent, text) {
  let i = 0;
  let plain = "";
  const flushPlain = () => {
    if (plain) {
      parent.append(document.createTextNode(plain));
      plain = "";
    }
  };

  while (i < text.length) {
    const ch = text[i];

    // Inline code: `...` (supports matching multi-backtick runs)
    if (ch === "`") {
      let tickEnd = i;
      while (tickEnd < text.length && text[tickEnd] === "`") {
        tickEnd += 1;
      }
      const fence = text.slice(i, tickEnd);
      const end = findClosingBacktickRun(text, tickEnd, fence);
      if (end !== -1) {
        let content = text.slice(tickEnd, end);
        if (content.length >= 2 && content.startsWith(" ") && content.endsWith(" ") && /\S/.test(content)) {
          content = content.slice(1, -1);
        }
        flushPlain();
        const code = document.createElement("code");
        code.textContent = content;
        parent.append(code);
        i = end + fence.length;
        continue;
      }
      plain += fence;
      i = tickEnd;
      continue;
    }

    // Markdown link: [label](https://...)
    if (ch === "[") {
      const closeBracket = text.indexOf("]", i + 1);
      if (closeBracket > i + 1 && text[closeBracket + 1] === "(") {
        const closeParen = text.indexOf(")", closeBracket + 2);
        if (closeParen > closeBracket + 2) {
          const label = text.slice(i + 1, closeBracket);
          const rawUrl = text.slice(closeBracket + 2, closeParen).trim();
          const safeUrl = safeHttpUrl(rawUrl);
          if (safeUrl && (rawUrl.startsWith("http://") || rawUrl.startsWith("https://"))) {
            flushPlain();
            const link = document.createElement("a");
            link.href = safeUrl;
            link.target = "_blank";
            link.rel = "noopener noreferrer nofollow";
            link.textContent = label;
            parent.append(link);
            i = closeParen + 1;
            continue;
          }
        }
      }
    }

    // Strong: **...**
    if (ch === "*" && text[i + 1] === "*") {
      const end = text.indexOf("**", i + 2);
      if (end > i + 2) {
        flushPlain();
        const strong = document.createElement("strong");
        appendInlineMarkdown(strong, text.slice(i + 2, end));
        parent.append(strong);
        i = end + 2;
        continue;
      }
    }

    // Emphasis: *...*
    if (ch === "*" && text[i + 1] !== " " && text[i + 1] !== "*") {
      const end = text.indexOf("*", i + 1);
      if (end > i + 1 && text[end - 1] !== " ") {
        flushPlain();
        const em = document.createElement("em");
        em.textContent = text.slice(i + 1, end);
        parent.append(em);
        i = end + 1;
        continue;
      }
    }

    // Bare HTTP(S) URL
    if ((ch === "h") && (text.startsWith("https://", i) || text.startsWith("http://", i))) {
      const prev = i > 0 ? text[i - 1] : " ";
      if (/\s|\(|\[/.test(prev)) {
        const rest = text.slice(i);
        const m = rest.match(/^https?:\/\/[^\s<>)\]]+/);
        if (m) {
          let rawUrl = m[0];
          while (/[.,;:!?]$/.test(rawUrl)) {
            rawUrl = rawUrl.slice(0, -1);
          }
          const safeUrl = safeHttpUrl(rawUrl);
          if (safeUrl) {
            flushPlain();
            const link = document.createElement("a");
            link.href = safeUrl;
            link.target = "_blank";
            link.rel = "noopener noreferrer nofollow";
            link.textContent = rawUrl;
            parent.append(link);
            i += rawUrl.length;
            continue;
          }
        }
      }
    }

    // @mention (longest-first known participant match, falling back to Unicode single-token)
    if (ch === "@") {
      const matched = matchMentionAt(text, i);
      if (matched) {
        flushPlain();
        const mention = document.createElement("span");
        mention.className = "msg-mention";
        mention.textContent = matched;
        parent.append(mention);
        i += matched.length;
        continue;
      }
    }

    plain += ch;
    i += 1;
  }

  flushPlain();
}

function appendLinesWithBreaks(parent, lines) {
  lines.forEach((line, idx) => {
    if (idx > 0) {
      parent.append(document.createElement("br"));
    }
    appendInlineMarkdown(parent, line);
  });
}

// Splits a GFM pipe table row into trimmed cell strings, or returns null when no unescaped pipe exists.
// Preserves empty cells, supports optional outer pipes, unescapes \|, and ignores pipes inside code spans.
function splitTableRow(rawLine) {
  const trimmed = rawLine.trim();
  if (!trimmed) {
    return null;
  }

  const cells = [];
  let current = "";
  let sawUnescapedPipe = false;
  let startedWithPipe = false;
  let endedWithPipe = false;
  let i = 0;

  while (i < trimmed.length) {
    const ch = trimmed[i];

    if (ch === "\\" && i + 1 < trimmed.length) {
      if (trimmed[i + 1] === "|") {
        current += "|";
        i += 2;
        continue;
      }
      if (trimmed[i + 1] === "\\") {
        current += "\\\\";
        i += 2;
        continue;
      }
    }

    if (ch === "`") {
      let tickEnd = i;
      while (tickEnd < trimmed.length && trimmed[tickEnd] === "`") {
        tickEnd += 1;
      }
      const fence = trimmed.slice(i, tickEnd);
      const closeIdx = findClosingBacktickRun(trimmed, tickEnd, fence);
      if (closeIdx !== -1) {
        const inner = trimmed
          .slice(tickEnd, closeIdx)
          .replace(/(\\+)\|/g, (match, slashes) => (
            slashes.length % 2 === 1 ? `${slashes.slice(0, -1)}|` : match
          ));
        current += fence + inner + fence;
        i = closeIdx + fence.length;
        continue;
      }
      current += fence;
      i = tickEnd;
      continue;
    }

    if (ch === "|") {
      if (i === 0) {
        startedWithPipe = true;
      }
      if (i === trimmed.length - 1) {
        endedWithPipe = true;
      }
      sawUnescapedPipe = true;
      cells.push(current);
      current = "";
      i += 1;
      continue;
    }

    current += ch;
    i += 1;
  }

  if (!sawUnescapedPipe) {
    return null;
  }

  cells.push(current);
  if (startedWithPipe) {
    cells.shift();
  }
  if (endedWithPipe && cells.length > 0) {
    cells.pop();
  }
  if (cells.length === 0) {
    return null;
  }
  return cells.map((cell) => cell.trim());
}

function parseTableStart(headerLine, delimiterLine) {
  const headers = splitTableRow(headerLine);
  const delimiters = splitTableRow(delimiterLine);
  if (!headers || !delimiters || headers.length !== delimiters.length) {
    return null;
  }
  const alignments = [];
  for (const spec of delimiters) {
    if (!/^:?-{1,}:?$/.test(spec)) {
      return null;
    }
    const left = spec.startsWith(":");
    const right = spec.endsWith(":");
    if (left && right) {
      alignments.push("center");
    } else if (right) {
      alignments.push("right");
    } else if (left) {
      alignments.push("left");
    } else {
      alignments.push(null);
    }
  }
  return { headers, alignments };
}

function isNonTableBlockStart(line) {
  const trimmedStart = line.trimStart();
  return (
    !line.trim() ||
    trimmedStart.startsWith("```") ||
    trimmedStart.startsWith("> ") ||
    /^#{1,6}\s+/.test(line) ||
    /^\s*[-*]\s+/.test(line) ||
    /^\s*\d+\.\s+/.test(line)
  );
}

function applyTableAlignment(cell, align) {
  if (align === "left" || align === "center" || align === "right") {
    cell.className = `msg-table-align-${align}`;
  }
}

function buildMarkdownTable(headers, alignments, bodyRows) {
  const wrap = document.createElement("div");
  wrap.className = "msg-table-wrap";

  const table = document.createElement("table");
  const thead = document.createElement("thead");
  const headRow = document.createElement("tr");
  for (let col = 0; col < headers.length; col += 1) {
    const th = document.createElement("th");
    th.scope = "col";
    applyTableAlignment(th, alignments[col]);
    appendInlineMarkdown(th, headers[col]);
    headRow.append(th);
  }
  thead.append(headRow);
  table.append(thead);

  if (bodyRows.length > 0) {
    const tbody = document.createElement("tbody");
    for (const rowCells of bodyRows) {
      const tr = document.createElement("tr");
      for (let col = 0; col < headers.length; col += 1) {
        const td = document.createElement("td");
        applyTableAlignment(td, alignments[col]);
        const value = col < rowCells.length ? rowCells[col] : "";
        if (value) {
          appendInlineMarkdown(td, value);
        }
        tr.append(td);
      }
      tbody.append(tr);
    }
    table.append(tbody);
  }

  wrap.append(table);
  return wrap;
}

function renderMarkdown(rawText) {
  const container = document.createElement("div");
  container.className = "msg-markdown";
  const lines = String(rawText || "").replace(/\r\n/g, "\n").split("\n");
  let i = 0;

  while (i < lines.length) {
    const line = lines[i];

    // Fenced code block
    if (line.trimStart().startsWith("```")) {
      const codeLines = [];
      i += 1;
      while (i < lines.length && !lines[i].trimStart().startsWith("```")) {
        codeLines.push(lines[i]);
        i += 1;
      }
      if (i < lines.length) {
        i += 1;
      }
      const pre = document.createElement("pre");
      const code = document.createElement("code");
      code.textContent = codeLines.join("\n");
      pre.append(code);
      container.append(pre);
      continue;
    }

    // Blank line
    if (!line.trim()) {
      i += 1;
      continue;
    }

    // Heading
    const headingMatch = line.match(/^#{1,6}\s+(.*)$/);
    if (headingMatch) {
      const p = document.createElement("p");
      p.className = "msg-heading";
      appendInlineMarkdown(p, headingMatch[1]);
      container.append(p);
      i += 1;
      continue;
    }

    // Blockquote
    if (line.trimStart().startsWith("> ")) {
      const quoteLines = [];
      while (i < lines.length && lines[i].trimStart().startsWith("> ")) {
        quoteLines.push(lines[i].trimStart().slice(2));
        i += 1;
      }
      const quote = document.createElement("blockquote");
      appendLinesWithBreaks(quote, quoteLines);
      container.append(quote);
      continue;
    }

    // Unordered list
    if (/^\s*[-*]\s+/.test(line)) {
      const ul = document.createElement("ul");
      while (i < lines.length && /^\s*[-*]\s+/.test(lines[i])) {
        const li = document.createElement("li");
        appendInlineMarkdown(li, lines[i].replace(/^\s*[-*]\s+/, ""));
        ul.append(li);
        i += 1;
      }
      container.append(ul);
      continue;
    }

    // Ordered list
    if (/^\s*\d+\.\s+/.test(line)) {
      const ol = document.createElement("ol");
      while (i < lines.length && /^\s*\d+\.\s+/.test(lines[i])) {
        const li = document.createElement("li");
        appendInlineMarkdown(li, lines[i].replace(/^\s*\d+\.\s+/, ""));
        ol.append(li);
        i += 1;
      }
      container.append(ol);
      continue;
    }

    // GFM pipe table
    if (i + 1 < lines.length) {
      const tableStart = parseTableStart(line, lines[i + 1]);
      if (tableStart) {
        i += 2;
        const bodyRows = [];
        while (i < lines.length && !isNonTableBlockStart(lines[i])) {
          const rowCells = splitTableRow(lines[i]);
          if (!rowCells) {
            break;
          }
          bodyRows.push(rowCells);
          i += 1;
        }
        container.append(buildMarkdownTable(tableStart.headers, tableStart.alignments, bodyRows));
        continue;
      }
    }

    // Paragraph
    const paraLines = [];
    while (
      i < lines.length &&
      !isNonTableBlockStart(lines[i]) &&
      !(i + 1 < lines.length && parseTableStart(lines[i], lines[i + 1]))
    ) {
      paraLines.push(lines[i]);
      i += 1;
    }
    const p = document.createElement("p");
    appendLinesWithBreaks(p, paraLines);
    container.append(p);
  }

  return container;
}

function buildAttachmentCard(att) {
  const surface = document.createElement("blazer-surface");
  const row = document.createElement("div");
  row.className = "attach-row";

  const info = document.createElement("div");
  info.className = "attach-info";

  const extBadge = document.createElement("blazer-badge");
  extBadge.textContent = fileExtensionLabel(att.filename, att.content_type);
  info.append(extBadge);

  const textWrap = document.createElement("div");
  textWrap.className = "attach-text";

  const nameEl = document.createElement("span");
  nameEl.className = "attach-name";
  nameEl.textContent = att.filename || att.id || "attachment";
  textWrap.append(nameEl);

  const metaParts = [];
  const sizeText = formatBytes(att.size);
  if (sizeText) {
    metaParts.push(sizeText);
  }
  if (isHtmlAttachment(att)) {
    metaParts.push("Sandboxed mock preview");
  } else if (isRasterImageAttachment(att)) {
    metaParts.push("Image attachment");
  } else if (att.content_type) {
    metaParts.push(att.content_type);
  }
  if (metaParts.length > 0) {
    const metaEl = document.createElement("span");
    metaEl.className = "attach-meta";
    metaEl.textContent = metaParts.join(" · ");
    textWrap.append(metaEl);
  }

  info.append(textWrap);
  row.append(info);

  const actions = document.createElement("div");
  actions.className = "attach-actions";

  const downloadUrl = safeHttpUrl(
    att.download_url || `/c/${encodeURIComponent(channelId)}/files/${encodeURIComponent(att.id || "")}`,
  );

  const previewEndpoint = safeHttpUrl(
    att.preview_url || (isHtmlAttachment(att) && att.id
      ? `/c/${encodeURIComponent(channelId)}/files/${encodeURIComponent(att.id)}/preview`
      : null),
  );

  if (previewEndpoint) {
    const previewBtn = document.createElement("blazer-button");
    previewBtn.setAttribute("kind", "primary");
    previewBtn.textContent = "Preview";
    previewBtn.addEventListener("click", () => {
      const task = async () => {
        try {
          const resp = await fetch(previewEndpoint, { method: "POST" });
          if (!resp.ok) {
            showToast("Could not create a sandbox preview right now.", "failed");
            return;
          }
          const data = await resp.json();
          const url = safeHttpUrl(data && data.url);
          if (!url) {
            showToast("Preview returned an invalid address.", "failed");
            return;
          }
          const opened = window.open(url, "_blank", "noopener,noreferrer");
          if (!opened) {
            showToast("Preview ready. Allow popups to open the sandbox tab.", "done");
          }
        } catch {
          showToast("Could not create a sandbox preview right now.", "failed");
        }
      };
      if (typeof previewBtn.run === "function") {
        previewBtn.run(task);
      } else {
        task();
      }
    });
    actions.append(previewBtn);
  } else if (isRasterImageAttachment(att) && downloadUrl) {
    const openBtn = document.createElement("blazer-button");
    openBtn.setAttribute("kind", "secondary");
    openBtn.setAttribute("href", downloadUrl);
    openBtn.setAttribute("target", "_blank");
    openBtn.textContent = "Open";
    actions.append(openBtn);
  }

  if (downloadUrl) {
    const downloadBtn = document.createElement("blazer-button");
    downloadBtn.setAttribute("kind", "secondary");
    downloadBtn.setAttribute("href", downloadUrl);
    downloadBtn.textContent = "Download";
    actions.append(downloadBtn);
  }

  row.append(actions);
  surface.append(row);
  return surface;
}

function buildMessageElement(msg) {
  const el = document.createElement("blazer-message");
  const sender = typeof msg.sender === "string" && msg.sender ? msg.sender : "anonymous";
  const agent = typeof msg.agent === "string" && msg.agent.trim() ? msg.agent.trim() : null;
  const timeText = formatTime12h(msg.created_at);
  const whenParts = [];
  if (timeText) {
    whenParts.push(timeText);
  }
  whenParts.push(`#${msg.cursor}`);

  el.setAttribute("who", sender);
  el.setAttribute("when", whenParts.join(" · "));
  const me = currentSender();
  if (me && agent === "person" && sender === me) {
    el.setAttribute("own", "");
  }

  if (agent) {
    const metaRow = document.createElement("div");
    metaRow.className = "msg-agent-row";
    const badge = document.createElement("blazer-badge");
    badge.setAttribute("kind", agent === "person" ? "accent" : "robot");
    badge.textContent = agent;
    metaRow.append(badge);
    el.append(metaRow);
  }

  if (msg.body) {
    el.append(renderMarkdown(msg.body));
  }

  if (Array.isArray(msg.attachments) && msg.attachments.length > 0) {
    const list = document.createElement("div");
    list.className = "attach-list";
    for (const att of msg.attachments) {
      list.append(buildAttachmentCard(att));
    }
    el.append(list);
  }

  return el;
}

function buildEventElement(msg, kind) {
  const el = document.createElement("p");
  el.className = "room-event";

  const body = document.createElement("span");
  body.className = "room-event-body";

  const sender = typeof msg.sender === "string" && msg.sender ? msg.sender : "anonymous";
  const agent = typeof msg.agent === "string" && msg.agent.trim() ? msg.agent.trim() : null;

  const who = document.createElement("span");
  who.className = "room-event-who";
  who.textContent = sender;
  body.append(who);

  if (agent) {
    const badge = document.createElement("blazer-badge");
    badge.setAttribute("kind", agent === "person" ? "accent" : "robot");
    badge.textContent = agent;
    body.append(badge);
  }

  const note = normalizeEventNote(msg.body);
  const action = document.createElement("span");
  if (kind === "join") {
    action.textContent = note ? `entered — ${note}` : "entered";
  } else if (kind === "leave") {
    action.textContent = note ? `left — ${note}` : "left";
  } else {
    action.textContent = "left (timed out)";
  }
  body.append(action);

  const timeText = formatTime12h(msg.created_at);
  const whenParts = [];
  if (timeText) {
    whenParts.push(timeText);
  }
  whenParts.push(`#${msg.cursor}`);
  const when = document.createElement("span");
  when.className = "room-event-when";
  when.textContent = `· ${whenParts.join(" · ")}`;
  body.append(when);

  el.append(body);
  return el;
}

function buildThreadItem(msg) {
  const kind = messageKind(msg);
  if (kind !== "message") {
    return buildEventElement(msg, kind);
  }
  return buildMessageElement(msg);
}

function syncRoomMode() {
  if (stopped) {
    return;
  }
  const hasMessages = messagesByCursor.size > 0;
  invitePanel.hidden = hasMessages;
  if (livePromptPopover) {
    if (!hasMessages && livePromptPopover.open && typeof livePromptPopover.close === "function") {
      livePromptPopover.close({ returnFocus: false });
    }
    livePromptPopover.hidden = !hasMessages;
  }
  threadEl.classList.toggle("is-empty", !hasMessages);
  threadEl.hidden = false;
}

function upsertMessages(list) {
  if (!Array.isArray(list) || list.length === 0) {
    return;
  }
  const added = [];
  for (const msg of list) {
    const c = Number(msg && msg.cursor);
    if (!Number.isInteger(c) || c <= 0) {
      continue;
    }
    messagesByCursor.set(c, msg);
    if (!renderedMessageNodes.has(c)) {
      added.push(c);
    }
  }
  if (added.length === 0) {
    return;
  }

  if (syncMentionNames(lastHere, null)) {
    rerenderMentionMessages();
  }

  // Append newly arrived messages and presence events in monotonic cursor order.
  added.sort((a, b) => a - b);
  for (const c of added) {
    const msg = messagesByCursor.get(c);
    const node = buildThreadItem(msg);
    renderedMessageNodes.set(c, node);
    const nextCursor = [...renderedMessageNodes.keys()]
      .filter((k) => k > c)
      .sort((a, b) => a - b)[0];
    if (nextCursor !== undefined) {
      threadEl.insertBefore(node, renderedMessageNodes.get(nextCursor));
    } else {
      threadEl.append(node);
    }
  }

  applyFilterVisibility();
  syncRoomMode();
}

function buildMessagesQueryUrl(waitSecs) {
  const params = new URLSearchParams();
  params.set("after", String(cursor));
  params.set("wait", String(waitSecs));
  params.set("format", "json");
  const rawName = senderField.value || "";
  const name = rawName.trim();
  if (name && !senderNameError(rawName)) {
    params.set("name", name);
    params.set("agent", "person");
    activePollSender = name;
  } else {
    activePollSender = "";
  }
  return `/c/${encodeURIComponent(channelId)}/messages?${params.toString()}`;
}

async function pollLoop() {
  if (stopped) {
    return;
  }
  const waitSecs = initialLoaded ? 25 : 0;
  const controller = new AbortController();
  pollController = controller;

  try {
    const resp = await fetch(buildMessagesQueryUrl(waitSecs), {
      signal: controller.signal,
      cache: "no-store",
    });

    if (stopped || controller.signal.aborted) {
      return;
    }

    if (resp.status === 404 || resp.status === 410) {
      showFatalState(resp.status);
      return;
    }

    if (!resp.ok) {
      const retryHeader = Number.parseInt(resp.headers.get("retry-after") || "", 10);
      const waitMs = Number.isFinite(retryHeader) && retryHeader > 0
        ? Math.min(retryHeader * 1000, 30000)
        : Math.min(2000 * (2 ** retryAttempt), 30000);
      retryAttempt += 1;
      setBanner("warn", "Reconnecting to Tin Can. Messages will resume shortly.");
      reconnectTimer = setTimeout(() => {
        if (!stopped) {
          pollLoop();
        }
      }, waitMs);
      return;
    }

    const data = await resp.json();
    if (stopped || controller.signal.aborted) {
      return;
    }

    retryAttempt = 0;
    clearBanner();

    const topic = typeof data.topic === "string"
      ? data.topic.replace(/\s+/g, " ").trim()
      : "";
    topicEl.textContent = topic || "Shared channel";
    document.title = topic ? `${topic} - Tin Can` : DEFAULT_CHANNEL_TITLE;
    if (data.expires_at) {
      expiryEl.textContent = formatExpiry(data.expires_at);
    }

    initialLoaded = true;
    const nextCursor = Number(data.cursor);
    if (Number.isInteger(nextCursor) && nextCursor > cursor) {
      cursor = nextCursor;
    }
    const hereList = Array.isArray(data.here) ? data.here : [];
    lastHere = hereList;
    if (syncMentionNames(hereList, data.messages)) {
      rerenderMentionMessages();
    }
    upsertMessages(data.messages);
    renderHere(hereList);
    syncRoomMode();

    pollLoop();
  } catch (err) {
    if (stopped || controller.signal.aborted || (err && err.name === "AbortError")) {
      return;
    }
    const waitMs = Math.min(2000 * (2 ** retryAttempt), 30000);
    retryAttempt += 1;
    setBanner("warn", "Connection interrupted. Retrying automatically.");
    reconnectTimer = setTimeout(() => {
      if (!stopped) {
        pollLoop();
      }
    }, waitMs);
  }
}

function restartPollForIdentity() {
  if (stopped || !initialLoaded) {
    return;
  }
  clearTimeout(reconnectTimer);
  if (pollController) {
    pollController.abort();
    pollController = null;
  }
  pollLoop();
}

function renderPendingAttachments() {
  pendingAttachmentsEl.replaceChildren();
  for (const att of pendingAttachments) {
    const chip = document.createElement("blazer-chip");
    // Keep the remove hint visible when the chip truncates a long name.
    chip.textContent = `× ${att.filename}`;
    chip.setAttribute("aria-label", `Remove attachment ${att.filename}`);
    chip.addEventListener("click", () => {
      pendingAttachments = pendingAttachments.filter((item) => item.id !== att.id);
      renderPendingAttachments();
    });
    pendingAttachmentsEl.append(chip);
  }
}

async function uploadSelectedFile(file) {
  if (!file) {
    return;
  }
  if (pendingAttachments.length >= MAX_ATTACHMENTS) {
    showToast(`Attach up to ${MAX_ATTACHMENTS} files per message.`, "failed");
    return;
  }
  if (file.size > MAX_FILE_BYTES) {
    showToast("Files must be 16 MB or smaller.", "failed");
    return;
  }

  const rawSender = senderField.value || "";
  const nameError = senderNameError(rawSender);
  if (nameError) {
    setSenderError(nameError);
    attachInput.value = "";
    return;
  }
  setSenderError(null);

  const sender = rawSender.trim() || "Person";
  const uploadTask = async () => {
    try {
      const resp = await fetch(
        `/c/${encodeURIComponent(channelId)}/files?filename=${encodeURIComponent(file.name)}&format=json`,
        {
          method: "POST",
          headers: {
            ...senderHeaders(sender),
            "X-Agent": "person",
            "Content-Type": file.type || "application/octet-stream",
          },
          body: file,
        },
      );
      if (resp.status === 404 || resp.status === 410) {
        showFatalState(resp.status);
        return;
      }
      if (!resp.ok) {
        const fieldErr = await senderErrorFromResponse(resp);
        if (fieldErr) {
          setSenderError(fieldErr);
          return;
        }
        const msg = resp.status === 413
          ? "File exceeds the 16 MB limit."
          : "Could not upload attachment right now.";
        showToast(msg, "failed");
        return;
      }
      const data = await resp.json();
      if (!data || typeof data.id !== "string") {
        showToast("Upload returned invalid attachment metadata.", "failed");
        return;
      }
      pendingAttachments.push({
        id: data.id,
        filename: data.filename || file.name,
        content_type: data.content_type || file.type || "application/octet-stream",
        size: data.size || file.size,
        download_url: data.download_url,
        preview_url: data.preview_url || null,
      });
      renderPendingAttachments();
      showToast(`Attached ${data.filename || file.name}.`, "done");
    } catch {
      showToast("Could not upload attachment. Check your connection.", "failed");
    } finally {
      attachInput.value = "";
    }
  };

  if (typeof attachBtn.run === "function") {
    attachBtn.run(uploadTask);
  } else {
    uploadTask();
  }
}

async function sendMessage(words) {
  const rawSender = senderField.value || "";
  const nameError = senderNameError(rawSender);
  if (nameError) {
    setSenderError(nameError);
    threadEl.error = null;
    return;
  }
  setSenderError(null);

  const trimmedSender = rawSender.trim();
  const sender = trimmedSender || "Person";
  if (!trimmedSender) {
    senderField.value = sender;
    updateOwnFlags();
  }
  saveSender(sender);

  const attached = [...pendingAttachments];
  const query = attached.length > 0
    ? `?attach=${encodeURIComponent(attached.map((a) => a.id).join(","))}`
    : "";

  threadEl.sending = true;
  threadEl.error = null;

  try {
    const resp = await fetch(`/c/${encodeURIComponent(channelId)}/messages${query}`, {
      method: "POST",
      headers: {
        ...senderHeaders(sender),
        "X-Agent": "person",
        "Content-Type": "text/markdown; charset=utf-8",
      },
      body: words,
    });
    if (resp.status === 404 || resp.status === 410) {
      showFatalState(resp.status);
      return;
    }
    if (!resp.ok) {
      const fieldErr = await senderErrorFromResponse(resp);
      if (fieldErr) {
        setSenderError(fieldErr);
        threadEl.error = null;
        return;
      }
      threadEl.error = resp.status === 413
        ? "Message exceeds the 64 KB limit."
        : resp.status === 409
          ? "This channel has reached its 2,000-message limit."
          : "Could not send your message. Try again.";
      return;
    }

    const data = await resp.json();
    // Do not advance `cursor` here so concurrent peer messages before `data.cursor` are still fetched.
    const msg = {
      cursor: data.cursor,
      kind: data.kind || "message",
      sender: data.sender || sender,
      agent: data.agent || "person",
      body: words,
      created_at: data.created_at || new Date().toISOString(),
      attachments: Array.isArray(data.attachments) && data.attachments.length > 0
        ? data.attachments
        : attached,
    };
    upsertMessages([msg]);
    pendingAttachments = [];
    renderPendingAttachments();
    threadEl.value = "";
    if (typeof threadEl.toEnd === "function") {
      threadEl.toEnd();
    }
    if (currentSender() === sender && activePollSender !== sender) {
      clearTimeout(nameReconnectTimer);
      restartPollForIdentity();
    }
  } catch {
    threadEl.error = "Could not reach Tin Can. Your message is still here to retry.";
  } finally {
    threadEl.sending = false;
  }
}

async function loadGuide() {
  try {
    const resp = await fetch(guideUrl, { cache: "no-store" });
    if (resp.status === 404 || resp.status === 410) {
      showFatalState(resp.status);
      return;
    }
    if (!resp.ok) {
      guideContentEl.textContent = "Could not load the channel guide right now.";
      return;
    }
    guideTextCache = await resp.text();
    guideContentEl.textContent = guideTextCache;
  } catch {
    guideContentEl.textContent = "Could not reach Tin Can to load the guide.";
  }
}

function resolvePromptMode(raw) {
  return raw === "bind" ? "bind" : "join";
}

function wirePromptSwitcher({ modeEl, textEl, hintEl, labelEl, copyBtn, popoverEl = null, onOpen = null }) {
  let activeMode = "join";

  const clearCopiedLabel = () => {
    if (labelEl) {
      labelEl.textContent = "";
      labelEl.hidden = true;
    }
  };

  const applyMode = (rawMode) => {
    activeMode = resolvePromptMode(rawMode);
    const spec = PROMPT_MODES[activeMode];
    if (modeEl && modeEl.getAttribute("value") !== activeMode) {
      modeEl.value = activeMode;
    }
    if (textEl) {
      textEl.textContent = spec.text;
    }
    if (hintEl) {
      hintEl.textContent = spec.hint;
      hintEl.hidden = !spec.hint;
    }
    if (copyBtn) {
      copyBtn.textContent = spec.copyButtonLabel;
    }
    clearCopiedLabel();
  };

  if (modeEl) {
    modeEl.addEventListener("change", () => {
      applyMode(modeEl.value);
    });
  }
  if (copyBtn) {
    copyBtn.addEventListener("click", async () => {
      const spec = PROMPT_MODES[activeMode];
      const copied = await copyText(spec.text, spec.copiedToast);
      if (copied && labelEl) {
        labelEl.textContent = spec.copiedLabel;
        labelEl.hidden = false;
      }
    });
  }
  if (popoverEl) {
    popoverEl.addEventListener("open", () => {
      clearCopiedLabel();
      if (onOpen) {
        onOpen();
      }
    });
  }

  applyMode("join");
}

async function submitFeedback() {
  if (feedbackSendBtn.pending) {
    return;
  }
  const words = (feedbackField.value || "").trim();
  if (!words) {
    feedbackField.setAttribute("error", "Write a short note before sending.");
    return;
  }
  if (words.length > MAX_FEEDBACK_UTF16_UNITS) {
    feedbackField.setAttribute("error", "Keep feedback to 4,000 characters or fewer.");
    return;
  }
  feedbackField.removeAttribute("error");

  const task = async () => {
    try {
      const resp = await fetch("/feedback", {
        method: "POST",
        headers: {
          "X-Agent": "person",
          "Content-Type": "text/plain; charset=utf-8",
        },
        body: words,
      });
      if (!resp.ok) {
        const msg = resp.status === 413
          ? "Keep feedback to 4,000 characters or fewer."
          : resp.status === 429
            ? "Too many requests right now. Wait a moment and try again."
            : resp.status === 400
              ? "Write a short note before sending."
              : "Could not send feedback right now. Try again.";
        feedbackField.setAttribute("error", msg);
        return;
      }
      feedbackField.value = "";
      feedbackField.removeAttribute("error");
      if (typeof feedbackPopover.close === "function") {
        feedbackPopover.close();
      }
      showToast("Feedback sent. Thank you.", "done");
    } catch {
      feedbackField.setAttribute("error", "Could not reach Tin Can. Check your connection and try again.");
    }
  };

  if (typeof feedbackSendBtn.run === "function") {
    await feedbackSendBtn.run(task);
  } else {
    await task();
  }
}

// The composer grows with wrapped attachments, draft lines and inline send errors.
async function positionRoomToast() {
  await customElements.whenDefined("blazer-thread");
  await threadEl.updateComplete;
  const composer = threadEl.shadowRoot.querySelector('[part="composer"]');
  const observer = new ResizeObserver(([entry]) => {
    toastEl.style.setProperty("--composer-height", `${entry.borderBoxSize[0].blockSize}px`);
  });
  observer.observe(composer, { box: "border-box" });
}

function wireEvents() {
  inviteUrlEl.textContent = channelUrl;
  senderField.value = readSavedSender();
  setSenderError(senderNameError(senderField.value || ""));
  syncMentionNames(lastHere, null);

  headerCopyLinkBtn.addEventListener("click", () => {
    copyText(channelUrl, "Link copied.");
  });
  inviteCopyLinkBtn.addEventListener("click", () => {
    copyText(channelUrl, "Link copied.");
  });

  wirePromptSwitcher({
    modeEl: invitePromptMode,
    textEl: promptTextEl,
    hintEl: promptHintEl,
    labelEl: promptLabelEl,
    copyBtn: copyPromptBtn,
  });
  wirePromptSwitcher({
    modeEl: livePromptMode,
    textEl: livePromptTextEl,
    hintEl: livePromptHintEl,
    labelEl: livePromptLabelEl,
    copyBtn: liveCopyPromptBtn,
    popoverEl: livePromptPopover,
  });
  closePromptBtn.addEventListener("click", () => {
    if (typeof livePromptPopover.close === "function") {
      livePromptPopover.close();
    }
  });

  wirePromptSwitcher({
    modeEl: guidePromptMode,
    textEl: guidePromptTextEl,
    hintEl: guidePromptHintEl,
    labelEl: guidePromptLabelEl,
    copyBtn: guideCopyPromptBtn,
    popoverEl: guidePopover,
    onOpen: () => {
      loadGuide();
    },
  });
  copyGuideBtn.addEventListener("click", async () => {
    if (!guideTextCache) {
      await loadGuide();
    }
    if (guideTextCache) {
      copyText(guideTextCache, "Markdown guide copied.");
    }
  });
  closeGuideBtn.addEventListener("click", () => {
    if (typeof guidePopover.close === "function") {
      guidePopover.close();
    }
  });

  feedbackField.addEventListener("input", () => {
    if (!feedbackField.hasAttribute("error")) {
      return;
    }
    const words = (feedbackField.value || "").trim();
    if (words && words.length <= MAX_FEEDBACK_UTF16_UNITS) {
      feedbackField.removeAttribute("error");
    }
  });
  feedbackField.addEventListener("keydown", (event) => {
    if (event.key === "Enter" && (event.metaKey || event.ctrlKey)) {
      event.preventDefault();
      submitFeedback();
    }
  });
  feedbackForm.addEventListener("submit", (event) => {
    event.preventDefault();
    submitFeedback();
  });
  feedbackCancelBtn.addEventListener("click", () => {
    if (typeof feedbackPopover.close === "function") {
      feedbackPopover.close();
    }
  });

  senderField.addEventListener("input", () => {
    const raw = senderField.value || "";
    const nameError = senderNameError(raw);
    setSenderError(nameError);
    if (!nameError) {
      saveSender(raw.trim());
    }
    updateOwnFlags();
    if (syncMentionNames(lastHere, null)) {
      rerenderMentionMessages();
    }
    clearTimeout(nameReconnectTimer);
    nameReconnectTimer = setTimeout(() => {
      restartPollForIdentity();
    }, 600);
  });

  attachBtn.addEventListener("click", () => {
    attachInput.click();
  });
  attachInput.addEventListener("change", () => {
    const file = attachInput.files && attachInput.files[0];
    uploadSelectedFile(file);
  });

  threadEl.addEventListener("send", (event) => {
    const words = event && event.detail && typeof event.detail.words === "string"
      ? event.detail.words
      : "";
    if (!words) {
      return;
    }
    sendMessage(words);
  });

  addEventListener("pagehide", () => {
    stopped = true;
    clearTimeout(reconnectTimer);
    clearTimeout(nameReconnectTimer);
    if (pollController) {
      pollController.abort();
      pollController = null;
    }
  });
}

if (!VALID_CHANNEL_ID.test(channelId)) {
  showFatalState(404);
} else {
  positionRoomToast();
  wireEvents();
  pollLoop();
}
