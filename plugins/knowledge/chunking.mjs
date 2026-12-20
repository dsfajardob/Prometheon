import crypto from 'node:crypto';

export const MAX_CHUNK_CHARS = 1500;
const sha256 = (data) => crypto.createHash('sha256').update(data).digest('hex');

const deterministicUuid = (seed) => {
  const h = sha256(seed);
  return `${h.slice(0, 8)}-${h.slice(8, 12)}-5${h.slice(13, 16)}-a${h.slice(17, 20)}-${h.slice(20, 32)}`;
};

function sliceLongLine(lineText, maxChars) {
  const parts = [];
  let rest = lineText;
  while (rest.length > maxChars) {
    const space = rest.lastIndexOf(' ', maxChars);
    const cut = space >= Math.floor(maxChars * 0.8) && space > 0 ? space : maxChars;
    parts.push(rest.slice(0, cut).trimEnd());
    rest = rest.slice(cut).trimStart();
  }
  if (rest.length > 0) parts.push(rest);
  return parts;
}

function splitParagraphs(sectionLines) {
  const blocks = [];
  let cur = [];
  let inFence = false;
  for (const item of sectionLines) {
    const trimmed = item.text.trim();
    if (/^(```|~~~)/.test(trimmed)) inFence = !inFence;
    if (!inFence && trimmed === '') {
      if (cur.length > 0) { blocks.push(cur); cur = []; }
    } else {
      cur.push(item);
    }
  }
  if (cur.length > 0) blocks.push(cur);
  return blocks;
}

function packSectionLines(sectionLines, maxChars) {
  const chunks = [];
  let [acc, accText] = [[], ''];
  const flush = () => {
    const text = accText.trim();
    if (acc.length > 0 && text.length > 0) chunks.push({ start_line: acc[0].lineNum, end_line: acc.at(-1).lineNum, text });
    [acc, accText] = [[], ''];
  };
  const appendLine = (lineNum, text) => {
    const next = acc.length === 0 ? text : `${accText}\n${text}`;
    if (next.length <= maxChars) { acc.push({ lineNum, text }); accText = next; return; }
    flush();
    if (text.length <= maxChars) { acc.push({ lineNum, text }); accText = text; return; }
    for (const slice of sliceLongLine(text, maxChars)) {
      if (slice.trim()) chunks.push({ start_line: lineNum, end_line: lineNum, text: slice });
    }
  };
  for (const block of splitParagraphs(sectionLines)) {
    const blockText = block.map((l) => l.text).join('\n');
    const sep = acc.length === 0 ? '' : '\n\n';
    if (accText.length + sep.length + blockText.length <= maxChars) { accText = `${accText}${sep}${blockText}`; acc.push(...block); continue; }
    flush();
    if (blockText.length <= maxChars) { acc.push(...block); accText = blockText; continue; }
    for (const line of block) appendLine(line.lineNum, line.text);
  }
  flush();
  return chunks;
}

/** Pure Markdown chunker: <= maxChars (1500), never crosses headings, embeds file + heading trail. */
export function chunkMarkdown(file, rawContent, { maxChars = MAX_CHUNK_CHARS } = {}) {
  if (typeof file !== 'string' || !file.trim() || typeof rawContent !== 'string') return [];
  const limit = Number.isInteger(maxChars) && maxChars > 0 ? maxChars : MAX_CHUNK_CHARS;
  const normFile = file.replace(/\\/g, '/').replace(/^\/+/, '');
  const lines = rawContent.replace(/\r\n?/g, '\n').split('\n');

  let bodyStart = 0;
  if (lines[0]?.trim() === '---') {
    const endIdx = lines.findIndex((l, idx) => idx > 0 && (l.trim() === '---' || l.trim() === '...'));
    if (endIdx > 0) bodyStart = endIdx + 1;
  }

  const [sections, stack] = [[], []];
  let current = { headingTrail: [], lines: [] };
  let inFence = false;
  for (let i = bodyStart; i < lines.length; i++) {
    const line = lines[i];
    if (/^(```|~~~)/.test(line.trim())) { inFence = !inFence; current.lines.push({ lineNum: i + 1, text: line }); continue; }
    const m = !inFence ? line.match(/^(#{1,6})\s+(.+?)\s*#*$/) : null;
    if (m) {
      if (current.lines.length > 0) sections.push(current);
      while (stack.length > 0 && stack.at(-1).level >= m[1].length) stack.pop();
      stack.push({ level: m[1].length, title: m[2].trim() });
      current = { headingTrail: stack.map((h) => h.title), lines: [{ lineNum: i + 1, text: line }] };
    } else {
      current.lines.push({ lineNum: i + 1, text: line });
    }
  }
  if (current.lines.length > 0) sections.push(current);

  const chunks = [];
  for (const sec of sections) {
    for (const [part, { start_line, end_line, text }] of packSectionLines(sec.lines, limit).entries()) {
      const heading_trail = [...sec.headingTrail];
      const header = heading_trail.length > 0 ? `${normFile} > ${heading_trail.join(' > ')}` : normFile;
      const embed_text = `${header}\n\n${text}`;
      chunks.push({
        chunk_id: deterministicUuid(`${normFile}\0${heading_trail.join('\0')}\0${start_line}\0${end_line}\0${part}`),
        file: normFile, heading_trail, start_line, end_line, text, embed_text, content_hash: sha256(embed_text),
      });
    }
  }
  return chunks;
}
