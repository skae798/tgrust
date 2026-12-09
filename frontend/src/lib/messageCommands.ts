import type { Message } from './generated/Message';
export interface MessageCommands {
  openProfile?: (message:Message)=>void;
  openReply: (message: Message) => void;
  reply: (message: Message) => void;
  remove: (message: Message) => void;
  edit: (message: Message) => void;
  pin: (message: Message) => void;
  react: (message: Message, emoji: string) => void;
  forward: (message: Message) => void;
  save: (message: Message) => void;
  play: (message: Message) => void;
  preview: (message: Message) => void;
  reveal: (message: Message) => void;
  openLink: (uri: string) => void;
}
export const messageTime = (timestamp: number) => new Date(timestamp*1000).toLocaleTimeString([], {hour:'2-digit',minute:'2-digit'});
