import { describe, it, expect } from 'vitest';
import { adjustSpans, normalizeSpans, safeHref, textParts, toggleStyle } from './text';
import type { TextSpan } from './generated/TextSpan';

describe('structured text without HTML parsing', () => {
  it('keeps Unicode scalar boundaries and canonical overlapping styles', () => {
    const text = '😀Привет e\u0301';
    expect(normalizeSpans(text, [{ start: 1, end: 3, style: 'bold' }])).toEqual([]);
    const spans = normalizeSpans(text, [{ start: 2, end: 5, style: 'bold' }, { start: 4, end: 8, style: 'bold' }]);
    expect(spans).toEqual([{ start: 2, end: 8, style: 'bold' }]);
    expect(textParts(text, spans, []).map((part) => [part.text, part.styles])).toEqual([['😀', []], ['Привет', ['bold']], [' e\u0301', []]]);
  });
  it('makes code exclusive and toggles only the selected range', () => {
    const bold: TextSpan[] = [{ start: 0, end: 6, style: 'bold' }];
    const code = toggleStyle('abcdef', bold, 2, 4, 'code');
    expect(code).toEqual([{ start: 0, end: 2, style: 'bold' }, { start: 2, end: 4, style: 'code' }, { start: 4, end: 6, style: 'bold' }]);
    const partial = toggleStyle('abcdef', bold, 2, 4, 'bold');
    expect(partial).toEqual([{ start: 0, end: 2, style: 'bold' }, { start: 4, end: 6, style: 'bold' }]);
    expect(toggleStyle('abcdef', partial, 2, 4, 'bold')).toEqual(bold);
    const italic = toggleStyle('abcdef', code, 3, 5, 'italic');
    expect(textParts('abcdef', italic, []).filter((part) => part.styles.includes('code')).map((part) => part.text)).toEqual(['c']);
  });
  it('preserves formatting across insertions, removals and changed astral characters', () => {
    const spans: TextSpan[] = [{ start: 3, end: 8, style: 'bold' }];
    expect(adjustSpans('😀 alpha tail', '😀 alΩpha tail', spans)).toEqual([{ start: 3, end: 9, style: 'bold' }]);
    expect(adjustSpans('😀 alpha tail', ' alpha tail', spans)).toEqual([{ start: 1, end: 6, style: 'bold' }]);
    expect(adjustSpans('😄 bold', '😁 bold', [{ start: 0, end: 2, style: 'italic' }])).toEqual([{ start: 0, end: 2, style: 'italic' }]);
    expect(adjustSpans('abcdef', 'xy', [{ start: 2, end: 4, style: 'bold' }])).toEqual([]);
  });
  it('conceals merged spoilers and their links until explicit reveal', () => {
    const text = 'one SECRET https://secret.invalid final';
    const end = text.indexOf(' final');
    const spans: TextSpan[] = [{ start: 4, end: 15, style: 'spoiler' }, { start: 10, end, style: 'spoiler' }, { start: 6, end: 20, style: 'bold' }];
    const links = [{ start: 11, end, uri: 'https://secret.invalid/' }];
    const concealed = textParts(text, spans, links);
    expect(concealed.map((part) => part.text).join('')).toBe('one ▰▰▰ final');
    expect(JSON.stringify(concealed)).not.toMatch(/SECRET|secret\.invalid/);
    expect(textParts(text, spans, links, true).map((part) => part.text).join('')).toBe(text);
  });
  it('keeps hostile markup literal and rejects unsafe links and code links', () => {
    const text = '<img src=x onerror="window.evil=true">';
    expect(textParts(text, [], []).map((part) => part.text).join('')).toBe(text);
    for (const uri of ['javascript:alert(1)', 'file:///tmp/private', 'data:text/html,test', 'https://user:pass@example.org', 'https://example.org/\nwrong']) expect(safeHref(uri)).toBeUndefined();
    expect(safeHref('https://example.org/')).toBe('https://example.org/');
    expect(safeHref('mailto:fake@example.invalid')).toBeDefined();
    expect(safeHref('tg://resolve?domain=synthetic')).toBeDefined();
    expect(textParts('link', [{ start: 0, end: 4, style: 'code' }], [{ start: 0, end: 4, uri: 'https://example.org/' }])[0].uri).toBeUndefined();
  });
});
