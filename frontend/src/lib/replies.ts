import type { Message } from './generated/Message';

export function replyQuote(message:Message, original?:Message) {
  const quote=message.reply_preview;
  const fallback=original?.ephemeral ? 'Самоуничтожающееся сообщение' : original?.summary || (original?.spoiler ? 'Скрытое медиа' : original?.attachment) || '';
  return {
    sender: original?.sender ?? (quote?.self_authored ? 'Вы' : quote?.sender) ?? (message.reply_to ? 'Исходное сообщение' : 'Цитата'),
    text: original?.ephemeral ? 'Самоуничтожающееся сообщение' : quote?.text ?? fallback,
  };
}
