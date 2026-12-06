import { describe, it, expect } from 'vitest';
import { topicAllows, topicTitle, topicWriteKey } from './topics';
const topic = { id: 100, title: 'Synthetic', unread: 0, closed: false, hidden: false, pinned: false, mine: false };
const none = { create: false, manage: false, delete_messages: false };
describe('forum rights and conflict inputs', () => {
  it('offers author actions separately from manager, General-only and message-delete rights', () => {
    expect(topicAllows(null, topic, { kind: 'delete' })).toBe(false);
    expect(topicAllows(none, topic, { kind: 'closed', closed: true })).toBe(false);
    expect(topicAllows(none, { ...topic, mine: true }, { kind: 'closed', closed: true })).toBe(true);
    expect(topicAllows(none, { ...topic, mine: true }, { kind: 'delete' })).toBe(true);
    expect(topicAllows(none, { ...topic, mine: true }, { kind: 'pinned', pinned: true })).toBe(false);
    expect(topicAllows({ ...none, manage: true }, topic, { kind: 'delete' })).toBe(false);
    expect(topicAllows({ ...none, delete_messages: true }, topic, { kind: 'delete' })).toBe(true);
    expect(topicAllows({ ...none, manage: true }, topic, { kind: 'hidden', hidden: true })).toBe(false);
    expect(topicAllows({ ...none, manage: true }, { ...topic, id: 1 }, { kind: 'hidden', hidden: true })).toBe(true);
    expect(topicAllows({ ...none, delete_messages: true }, { ...topic, id: 1 }, { kind: 'delete' })).toBe(false);
  });
  it('validates UTF-8 byte length and controls and fingerprints semantic fields independently of object order', () => {
    expect(topicTitle('  Тема  ')).toBe('Тема'); expect(topicTitle('Я'.repeat(64))).toHaveLength(64);
    for (const value of ['', 'Я'.repeat(65), 'a\nb', 'a\u0085b']) expect(() => topicTitle(value)).toThrow();
    expect(topicWriteKey({ kind: 'change', original: topic, change: { kind: 'closed', closed: true } })).toBe(topicWriteKey({ change: { closed: true, kind: 'closed' }, original: { ...topic, unread: 3 }, kind: 'change' }));
    expect(topicWriteKey({ kind: 'create', title: 'Synthetic', nonce: '1' })).not.toBe(topicWriteKey({ kind: 'create', title: 'Synthetic', nonce: '2' }));
  });
});
