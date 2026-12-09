<script lang="ts">
  import ReplyQuote from './ReplyQuote.svelte';
  export let originals=new Map<number,Message>();
  export let openingReply:number|null=null;
  import MessageText from './MessageText.svelte';
  import MessageMenu from './MessageMenu.svelte';
  import RemoteImage from './RemoteImage.svelte';
  import MediaAttachment from './MediaAttachment.svelte';
  import type { MediaReveal } from './lib/reveals';
  export let revealState: MediaReveal | undefined = undefined;
  import { messageTime as time } from './lib/messageCommands';
  import type { Message } from './lib/generated/Message';
  import type { MessageCommands } from './lib/messageCommands';
  import type { Images } from './lib/images';
  export let message: Message;
  export let commands: MessageCommands;
  export let images: Images;
  export let account: string;
  export let unread = false;
  export let canReply = true;
  export let canAct = true;
  export let commonReactions: string[] = [];
  export let marking = new Set<number>();
</script>
          <article class:outgoing={message.outgoing} class="message" tabindex="-1" data-message-id={message.id} data-message-anchor={message.id} aria-label={`${message.sender}, ${time(message.timestamp)}`}>
            {#if unread}<div class="unread-boundary">Непрочитанные сообщения</div>{/if}
            <div class="message-meta">{#if message.avatar}<span class="sender-avatar"><RemoteImage {images} {account} reference={message.avatar} avatar /></span>{/if}{#if message.sender_peer && commands.openProfile}<button class="sender-profile" disabled={!canAct} aria-label={`Открыть профиль отправителя ${message.sender}`} on:click={()=>commands.openProfile?.(message)}><strong>{message.sender}</strong></button>{:else}<strong>{message.sender}</strong>{/if}{#if message.pinned}<span title="Закреплено">⌖</span>{/if}{#if (canReply && message.can_reply) || message.can_delete || message.can_edit || (canAct && message.can_forward && !message.ephemeral) || (canAct && message.can_reply && !message.ephemeral)}<MessageMenu {message} {commands} {canReply} {canAct} {commonReactions} {marking} />{/if}</div>
            {#if message.forwarded}<div class="forwarded-hint">Пересланное сообщение</div>{/if}
            <ReplyQuote {message} original={message.reply_to ? originals.get(message.reply_to) : undefined} pending={openingReply===message.id} {canAct} openReply={commands.openReply} />
            <p class="message-text" class:timed={message.ephemeral} dir="auto"><MessageText text={message.text} spans={message.spans} links={message.links} identity={message.id} openLink={commands.openLink} /></p>
            <MediaAttachment {message} {commands} {images} {account} {revealState} {canAct} />
            {#if message.reactions.length}<div class="message-reactions" role="group" aria-label="Реакции">{#each message.reactions.filter((r) => r.count > 0) as reaction}<button aria-pressed={reaction.chosen} aria-label={`${reaction.chosen ? 'Убрать' : 'Поставить'} реакцию ${reaction.emoji}, ${reaction.count}`} disabled={!canAct || !message.can_reply || message.ephemeral || marking.has(message.id)} on:click={() => commands.react(message, reaction.emoji)}><span>{reaction.emoji}</span> {reaction.count}</button>{/each}</div>{/if}
            <footer>{#if message.edited}изменено · {/if}<time datetime={new Date(message.timestamp * 1000).toISOString()}>{time(message.timestamp)}</time>{#if message.outgoing}<span aria-label="Отправлено"> ✓</span>{/if}</footer>
          </article>
