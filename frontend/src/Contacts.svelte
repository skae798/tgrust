<script lang="ts">
  import {onMount,tick} from 'svelte';
  import type {Contacts,ContactView} from './lib/contacts';
  import type {Contact} from './lib/generated/Contact';
  import type {Images} from './lib/images';
  import RemoteImage from './RemoteImage.svelte';
  export let manager:Contacts;
  export let state:ContactView;
  export let images:Images;
  let viewport:HTMLDivElement;
  let input:HTMLInputElement;
  let top=0,height=350,focused=-1,previous='';
  const row=72;
  $: identity=`${state.snapshot}/${state.query}`;
  $: if(identity!==previous){previous=identity;top=0;focused=-1;if(viewport)viewport.scrollTop=0;}
  $: start=Math.max(0,Math.floor(top/row)-4);
  $: end=Math.min(state.items.length,Math.ceil((top+height)/row)+4);
  function mount(node:HTMLDialogElement){const opener=document.activeElement as HTMLElement|null;node.showModal();input?.focus();return{destroy(){node.close();if(!state.navigated && opener?.isConnected)opener.focus();else if(state.focusComposer)void tick().then(()=>document.querySelector<HTMLTextAreaElement>('#message')?.focus());}};}
  function choose(contact:Contact){const previous=document.activeElement;void manager.choose(contact,()=>document.activeElement===previous || document.activeElement===document.body);}
  function first(){const previous=document.activeElement;void manager.first(()=>document.activeElement===previous || document.activeElement===document.body);}
  async function focus(index:number,direction:number){if(index<0 || index>=state.items.length)return;while(index>=0 && index<state.items.length && !state.items[index].available)index+=direction;if(index<0 || index>=state.items.length)return;focused=index;viewport.scrollTop=Math.max(0,index*row-viewport.clientHeight/2);top=viewport.scrollTop;await tick();viewport.querySelector<HTMLButtonElement>(`[data-contact-index="${index}"]`)?.focus();}
  function keydown(event:KeyboardEvent){if(!['ArrowDown','ArrowUp','Home','End'].includes(event.key))return;event.preventDefault();event.stopPropagation();const next=event.key==='Home'?0:event.key==='End'?state.items.length-1:focused<0?(event.key==='ArrowDown'?0:state.items.length-1):focused+(event.key==='ArrowDown'?1:-1);void focus(next,event.key==='End' || event.key==='ArrowUp'?-1:1);}
  function scroll(){top=viewport.scrollTop;if(state.error)return;if(state.next!==null && top+viewport.clientHeight>=viewport.scrollHeight-140)void manager.more();else void manager.visible(Math.floor(top/row/50)*50);}
  onMount(()=>{input.focus();const observer=new ResizeObserver(()=>height=viewport.clientHeight);observer.observe(viewport);height=viewport.clientHeight;return()=>observer.disconnect();});
</script>
<dialog use:mount class="modal contacts-modal" aria-labelledby="contacts-title" on:cancel|preventDefault={()=>manager.close()}>
  <header><h2 id="contacts-title">Контакты</h2><button class="refresh-contacts" aria-label="Обновить контакты" disabled={state.loading} on:click={()=>void manager.refresh()}>↻</button><button class="close-contacts" aria-label="Закрыть контакты" on:click={()=>manager.close()}>×</button></header>
  <form on:submit|preventDefault={first}><label for="contacts-query">Имя, username или телефон</label><input id="contacts-query" bind:this={input} type="search" value={state.query} maxlength="4096" on:input={(event)=>manager.change(event.currentTarget.value)} /></form>
  <p class="contacts-status" role="status">{state.loading?'Загрузка контактов…':state.opening?'Открытие чата…':state.busy?'Поиск…':!state.total?state.query?'Контакты не найдены':'Контактов пока нет':`Контакты: ${state.total}`}</p>
  {#if state.error}<p class="contacts-error" role="alert">{state.error}</p><button class="contacts-retry" disabled={state.busy} on:click={()=>void manager.retry()}>Повторить</button>{/if}
  <div class="contacts-results" role="listbox" aria-label="Список контактов" tabindex={focused<0?0:-1} bind:this={viewport} on:keydown={keydown} on:scroll={scroll}>
    <ol role="presentation" style:height={`${state.items.length*row}px`}>
      {#each state.items.slice(start,end) as contact,index (contact.chat.id)}
        {@const position=start+index}
        <li role="presentation" style:top={`${position*row}px`}><button role="option" class="contact-row" data-contact-id={contact.chat.id} data-contact-index={position} aria-selected={focused===position} aria-posinset={position+1} aria-setsize={state.total} tabindex={focused===position?0:-1} disabled={!contact.available} on:focus={()=>focused=position} on:click={()=>void choose(contact)}><span class="contact-avatar"><RemoteImage {images} account={state.account} reference={contact.chat.avatar} fallback={contact.name.slice(0,1)} avatar /></span><span class="contact-labels"><strong dir="auto">{contact.name}</strong><small dir="auto">{!contact.available?'Недоступен':contact.is_self?'Ваш аккаунт':contact.usernames[0] ?? (contact.chat.chat_kind==='bot'?'Бот':'Контакт')}</small></span></button></li>
      {/each}
    </ol>
  </div>
  {#if state.next!==null}<button class="contacts-more" disabled={state.busy || !!state.opening} on:click={()=>void manager.more()}>Показать ещё</button>{/if}
</dialog>
<style>
.contacts-modal{width:min(460px,calc(100vw - 24px));display:flex;flex-direction:column;max-height:calc(100dvh - 40px);height:560px;padding:18px;gap:12px}
.contacts-modal header{display:flex;align-items:center;gap:8px}.contacts-modal h2{flex:1}.contacts-modal form{display:grid;gap:6px}.contacts-modal p{margin:0;flex-shrink:0}.contacts-status{color:var(--muted)}.contacts-error{color:#b3261e}
.contacts-results{overflow:auto;min-height:72px;flex:1;padding:4px}.contacts-results ol{position:relative;list-style:none;padding:0;margin:0}.contacts-results li{position:absolute;left:0;right:0;height:72px}
.contact-row{display:flex;align-items:center;gap:12px;width:100%;height:64px;text-align:start;padding:8px;background:transparent}.contact-avatar{width:40px;height:40px;flex-shrink:0}.contact-labels{min-width:0;display:flex;flex-direction:column;gap:4px}.contact-labels strong,.contact-labels small{white-space:nowrap;overflow:hidden;text-overflow:ellipsis;line-height:20px}.contact-labels small{color:var(--muted)}
</style>
