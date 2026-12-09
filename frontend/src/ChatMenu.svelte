<script lang="ts">
  import type {Chat} from './lib/generated/Chat';
  import type {ChatFolder} from './lib/generated/ChatFolder';
  import type {DialogChange} from './lib/generated/DialogChange';
  import {menuKey,messageMenu} from './lib/messageMenu';
  export let chat:Chat;
  export let identity='';
  let previous='';let menu:HTMLDetailsElement;
  $: if(previous!==identity){if(menu)menu.open=false;previous=identity;}
  export let folder:ChatFolder|undefined=undefined;
  export let disabled=false;
  export let writing=false;
  export let mark:()=>void;
  export let all:()=>void;
  export let change:(value:DialogChange)=>void;
  export let profile:(()=>void)|undefined=undefined;
  export let search:(()=>void)|undefined=undefined;
  $: pinned=folder ? folder.pinned.includes(chat.id) : chat.pinned;
  function close(event:MouseEvent) {
    const menu=(event.currentTarget as HTMLElement).closest('details')!;menu.open=false;menu.querySelector<HTMLElement>('summary')?.focus();
  }
</script>
<details class="chat-read-menu chat-settings-menu" data-dialog-menu={chat.id} bind:this={menu} use:messageMenu>
  <summary aria-label={`Действия чата ${chat.title}`} title="Действия чата" aria-haspopup="menu" on:keydown={menuKey}>⋯</summary>
  <div popover="manual" role="menu" tabindex="-1" aria-label={`Настройки чата ${chat.title}`} aria-busy={writing} on:keydown={menuKey}>
    <button role="menuitem" disabled={disabled || writing} on:click={(event)=>{close(event);change({kind:'pinned',pinned:!pinned,folder:folder?.id ?? null});}}>{pinned ? 'Открепить' : 'Закрепить'}{folder ? ` в папке «${folder.title}»` : ' в общем списке'}</button>
    {#if !chat.saved_messages}
      <button role="menuitem" disabled={disabled || writing} on:click={(event)=>{close(event);change({kind:'muted',muted:!chat.muted});}}>{chat.muted ? 'Включить уведомления' : 'Выключить уведомления'}</button>
      <button role="menuitem" disabled={disabled || writing} on:click={(event)=>{close(event);change({kind:'archived',archived:!chat.archived});}}>{chat.archived ? 'Вернуть из архива' : 'Переместить в архив'}</button>
    {/if}
    {#if profile}<button role="menuitem" {disabled} on:click={(event)=>{close(event);profile?.();}}>Открыть профиль</button>{/if}
    {#if search}<button role="menuitem" {disabled} on:click={(event)=>{close(event);search?.();}}>Поиск сообщений</button>{/if}
    <button role="menuitem" {disabled} on:click={(event)=>{close(event);mark();}}>Отметить непрочитанным</button>
    <button role="menuitem" disabled={disabled || !(chat.unread>0 || chat.unread_mark)} on:click={(event)=>{close(event);all();}}>Прочитать весь чат…</button>
  </div>
</details>
