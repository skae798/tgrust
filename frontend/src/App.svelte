<script lang="ts">
  import { onMount, tick } from 'svelte';
  import { Client, scope } from './lib/client';
  import { native, subscribe, imageUrl } from './lib/transport';
  import type { UploadKind } from './lib/generated/UploadKind';
  import type { FormattedText } from './lib/generated/FormattedText';
  import type { Message } from './lib/generated/Message';
  import History from './History.svelte';
  import RemoteImage from './RemoteImage.svelte';
  import Topics from './Topics.svelte';
  import TopicEditor from './TopicEditor.svelte';
  import ChatMenu from './ChatMenu.svelte';
  import {openMessageMenu} from './lib/messageMenu';
  import SearchDialog from './MessageSearch.svelte';
  import ContactsDialog from './Contacts.svelte';
  import ProfileDialog from './Profiles.svelte';
  import OwnProfileDialog from './OwnProfile.svelte';
  import PrivacyDialog from './Privacy.svelte';
  import DevicesDialog from './Devices.svelte';
  import {visibleDialogs,folderContains} from './lib/dialogs';
  import type {Chat} from './lib/generated/Chat';
  import type {DialogChange} from './lib/generated/DialogChange';
  import LoginQr from './LoginQr.svelte';
  import MediaPlayer from './MediaPlayer.svelte';
  import type { Topic } from './lib/generated/Topic';
  import { topicEditable } from './lib/topics';
  import { parentChat, conversation, conversationKey } from './lib/conversation';
  import TextEditor from './TextEditor.svelte';

  const client = new Client(native);
  const view = client.store;
  let query = '';
  let readTarget: { account: string; chat: string; title: string; forum: boolean; through: number } | null = null;
  let topicTarget: { account: string; forum: string; original: Topic | null } | null = null;
  let loginValue = '';
  let credentialsOpen = false;
  let apiId = '';
  let apiHash = '';
  let working = false;
  let toast = '';
  let toastTimer: ReturnType<typeof setTimeout> | undefined;
  $: photo = $view.photo ? imageUrl($view.photo.token) : null;
  $: photoName = $view.photo?.name ?? '';
  let deleteTarget: { account: string; chat: string; message: Message } | null = null;
  let composer: HTMLTextAreaElement;
  let editEditor: HTMLTextAreaElement;
  let accountsView = false;
  let modalRealm = '';
  let retryStart: () => Promise<void> = async () => {};
  let editTarget: { account: string; chat: string; message: Message; body: FormattedText } | null = null;
  let search: HTMLInputElement;
  let sidebar: HTMLElement;

  $: accountState = $view.accountStates.get($view.account);
  $: dialogState=$view.account ? client.dialogs($view.account) : undefined;
  $: folder=dialogState?.folders.find(item=>item.id===dialogState?.selected);
  $: archive=dialogState?.archive ?? false;
  $: chats=visibleDialogs(accountState?.chats ?? [],folder,archive,query);
  $: chat = accountState?.chats.find((chat) => chat.id === parentChat($view.chat));
  $: selectedFolder=chat && !archive && folder && folderContains(folder,chat) ? folder : undefined;
  $: menuIdentity=`${$view.account}/${accountState?.connection}/${accountState?.realm}/${selectedFolder?.id ?? 'global'}/${archive}`;
  $: forumRoot = !!chat?.forum && conversation($view.chat).topic === null;
  $: topics = chat?.forum ? client.forum($view.account, chat.id) : undefined;
  $: history = $view.chat && !forumRoot ? client.history($view.account, $view.chat) : undefined;
  $: forwardChat = $view.forward?.destination ? $view.accountStates.get($view.forward.account)?.chats.find((item) => item.id === parentChat($view.forward!.destination)) : undefined;
  $: forwardTopics = forwardChat?.forum && $view.forward ? client.forum($view.forward.account, forwardChat.id) : undefined;
  $: forwardTopic = $view.forward?.destination ? conversation($view.forward.destination).topic : null;
  $: forwardReady = !!forwardChat && (!forwardChat.forum || (forwardTopic !== null && !!forwardTopics?.items.get(forwardTopic) && !forwardTopics.items.get(forwardTopic)?.closed));
  $: messages = history ? [...history.messages.values()].sort((a, b) => a.id - b.id) : [];
  $: deleteHistory = deleteTarget ? $view.histories.get(scope(deleteTarget.account, deleteTarget.chat)) : undefined;
  $: editHistory = editTarget ? $view.histories.get(scope(editTarget.account, editTarget.chat)) : undefined;
  $: step = accountState?.step;
  $: authVisible = !!step && step !== 'authorized' && !accountsView;
  $: currentRealm = scope($view.account, String(accountState?.realm ?? 0));
  $: if (modalRealm !== currentRealm) { modalRealm = currentRealm; editTarget = null; deleteTarget = null; topicTarget = null; readTarget = null; loginValue = ''; accountsView = false; }
  $: canWrite = !!chat?.can_write && (!chat.forum || (!!history?.topic && !history.topic.closed)) && !accountState?.failed;

  function notice(text: string) {
    toast = text; if (toastTimer) clearTimeout(toastTimer);
    toastTimer = setTimeout(() => toast = '', 5000);
  }
  async function chooseTopic(id: number) { await client.selectTopic(id); await tick(); composer?.focus(); }
  async function back() { await client.back(); await tick(); if (client.value.chat) document.querySelector<HTMLButtonElement>('.topic-button')?.focus(); else sidebar?.querySelector<HTMLButtonElement>('[aria-current="true"]')?.focus(); }
  function confirmDialogRead(item:Chat,account:string){readTarget={account,chat:item.id,title:item.title,forum:item.forum,through:item.last_message_id};}
  async function changeDialog(account:string,id:string,change:DialogChange){
    const row=document.activeElement?.closest('.chat-list-row');
    const applied=await client.writeDialog(account,id,change);await tick();
    if(applied && client.value.account===account && row && !row.isConnected && document.activeElement===document.body)sidebar?.querySelector<HTMLButtonElement>('.chat-button')?.focus();
  }
  function confirmReadAll() { if (chat) readTarget = { account: $view.account, chat: chat.id, title: chat.title, forum: chat.forum, through: chat.last_message_id }; }
  async function readAll() { const target = readTarget; if (!target) return; if (await client.markUnread(target.account, target.chat, false, target.through)) { if (readTarget === target) readTarget = null; } }
  function editTopic(topic: Topic | null) { if (chat) { const state = client.forum($view.account, chat.id); state.error = ''; topicTarget = { account: $view.account, forum: chat.id, original: topic ? { ...topic } : null }; client.notify(); } }
  function forwardDestination(id: string) {
    const draft = $view.forward; if (!draft) return;
    draft.destination = id; draft.error = ''; client.notify();
    if ($view.accountStates.get(draft.account)?.chats.find((item) => item.id === id)?.forum) void client.loadTopics(draft.account, id);
  }
  function forward(message: Message) { client.beginForward(message); }
  function pin(message: Message) { void client.markMessage($view.account, $view.chat, message.id, { pinned: !message.pinned }); }
  function react(message: Message, emoji: string) { void client.markMessage($view.account, $view.chat, message.id, { emoji }); }
  async function chooseChat(id: string) { await client.selectChat(id); await tick(); composer?.focus(); }
  async function save(message: Message) {
    const account = $view.account; const chat = $view.chat;
    working = true;
    try {
      const response = await client.call({ kind: 'save', account, chat, message: message.id });
      if (response.kind === 'saved' && response.saved) notice('Вложение сохранено');
    } catch (error) { notice(String(error)); }
    finally { working = false; }
  }
  async function openLink(uri: string) {
    try {
      const response = await client.call({ kind: 'open_link', uri });
      if (response.kind === 'link_opened' && response.demo) notice(`Демо · ${response.uri}`);
    } catch (error) { notice(String(error)); }
  }
  async function preview(message: Message) { await client.preview(message); }
  function reply(message: Message) { if (!canWrite) return; client.replyTo(message); composer?.focus(); }
  function edit(message: Message) { editTarget = { account: $view.account, chat: $view.chat, message, body: { text: message.text, spans: message.spans.map((span) => ({ ...span })) } }; }
  async function confirmEdit() {
    const target = editTarget; if (!target) return;
    const edited = await client.editMessage(target.account, target.chat, target.message.id, target.body);
    if (edited && editTarget === target) editTarget = null;
  }
  function remove(message: Message) { deleteTarget = { account: $view.account, chat: $view.chat, message }; }
  async function confirmDelete() {
    const target = deleteTarget; if (!target) return;
    const removed = await client.deleteMessage(target.account, target.chat, target.message.id);
    if (removed && deleteTarget === target) deleteTarget = null;
  }
  function chooseUploads(kind: UploadKind, event: MouseEvent) {
    const menu = (event.currentTarget as HTMLElement).closest('details');
    if (menu) menu.open = false;
    void client.chooseUploads(kind);
  }
  function fileSize(size: number) {
    const units = ['Б', 'КиБ', 'МиБ', 'ГиБ']; let unit = 0;
    while (size >= 1024 && unit < units.length - 1) { size /= 1024; unit++; }
    return `${new Intl.NumberFormat('ru', { maximumFractionDigits: unit ? 1 : 0 }).format(size)} ${units[unit]}`;
  }
  async function login() { const value = loginValue; loginValue = ''; await client.login(value); }
  async function saveCredentials() {
    working = true;
    try {
      await client.call({ kind: 'save_credentials', api_id: Number(apiId), api_hash: apiHash });
      apiHash = ''; apiId = ''; credentialsOpen = false; $view.hasCredentials = true; client.notify(); notice('Ключи приложения сохранены');
    } catch (error) { notice(String(error)); }
    finally { working = false; }
  }
  async function addAccount() {
    working = true;
    try {
      const response = await client.call({ kind: 'add_account' });
      if (response.kind === 'connection') {
        $view.accounts = [...$view.accounts, { key: response.account, label: 'Новый аккаунт' }];
        await client.connect(response.account);
      }
    } catch (error) { notice(String(error)); }
    finally { working = false; }
  }
  function keydown(event: KeyboardEvent) {
    if($view.profiles || $view.ownProfile || $view.privacy || $view.devices)return;
    if($view.contacts){if(event.key==='Escape'){event.preventDefault();client.contacts.close();}return;}
    if($view.search){if(event.key==='Escape'){event.preventDefault();client.messageSearch.close();}return;}
    if((event.ctrlKey || event.metaKey) && event.key.toLowerCase()==='f' && !document.querySelector('dialog[open]') && step==='authorized'){
      event.preventDefault();client.openMessageSearch(!event.shiftKey);return;
    }
    if (event.key === 'Escape') {
      if ($view.forward) client.closeForward();
      else if (readTarget) readTarget = null;
      else if (topicTarget) topicTarget = null;
      else if (editTarget) editTarget = null;
      else if (deleteTarget) deleteTarget = null;
      else if ($view.playback) { event.preventDefault(); client.player.close(); }
      else if (photo || $view.photoLoading) client.closePhoto();
      else if (document.querySelector<HTMLDetailsElement>('.attach-menu[open], .message-menu[open], .chat-read-menu[open]')) { const menu = document.querySelector<HTMLDetailsElement>('.attach-menu[open], .message-menu[open], .chat-read-menu[open]')!; menu.open = false; menu.querySelector<HTMLElement>('summary')?.focus(); event.preventDefault(); }
      else if (credentialsOpen) { credentialsOpen = false; apiHash = ''; }
      else if ($view.chat) void back();
    }
    if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'k') { event.preventDefault(); search?.focus(); }
  }
  function openChatMenu(event:Event){
    event.preventDefault();const row=(event.currentTarget as HTMLElement).closest('.chat-list-row');
    const menu=row?.querySelector<HTMLDetailsElement>('.chat-settings-menu');if(!menu)return;openMessageMenu(menu);
  }
  function chatKeys(event: KeyboardEvent) {
    if(event.key==='ContextMenu' || (event.shiftKey && event.key==='F10')){openChatMenu(event);return;}
    if (!['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key)) return;
    const buttons = [...sidebar.querySelectorAll<HTMLButtonElement>('.chat-button')];
    const index = buttons.indexOf(document.activeElement as HTMLButtonElement);
    const next = event.key === 'Home' ? 0 : event.key === 'End' ? buttons.length - 1 : index + (event.key === 'ArrowDown' ? 1 : -1);
    buttons[Math.max(0, Math.min(next, buttons.length - 1))]?.focus(); event.preventDefault();
  }
  function dialog(node: HTMLDialogElement) {
    const previous = document.activeElement as HTMLElement | null;
    node.showModal();
    return { destroy() { node.close(); if (previous?.isConnected) previous.focus(); else composer?.focus(); } };
  }
  onMount(() => {
    let disposed = false; let unlisten: (() => void) | undefined;
    let starting = false;
    retryStart = async () => {
      if (disposed || starting) return;
      starting = true;
      try {
        if (!unlisten) {
          const cleanup = await subscribe((event) => { void client.update(event); });
          if (disposed) { cleanup(); return; }
          unlisten = cleanup;
        }
        await client.startup();
      } catch (error) { if (!disposed) { $view.error = String(error); $view.initialized = true; client.notify(); notice('Не удалось получать обновления. Повторите запуск.'); } }
      finally { starting = false; }
    };
    void retryStart();
    return () => { disposed = true; client.dispose(); unlisten?.(); if (toastTimer) clearTimeout(toastTimer); };
  });
</script>

<svelte:window on:keydown={keydown} />
<div class="app-shell" class:conversation-open={!!$view.chat || authVisible}>
  <aside class="sidebar" bind:this={sidebar} aria-label="Аккаунты и чаты">
    <header class="brand"><span class="brand-mark" aria-hidden="true">↗</span><div><h1>tgrust <span>Preview</span></h1><p>{$view.demo ? 'Демонстрационные данные' : 'Telegram · Tauri'}</p></div></header>
    <div class="account-bar">
      <select aria-label="Аккаунт" value={$view.account} on:change={(event) => { loginValue = ''; void client.connect(event.currentTarget.value); }} disabled={working}>
        <option value="" disabled>Выберите аккаунт</option>
        {#each $view.accounts as account}<option value={account.key}>{account.label}</option>{/each}
      </select>
      {#if !$view.demo}<button class="icon-button" title="Добавить аккаунт" aria-label="Добавить аккаунт" on:click={addAccount} disabled={working || !$view.hasCredentials}>+</button>{/if}
    </div>
    {#if accountsView && step && step !== 'authorized'}<button class="resume-login" on:click={() => accountsView = false}>Продолжить вход</button>{/if}
    <div class="search-box"><span aria-hidden="true">⌕</span><input bind:this={search} bind:value={query} type="search" placeholder="Поиск чатов" aria-label="Поиск чатов" /></div>
    <div class="account-actions"><button class="own-profile-open" disabled={step!=='authorized' || $view.connecting || !!accountState?.failed} on:click={()=>void client.openOwnProfile()}>Мой профиль</button><button class="blocked-open" disabled={step!=='authorized' || $view.connecting || !!accountState?.failed} on:click={()=>void client.openProfile(null)}>Заблокированные</button></div>
    <div class="account-actions privacy-devices-actions"><button class="privacy-open" disabled={step!=='authorized' || $view.connecting || !!accountState?.failed} on:click={()=>void client.openPrivacy()}>Конфиденциальность</button><button class="devices-open" disabled={step!=='authorized' || $view.connecting || !!accountState?.failed} on:click={()=>void client.openDevices()}>Устройства</button></div>
    <button class="contacts-open" disabled={step!=='authorized' || $view.connecting || !!accountState?.failed} on:click={()=>void client.openContacts()}>Контакты</button>
    <button class="message-search-open" disabled={step!=='authorized' || $view.connecting || !!accountState?.failed} on:click={()=>client.openMessageSearch()}>Поиск по сообщениям</button>
    <nav class="chat-tabs" aria-label="Список чатов"><button class:active={!archive} aria-pressed={!archive} on:click={() => client.archiveView($view.account,false)}>{folder?.title ?? 'Все чаты'}</button><button class:active={archive} aria-pressed={archive} on:click={() => client.archiveView($view.account,true)}>Архив</button></nav>
    {#if step==='authorized' && dialogState}<div class="folder-controls"><label for="dialog-folder">Папка<select id="dialog-folder" value={dialogState.selected ?? ''} on:change={(event)=>client.selectFolder($view.account,event.currentTarget.value===''?null:Number(event.currentTarget.value))}><option value="">Все чаты</option>{#each dialogState.folders as entry (entry.id)}<option value={entry.id}>{entry.title}</option>{/each}</select></label><button class="refresh-dialogs" aria-label="Обновить чаты и папки" title="Обновить чаты и папки" disabled={dialogState.loading || !!accountState?.failed} on:click={()=>void client.loadDialogs($view.account)}>↻</button></div>
      {#if dialogState.error || dialogState.folderError}<p class="dialog-error" role="alert">{dialogState.error || dialogState.folderError}</p>{/if}
    {/if}
    <div class="chat-list" role="region" aria-label="Чаты" tabindex="-1">
      {#each chats as item (item.id)}
        {@const owner=$view.account}
        {@const context=!archive ? folder : undefined}
        <div class="chat-list-row" data-dialog-id={item.id}>
        <button class="chat-button" on:keydown={chatKeys} on:contextmenu={openChatMenu} class:selected={item.id === parentChat($view.chat)} aria-current={item.id === parentChat($view.chat) ? 'true' : undefined} on:click={() => chooseChat(item.id)}>
          <span class="avatar" aria-hidden="true"><RemoteImage images={client.images} account={$view.account} reference={item.avatar} fallback={item.title.slice(0, 1)} avatar /></span>
          <span class="chat-copy"><strong>{item.title}</strong><span>{#if item.thumbnail}<span class="chat-thumbnail"><RemoteImage images={client.images} account={$view.account} reference={item.thumbnail} /></span>{/if}{item.preview || 'Нет сообщений'}</span></span>
          {#if item.muted}<span class="dialog-muted" aria-label="Уведомления выключены">⊘</span>{/if}{#if context ? context.pinned.includes(item.id) : item.pinned}<span class="dialog-pinned" aria-label="Чат закреплён">⌖</span>{/if}
          {#if item.unread > 0 || item.unread_mark}<span class="unread" aria-label={[item.unread > 0 ? `${item.unread} непрочитанных` : '', item.unread_mark ? 'Отмечено непрочитанным' : ''].filter(Boolean).join(' · ')}>{item.unread || '•'}</span>{/if}
        </button>
        <ChatMenu profile={()=>void client.openProfile({kind:'peer',peer:item.id})} chat={item} folder={context} identity={`${owner}/${accountState?.connection}/${accountState?.realm}/${context?.id ?? 'global'}/${archive}/${item.id}`} writing={!!dialogState?.pending.has(item.id)} disabled={!!accountState?.failed || $view.connecting} mark={()=>void client.markUnread(owner,item.id,true)} all={()=>confirmDialogRead(item,owner)} change={(value)=>void changeDialog(owner,item.id,value)} />
        </div>
        {#if dialogState?.errors.get(item.id)}<p class="dialog-error" role="alert">{dialogState.errors.get(item.id)}</p>{/if}
      {/each}
      {#if !chats.length && step === 'authorized' && !$view.connecting}<p class="empty-hint">{query ? 'Чаты не найдены. Измените запрос.' : 'В этом списке пока нет чатов.'}</p>{/if}
    </div>
    <footer class="sidebar-footer" data-connection={accountState?.connection ?? '0'}><span class="connection-dot" class:offline={accountState?.reconnecting || accountState?.failed || $view.retrying}></span><span>{accountState?.failed || $view.retrying ? 'Восстановление соединения…' : accountState?.reconnecting ? 'Переподключение…' : $view.connecting ? 'Подключение…' : step === 'authorized' ? 'Подключено' : 'Вход в аккаунт'}</span>{#if accountState?.failed || $view.retrying || $view.error}<button on:click={() => $view.account ? client.reconnect() : retryStart()} disabled={$view.connecting} aria-label="Повторить подключение" title="Повторить подключение">↻</button>{/if}{#if !$view.demo}<button on:click={() => credentialsOpen = true} aria-label="Ключи приложения Telegram" title="Ключи приложения Telegram">⚙</button>{/if}</footer>
  </aside>
  <main class="conversation">
    {#if $view.error}<div role="alert" class="error-banner"><span>{$view.error}</span><button on:click={() => $view.account ? client.reconnect() : retryStart()}>Повторить</button></div>{/if}
    {#if $view.connecting}<div role="status" class="progress-line">Подключение…</div>{/if}
    {#if chat && forumRoot && topics}
      <header class="conversation-header"><button class="back-button" aria-label="К списку чатов" on:click={back}>‹</button><span class="avatar small" aria-hidden="true"><RemoteImage images={client.images} account={$view.account} reference={chat.avatar} fallback="#" avatar /></span><div><h2><button class="chat-profile-title" disabled={!!accountState?.failed || $view.connecting} on:click={()=>void client.openProfile({kind:'peer',peer:chat.id})}>{chat.title}</button></h2><p>Форум · выберите тему</p></div>{#if topics.permissions?.create}<button class="new-topic" disabled={topics.writing} on:click={() => editTopic(null)}>Новая тема</button>{/if}<button class="refresh" on:click={() => client.loadTopics($view.account, chat.id)} disabled={topics.loading} aria-label="Обновить темы" title="Обновить темы">↻</button><ChatMenu profile={()=>void client.openProfile({kind:'peer',peer:chat.id})} {chat} search={()=>client.openMessageSearch(true)} folder={selectedFolder} identity={`${menuIdentity}/${chat.id}`} disabled={!!accountState?.failed || $view.connecting} writing={!!dialogState?.pending.has(chat.id)} mark={() => void client.markUnread($view.account,chat.id,true)} all={confirmReadAll} change={(value)=>void changeDialog($view.account,chat.id,value)} /></header>
      <Topics state={topics} edit={editTopic} select={(id) => void chooseTopic(id)} more={() => void client.loadTopics($view.account, chat.id, true)} retry={() => void client.loadTopics($view.account, chat.id)} />
    {:else if chat && history}
      <header class="conversation-header"><button class="back-button" class:topic-back={chat.forum} aria-label={chat.forum ? 'К списку тем' : 'К списку чатов'} on:click={back}>‹</button><span class="avatar small" aria-hidden="true"><RemoteImage images={client.images} account={$view.account} reference={chat.avatar} fallback={chat.title.slice(0, 1)} avatar /></span><div><h2><button class="chat-profile-title" disabled={!!accountState?.failed || $view.connecting} on:click={()=>void client.openProfile({kind:'peer',peer:chat.id})}>{history.topic?.title ?? chat.title}</button></h2><p>{chat.forum ? `${chat.title}${history.topic?.closed ? ' · Тема закрыта' : ''}` : chat.can_write ? 'Переписка' : 'Только чтение'}</p></div><button class="refresh" on:click={() => client.load($view.account, $view.chat)} disabled={history.loading} aria-label="Обновить историю" title="Обновить историю">↻</button>{#if history.topic && topicEditable(topics?.permissions ?? null, history.topic)}<button aria-label="Управлять темой" title="Управление темой" on:click={() => editTopic(history!.topic)}>⋯</button>{/if}<ChatMenu profile={()=>void client.openProfile({kind:'peer',peer:chat.id})} {chat} search={()=>client.openMessageSearch(true)} folder={selectedFolder} identity={`${menuIdentity}/${chat.id}`} disabled={!!accountState?.failed || $view.connecting} writing={!!dialogState?.pending.has(chat.id)} mark={() => void client.markUnread($view.account,chat.id,true)} all={confirmReadAll} change={(value)=>void changeDialog($view.account,chat.id,value)} /></header>
      {#if chat && dialogState?.errors.get(chat.id)}<div class="error-banner" role="alert">{dialogState.errors.get(chat.id)}<button on:click={()=>void client.loadDialogs($view.account)}>Обновить список</button></div>{/if}
      {#if history.error}<div class="error-banner" role="alert">{history.error}</div>{/if}
      {#if history.replyError}<div class="error-banner" role="alert">{history.replyError}</div>{/if}
      {#if history.readError}<div class="error-banner read-error" role="alert"><span>Прочтение не подтверждено: {history.readError}</span><button on:click={() => client.load($view.account, $view.chat)}>Повторить</button></div>{/if}
      {#if history.loading}<div class="progress-line" role="status">Загрузка истории…</div>{/if}
      {#key scope($view.account, $view.chat)}
        {@const ownerAccount = $view.account}
        {@const ownerChat = $view.chat}
        <History openProfile={(message)=>void client.openSender(message)} jump={history.jump} openingReply={history.openingReply} openReply={(message) => { const focused=document.activeElement; void client.openReply(message,()=>document.activeElement===focused || document.activeElement===document.body); }} {messages} images={client.images} account={ownerAccount} hasOlder={history.hasOlder} hasNewer={history.hasNewer} anchor={history.anchor} position={history.position} readCursor={history.read?.cursor ?? 0} marked={history.read?.marked ?? false} readingEnabled={history.loaded && !history.loading && !history.paging && !history.reading && !accountState?.failed && step === 'authorized'} readVisible={(through) => void client.readVisible(ownerAccount, ownerChat, through)} loadNewer={() => client.loadNewer(ownerAccount, ownerChat)} jumpLatest={() => client.latest(ownerAccount, ownerChat)} paging={history.paging} loadOlder={() => client.load(ownerAccount, ownerChat, true)} {save} {preview} play={(message) => void client.play(message)} {reply} {remove} {edit} {pin} {react} {forward} {openLink} marking={history.marking} reveals={history.reveals} reveal={(message) => void client.revealMedia(message)} commonReactions={$view.commonReactions} canAct={!accountState?.failed && step === 'authorized'} canReply={canWrite} />
      {/key}
      {#if history.reply}<div class="reply-draft"><span><strong>Ответ · {history.reply.sender}</strong><small>{history.reply.summary || history.reply.attachment || 'Сообщение'}</small></span><button on:click={() => client.replyTo(null)} aria-label="Отменить ответ">×</button></div>{/if}
      <div class="upload-draft" aria-label="Вложения черновика">
        {#if history.preparing}<div class="upload-preparing" role="status">Подготовка файлов… <button on:click={() => client.cancelPreparation()}>Отменить</button></div>{/if}
        {#each history.uploads as file, index (file.token)}
          <div class="upload-chip"><span aria-hidden="true">{file.upload_kind === 'photo' ? '▧' : '↧'}</span><span class="upload-name">{file.name}<small>{file.upload_kind === 'photo' ? 'Фотография' : 'Исходный файл'} · {fileSize(file.size)}</small></span><button type="button" aria-label={`Переместить ${file.name} раньше`} disabled={index === 0} on:click={() => client.moveUpload(index, -1)}>‹</button><button type="button" aria-label={`Переместить ${file.name} позже`} disabled={index === history.uploads.length - 1} on:click={() => client.moveUpload(index, 1)}>›</button><button type="button" aria-label={`Удалить вложение ${file.name}`} on:click={() => client.removeUpload(index)}>×</button></div>
        {/each}
      </div>
      <form class="composer" on:submit|preventDefault={() => client.send()}>
        <details class="attach-menu"><summary aria-label="Прикрепить вложения" title="Прикрепить вложения">＋</summary><div><button type="button" disabled={!canWrite || history.preparing} on:click={(event) => chooseUploads('file', event)}>Файлы…</button><button type="button" disabled={!canWrite || history.preparing} on:click={(event) => chooseUploads('photo', event)}>Фотографии…</button><small>Выберите до 10 файлов. Новый выбор заменит прежние вложения.</small></div></details>
        <label class="sr-only" for="message">Сообщение</label>
        <TextEditor id="message" bind:element={composer} value={{ text: history.draft, spans: history.styles }} change={(body) => client.setFormattedDraft(body)} disabled={!canWrite} placeholder={canWrite ? 'Написать сообщение…' : chat.forum ? 'Тема закрыта или недоступна' : 'В этом чате нельзя отправлять сообщения'} sendOnEnter submit={() => client.send()} />
        <button class="primary send" type="submit" disabled={!canWrite || history.sending || history.preparing || (!history.draft.trim() && !history.uploads.length)} aria-label="Отправить сообщение">{history.sending ? '…' : '↑'}</button>
        <small>{history.attempt && !history.sending ? 'При повторной отправке сохраняется идентификатор сообщения.' : 'Enter — отправить · Shift+Enter — новая строка'}</small>
      </form>
    {:else if step && step !== 'authorized'}
      <section class="welcome"><button class="back-button auth-back" aria-label="К списку аккаунтов" on:click={() => { client.dismissQr(); accountsView = true; }}>‹ Аккаунты</button>
        <div class="welcome-symbol">↗</div><h2>{$view.qr ? 'Вход по QR-коду' : 'Вход в Telegram'}</h2>
        {#if $view.qr}
          <p>Откройте Telegram на телефоне: «Настройки» → «Устройства» → «Подключить устройство».</p>
          {#if $view.demo}<p class="preview-note">Вымышленный QR-код. Сканирование не подключает Telegram.</p>{/if}
          {#if $view.qr.error}<p role="alert">{$view.qr.error}</p>{/if}
          {#if $view.qr.cancelling}<p role="status">Завершаем QR-вход…</p>
          {:else if $view.qr.busy}<LoginQr code={$view.qr.code} />{/if}
          {#if $view.demo && $view.qr.code}<button class="primary" on:click={() => void client.demoScanQr()}>Демо: подтвердить QR</button>{/if}
          <button class="qr-cancel" disabled={$view.qr.cancelling} on:click={() => void client.cancelQr()}>Войти по номеру телефона</button>
        {:else}
          <p>{step === 'phone' ? 'Введите номер телефона в международном формате.' : step === 'code' ? 'Введите код, полученный в Telegram.' : 'Введите облачный пароль Telegram.'}</p>
          <form class="login-form" on:submit|preventDefault={login}><label for="login-value">{step === 'phone' ? 'Номер телефона' : step === 'code' ? 'Код входа' : 'Облачный пароль'}</label><input id="login-value" type={step === 'password' ? 'password' : 'text'} autocomplete="off" bind:value={loginValue} required disabled={$view.connecting} /><button type="submit" class="primary" disabled={$view.connecting}>Продолжить</button>{#if step !== 'phone'}<button type="button" on:click={() => client.login('', true)} disabled={$view.connecting}>Начать вход заново</button>{/if}</form>
          {#if step === 'phone'}<button class="qr-start" disabled={$view.connecting || accountState?.failed} on:click={() => { loginValue = ''; void client.startQr(); }}>Войти по QR-коду</button>{/if}
        {/if}
      </section>
    {:else}
      <section class="welcome"><div class="welcome-symbol">↗</div><h2>{$view.accounts.length ? 'Ваши чаты — рядом' : 'Добро пожаловать в tgrust'}</h2><p>{$view.accounts.length ? 'Выберите чат слева, чтобы начать переписку.' : 'Сохраните ключи собственного приложения Telegram и добавьте аккаунт.'}</p>{#if !$view.accounts.length && !$view.demo}<button class="primary" on:click={() => credentialsOpen = true}>Ключи приложения Telegram</button>{/if}<span class="shortcut">Ctrl+K · поиск чатов</span><p class="preview-note">Предварительная версия. Полный набор функций остаётся доступен в GTK-клиенте.</p></section>
    {/if}
  </main>
</div>
{#if toast}<div role="status" class="toast">{toast}</div>{/if}
{#if working || $view.photoLoading}<div class="activity" role="status">Обработка…</div>{/if}
{#if credentialsOpen}
  <dialog use:dialog class="modal" aria-labelledby="credentials-title" on:cancel={() => { credentialsOpen = false; apiHash = ''; }}><h2 id="credentials-title">Ключи приложения Telegram</h2><p>Используйте собственную пару с my.telegram.org. Она хранится локально с правами 0600.</p><form on:submit|preventDefault={saveCredentials}><label for="api-id">API ID</label><input id="api-id" bind:value={apiId} inputmode="numeric" pattern="[0-9]+" required /><label for="api-hash">API hash</label><input id="api-hash" type="password" bind:value={apiHash} autocomplete="off" required minlength="32" maxlength="32" /><div class="dialog-actions"><button type="button" on:click={() => { credentialsOpen = false; apiHash = ''; }}>Отмена</button><button class="primary" disabled={working}>Сохранить</button></div></form></dialog>
{/if}
{#if photo}
  <dialog use:dialog class="modal photo-modal" data-photo-message={$view.photo?.message} aria-label={photoName} on:cancel={() => client.closePhoto()}><header><strong>{photoName}</strong><div class="photo-tools" aria-busy={!!$view.photo?.busy}><button class="photo-save" disabled={!!$view.photo?.busy} on:click={() => client.photoAction('save')}>Сохранить…</button><button class="photo-copy" disabled={!!$view.photo?.busy} on:click={() => client.photoAction('copy')}>Скопировать изображение</button><button class="close-photo" on:click={() => client.closePhoto()} aria-label="Закрыть фото">×</button></div></header><img src={photo} alt={photoName} on:error={() => notice('Предпросмотр устарел. Откройте фото заново.')} />{#if $view.photo?.error}<p role="alert">{$view.photo.error}</p>{/if}<p class="photo-feedback" role="status">{$view.photo?.feedback ?? ''}</p></dialog>
{/if}

{#if $view.playback}
  {#key $view.playback.request}
    {@const playing = $view.playback}
    <MediaPlayer view={playing} close={() => client.player.close()} retry={(whole) => void client.play(playing.message, whole)} save={() => void save(playing.message)} />
  {/key}
{/if}

{#if deleteTarget}
  <dialog use:dialog class="modal" aria-labelledby="delete-title" on:cancel={() => deleteTarget = null}><h2 id="delete-title">Удалить сообщение для всех?</h2><p>Сообщение будет удалено из исходного чата. Это действие нельзя отменить.</p><blockquote>{deleteTarget.message.summary || deleteTarget.message.attachment || 'Сообщение'}</blockquote>{#if deleteHistory?.error}<p role="alert">{deleteHistory?.error}</p>{/if}<div class="dialog-actions"><button on:click={() => deleteTarget = null}>Отмена</button><button class="danger" disabled={deleteHistory?.deleting.has(deleteTarget.message.id)} on:click={confirmDelete}>Удалить для всех</button></div></dialog>
{/if}

{#if editTarget}
  <dialog use:dialog class="modal edit-modal" aria-labelledby="edit-title" on:cancel={() => editTarget = null}><h2 id="edit-title">Изменить сообщение</h2><form on:submit|preventDefault={confirmEdit}><label for="edit-message">Текст сообщения</label><TextEditor id="edit-message" bind:element={editEditor} value={editTarget.body} change={(body) => { if (editTarget) editTarget = { ...editTarget, body }; }} />{#if editHistory?.error}<p role="alert">{editHistory.error}</p>{/if}<div class="dialog-actions"><button type="button" on:click={() => editTarget = null}>Отмена</button><button class="primary" disabled={editHistory?.editing.has(editTarget.message.id) || !editTarget.body.text.trim()}>Сохранить изменения</button></div></form></dialog>
{/if}

{#if $view.forward}
  <dialog use:dialog class="modal forward-modal" aria-labelledby="forward-title" on:cancel={() => client.closeForward()}><h2 id="forward-title">Переслать сообщение</h2><p class="forward-summary">{$view.forward.message.sender}: {$view.forward.message.summary}</p><form on:submit|preventDefault={() => client.forwardTo()}><label for="forward-destination">Получатель</label><select id="forward-destination" value={parentChat($view.forward.destination)} on:change={(event) => forwardDestination(event.currentTarget.value)} disabled={$view.forward.busy} required><option value="" disabled>Выберите чат</option>{#each ($view.accountStates.get($view.forward.account)?.chats ?? []).filter((chat) => chat.can_write) as destination}<option value={destination.id}>{destination.title}{destination.archived ? ' · Архив' : ''}</option>{/each}</select>
    {#if forwardChat?.forum && forwardTopics}<label for="forward-topic">Тема</label><select id="forward-topic" value={forwardTopic ?? ''} on:change={(event) => { if ($view.forward && forwardChat) { $view.forward.destination = conversationKey({ chat: forwardChat.id, topic: Number(event.currentTarget.value) }); client.notify(); } }} disabled={$view.forward.busy || forwardTopics.loading} required><option value="" disabled>Выберите тему</option>{#each [...forwardTopics.items.values()] as topic}<option value={topic.id} disabled={topic.closed}>{topic.title}{topic.closed ? ' · Закрыта' : ''}</option>{/each}</select>{#if forwardTopics.error}<p role="alert">{forwardTopics.error}</p><button type="button" on:click={() => client.loadTopics($view.forward!.account, forwardChat!.id)}>Повторить загрузку тем</button>{/if}{#if forwardTopics.next}<button type="button" disabled={forwardTopics.paging} on:click={() => client.loadTopics($view.forward!.account, forwardChat!.id, true)}>Ещё темы</button>{/if}{/if}
    {#if $view.forward.error}<p role="alert">{$view.forward.error}</p>{/if}<div class="dialog-actions"><button type="button" on:click={() => client.closeForward()}>{$view.forward.busy ? 'Закрыть' : 'Отмена'}</button><button type="submit" class="primary" disabled={$view.forward.busy || !forwardReady || $view.connecting || !!accountState?.failed}>{$view.forward.busy ? 'Пересылка…' : 'Переслать'}</button></div></form></dialog>
{/if}

{#if topicTarget}{#key JSON.stringify([topicTarget.account, topicTarget.forum, topicTarget.original?.id ?? null])}<TopicEditor {client} account={topicTarget.account} forum={topicTarget.forum} original={topicTarget.original} close={() => topicTarget = null} />{/key}{/if}

{#if readTarget}<dialog use:dialog class="modal" aria-labelledby="read-all-title" on:cancel={() => readTarget = null}><h2 id="read-all-title">Прочитать весь чат?</h2><p>Все известные сообщения в «{readTarget.title}»{readTarget.forum ? ', включая все темы форума,' : ''} будут отмечены прочитанными.</p><div class="dialog-actions"><button on:click={() => readTarget = null}>Отмена</button><button class="primary" on:click={readAll}>Отметить прочитанным</button></div></dialog>{/if}

{#if $view.search}<SearchDialog manager={client.messageSearch} state={$view.search} currentChat={parentChat($view.chat) || null} chatTitle={chat?.title ?? "Текущий чат"} />{/if}

{#if $view.contacts}<ContactsDialog manager={client.contacts} state={$view.contacts} images={client.images} />{/if}

{#if $view.profiles}{#key JSON.stringify([$view.profiles.account,$view.profiles.connection,$view.profiles.realm,$view.profiles.scope,$view.profiles.request])}<ProfileDialog manager={client.profiles} state={$view.profiles} images={client.images} />{/key}{/if}

{#if $view.ownProfile}{#key JSON.stringify([$view.ownProfile.account,$view.ownProfile.connection,$view.ownProfile.realm,$view.ownProfile.scope,$view.ownProfile.request])}<OwnProfileDialog manager={client.ownEditor} state={$view.ownProfile} images={client.images} demo={$view.demo} />{/key}{/if}

{#if $view.privacy}{#key JSON.stringify([$view.privacy.account,$view.privacy.connection,$view.privacy.realm,$view.privacy.scope,$view.privacy.request])}<PrivacyDialog manager={client.privacy} state={$view.privacy} />{/key}{/if}

{#if $view.devices}{#key JSON.stringify([$view.devices.account,$view.devices.connection,$view.devices.realm,$view.devices.scope,$view.devices.request])}<DevicesDialog manager={client.devices} state={$view.devices} />{/key}{/if}
