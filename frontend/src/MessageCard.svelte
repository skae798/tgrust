<script lang="ts">
  import MessageText from './MessageText.svelte';
  import MessageMenu from './MessageMenu.svelte';
  import RemoteImage from './RemoteImage.svelte';
  import Waveform from './Waveform.svelte';
  import { mediaTime, mediaTitle } from './lib/audio';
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
          <article class:outgoing={message.outgoing} class="message" data-message-id={message.id} data-message-anchor={message.id} aria-label={`${message.sender}, ${time(message.timestamp)}`}>
            {#if unread}<div class="unread-boundary">Непрочитанные сообщения</div>{/if}
            <div class="message-meta">{#if message.avatar}<span class="sender-avatar"><RemoteImage {images} {account} reference={message.avatar} avatar /></span>{/if}<strong>{message.sender}</strong>{#if message.pinned}<span title="Закреплено">⌖</span>{/if}{#if (canReply && message.can_reply) || message.can_delete || message.can_edit || (canAct && message.can_forward && !message.ephemeral) || (canAct && message.can_reply && !message.ephemeral)}<MessageMenu {message} {commands} {canReply} {canAct} {commonReactions} {marking} />{/if}</div>
            {#if message.forwarded}<div class="forwarded-hint">Пересланное сообщение</div>{/if}
            {#if message.reply_to}<div class="reply-hint">Ответ на сообщение #{message.reply_to}</div>{/if}
            <p class="message-text" dir="auto"><MessageText text={message.text} spans={message.spans} links={message.links} identity={message.id} openLink={commands.openLink} /></p>
            {#if message.thumbnail && !message.ephemeral && !message.spoiler}<div class="attachment-thumbnail"><RemoteImage {images} {account} reference={message.thumbnail} /></div>{/if}
            {#if message.attachment}
              <div class="attachment"><span aria-hidden="true">↧</span><span>{message.attachment}</span></div>
              {#if message.audio && !message.ephemeral && !message.spoiler}
                <div class="audio-details" dir="auto"><strong>{mediaTitle(message)}</strong>{#if message.audio.performer}<span class="audio-performer">{message.audio.performer}</span>{/if}{#if message.audio.duration !== null}<span>{mediaTime(message.audio.duration)}</span>{/if}{#if message.playback === 'voice' && message.audio.waveform.length}<Waveform values={message.audio.waveform} />{/if}</div>
              {/if}
              <div class="message-actions">
                {#if message.playback && !message.ephemeral}<button class="open-playback" on:click={() => commands.play(message)}>{message.spoiler ? 'Показать скрытое медиа' : message.playback === 'video' ? 'Открыть видео' : message.playback === 'voice' ? 'Воспроизвести голосовое' : 'Воспроизвести аудио'}</button>{/if}
                {#if message.photo}<button on:click={() => commands.preview(message)}>{message.spoiler ? 'Показать скрытое фото' : 'Открыть фото'}</button>{/if}
                <button on:click={() => commands.save(message)} aria-label={`Сохранить ${message.attachment}`}>Сохранить…</button>
              </div>
            {/if}
            {#if message.reactions.length}<div class="message-reactions" role="group" aria-label="Реакции">{#each message.reactions.filter((r) => r.count > 0) as reaction}<button aria-pressed={reaction.chosen} aria-label={`${reaction.chosen ? 'Убрать' : 'Поставить'} реакцию ${reaction.emoji}, ${reaction.count}`} disabled={!canAct || !message.can_reply || message.ephemeral || marking.has(message.id)} on:click={() => commands.react(message, reaction.emoji)}><span>{reaction.emoji}</span> {reaction.count}</button>{/each}</div>{/if}
            <footer>{#if message.edited}изменено · {/if}<time datetime={new Date(message.timestamp * 1000).toISOString()}>{time(message.timestamp)}</time>{#if message.outgoing}<span aria-label="Отправлено"> ✓</span>{/if}</footer>
          </article>
