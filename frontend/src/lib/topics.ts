import type { Topic } from './generated/Topic';
import type { TopicChange } from './generated/TopicChange';
import type { TopicPermissions } from './generated/TopicPermissions';
import type { TopicWrite } from './generated/TopicWrite';
export function topicAllows(permissions: TopicPermissions | null, topic: Topic, change: TopicChange): boolean {
  if (!permissions) return false;
  switch (change.kind) {
    case 'rename': case 'closed': return permissions.manage || topic.mine;
    case 'hidden': return permissions.manage && topic.id === 1;
    case 'pinned': return permissions.manage;
    case 'delete': return topic.id !== 1 && (permissions.delete_messages || topic.mine);
  }
}
export const topicEditable = (permissions: TopicPermissions | null, topic: Topic) => topicAllows(permissions, topic, { kind: 'closed', closed: !topic.closed }) || topicAllows(permissions, topic, { kind: 'pinned', pinned: !topic.pinned }) || topicAllows(permissions, topic, { kind: 'delete' });
export function topicTitle(value: string) {
  const title = value.trim();
  if (!title || new TextEncoder().encode(title).length > 128 || /[\u0000-\u001f\u007f-\u009f]/u.test(title)) throw new Error('Введите название без переносов, до 128 байт в UTF-8');
  return title;
}
export function topicWriteKey(write: TopicWrite): string {
  if (write.kind === 'create') return JSON.stringify(['create', write.title, write.nonce]);
  const c = write.change;
  const value = c.kind === 'rename' ? c.title : c.kind === 'closed' ? c.closed : c.kind === 'hidden' ? c.hidden : c.kind === 'pinned' ? c.pinned : null;
  return JSON.stringify(['change', write.original.id, write.original.title, c.kind, value]);
}
