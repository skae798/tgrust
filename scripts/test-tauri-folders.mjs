import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';

/** Exercise native IPC and keyboard input with account-owned fictional dialogs. */
export async function checkFolders({script,click,until,keys,chord,screenshot,command,session}) {
  async function account(key) {
    await script('const n=document.querySelector(".account-bar select");n.value=arguments[0];n.dispatchEvent(new Event("change",{bubbles:true}));',[key]);
    await until(()=>script('return document.querySelector(".account-bar select").value===arguments[0] && !document.querySelector(".account-bar select").disabled && document.querySelector(".sidebar-footer").textContent.includes("Подключено") && !document.querySelector(".refresh-dialogs")?.disabled;',[key]),'Folder account did not connect');
  }
  async function root(){for(let i=0;i<3 && await script('return !!document.querySelector(".back-button");');i++)await click('.back-button');}
  async function folder(id) {
    await script('const n=document.querySelector("#dialog-folder");n.value=arguments[0];n.dispatchEvent(new Event("change",{bubbles:true}));',[String(id)]);
    await until(()=>script('return document.querySelector("#dialog-folder").value===arguments[0];',[String(id)]),'Folder selection failed');
  }
  const ids=()=>script('return [...document.querySelectorAll(".chat-list-row")].map(n=>n.dataset.dialogId);');
  const present=id=>script('return !!document.querySelector(`.chat-list-row[data-dialog-id="${arguments[0]}"]`);',[id]);
  async function action(id,label,header=false) {
    const scope=header?'.conversation-header':`.chat-list-row[data-dialog-id="${id}"]`;
    assert(await click(`${scope} .chat-settings-menu summary`),`Missing chat menu ${id}`);
    assert(await script('const n=[...document.querySelectorAll(arguments[0]+" .chat-settings-menu button")].find(n=>n.textContent.startsWith(arguments[1]));if(!n || n.disabled)return false;n.click();return true;',[scope,label]),`Missing enabled action ${label}`);
    await until(()=>script('return !document.querySelector(arguments[0]+" .chat-settings-menu [aria-busy=true]") && ![...document.querySelectorAll(".dialog-error")].some(n=>n.textContent.trim());',[scope]),`Dialog action ${label} did not complete`);
  }
  async function refresh() {await click('.refresh-dialogs');await until(()=>script('return !document.querySelector(".refresh-dialogs").disabled;'),'Dialog snapshot did not refresh');}
  async function fixture(replaced) {
    await script('window.__foldersReady=false;window.__TAURI_INTERNALS__.invoke("execute",{request:{kind:"demo_dialogs",account:"demo",replaced:arguments[0]},connection:document.querySelector(".sidebar-footer").dataset.connection}).then(()=>window.__foldersReady=true);',[replaced]);
    await until(()=>script('return window.__foldersReady;'),'Folder fixture unavailable');await refresh();
  }
  await command('POST',`/session/${session}/window/rect`,{width:1120,height:760});
  await account('demo');await root();await folder('');await fixture(false);
  assert.deepEqual(await script('return [...document.querySelectorAll("#dialog-folder option")].map(n=>n.value);'),['','2','3','4','5']);
  await action('5','Закрепить в общем');
  assert.equal((await ids())[0],'5','Global pin did not order the list');
  await folder(2);await action('6','Закрепить в папке');
  assert.equal((await ids())[0],'6','Folder pin did not order the folder');
  await folder('');assert.equal((await ids())[0],'5','Folder pin changed the global order');
  assert.equal(await script('return !!document.querySelector(`.chat-list-row[data-dialog-id="6"] .dialog-pinned`);'),false,'Folder pin leaked into the global list');
  await folder(3);await action('5','Выключить уведомления');
  await until(async()=>!await present('5'),'Muted chat stayed in the notifications folder');
  await folder('');assert(await script('return !!document.querySelector(`.chat-list-row[data-dialog-id="5"] .dialog-muted`);'));
  await action('5','Включить уведомления');await folder(3);assert(await present('5'),'Unmuted chat did not rejoin the folder');
  await folder('');await click('.chat-list-row[data-dialog-id="6"] .chat-button');
  await until(()=>script('return !!document.querySelector("#message") && !document.querySelector(".progress-line");'),'Archive source did not load');
  await script('const n=document.querySelector("#message");n.value="Synthetic archive draft";n.dispatchEvent(new Event("input",{bubbles:true}));');
  await action('6','Переместить в архив',true);
  assert.equal(await script('return document.querySelector("#message").value;'),'Synthetic archive draft');
  await root();assert(await script('return document.querySelectorAll(".chat-tabs button")[1].getAttribute("aria-pressed")==="true";'),'Archiving the selected chat did not switch the list');
  assert(await present('6'));await action('6','Вернуть из архива');
  await until(async()=>!await present('6'),'Unarchived chat stayed in the archive');
  await click('.chat-tabs button');await click('.chat-list-row[data-dialog-id="6"] .chat-button');
  await until(()=>script('return document.querySelector("#message")?.value==="Synthetic archive draft";'),'Archive roundtrip lost the draft');await root();
  // Saved Messages only supports global/folder pins and read actions.
  await click('.chat-list-row[data-dialog-id="2"] summary');
  assert.equal(await script('return [...document.querySelectorAll(`.chat-list-row[data-dialog-id="2"] [role=menuitem]`)].some(n=>/уведомления|архив/.test(n.textContent));'),false);
  await keys('\uE00C');
  await folder(5);assert.equal((await ids())[0],'5','Synthetic explicit folder pin did not win over read flags');
  assert(!(await present('1')),'Excluded peer won over explicit exclusion');assert(await present('3'),'Explicit included archived peer was filtered out');
  assert(await script('return document.querySelector("#dialog-folder option:checked").textContent==="<b>Synthetic rules</b>" && !document.querySelector("#dialog-folder b");'),'Folder title was parsed as markup');
  await screenshot('tauri-folder-rules.png');
  await folder(4);await folder('');await action('5','Отметить непрочитанным');await folder(4);
  await until(()=>present('5'),'Manual unread marker did not update folder membership');
  await action('5','Прочитать весь чат');await until(()=>script('return !!document.querySelector("#read-all-title");'),'Read-all did not require confirmation');await click('dialog .primary');
  await until(async()=>!await present('5'),'Confirmed read-all did not update the unread folder');
  await folder('');await command('POST',`/session/${session}/window/rect`,{width:390,height:760});
  // Native bounds can arrive before WebKit has dispatched resize. Menus
  // intentionally close on resize; start keyboard input after layout settles.
  const settled=await command('POST',`/session/${session}/execute/async`,{
    script:'const done=arguments[arguments.length-1];let previous="",stable=0,frames=0;function sample(){const next=[innerWidth,innerHeight,document.documentElement.scrollWidth].join(",");stable=next===previous?stable+1:0;previous=next;if(innerWidth===390 && stable>=4)done(true);else if(++frames>120)done(false);else requestAnimationFrame(sample);}requestAnimationFrame(sample);',args:[],
  });
  assert.equal(settled,true,'Narrow folder viewport did not settle');
  if(process.env.GDK_BACKEND==='x11') {
    const found=spawnSync('xdotool',['search','--onlyvisible','--name','^tgrust Preview$'],{encoding:'utf8'});assert.equal(found.status,0,found.stderr);
    const focused=spawnSync('xdotool',['windowfocus','--sync',found.stdout.trim().split('\n')[0]],{encoding:'utf8'});assert.equal(focused.status,0,focused.stderr);
  }
  await until(()=>script('return document.hasFocus();'),'Folder keyboard scenario lacks native focus');
  // Exercise repeated independent details-toggle/paint ordering on actual WebKit.
  for(let iteration=0;iteration<6;iteration++){
  await script('document.querySelector(`.chat-list-row[data-dialog-id="6"] .chat-button`).focus();');
  await chord(['\uE008'],'\uE03A'); // Shift+F10, native WebDriver keys.
  await until(()=>script('const n=document.activeElement;return n?.matches("[role=menuitem]") && n.closest("details").open;'),'Keyboard context menu did not focus its first action');
  await keys('\uE010'); // End.
  assert(await script('return document.activeElement===[...document.querySelectorAll(`.chat-list-row[data-dialog-id="6"] [role=menuitem]:not(:disabled)`)].at(-1);'),'Menu End did not focus its last action');
  assert(await script('const n=document.activeElement.closest("[role=menu]"),r=n.getBoundingClientRect();return n.matches(":popover-open") && r.left>=0 && r.right<=innerWidth && r.top>=0 && r.bottom<=innerHeight && document.documentElement.scrollWidth<=innerWidth;'),'Narrow menu was clipped or overflowed');
  if(iteration===5)await screenshot('tauri-folder-menu-narrow.png');await keys('\uE00C');
  assert(await script('return !document.querySelector(".chat-settings-menu[open]") && document.activeElement.matches(`.chat-list-row[data-dialog-id="6"] summary`);'),'Escape did not restore menu focus');
  }
  await account('demo-work');await root();await folder(4);
  await account('demo');await root();await folder(2);await fixture(true);
  assert.equal(await script('return document.querySelector("#dialog-folder").value;'),'','Removed folder did not fall back to All');
  await folder(3);assert.equal(await script('return document.querySelector("#dialog-folder option:checked").textContent;'),'Synthetic renamed folder');
  await account('demo-work');assert.equal(await script('return document.querySelector("#dialog-folder").value;'),'4','Other account folder preference changed');
  await account('demo');const previous=await script('return document.querySelector(".sidebar-footer").dataset.connection;');
  await script('window.__TAURI_INTERNALS__.invoke("execute",{request:{kind:"demo_disconnect",account:"demo"},connection:null});');
  await until(()=>script('return document.querySelector(".sidebar-footer").dataset.connection!==arguments[0] && document.querySelector(".sidebar-footer").textContent.includes("Подключено") && !document.querySelector(".refresh-dialogs").disabled;',[previous]),'Folder account did not recover');
  assert.equal(await script('return document.querySelector("#dialog-folder").value;'),'3','Transport recovery lost the selected folder');
  await folder('');assert.equal((await ids())[0],'5','Transport recovery lost the global pin');
  await click('.chat-list-row[data-dialog-id="6"] .chat-button');
  await until(()=>script('return document.querySelector("#message")?.value==="Synthetic archive draft";'),'Account switch or reconnect lost the archive draft');
}
