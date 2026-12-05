import type { TextSpan } from './generated/TextSpan';
import type { TextStyle } from './generated/TextStyle';
import type { TextLink } from './generated/TextLink';

export const styles: TextStyle[] = ['bold', 'italic', 'underline', 'strike', 'code', 'spoiler'];
export function boundary(text: string, index: number) {
  return Number.isInteger(index) && index >= 0 && index <= text.length && !(index > 0 && index < text.length && /[\uD800-\uDBFF]/.test(text[index - 1]) && /[\uDC00-\uDFFF]/.test(text[index]));
}
function validRange(text: string, range: { start: number; end: number }) {
  return range.start < range.end && boundary(text, range.start) && boundary(text, range.end);
}
export function normalizeSpans(text: string, spans: TextSpan[]): TextSpan[] {
  const result: TextSpan[] = [];
  for (const style of styles) {
    const ranges = spans.filter((span) => span.style === style && validRange(text, span)).sort((a, b) => a.start - b.start || a.end - b.end);
    let previous: TextSpan | undefined;
    for (const range of ranges) {
      if (previous && previous.end >= range.start) previous.end = Math.max(previous.end, range.end);
      else { previous = { ...range }; result.push(previous); }
    }
  }
  return result.sort((a, b) => a.start - b.start || a.end - b.end || a.style.localeCompare(b.style));
}
function subtract(span: TextSpan, start: number, end: number): TextSpan[] {
  if (span.end <= start || span.start >= end) return [span];
  return [...(span.start < start ? [{ ...span, end: start }] : []), ...(span.end > end ? [{ ...span, start: end }] : [])];
}
export function toggleStyle(text: string, spans: TextSpan[], start: number, end: number, style: TextStyle): TextSpan[] {
  const normalized = normalizeSpans(text, spans);
  if (!validRange(text, { start, end })) return normalized;
  const active = normalized.some((span) => span.style === style && span.start <= start && span.end >= end);
  const result = normalized.flatMap((span) => {
    const remove = active ? span.style === style : style === 'code' || span.style === 'code';
    return remove ? subtract(span, start, end) : [span];
  });
  if (!active) result.push({ start, end, style });
  return normalizeSpans(text, result);
}

/** Preserve unaffected formatting and inherit the style surrounding a replacement. */
export function adjustSpans(previous: string, text: string, spans: TextSpan[]): TextSpan[] {
  let start = 0;
  while (start < previous.length && start < text.length && previous[start] === text[start]) start++;
  while (start > 0 && (!boundary(previous, start) || !boundary(text, start))) start--;
  let suffix = 0;
  while (suffix < previous.length - start && suffix < text.length - start && previous[previous.length - 1 - suffix] === text[text.length - 1 - suffix]) suffix++;
  while (suffix > 0 && (!boundary(previous, previous.length - suffix) || !boundary(text, text.length - suffix))) suffix--;
  const oldEnd = previous.length - suffix; const newEnd = text.length - suffix;
  const delta = text.length - previous.length;
  return normalizeSpans(text, normalizeSpans(previous, spans).flatMap((span) => {
    if (span.start <= start && span.end >= oldEnd) return [{ ...span, end: span.end + delta }];
    if (span.end <= start) return [span];
    if (span.start >= oldEnd) return [{ ...span, start: span.start + delta, end: span.end + delta }];
    return [...(span.start < start ? [{ ...span, end: start }] : []), ...(span.end > oldEnd ? [{ ...span, start: newEnd, end: span.end + delta }] : [])];
  }));
}

export function safeHref(uri: string): string | undefined {
  if (/\s|[\u0000-\u001f\u007f]/u.test(uri)) return;
  try {
    const url = new URL(uri);
    if (url.username || url.password) return;
    if (['http:', 'https:', 'tg:'].includes(url.protocol) && url.hostname) return url.href;
    if (url.protocol === 'mailto:' && url.pathname.includes('@')) return url.href;
  } catch { /* Untrusted input remains ordinary text. */ }
}

export interface TextPart { text: string; styles: TextStyle[]; hidden: boolean; uri?: string }
export function textParts(text: string, spans: TextSpan[], links: TextLink[], revealed = false): TextPart[] {
  const normalized = normalizeSpans(text, spans);
  const targets = links.filter((link) => validRange(text, link)).map((link) => ({ ...link, uri: safeHref(link.uri) })).filter((link) => link.uri);
  const points = [...new Set([0, text.length, ...normalized.flatMap((span) => [span.start, span.end]), ...targets.flatMap((link) => [link.start, link.end])])].sort((a, b) => a - b);
  const result: TextPart[] = [];
  for (let index = 1; index < points.length; index++) {
    const start = points[index - 1]; const end = points[index];
    const active = normalized.filter((span) => span.start <= start && span.end >= end).map((span) => span.style);
    if (!revealed && active.includes('spoiler')) {
      if (!result.at(-1)?.hidden) result.push({ text: '▰▰▰', styles: [], hidden: true });
      continue;
    }
    const code = active.includes('code');
    result.push({ text: text.slice(start, end), styles: code ? ['code'] : active.filter((style) => style !== 'spoiler'), hidden: false, uri: code ? undefined : targets.find((link) => link.start <= start && link.end >= end)?.uri });
  }
  return result;
}
