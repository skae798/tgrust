<script lang="ts">
  import { messageMenu } from './lib/messageMenu';
  import type { Message } from './lib/generated/Message';
  import type { MessageCommands } from './lib/messageCommands';
  export let message: Message;
  export let commands: MessageCommands;
  export let canReply = true;
  export let canAct = true;
  export let commonReactions: string[] = [];
  export let marking = new Set<number>();
</script>
{#if (canReply && message.can_reply) || message.can_delete || message.can_edit || (canAct && message.can_forward && !message.ephemeral) || (canAct && message.can_reply && !message.ephemeral)}
<details class="message-menu" use:messageMenu><summary aria-label={`Действия с сообщением ${message.id}`}>⋯</summary><div popover="manual">{#if canReply && message.can_reply}<button on:click={(event) => { event.currentTarget.closest('details')!.open = false; commands.reply(message); }}>Ответить</button>{/if}{#if canAct && message.can_reply && !message.ephemeral}<button disabled={marking.has(message.id)} on:click={(event) => { event.currentTarget.closest('details')!.open = false; commands.pin(message); }}>{message.pinned ? 'Открепить' : 'Закрепить'}</button><div class="reaction-picker" role="group" aria-label="Выбрать реакцию">{#each [...new Set([...commonReactions, ...message.reactions.map((r) => r.emoji)])] as emoji}<button disabled={marking.has(message.id)} aria-label={`${message.reactions.some((r) => r.emoji === emoji && r.chosen) ? 'Убрать' : 'Поставить'} реакцию ${emoji}`} aria-pressed={message.reactions.some((r) => r.emoji === emoji && r.chosen)} on:click={(event) => { event.currentTarget.closest('details')!.open = false; commands.react(message, emoji); }}>{emoji}</button>{/each}</div>{/if}{#if canAct && message.can_forward && !message.ephemeral}<button on:click={(event) => { event.currentTarget.closest('details')!.open = false; commands.forward(message); }}>Переслать…</button>{/if}{#if message.can_edit}<button on:click={(event) => { event.currentTarget.closest('details')!.open = false; commands.edit(message); }}>Изменить…</button>{/if}{#if message.can_delete}<button on:click={(event) => { event.currentTarget.closest('details')!.open = false; commands.remove(message); }}>Удалить…</button>{/if}</div></details>
{/if}
