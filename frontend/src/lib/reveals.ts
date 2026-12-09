import type { Message } from './generated/Message';

export interface MediaReveal {
  reference: string;
  revealed: boolean;
  pending: boolean;
  thumbnail: string | null;
  error: string;
}

export function mediaPresentation(message: Message, state?: MediaReveal) {
  const matched = !!message.spoiler_token && state?.reference === message.spoiler_token;
  const concealed = message.spoiler && !message.ephemeral && !(matched && state?.revealed);
  return {
    concealed,
    thumbnail: message.ephemeral || concealed ? null : message.spoiler ? (matched ? state?.thumbnail ?? null : null) : message.thumbnail,
    pending: concealed && matched && !!state?.pending,
    error: concealed ? (matched ? state?.error ?? '' : !message.spoiler_token ? 'Обновите историю, чтобы раскрыть медиа' : '') : '',
  };
}

export function pruneReveals(states: Map<number, MediaReveal>, messages: Map<number, Message>) {
  for (const [id,state] of states) {
    const message = messages.get(id);
    if (!message || message.ephemeral || !message.spoiler || message.spoiler_token !== state.reference) states.delete(id);
    else if(state.revealed && message.revealed_thumbnail)state.thumbnail=message.revealed_thumbnail;
  }
}
