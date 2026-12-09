<script lang="ts">
  import type { Message } from './lib/generated/Message';
  import { replyQuote } from './lib/replies';
  export let message:Message;
  export let original:Message|undefined=undefined;
  export let pending=false;
  export let canAct=true;
  export let openReply:(message:Message)=>void;
  $: quote=replyQuote(message,original);
</script>
{#if message.reply_to}
  <button class="reply-hint reply-link" data-reply-to={message.reply_to} disabled={(!canAct && !original) || message.ephemeral || original?.ephemeral} aria-label={`Перейти к исходному сообщению ${message.reply_to}`} aria-busy={pending} aria-disabled={pending || (!canAct && !original) || message.ephemeral || !!original?.ephemeral} on:click={()=>{if(!pending)openReply(message);}}><strong dir="auto">{quote.sender}</strong><span dir="auto">{pending ? 'Загрузка исходного сообщения…' : quote.text || `Сообщение #${message.reply_to}`}</span></button>
{:else if message.reply_preview}
  <blockquote class="reply-hint reply-quote"><strong dir="auto">{quote.sender}</strong><span dir="auto">{quote.text}</span></blockquote>
{/if}
