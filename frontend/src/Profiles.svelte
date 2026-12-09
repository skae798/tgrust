<script lang="ts">
  import {tick} from 'svelte';
  import type {Profiles,ProfileView} from './lib/profiles';
  import type {BlockedPeer} from './lib/generated/BlockedPeer';
  import type {Images} from './lib/images';
  import RemoteImage from './RemoteImage.svelte';
  export let manager:Profiles;
  export let state:ProfileView;
  export let images:Images;
  let dialog:HTMLDialogElement;
  let confirm:{name:string;blocked:boolean;peer:BlockedPeer|null}|null=null;
  let confirmTrigger:HTMLElement|null=null;
  function mount(node:HTMLDialogElement){const opener=document.activeElement as HTMLElement|null;node.showModal();node.querySelector<HTMLElement>('.profile-content')?.focus();return{destroy(){node.close();if(state.restoreFocus && opener?.isConnected)opener.focus();}};}
  async function ask(name:string,blocked:boolean,peer:BlockedPeer|null=null){confirmTrigger=document.activeElement as HTMLElement;confirm={name,blocked,peer};await tick();dialog.querySelector<HTMLButtonElement>('.cancel-profile-block')?.focus();}
  async function cancel(){const target=confirm;confirm=null;await tick();if(confirmTrigger?.isConnected)confirmTrigger.focus();else if(target?.peer)[...dialog.querySelectorAll<HTMLElement>('[data-blocked-peer]')].find(row=>row.dataset.blockedPeer===target.peer!.id)?.querySelector<HTMLButtonElement>('button')?.focus();else dialog.querySelector<HTMLButtonElement>('.profile-block')?.focus();}
  function close(){if(confirm)void cancel();else manager.close();}
  async function save(){const target=confirm;if(!target)return;confirm=null;await (target.peer?manager.unblock(target.peer):manager.setBlocked(target.blocked));dialog.querySelector<HTMLElement>('.profile-content')?.focus();}
  $: profile=state.kind==='profile'?state.profile:null;
  $: kind=profile?.is_self?'Ваш аккаунт':profile?.chat_kind==='contact'?'Контакт':profile?.chat_kind==='user'?'Пользователь':profile?.chat_kind==='bot'?'Бот':profile?.chat_kind==='group'?'Группа':'Канал';
</script>
<dialog use:mount bind:this={dialog} class="modal profile-modal" aria-labelledby="profile-title" on:cancel|preventDefault={close}>
  <header><h2 id="profile-title">{state.kind==='profile'?'Информация о чате':'Заблокированные'}</h2><button class="profile-refresh" aria-label="Обновить" disabled={state.busy || state.writing} on:click={()=>void manager.refresh()}>↻</button><button class="profile-close" aria-label="Закрыть" on:click={close}>×</button></header>
  <div class="profile-content" tabindex="-1" aria-busy={state.busy || state.writing}>
    {#if state.busy}<p class="profile-status" role="status">Загрузка…</p>{/if}
    {#if state.writing}<p class="profile-status" role="status">Сохранение…</p>{/if}
    {#if state.error}<p class="profile-error" role="alert">{state.error}</p><button class="profile-retry" disabled={state.busy} on:click={()=>void manager.retry()}>Повторить</button>{/if}
    {#if state.actionError}<p class="profile-error" role="alert">{state.actionError}</p>{/if}
    {#if state.feedback}<p class="profile-feedback" role="status">{state.feedback}</p>{/if}
    {#if confirm}
      <section class="profile-confirm" role="group" aria-label="Подтверждение блокировки"><h3>{confirm.blocked?'Заблокировать':'Разблокировать'} <span dir="auto">{confirm.name}</span>?</h3><p>{confirm.blocked?'Этот профиль будет добавлен в список заблокированных.':'Профиль будет удалён из списка заблокированных.'}</p><div><button class="cancel-profile-block" on:click={cancel}>Отмена</button><button class="confirm-profile-block" on:click={()=>void save()}>{confirm.blocked?'Заблокировать':'Разблокировать'}</button></div></section>
    {:else if state.kind==='profile' && profile}
      <section class="profile-identity"><span class="profile-avatar"><RemoteImage {images} account={state.account} reference={profile.avatar} fallback={profile.title.slice(0,1)} avatar /></span><h3 class="peer-profile-name" dir="auto">{profile.title}</h3><p>{kind}</p>{#if profile.verified}<p class="profile-verified">Проверен Telegram</p>{/if}{#if profile.scam}<p class="profile-warning">Метка Telegram: SCAM</p>{/if}{#if profile.fake}<p class="profile-warning">Метка Telegram: FAKE</p>{/if}</section>
      {#if profile.about.trim()}<p class="profile-about" dir="auto">{profile.about}</p>{/if}
      <dl class="profile-details">
        {#each profile.usernames as username,index}<div><dt>Имя пользователя</dt><dd><span dir="auto">{username}</span><button class="copy-profile-username" data-username-index={index} aria-label={`Скопировать имя пользователя ${index+1}`} disabled={state.busy || state.writing || state.copying} on:click={()=>void manager.copy({kind:'username',index})}>Копировать</button></dd></div>{/each}
        {#if profile.phone!==null}<div><dt>Телефон</dt><dd><span dir="auto">{profile.phone.startsWith('+')?profile.phone:`+${profile.phone}`}</span><button class="copy-profile-phone" aria-label="Скопировать телефон" disabled={state.busy || state.writing || state.copying} on:click={()=>void manager.copy({kind:'phone'})}>Копировать</button></dd></div>{/if}
        {#if profile.members!==null}<div><dt>{profile.chat_kind==='broadcast'?'Подписчики':'Участники'}</dt><dd>{profile.members}{#if profile.online_members!==null} · {profile.online_members} в сети{/if}</dd></div>{:else if profile.online_members!==null}<div><dt>В сети</dt><dd>{profile.online_members}</dd></div>{/if}
      </dl>
      {#if profile.blocked!==null && !profile.is_self}<button class="profile-block" disabled={state.busy || state.writing} on:click={()=>ask(profile!.title,!profile!.blocked)}>{profile.blocked?'Разблокировать':'Заблокировать'}</button>{/if}
    {:else if state.kind==='blocked'}
      {#if state.loaded && !state.peers.length}<p class="blocked-empty" role="status">Список заблокированных пуст</p>{/if}
      <ul class="blocked-list">{#each state.peers as peer (peer.id)}<li data-blocked-peer={peer.id}><span class="blocked-avatar"><RemoteImage {images} account={state.account} reference={peer.avatar} fallback={peer.name.slice(0,1)} avatar /></span><div><strong dir="auto">{peer.name}</strong>{#if peer.username}<small dir="auto">{peer.username}</small>{/if}{#if !peer.available}<small>Профиль недоступен</small>{/if}</div><button class="unblock-peer" aria-label={`Разблокировать: ${peer.name}`} disabled={!peer.available || state.busy || state.writing} on:click={()=>ask(peer.name,false,peer)}>Разблокировать</button></li>{/each}</ul>
      {#if state.next!==null}<button class="blocked-more" disabled={state.busy || state.writing} on:click={()=>void manager.more()}>Загрузить ещё</button>{/if}
    {/if}
  </div>
</dialog>
<style>
.profile-modal{width:min(480px,calc(100vw - 24px));max-height:calc(100dvh - 40px);padding:18px;display:flex;flex-direction:column;gap:12px}.profile-modal header{display:flex;align-items:center;gap:8px;flex-shrink:0}.profile-modal h2{flex:1}.profile-content{min-height:80px;overflow:auto;padding:4px;display:flex;flex-direction:column;gap:16px}.profile-modal p{margin:0}.profile-identity{display:flex;flex-direction:column;align-items:center;gap:8px;text-align:center}.profile-identity h3{font-size:20px;margin:0;overflow-wrap:anywhere}.profile-avatar{width:72px;height:72px}.profile-identity>p,.profile-status{color:var(--muted)}.profile-about{white-space:pre-wrap;overflow-wrap:anywhere}.profile-identity .profile-verified{color:var(--accent)}.profile-identity .profile-warning,.profile-error{color:#b3261e}.profile-details{margin:0}.profile-details>div{padding:10px 0;border-bottom:1px solid var(--line)}.profile-details dt{font-size:12px;color:var(--muted)}.profile-details dd{margin:6px 0 0;display:flex;align-items:center;gap:8px;justify-content:space-between}.profile-details dd span{overflow-wrap:anywhere;min-width:0}.profile-details dd button{flex-shrink:0}.profile-confirm h3{margin:0 0 12px;overflow-wrap:anywhere}.profile-confirm>div{display:flex;gap:8px;justify-content:end;margin-top:16px}.blocked-list{list-style:none;margin:0;padding:0;display:flex;flex-direction:column;gap:12px}.blocked-list li{display:flex;align-items:center;gap:10px;flex-wrap:wrap;padding:8px;border:1px solid var(--line);border-radius:9px}.blocked-list li>div{flex:1;min-width:100px;overflow-wrap:anywhere}.blocked-list strong,.blocked-list small{display:block}.blocked-list small{color:var(--muted)}.blocked-avatar{width:36px;height:36px;flex-shrink:0}.blocked-list button{margin-left:auto}
@media(prefers-color-scheme:dark){.profile-identity .profile-warning,.profile-error{color:#ffb4ab}}
</style>
