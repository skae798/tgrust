<script lang="ts">
  import {tick} from 'svelte';
  import type {OwnEditor,OwnView} from './lib/ownProfile';
  import type {Images} from './lib/images';
  import {imageUrl} from './lib/transport';
  import RemoteImage from './RemoteImage.svelte';
  export let manager:OwnEditor;export let state:OwnView;export let images:Images;export let demo=false;
  let dialog:HTMLDialogElement;let seen:string|null=null;let previewReady=false;let previewError='';
  function mount(node:HTMLDialogElement){const opener=document.activeElement as HTMLElement|null;node.showModal();node.querySelector<HTMLButtonElement>('.own-refresh')?.focus();return{destroy(){node.close();if(state.restoreFocus && opener?.isConnected)opener.focus();}};}
  async function focusPreview(){await tick();dialog?.querySelector<HTMLButtonElement>('.own-photo-cancel')?.focus();}
  $: if(state.preview!==seen){seen=state.preview;previewReady=false;previewError='';if(seen)void focusPreview();}
  async function cancelPhoto(){manager.cancelPhoto();await tick();dialog?.querySelector<HTMLButtonElement>('.own-photo-choose')?.focus();}
  async function choosePhoto(demo=false){await manager.choosePhoto(demo);await tick();if(dialog.isConnected && !state.preview)dialog.querySelector<HTMLButtonElement>('.own-photo-choose')?.focus();}
  async function refresh(){dialog.querySelector<HTMLElement>('.own-content')?.focus();await manager.refresh();await tick();if(dialog.isConnected)dialog.querySelector<HTMLButtonElement>('.own-refresh')?.focus();}
  function close(){if(state.preview && state.busy!=='photo')void cancelPhoto();else manager.close();}
  async function save(section:'details'|'username'|'photo'){dialog.querySelector<HTMLElement>('.own-content')?.focus();await (section==='photo'?manager.savePhoto():manager.save(section));if(dialog.isConnected)dialog.querySelector<HTMLButtonElement>('.own-refresh')?.focus();}
  $: disabled=!!state.busy || !state.profile || !!state.preview;
  $: name=state.profile?[state.profile.details.first_name,state.profile.details.last_name].filter(Boolean).join(' '):'Мой аккаунт';
</script>
<dialog use:mount bind:this={dialog} class="modal own-profile-modal" aria-labelledby="own-profile-title" on:cancel|preventDefault={close}>
  <header><h2 id="own-profile-title">Мой профиль</h2><button class="own-refresh" aria-label="Обновить профиль" disabled={!!state.busy || !!state.preview} on:click={()=>void refresh()}>↻</button><button class="own-close" aria-label="Закрыть" on:click={close}>×</button></header>
  <div class="own-content" tabindex="-1" aria-busy={!!state.busy}>
    {#if state.busy}<p role="status">{state.busy==='load'?'Загрузка профиля…':state.busy==='choose'?'Подготовка фото…':state.busy==='photo'?'Загрузка фото…':'Сохранение…'}</p>{/if}
    {#if state.error}<p class="own-error" role="alert">{state.error}</p>{#if !state.profile}<button class="own-retry" disabled={!!state.busy} on:click={()=>void refresh()}>Повторить</button>{/if}{/if}
    {#if state.status && !state.preview}<p class="own-status" role="status">{state.status}</p>{/if}
    {#if state.identityWarning}<p class="own-error" role="status">{state.identityWarning}</p>{/if}
    {#if state.profile}
      {#if state.preview}
        <section class="own-photo-confirm" aria-labelledby="own-photo-heading"><h3 id="own-photo-heading">Фото профиля</h3><img class="own-photo-preview" src={imageUrl(state.preview)} alt="Предпросмотр фото" on:load={()=>previewReady=true} on:error={()=>{previewReady=false;previewError='Не удалось открыть предпросмотр. Выберите фото заново.';}} /><p>Это фото будет установлено для вашего аккаунта.</p>{#if previewError}<p class="own-error" role="alert">{previewError}</p>{/if}<div class="own-photo-actions"><button class="own-photo-cancel" disabled={state.busy==='photo'} on:click={cancelPhoto}>Отмена</button><button class="own-photo-save primary" disabled={!!state.busy || !previewReady} on:click={()=>void save('photo')}>Установить фото</button></div></section>
      {:else}
        <div class="own-photo-row"><span class="own-avatar"><RemoteImage {images} account={state.account} reference={state.profile.avatar} fallback={name.slice(0,1)} avatar /></span><button class="own-photo-choose" disabled={disabled} on:click={()=>void choosePhoto()}>Изменить фото</button>{#if demo}<button class="own-demo-photo" disabled={disabled} on:click={()=>void choosePhoto(true)}>Демо-фото</button>{/if}</div>
      {/if}
      {#if state.photoError}<p class="own-error" role="alert">{state.photoError}</p>{/if}{#if state.photoStatus}<p class="own-photo-status" role="status">{state.photoStatus}</p>{/if}
      {#if !state.preview}<form on:submit|preventDefault={()=>void save('details')}><label>Имя<input class="own-first" bind:value={state.details.first_name} disabled={disabled} autocomplete="given-name" /></label><label>Фамилия<input class="own-last" bind:value={state.details.last_name} disabled={disabled} autocomplete="family-name" /></label><label>О себе<textarea class="own-about" bind:value={state.details.about} disabled={disabled} rows="4"></textarea></label><button class="own-details-save primary" disabled={disabled}>Сохранить профиль</button></form>
      <form on:submit|preventDefault={()=>void save('username')}><label>Имя пользователя<input class="own-username" bind:value={state.username} disabled={disabled} autocapitalize="off" spellcheck="false" autocomplete="off" /></label><p class="own-hint">Пустое поле удаляет текущее публичное имя пользователя.</p><button class="own-username-save primary" disabled={disabled}>Сохранить имя пользователя</button></form>{/if}
    {/if}
  </div>
</dialog>
<style>
.own-profile-modal{width:min(480px,calc(100vw - 24px));max-height:calc(100dvh - 40px);padding:18px;display:flex;flex-direction:column;gap:12px}.own-profile-modal header{display:flex;align-items:center;gap:8px;flex-shrink:0}.own-profile-modal h2{flex:1}.own-content{overflow:auto;min-height:80px;padding:4px;display:flex;flex-direction:column;gap:16px}.own-content p{margin:0;white-space:pre-wrap;overflow-wrap:anywhere}.own-content form,.own-content label{display:flex;flex-direction:column;gap:8px}.own-content form{gap:14px}.own-content form+form{border-top:1px solid var(--line);padding-top:16px}.own-content input,.own-content textarea{width:100%;box-sizing:border-box;min-width:0}.own-content textarea{resize:vertical;min-height:72px}.own-content form button{align-self:flex-end;max-width:100%;white-space:normal}.own-photo-row{display:flex;flex-wrap:wrap;align-items:center;justify-content:center;gap:14px}.own-avatar{width:64px;height:64px;flex-shrink:0}.own-photo-confirm{display:flex;flex-direction:column;align-items:center;gap:12px;text-align:center}.own-photo-confirm h3{margin:0}.own-photo-preview{width:166px;height:166px;border-radius:50%;object-fit:cover}.own-photo-actions{display:flex;gap:8px;flex-wrap:wrap;justify-content:end}.own-hint{font-size:12px;color:var(--muted)}.own-error{color:#b3261e}@media(prefers-color-scheme:dark){.own-error{color:#ffb4ab}}
</style>
