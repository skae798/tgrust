<script lang="ts">
  import ReplyQuote from './ReplyQuote.svelte';
  export let originals=new Map<number,Message>();
  export let openingReply:number|null=null;
  import MediaCollage from './MediaCollage.svelte';
  import MessageText from './MessageText.svelte';
  import RemoteImage from './RemoteImage.svelte';
  import { messageTime } from './lib/messageCommands';
  import type { Message } from './lib/generated/Message';
  import type { MessageCommands } from './lib/messageCommands';
  import type { Images } from './lib/images';
  import type { MediaReveal } from './lib/reveals';
  export let reveals = new Map<number, MediaReveal>();
  export let messages: Message[];
  export let commands: MessageCommands;
  export let images: Images;
  export let account: string;
  export let unread = false;
  export let canReply = true;
  export let canAct = true;
  export let commonReactions: string[] = [];
  export let marking = new Set<number>();
  $: first=messages[0]; $: last=messages.at(-1)!;
</script>
<article class="message album-message" class:outgoing={first.outgoing} data-album={first.album} data-read-message-id={last.id} aria-label={`Альбом, ${first.sender}, ${messages.length} вложений`}>
  {#if unread}<div class="unread-boundary">Непрочитанные сообщения</div>{/if}
  <div class="message-meta">{#if first.avatar}<span class="sender-avatar"><RemoteImage {images} {account} reference={first.avatar} avatar /></span>{/if}{#if first.sender_peer && commands.openProfile}<button class="sender-profile" disabled={!canAct} aria-label={`Открыть профиль отправителя ${first.sender}`} on:click={()=>commands.openProfile?.(first)}><strong>{first.sender}</strong></button>{:else}<strong>{first.sender}</strong>{/if}<span>Альбом · {messages.length}</span>{#if messages.some(m=>m.pinned)}<span title="Закреплено">⌖</span>{/if}</div>
  {#if first.forwarded}<div class="forwarded-hint">Пересланное сообщение</div>{/if}
  <MediaCollage {messages} {commands} {images} {account} {reveals} {canReply} {canAct} {commonReactions} {marking} />
  {#each messages as message, index (message.id)}
    <ReplyQuote {message} original={message.reply_to ? originals.get(message.reply_to) : undefined} pending={openingReply===message.id} {canAct} openReply={commands.openReply} />
    {#if message.text}<p class="message-text album-caption" data-caption-message={message.id} dir="auto"><MessageText text={message.text} spans={message.spans} links={message.links} identity={message.id} openLink={commands.openLink} /></p>{/if}
    {#if message.reactions.length}<div class="message-reactions" role="group" aria-label={`Реакции на вложение ${index+1}`}>{#each message.reactions.filter(r=>r.count>0) as reaction}<button aria-pressed={reaction.chosen} disabled={!canAct || !message.can_reply || marking.has(message.id)} on:click={()=>commands.react(message,reaction.emoji)}>{reaction.emoji} {reaction.count}</button>{/each}</div>{/if}
  {/each}
  <footer>{#if messages.some(m=>m.edited)}изменено · {/if}<time datetime={new Date(first.timestamp*1000).toISOString()}>{messageTime(first.timestamp)}</time>{#if first.outgoing}<span aria-label="Отправлено"> ✓</span>{/if}</footer>
</article>
