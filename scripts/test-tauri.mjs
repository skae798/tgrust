#!/usr/bin/env node
// Exercise the actual WebKit/Tauri IPC using only the synthetic --demo account.
import assert from 'node:assert/strict';
import { checkAlbums } from './test-tauri-albums.mjs';
import { checkSpoilers } from './test-tauri-spoilers.mjs';
import { checkReplies } from './test-tauri-replies.mjs';
import { checkFolders } from './test-tauri-folders.mjs';
import { checkSearch } from './test-tauri-search.mjs';
import { checkContacts } from './test-tauri-contacts.mjs';
import { checkProfiles } from './test-tauri-profiles.mjs';
import { checkOwnProfile } from './test-tauri-own-profile.mjs';
import { checkPrivacy } from './test-tauri-privacy.mjs';
import { checkDevices } from './test-tauri-devices.mjs';
import { spawn, spawnSync } from 'node:child_process';
import { open, writeFile, readFile, mkdir } from 'node:fs/promises';
import { createServer } from 'node:net';
import { resolve, dirname } from 'node:path';

const [binary, output] = process.argv.slice(2);
assert(binary && output, 'Usage: test-tauri.mjs ABSOLUTE_BINARY OUTPUT_DIRECTORY');
async function freePort() {
  const server = createServer(); await new Promise((yes) => server.listen(0, '127.0.0.1', yes));
  const port = server.address().port; await new Promise((yes) => server.close(yes)); return port;
}
const port = await freePort(); const nativePort = await freePort();
const log = await open(resolve(output, 'webdriver.log'), 'w');
const driver = spawn('tauri-driver', ['--port', String(port), '--native-port', String(nativePort)], { stdio: ['ignore', log.fd, log.fd] });
const base = `http://127.0.0.1:${port}`;
let session;
async function command(method, path, data) {
  const response = await fetch(base + path, { method, headers: { 'Content-Type': 'application/json' }, body: data === undefined ? undefined : JSON.stringify(data), signal: AbortSignal.timeout(30000) });
  const result = await response.json();
  if (!response.ok || result.value?.error) throw new Error(JSON.stringify(result));
  return result.value;
}
async function until(action, message) {
  const deadline = Date.now() + 20000; let last;
  while (Date.now() < deadline) {
    try { const value = await action(); if (value) return value; } catch (error) { last = error; }
    await new Promise((yes) => setTimeout(yes, 100));
  }
  throw new Error(`${message}${last ? `: ${last}` : ''}`);
}
const script = (source, args = []) => command('POST', `/session/${session}/execute/sync`, { script: source, args });
const click = (selector) => script('const node=document.querySelector(arguments[0]); if(!node) return false; node.click(); return true;', [selector]);
const input = (selector, text) => script('const node=document.querySelector(arguments[0]); if(!node) return false; node.value=arguments[1]; node.dispatchEvent(new Event("input",{bubbles:true})); return true;', [selector, text]);
const text = () => script('return document.body.innerText;');
const keys = (...values) => command('POST', `/session/${session}/actions`, { actions: [{ type: 'key', id: 'keyboard', actions: values.flatMap((value) => [{ type: 'keyDown', value }, { type: 'keyUp', value }]) }] });
const chord = (modifiers, value) => command('POST', `/session/${session}/actions`, { actions: [{ type: 'key', id: 'keyboard', actions: [...modifiers.map((value) => ({ type: 'keyDown', value })), { type: 'keyDown', value }, { type: 'keyUp', value }, ...[...modifiers].reverse().map((value) => ({ type: 'keyUp', value }))] }] });
async function nativePicker(title, paths, saveMode = false) {
  const dialog = await until(() => {
    const found = spawnSync('xdotool', ['search', '--onlyvisible', '--name', title], { encoding: 'utf8' });
    return found.status === 0 && found.stdout.trim().split('\n')[0];
  }, `Native picker did not open: ${title}`);
  const run = (...args) => { const result = spawnSync('xdotool', args, { encoding: 'utf8' }); assert.equal(result.status, 0, result.stderr); };
  run('windowfocus', '--sync', dialog); run('key', '--clearmodifiers', 'ctrl+l'); run('key', '--clearmodifiers', 'ctrl+a');
  const location = paths.length === 1 ? paths[0] : `${dirname(paths[0])}/.`;
  run('type', '--clearmodifiers', '--delay', '1', location); await new Promise((yes) => setTimeout(yes, 300)); run('key', 'Return');
  await new Promise((yes) => setTimeout(yes, paths.length > 1 ? 1000 : 300));
  if (paths.length > 1) {
    // GTK selects the directory in its parent first; activate it before selecting its files.
    run('key', '--clearmodifiers', 'alt+o'); await new Promise((yes) => setTimeout(yes, 1000));
    run('key', '--clearmodifiers', 'ctrl+a');
  }
  run('key', '--clearmodifiers', saveMode ? 'alt+s' : 'alt+o');
}
async function settledHistory() {
  // Focus and virtualized row measurement can still scroll the viewport. Its
  // intended scroll handler closes menus, so open only after layout settles.
  const settled = await command('POST', `/session/${session}/execute/async`, {
    script: 'const done=arguments[arguments.length-1],v=document.querySelector(".history");let previous="",stable=0,frames=0;function sample(){const next=[v.scrollTop,v.scrollHeight,v.clientHeight,...[...v.querySelectorAll(".message-row")].map(n=>n.getBoundingClientRect().height)].join(",");stable=next===previous?stable+1:0;previous=next;if(stable>=4 && v.dataset.positioning!=="true")done(true);else if(++frames>120)done(false);else requestAnimationFrame(sample);}requestAnimationFrame(sample);', args: [],
  });
  assert.equal(settled, true, 'Virtual history did not settle before interaction');
}
async function recoverDemo() {
  const previous = await script('return document.querySelector(".sidebar-footer").dataset.connection;');
  const draft = await script('return document.querySelector("#message").value;');
  await script('window.__recoveryDone=false;window.__TAURI_INTERNALS__.invoke("execute",{request:{kind:"demo_disconnect",account:"demo"},connection:null}).then(()=>window.__recoveryDone=true);');
  await until(() => script('return window.__recoveryDone && document.querySelector(".sidebar-footer").dataset.connection !== arguments[0] && document.querySelector(".sidebar-footer").textContent.includes("Подключено") && !document.querySelector(".progress-line");', [previous]), 'Automatic connection recovery did not complete');
  assert.equal(await script('return document.querySelector("#message")?.value;'), draft, 'Reconnect lost the selected chat or its draft');
  assert.equal(await script('return !!document.querySelector("#login-value");'), false, 'A retained demo session unexpectedly required login');
}
async function screenshot(name) { const png = await command('GET', `/session/${session}/screenshot`); await writeFile(resolve(output, name), Buffer.from(png, 'base64')); }
async function checkPhotoTools() {
  const original = await command('GET', `/session/${session}/window/rect`);
  await script('document.querySelector(".photo-copy").focus();');
  await keys('\uE007');
  await until(()=>script('return document.querySelector(".photo-feedback")?.textContent.includes("Изображение скопировано");'),'Photo copy IPC did not complete');
  const probe = spawn('python3',[new URL('./test-clipboard-probe.py',import.meta.url).pathname,new URL('../data/demo-sticker.png',import.meta.url).pathname],{env:{...process.env,TGRUST_CLIPBOARD_TEST:'1',GDK_BACKEND:process.env.WAYLAND_DISPLAY?'wayland':'x11'},stdio:['ignore','pipe','pipe']});
  let report='',errors='',closed=false;probe.stdout.on('data',data=>report+=data);probe.stderr.on('data',data=>errors+=data);
  probe.once('close',()=>closed=true);probe.once('error',error=>errors+=String(error));
  try {
    await until(()=>closed,'Clipboard receiver did not finish');
    assert.equal(probe.exitCode,0,`Native clipboard pixels differ: ${report} ${errors}`);
    assert.equal(JSON.parse(report.trim()).matched,true);
  } finally {if(probe.exitCode===null && probe.signalCode===null)probe.kill('SIGTERM');}
  await command('POST',`/session/${session}/window`,{handle:await command('GET',`/session/${session}/window`)});
  if(process.env.GDK_BACKEND==='x11') {
    const found=spawnSync('xdotool',['search','--onlyvisible','--name','^tgrust Preview$'],{encoding:'utf8'});assert.equal(found.status,0,found.stderr);
    const focused=spawnSync('xdotool',['windowfocus','--sync',found.stdout.trim().split('\n')[0]],{encoding:'utf8'});assert.equal(focused.status,0,focused.stderr);
  }
  await until(()=>script('return document.hasFocus();'),'Photo viewer did not regain focus');
  if(process.env.GDK_BACKEND==='x11') {
    const path=resolve(output,'chosen-viewer-photo.png');
    await click('.photo-save');await nativePicker('Сохранить вложение',[path],true);
    await until(()=>script('return document.querySelector(".photo-feedback")?.textContent.includes("Вложение сохранено");'),'Photo viewer save did not finish');
    assert((await readFile(path)).equals(await readFile(new URL('../data/demo-sticker.png',import.meta.url))),'Viewer saved the wrong photo');
  }
  await command('POST',`/session/${session}/window/rect`,{width:340,height:760});
  await until(()=>script('const n=document.querySelector(".photo-modal").getBoundingClientRect();return innerWidth<680 && document.documentElement.scrollWidth<=innerWidth && n.left>=0 && n.right<=innerWidth;'),'Photo toolbar overflowed a narrow window');
  await screenshot('tauri-photo-tools-narrow.png');
  await command('POST',`/session/${session}/window/rect`,original);
}
const frame = () => script('const v=document.querySelector("video");if(!v || v.readyState<2 || !v.videoWidth) return null; const c=document.createElement("canvas");c.width=160;c.height=90;const x=c.getContext("2d");x.drawImage(v,0,0,160,90);const d=x.getImageData(0,0,160,90).data;let h=0;for(let i=0;i<d.length;i+=4)h=(Math.imul(h,31)+d[i]+d[i+1]*3+d[i+2]*7)|0;return h;');
try {
  await until(async () => { const response = await fetch(base + '/status'); return response.ok; }, 'WebDriver did not start');
  const created = await command('POST', '/session', { capabilities: { alwaysMatch: { 'tauri:options': { application: binary, args: ['--demo'] } } } });
  session = created.sessionId;
  await until(async () => (await text()).includes('Демонстрационные данные') && (await script('return document.querySelectorAll(".chat-button").length;')) > 0, 'Synthetic accounts/chats did not load through IPC');
  if(process.env.TGRUST_TAURI_SCENARIO==='devices') {
    await checkDevices({script,click,input,until,keys,screenshot,command,session,settledHistory});console.log(`Devices subset passed; artifacts: ${output}`);
  } else if(process.env.TGRUST_TAURI_SCENARIO==='privacy') {
    await checkPrivacy({script,click,input,until,keys,screenshot,command,session,settledHistory});console.log(`Privacy subset passed; artifacts: ${output}`);
  } else if(process.env.TGRUST_TAURI_SCENARIO==='own-profile') {
    await checkOwnProfile({script,click,input,until,keys,screenshot,command,session,nativePicker,output,settledHistory});console.log(`Own profile subset passed; artifacts: ${output}`);
  } else if(process.env.TGRUST_TAURI_SCENARIO==='profiles') {
    await checkProfiles({script,click,until,keys,screenshot,command,session,settledHistory});console.log(`Profiles subset passed; artifacts: ${output}`);
  } else if(process.env.TGRUST_TAURI_SCENARIO==='contacts') {
    await checkContacts({script,click,until,keys,screenshot,command,session,settledHistory});console.log(`Contacts subset passed; artifacts: ${output}`);
  } else if(process.env.TGRUST_TAURI_SCENARIO==='search') {
    await checkSearch({script,click,until,keys,chord,screenshot,command,session,settledHistory});console.log(`Search subset passed; artifacts: ${output}`);
  } else if(process.env.TGRUST_TAURI_SCENARIO==='folders') {
    await checkFolders({script,click,until,keys,chord,screenshot,command,session});console.log(`Folders subset passed; artifacts: ${output}`);
  } else if(process.env.TGRUST_TAURI_SCENARIO==='replies') {
    await checkReplies({script,click,until,keys,screenshot,command,session,settledHistory});console.log(`Replies subset passed; artifacts: ${output}`);
  } else if(process.env.TGRUST_TAURI_SCENARIO==='spoilers') {
    await checkSpoilers({script,click,until,keys,screenshot,command,session,frame,nativePicker,output,settledHistory});console.log(`Spoilers subset passed; artifacts: ${output}`);
  } else if(process.env.TGRUST_TAURI_SCENARIO==='photo-tools') {
    await click('.chat-button');
    await until(()=>script('return [...document.querySelectorAll(".message-actions button")].some(n=>n.textContent.includes("фото"));'),'Photo fixture unavailable');
    await script('[...document.querySelectorAll(".message-actions button")].find(n=>n.textContent.includes("фото")).click();');
    await until(()=>script('const i=document.querySelector(".photo-modal img");return i?.complete && i.naturalWidth>0;'),'Photo fixture did not decode');
    await checkPhotoTools();console.log(`Photo tools subset passed; artifacts: ${output}`);
  } else if (['albums','album-tail','album-prepend'].includes(process.env.TGRUST_TAURI_SCENARIO)) {
    await script('const s=document.querySelector(".account-bar select");s.value="demo-work";s.dispatchEvent(new Event("change",{bubbles:true}));');
    await until(()=>script('return !document.querySelector(".account-bar select").disabled && document.querySelector(".sidebar-footer").textContent.includes("Подключено");'),'Album account did not connect');
    await script('[...document.querySelectorAll(".chat-button")].find(n=>n.querySelector("strong")?.textContent==="Демомедиа").click();');
    await until(()=>script('return !!document.querySelector(".history");'),'Album chat unavailable');
    await checkAlbums({script,click,until,screenshot,keys,command,session,frame,nativePicker,output,settledHistory,onlyBoundary:process.env.TGRUST_TAURI_SCENARIO==='album-tail',onlyPrepend:process.env.TGRUST_TAURI_SCENARIO==='album-prepend'});
    console.log(`Album subset passed; artifacts: ${output}`);
  } else {
  await click('.chat-button');
  await until(async () => (await script('return document.querySelectorAll(".message").length')) > 0, 'History did not render');
  await until(()=>script('const image=document.querySelector(".conversation-header .avatar img");return image?.complete && image.naturalWidth>0;'),'Header avatar was not decoded');
  const originalAvatar = await script('return document.querySelector(".conversation-header .avatar img").src;');
  async function imageProbe(uri, tag) {
    await script('window.__imageProbe=null;const i=new Image();i.onload=()=>window.__imageProbe=true;i.onerror=()=>window.__imageProbe=false;i.src=arguments[0]+"?probe="+arguments[1];',[uri,tag]);
    await until(()=>script('return window.__imageProbe!==null;'),'Image probe did not complete'); return script('return window.__imageProbe;');
  }
  assert.equal(await imageProbe(originalAvatar,'live'),true,'Live image capability failed');
  await screenshot('tauri-wide.png');
  const rendered = await script('return document.querySelectorAll(".message").length;');
  assert(rendered < 40, `Expected windowed history, rendered ${rendered} rows`);
  const oldCount = await script('return document.querySelectorAll(".message").length;');
  assert(oldCount > 0);
  await input('#message', 'Synthetic Tauri smoke message');
  await script('document.querySelector(".composer").requestSubmit();');
  await until(async () => (await text()).includes('Synthetic Tauri smoke message'), 'Sent message did not return through IPC');
  await until(() => script('return document.querySelector("#message").value === ""'), 'Successful send did not clear its draft');
  // HTML-looking message bodies must remain literal text with no executable node.
  await input('#message', '<img src=x onerror="window.__unsafe_message=true">');
  await script('document.querySelector(".composer").requestSubmit();');
  await until(async () => (await text()).includes('<img src=x'), 'Literal message text did not render');
  assert.equal(await script('return window.__unsafe_message === true || document.querySelector(".message-text img") !== null;'), false);
  // Real message menus, keyboard focus, reply drafts and confirmed deletion.
  const sourceId = await script('const source=[...document.querySelectorAll(".message")].find(n=>n.textContent.includes("Synthetic Tauri smoke message"));source.querySelector("summary").focus();return source.dataset.messageId;');
  await settledHistory();
  await keys('\uE007');
  await until(() => script('return !!document.querySelector(".message-menu[open] > div:popover-open");'), 'Enter did not open the message menu above the virtual history');
  assert.equal(await script('const r=document.querySelector(".message-menu[open] > div:popover-open").getBoundingClientRect();return r.left>=0 && r.top>=0 && r.right<=innerWidth && r.bottom<=innerHeight;'), true, 'Message menu escaped the viewport');
  await screenshot('tauri-message-menu.png');
  await keys('\uE00C');
  assert.equal(await script('return !document.querySelector(".message-menu[open]") && document.activeElement.matches(".message-menu summary") && !!document.querySelector(".chat-button.selected");'), true, 'Escape did not close the menu and retain its focus/chat');
  const sourceAction = (title) => script('const source=document.querySelector(`[data-message-id="${arguments[0]}"]`);source.querySelector("summary").click();[...source.querySelectorAll(".message-menu button")].find(n=>n.textContent===arguments[1]).click();', [sourceId, title]);
  await sourceAction('Закрепить');
  await until(() => script('return !!document.querySelector(`[data-message-id="${arguments[0]}"] [title="Закреплено"]`);', [sourceId]), 'Pin did not return through IPC');
  await sourceAction('Открепить');
  await until(() => script('return !document.querySelector(`[data-message-id="${arguments[0]}"] [title="Закреплено"]`);', [sourceId]), 'Unpin did not return through IPC');
  await sourceAction('Закрепить');
  await until(() => script('return !!document.querySelector(`[data-message-id="${arguments[0]}"] [title="Закреплено"]`);', [sourceId]), 'Second pin failed');
  await sourceAction('👍');
  await until(() => script('return document.querySelector(`[data-message-id="${arguments[0]}"] .message-reactions button`)?.getAttribute("aria-pressed")==="true";', [sourceId]), 'Reaction did not return through IPC');
  await script('document.querySelector(`[data-message-id="${arguments[0]}"] .message-reactions button`).click();', [sourceId]);
  await until(() => script('return !document.querySelector(`[data-message-id="${arguments[0]}"] .message-reactions`);', [sourceId]), 'Reaction was not removed');
  await sourceAction('❤️');
  await until(() => script('return document.querySelector(`[data-message-id="${arguments[0]}"] .message-reactions`)?.textContent.includes("❤️");', [sourceId]), 'Independent emoji selection failed');
  await screenshot('tauri-reactions.png');
  await script('const source=document.querySelector(`[data-message-id="${arguments[0]}"]`);source.querySelector("summary").click();[...source.querySelectorAll(".message-menu button")].find(n=>n.textContent==="Ответить").click();', [sourceId]);
  await until(() => script('return document.querySelector(".reply-draft")?.textContent.includes("Synthetic Tauri smoke message");'), 'Reply draft did not appear');
  await script('document.querySelectorAll(".chat-button")[1].click();');
  await until(() => script('return !document.querySelector(".reply-draft");'), 'Other chat inherited a reply');
  await script('document.querySelectorAll(".chat-button")[0].click();');
  await until(() => script('return document.querySelector(".reply-draft")?.textContent.includes("Synthetic Tauri smoke message");'), 'Reply draft was lost after switching chats');
  await input('#message', 'Synthetic reply smoke'); await script('document.querySelector(".composer").requestSubmit();');
  const replyId = await until(() => script('const message=[...document.querySelectorAll(".message")].find(n=>n.querySelector(".message-text")?.textContent === "Synthetic reply smoke");return message?.querySelector(".reply-hint")?.dataset.replyTo===String(arguments[0]) && message.dataset.messageId;', [sourceId]), 'Reply did not send through IPC');
  await until(() => script('return !document.querySelector(".reply-draft");'), 'Acknowledged reply did not clear its own draft');
  const openDelete = () => script('const source=document.querySelector(`[data-message-id="${arguments[0]}"]`);source.querySelector("summary").click();[...source.querySelectorAll(".message-menu button")].find(n=>n.textContent.includes("Удалить")).click();', [replyId]);
  await input('#message', 'Draft survives deletion'); await openDelete();
  await until(() => script('return !!document.querySelector("#delete-title");'), 'Delete confirmation did not open');
  await screenshot('tauri-delete-confirmation.png');
  await script('[...document.querySelectorAll("dialog button")].find(n=>n.textContent === "Отмена").click();');
  assert.equal(await script('return !!document.querySelector(`[data-message-id="${arguments[0]}"]`);', [replyId]), true, 'Cancel deleted a message');
  await openDelete(); await script('[...document.querySelectorAll("dialog button")].find(n=>n.textContent === "Удалить для всех").click();');
  await until(() => script('return !document.querySelector("#delete-title") && !document.querySelector(`[data-message-id="${arguments[0]}"]`);', [replyId]), 'Confirmed deletion did not finish');
  await click('.refresh');
  await until(() => script('return !document.querySelector(".refresh").disabled;'), 'History refresh after deletion did not finish');
  assert.equal(await script('return !!document.querySelector(`[data-message-id="${arguments[0]}"]`);', [replyId]), false, 'Refresh resurrected a deleted message');
  assert.equal(await script('return document.querySelector("#message").value;'), 'Draft survives deletion');
  // Drafts survive chat and account switching.
  await input('#message', 'Draft retained in first chat');
  const firstId = await script('return document.querySelector(".chat-button.selected").getAttribute("aria-current");');
  assert.equal(firstId, 'true');
  await script('document.querySelectorAll(".chat-button")[1].click();');
  await until(() => script('return document.querySelector("#message")?.value === ""'), 'Other chat inherited a draft');
  await input('#message', 'Second chat draft');
  await script('document.querySelectorAll(".chat-button")[0].click();');
  await until(() => script('return document.querySelector("#message")?.value === "Draft retained in first chat"'), 'First chat draft was lost');
  // Real binary protocol, not JSON/base64, provides the photo.
  await until(() => script('return [...document.querySelectorAll(".message-actions button")].some(n=>n.textContent.includes("фото"));'), 'Photo action did not appear');
  await script('[...document.querySelectorAll(".message-actions button")].find(n=>n.textContent.includes("фото")).click();');
  await until(() => script('const img=document.querySelector(".photo-modal img");return img?.complete && img.naturalWidth>0;'), 'Photo protocol failed');
  await checkPhotoTools();
  // The inline thumbnail uses its own scoped binary resource.
  await screenshot('tauri-photo.png');
  await click('.photo-modal .close-photo');
  await script('document.querySelector(".attachment-thumbnail")?.scrollIntoView({block:"center"});');
  await until(()=>script('const image=document.querySelector(".attachment-thumbnail img");return image?.complete && image.naturalWidth>0;'),'Inline attachment thumbnail was not decoded');
  await screenshot('tauri-inline-thumbnail.png');
  if (process.env.GDK_BACKEND === 'x11') {
    await script('[...document.querySelectorAll(".message-actions")].find(n=>n.textContent.includes("фото")).querySelectorAll("button")[1].click();');
    const dialog = await until(() => {
      const found = spawnSync('xdotool', ['search', '--onlyvisible', '--name', 'Сохранить вложение'], { encoding: 'utf8' });
      return found.status === 0 && found.stdout.trim().split('\n')[0];
    }, 'Native save picker did not open');
    const run = (...args) => { const result = spawnSync('xdotool', args, { encoding: 'utf8' }); assert.equal(result.status, 0, result.stderr); };
    run('windowfocus', '--sync', dialog);
    run('key', '--clearmodifiers', 'ctrl+l');
    run('key', '--clearmodifiers', 'ctrl+a');
    const destination = resolve(output, 'chosen-attachment.png');
    run('type', '--clearmodifiers', '--delay', '1', destination);
    run('key', 'Return');
    await new Promise((yes) => setTimeout(yes, 200));
    run('key', '--clearmodifiers', 'alt+s');
    await until(async () => { const bytes = await readFile(destination); return bytes.subarray(0, 8).equals(Buffer.from([137,80,78,71,13,10,26,10])); }, 'Native save did not produce the chosen local PNG');
  }
  // Structured formatting, hidden spoiler DOM, native-safe demo links and editing.
  const formatted = '😀Styled SECRET https://hidden.invalid/ https://example.invalid/';
  await input('#message', formatted);
  await script('const input=document.querySelector("#message");input.focus();input.setSelectionRange(2,8);input.dispatchEvent(new Event("select",{bubbles:true}));');
  await chord(['\uE009'], 'b');
  const hiddenEnd = formatted.indexOf(' https://example.invalid/');
  await script('const input=document.querySelector("#message");input.focus();input.setSelectionRange(9,arguments[0]);input.dispatchEvent(new Event("select",{bubbles:true}));', [hiddenEnd]);
  await until(() => script('return !document.querySelector(arguments[0]).disabled;', ['.composer [aria-label="Спойлер"]']), 'Formatting selection was not retained');
  await click('.composer [aria-label="Спойлер"]');
  await script('document.querySelector(".composer").requestSubmit();');
  const formattedId = await until(() => script('const row=[...document.querySelectorAll(".message")].find(n=>n.querySelector(".message-text")?.textContent.includes("Styled"));return row?.querySelector(".text-bold")?.textContent === "Styled" && row.dataset.messageId;'), 'Unicode bold text did not send/render');
  const formattedSelector = `[data-message-id="${formattedId}"]`;
  assert.equal(await script('const p=document.querySelector(arguments[0]+" .message-text");return p.textContent.startsWith("😀Styled") && !/SECRET|hidden[.]invalid/.test(p.innerHTML);', [formattedSelector]), true, 'Spoiler text/link leaked into DOM or Unicode spacing changed');
  await screenshot('tauri-formatted.png');
  const currentUrl = await script('return location.href;');
  await script('[...document.querySelector(arguments[0]).querySelectorAll("a")].find(n=>n.href === "https://example.invalid/").click();', [formattedSelector]);
  await until(() => script('return document.querySelector(".toast")?.textContent.includes("Демо · https://example.invalid/");'), 'Safe demo link did not use native IPC');
  assert.equal(await script('return location.href;'), currentUrl, 'Message link navigated the webview');
  await script('const row=document.querySelector(arguments[0]);row.querySelector("summary").click();[...row.querySelectorAll(".message-menu button")].find(n=>n.textContent==="Ответить").click();', [formattedSelector]);
  assert.equal(await script('return /SECRET|hidden[.]invalid/.test(document.querySelector(".reply-draft").textContent);'), false, 'Reply snippet exposed a spoiler');
  await click('.reply-draft button');
  await script('const row=document.querySelector(arguments[0]);row.querySelector("summary").click();[...row.querySelectorAll(".message-menu button")].find(n=>n.textContent.includes("Удалить")).click();', [formattedSelector]);
  await until(() => script('return !!document.querySelector("#delete-title");'), 'Styled deletion confirmation did not open');
  assert.equal(await script('return /SECRET|hidden[.]invalid/.test(document.querySelector("dialog blockquote").textContent);'), false, 'Deletion confirmation exposed a spoiler');
  await script('[...document.querySelectorAll("dialog button")].find(n=>n.textContent==="Отмена").click();');
  await script('document.querySelector(arguments[0]+" .spoiler-reveal").click();', [formattedSelector]);
  await until(() => script('return document.querySelector(arguments[0]+" .message-text").textContent.includes("SECRET");', [formattedSelector]), 'Explicit spoiler reveal failed');
  await input('#message', 'Draft preserved through edit');
  const openEdit = () => script('const row=document.querySelector(arguments[0]);row.querySelector("summary").click();[...row.querySelectorAll(".message-menu button")].find(n=>n.textContent.includes("Изменить")).click();', [formattedSelector]);
  await openEdit(); await until(() => script('return !!document.querySelector("#edit-message");'), 'Edit dialog did not open');
  assert.equal(await script('return document.querySelector("#edit-message").value;'), formatted, 'Editor lost the original spoiler text');
  const amended = formatted + ' amended'; await input('#edit-message', amended);
  await script('const input=document.querySelector("#edit-message");input.focus();input.setSelectionRange(arguments[0],arguments[1]);input.dispatchEvent(new Event("select",{bubbles:true}));', [formatted.length + 1, amended.length]);
  await chord(['\uE009'], 'u');
  await script('[...document.querySelectorAll("dialog button")].find(n=>n.textContent==="Сохранить изменения").click();');
  await until(() => script('const row=document.querySelector(arguments[0]);return !document.querySelector("#edit-title") && row?.querySelector(".text-underline")?.textContent === "amended" && row.textContent.includes("изменено");', [formattedSelector]), 'Formatted edit did not return through IPC');
  assert.equal(await script('return document.querySelector("#message").value;'), 'Draft preserved through edit');
  assert.equal(await script('return document.querySelector(arguments[0]+" .text-bold").textContent;', [formattedSelector]), 'Styled', 'Editing discarded the original formatting');
  assert.equal(await script('return /SECRET|hidden[.]invalid/.test(document.querySelector(arguments[0]+" .message-text").innerHTML);', [formattedSelector]), false, 'Edited spoilers did not conceal again');
  await screenshot('tauri-edited.png');
  await openEdit(); await until(() => script('return !!document.querySelector("#edit-message");'), 'Second edit dialog did not open');
  await command('POST', `/session/${session}/window/rect`, { width: 390, height: 760 });
  await until(() => script('return window.innerWidth < 680;'), 'Narrow editor did not resize');
  assert.equal(await script('const r=document.querySelector(".edit-modal").getBoundingClientRect();return r.left>=0 && r.right<=innerWidth && document.documentElement.scrollWidth<=innerWidth;'), true, 'Edit dialog overflows a narrow window');
  await screenshot('tauri-edit-narrow.png');
  await input('#edit-message', 'Cancelled edit must not persist');
  await script('[...document.querySelectorAll("dialog button")].find(n=>n.textContent==="Отмена").click();');
  assert.equal(await script('return document.querySelector(arguments[0]).textContent.includes("Cancelled edit");', [formattedSelector]), false, 'Cancelled edit changed the message');
  const openForward = () => script('const source=document.querySelector(arguments[0]);source.querySelector("summary").click();[...source.querySelectorAll(".message-menu button")].find(n=>n.textContent.includes("Переслать")).click();', [formattedSelector]);
  await openForward(); await until(() => script('return !!document.querySelector("#forward-title");'), 'Forward dialog did not open');
  assert.equal(await script('const r=document.querySelector(".forward-modal").getBoundingClientRect();return r.left>=0 && r.right<=innerWidth && document.documentElement.scrollWidth<=innerWidth;'), true, 'Forward dialog overflows a narrow window');
  assert.equal(await script('return /SECRET|hidden[.]invalid/.test(document.querySelector(".forward-summary").textContent);'), false, 'Forward summary disclosed a spoiler');
  await screenshot('tauri-forward-narrow.png');
  await script('[...document.querySelectorAll(".forward-modal button")].find(n=>n.textContent==="Отмена").click();');
  assert.equal(await script('return document.querySelector("#message").value;'), 'Draft preserved through edit', 'Cancelled forwarding changed the composer');
  await openForward(); await until(() => script('return !!document.querySelector("#forward-destination");'), 'Forward destination did not reopen');
  await script('const select=document.querySelector("#forward-destination");select.value="2";select.dispatchEvent(new Event("change",{bubbles:true}));document.querySelector(".forward-modal form").requestSubmit();');
  await until(() => script('return !document.querySelector("#forward-title");'), 'Forwarding did not complete through IPC');
  await script('document.querySelectorAll(".chat-button")[1].click();');
  await until(() => script('return [...document.querySelectorAll(".message")].some(n=>n.querySelector(".forwarded-hint") && n.textContent.includes("Styled") && n.textContent.includes("amended"));'), 'Forwarded message did not reach its destination');
  assert.equal(await script('return document.querySelector("#message").value;'), 'Second chat draft', 'Forwarding changed the destination draft');
  assert.equal(await script('const rows=[...document.querySelectorAll(".message")].filter(n=>n.querySelector(".forwarded-hint") && n.textContent.includes("Styled") && n.textContent.includes("amended"));return rows.length===1 && rows[0].querySelector(".text-bold")?.textContent==="Styled" && rows[0].querySelector(".text-underline")?.textContent==="amended" && !/SECRET|hidden[.]invalid/.test(rows[0].querySelector(".message-text").innerHTML);'), true, 'Forwarding duplicated or lost formatting/spoiler concealment');
  await screenshot('tauri-forwarded.png');
  await script('document.querySelectorAll(".chat-button")[0].click();');
  await until(() => script('return document.querySelector("#message")?.value === "Draft preserved through edit";'), 'Forwarding changed the source draft');
  await command('POST', `/session/${session}/window/rect`, { width: 1120, height: 780 });
  await until(() => script('return window.innerWidth >= 680;'), 'Window did not restore after editing');
  await recoverDemo();
  await until(()=>script('const image=document.querySelector(".conversation-header .avatar img");return image?.complete && image.naturalWidth>0;'),'Replacement connection avatar unavailable');
  assert.notEqual(await script('return document.querySelector(".conversation-header .avatar img").src;'),originalAvatar,'Reconnect reused an old image capability');
  assert.equal(await imageProbe(originalAvatar,'retired'),false,'Retired connection still exposes an image');
  await screenshot('tauri-reconnected.png');
  if (process.env.GDK_BACKEND === 'x11') {
    const original = resolve(output, 'synthetic-upload.txt');
    const contents = 'Immutable synthetic upload bytes\n';
    await writeFile(original, contents);
    await click('.attach-menu summary'); await script('document.querySelector(".attach-menu button").click();');
    await nativePicker('Выберите файлы', [original]);
    await until(() => script('return document.querySelector(".upload-chip")?.textContent.includes("synthetic-upload.txt");'), 'Immutable file was not prepared');
    await input('#message', 'Synthetic attachment caption');
    await script('document.querySelectorAll(".chat-button")[1].click();');
    await until(() => script('return document.querySelectorAll(".upload-chip").length === 0;'), 'Other chat inherited an attachment draft');
    await script('document.querySelectorAll(".chat-button")[0].click();');
    await until(() => script('return document.querySelector(".upload-chip")?.textContent.includes("synthetic-upload.txt") && document.querySelector("#message")?.value === "Synthetic attachment caption";'), 'File/caption draft was lost');
    await recoverDemo();
    assert.equal(await script('return document.querySelector(".upload-chip")?.textContent.includes("synthetic-upload.txt");'), true, 'Reconnect lost an immutable attachment capability');
    await writeFile(original, 'Changed after selection');
    await script('document.querySelector(".composer").requestSubmit();');
    await until(() => script('return document.querySelectorAll(".upload-chip").length === 0 && [...document.querySelectorAll(".message")].some(n=>n.textContent.includes("Synthetic attachment caption") && n.textContent.includes("synthetic-upload.txt"));'), 'Attachment send failed');
    await script('[...document.querySelectorAll(".message")].find(n=>n.textContent.includes("Synthetic attachment caption")).querySelector(".message-actions button").click();');
    const saved = resolve(output, 'sent-attachment.txt'); await nativePicker('Сохранить вложение', [saved], true);
    await until(async () => (await readFile(saved, 'utf8')) === contents, 'Sent file did not retain its immutable bytes');
    const photoPath = resolve(output, 'synthetic-photo.png');
    await writeFile(photoPath, await readFile(new URL('../data/demo-sticker.png', import.meta.url)));
    await click('.attach-menu summary'); await script('document.querySelectorAll(".attach-menu button")[1].click();');
    await nativePicker('Выберите фотографии', [photoPath]);
    await until(() => script('return document.querySelector(".upload-chip")?.textContent.includes("synthetic-photo.png");'), 'Photo was not prepared');
    await script('document.querySelector(".composer").requestSubmit();');
    await until(() => script('return [...document.querySelectorAll(".message")].some(n=>n.textContent.includes("synthetic-photo.png") && n.textContent.includes("Открыть фото"));'), 'Photo-only send failed');
    await script('[...document.querySelectorAll(".message")].find(n=>n.textContent.includes("synthetic-photo.png")).querySelector(".message-actions button").click();');
    await until(() => script('const img=document.querySelector(".photo-modal img"); return img?.complete && img.naturalWidth>0;'), 'Sent photo preview failed');
    await click('.photo-modal .close-photo');
    const album = resolve(output, 'album'); await mkdir(album);
    const files = [resolve(album, 'synthetic-a.txt'), resolve(album, 'synthetic-b.txt')];
    await Promise.all(files.map((path, index) => writeFile(path, `Synthetic album item ${index}`)));
    await click('.attach-menu summary'); await script('document.querySelector(".attach-menu button").click();');
    await nativePicker('Выберите файлы', files);
    await until(() => script('return document.querySelectorAll(".upload-chip").length === 2;'), 'Album selection did not prepare two files');
    await script('document.querySelectorAll(".upload-chip button")[1].click();');
    assert.equal(await script('return document.querySelector(".upload-name").textContent.includes("synthetic-b.txt");'), true, 'Album reorder failed');
    await command('POST', `/session/${session}/window/rect`, { width: 390, height: 760 });
    await until(() => script('return window.innerWidth < 680;'), 'Attachment draft did not resize');
    assert.equal(await script('return document.documentElement.scrollWidth > window.innerWidth;'), false, 'Attachment draft overflows a narrow window');
    await screenshot('tauri-attachment-draft.png');
    await command('POST', `/session/${session}/window/rect`, { width: 1120, height: 780 });
    await input('#message', 'Synthetic album caption'); await script('document.querySelector(".composer").requestSubmit();');
    await until(() => script('return document.querySelectorAll(".upload-chip").length === 0 && document.body.innerText.includes("synthetic-a.txt") && document.body.innerText.includes("synthetic-b.txt");'), 'Album did not send both files');
    await screenshot('tauri-uploads.png');
  }
  // The forum root lists topics; General is explicit and never shares a composer/history.
  await script('[...document.querySelectorAll(".chat-button")].find(n=>n.textContent.includes("Демофорум")).click();');
  await until(() => script('return !!document.querySelector(".topic-button[data-topic=\\"100\\"]") && !document.querySelector("#message");'), 'Forum root did not show its topic list');
  await screenshot('tauri-forum-topics.png');
  await script('document.querySelector(".topic-button").focus();'); await keys('\uE015');
  assert.equal(await script('return document.activeElement.dataset.topic;'), '100', 'Arrow navigation did not select the next topic');
  await keys('\uE007');
  await until(() => script('return document.querySelector(".conversation-header h2")?.textContent === "Инфраструктура" && !!document.querySelector(".message") && !document.querySelector(".progress-line");'), 'Topic history did not render');
  assert.equal(await script('return document.body.innerText.includes("Макеты · запись") || document.body.innerText.includes("Общий разговор форума");'), false, 'Topic history includes another topic');
  await input('#message', 'Synthetic infrastructure draft');
  await click('.topic-back'); await until(() => script('return !!document.querySelector(".topic-button[data-topic=\\"200\\"]");'), 'Topic Back did not open topic list');
  await click('.topic-button[data-topic="200"]');
  await until(() => script('return document.querySelector(".conversation-header h2")?.textContent === "Обсуждение макетов" && document.querySelector("#message")?.value === "" && !document.querySelector(".progress-line");'), 'Another topic inherited the draft');
  await input('#message', 'Synthetic topic message'); await script('document.querySelector(".composer").requestSubmit();');
  await until(() => script('return document.querySelector("#message")?.value === "" && document.body.innerText.includes("Synthetic topic message");'), 'Topic send failed');
  await script('const row=[...document.querySelectorAll(".message")].find(n=>n.textContent.includes("Synthetic topic message")); row.querySelector("summary").focus();'); await settledHistory();
  await script('const row=[...document.querySelectorAll(".message")].find(n=>n.textContent.includes("Synthetic topic message")); row.querySelector("summary").click(); [...row.querySelectorAll(".message-menu button")].find(n=>n.textContent.includes("Переслать")).click();');
  await until(() => script('return !!document.querySelector("#forward-destination");'), 'Topic forward dialog did not open');
  await script('const select=document.querySelector("#forward-destination"); select.value="14"; select.dispatchEvent(new Event("change",{bubbles:true}));');
  await until(() => script('return !!document.querySelector("#forward-topic option[value=\\"1\\"]") && !document.querySelector("#forward-topic").disabled;'), 'Forward topic chooser did not load');
  await script('const select=document.querySelector("#forward-topic"); select.value="1"; select.dispatchEvent(new Event("change",{bubbles:true}));');
  await script('document.querySelector(".forward-modal form").requestSubmit();');
  await until(() => script('return !document.querySelector(".forward-modal");'), 'Forward to General failed');
  await keys('\uE00C'); await until(() => script('return !!document.querySelector(".topic-button[data-topic=\\"1\\"]");'), 'Escape did not return to topic list');
  await click('.topic-button[data-topic="1"]');
  await until(() => script('return document.querySelector(".conversation-header h2")?.textContent === "Общая" && document.body.innerText.includes("Synthetic topic message") && !document.querySelector(".progress-line");'), 'General did not receive the forwarded message');
  assert.equal(await script('return document.body.innerText.includes("Инфраструктура · запись") || document.body.innerText.includes("Макеты · запись");'), false, 'General mixed topic histories');
  await screenshot('tauri-forum-general.png');
  await click('.topic-back'); await until(() => script('return !!document.querySelector(".topic-button[data-topic=\\"300\\"]");'), 'Forum topics disappeared');
  await click('.topic-button[data-topic="300"]');
  await until(() => script('return document.querySelector("#message")?.disabled && document.querySelector(".conversation-header").textContent.includes("Тема закрыта");'), 'Closed topic allowed composing');
  await click('.topic-back'); await until(() => script('return !!document.querySelector(".topic-button[data-topic=\\"100\\"]");'), 'Forum Back failed');
  await click('.topic-button[data-topic="100"]');
  await until(() => script('return document.querySelector("#message")?.value === "Synthetic infrastructure draft";'), 'Original topic draft was lost');
  await command('POST', `/session/${session}/window/rect`, { width: 390, height: 760 });
  await until(() => script('return window.innerWidth < 680;'), 'Topic narrow window did not resize');
  assert.equal(await script('return document.documentElement.scrollWidth > window.innerWidth;'), false, 'Topic layout overflows a narrow window');
  await screenshot('tauri-forum-narrow.png');
  await click('.topic-back'); await until(() => script('return !!document.querySelector(".topic-list");'), 'Narrow Back did not show topics');
  // Exercise the real permission-driven editor, including confirmed topic deletion.
  const topicSettings = (id) => script('document.querySelector(arguments[0]).closest(".topic-row").querySelector(".topic-settings").click();', [`.topic-button[data-topic="${id}"]`]);
  const topicAction = (label) => script('[...document.querySelectorAll(".topic-management button")].find(n=>n.textContent===arguments[0]).click();', [label]);
  await click('.new-topic'); await until(() => script('return !!document.querySelector("#topic-name");'), 'Create-topic dialog did not open');
  await input('#topic-name', 'Synthetic managed topic'); await script('document.querySelector(".topic-editor form").requestSubmit();');
  await until(() => script('return !document.querySelector(".topic-editor") && document.body.innerText.includes("Synthetic managed topic");'), 'Topic creation failed');
  const managedId = await script('return [...document.querySelectorAll(".topic-button")].find(n=>n.textContent.includes("Synthetic managed topic")).dataset.topic;');
  await topicSettings(managedId); await input('#topic-name', 'Synthetic renamed topic'); await script('document.querySelector(".topic-editor form").requestSubmit();');
  await until(() => script('return !document.querySelector(".topic-editor") && document.body.innerText.includes("Synthetic renamed topic");'), 'Topic rename failed');
  await click(`.topic-button[data-topic="${managedId}"]`); await until(() => script('return !!document.querySelector("#message") && !document.querySelector(".progress-line");'), 'Created topic did not open');
  await input('#message', 'Synthetic managed topic message'); await script('document.querySelector(".composer").requestSubmit();');
  await until(() => script('return document.querySelector("#message").value==="" && document.body.innerText.includes("Synthetic managed topic message");'), 'Created topic did not accept a message');
  await click('button[aria-label="Управлять темой"]'); await topicAction('Закрепить тему'); await until(() => script('return !document.querySelector(".topic-editor");'), 'Topic pin failed');
  await click('button[aria-label="Управлять темой"]'); await topicAction('Закрыть тему'); await until(() => script('return !document.querySelector(".topic-editor") && document.querySelector("#message").disabled;'), 'Closing the current topic did not disable sending');
  await click('button[aria-label="Управлять темой"]'); await screenshot('tauri-topic-editor-narrow.png'); await topicAction('Открыть тему'); await until(() => script('return !document.querySelector(".topic-editor") && !document.querySelector("#message").disabled;'), 'Reopening the current topic failed');
  await click('button[aria-label="Управлять темой"]'); await topicAction('Удалить тему…');
  assert.equal(await script('return document.querySelector("#topic-editor-title").textContent;'), 'Удалить тему?', 'Topic deletion skipped confirmation');
  await screenshot('tauri-topic-delete.png'); await click('.topic-editor .danger');
  await until(() => script('return !document.querySelector(".topic-editor") && !!document.querySelector(".topic-list");'), 'Confirmed topic deletion did not return to topic list');
  assert.equal(await script('return !!document.querySelector(arguments[0]);', [`.topic-button[data-topic="${managedId}"]`]), false, 'Deleted topic remained in its list');
  await topicSettings(1); await topicAction('Скрыть общую тему'); await until(() => script('return !document.querySelector(".topic-editor") && document.querySelector(arguments[0]).textContent.includes("Скрыта");', ['.topic-button[data-topic="1"]']), 'General hide failed');
  await topicSettings(1); await topicAction('Показать общую тему'); await until(() => script('return !document.querySelector(".topic-editor") && !document.querySelector(arguments[0]).textContent.includes("Скрыта");', ['.topic-button[data-topic="1"]']), 'General show failed');
  await topicSettings(1); await topicAction('Открыть тему'); await until(() => script('return !document.querySelector(".topic-editor") && !document.querySelector(arguments[0]).textContent.includes("Закрыта");', ['.topic-button[data-topic="1"]']), 'General reopen failed');
  await click('.back-button');
  await click('.chat-button'); await until(() => script('return !!document.querySelector("#message") && !document.querySelector(".progress-line");'), 'Ordinary chat did not reopen');
  await command('POST', `/session/${session}/window/rect`, { width: 390, height: 760 });
  await until(() => script('return window.innerWidth < 680;'), 'Narrow window did not resize');
  assert.equal(await script('return document.documentElement.scrollWidth > window.innerWidth;'), false, 'Narrow layout overflows horizontally');
  await screenshot('tauri-narrow.png');
  await click('.back-button');
  assert.equal(await script('return getComputedStyle(document.querySelector(".sidebar")).display !== "none";'), true);
  await script('const select=document.querySelector("select[aria-label=Аккаунт]");select.value="demo-work";select.dispatchEvent(new Event("change",{bubbles:true}));');
  await until(() => script('return document.querySelector("select").value === "demo-work" && document.querySelectorAll(".chat-button").length>0 && !document.querySelector(".progress-line");'), 'Second account did not connect');
  await click('.chat-button');
  await until(() => script('return document.querySelector("#message")?.value === "";'), 'Other account inherited a draft');
  assert(!(await text()).includes('Synthetic Tauri smoke message'), 'Other account inherited sent messages');
  // Terminal authorization expiry is distinct from transport recovery: clear
  // the previous realm and require explicit fictional credentials at each step.
  await script('window.__expiryDone=false;window.__TAURI_INTERNALS__.invoke("execute",{request:{kind:"demo_expire",account:"demo-work"},connection:null}).then(()=>window.__expiryDone=true);');
  await until(() => script('return window.__expiryDone && !!document.querySelector("#login-value") && !document.querySelector(".progress-line");'), 'Expired authorization did not show an explicit login');
  assert.equal(await script('const input=document.querySelector("#login-value");const r=input.getBoundingClientRect();return input.value==="" && r.width>0 && r.left>=0 && r.right<=innerWidth && document.documentElement.scrollWidth<=innerWidth;'), true, 'Narrow login is hidden, filled or overflows');
  await screenshot('tauri-login-narrow.png');
  await click('.auth-back');
  assert.equal(await script('return getComputedStyle(document.querySelector(".sidebar")).display!=="none";'), true, 'Cannot return from login to accounts');
  await click('.resume-login');
  for (const [label, value] of [['Номер телефона', '+00000000000'], ['Код входа', '00000'], ['Облачный пароль', 'synthetic-password']]) {
    await until(() => script('return document.querySelector("label[for=login-value]")?.textContent===arguments[0] && !document.querySelector(".progress-line");', [label]), `Missing explicit demo step: ${label}`);
    assert.equal(await script('return document.querySelector("#login-value").value;'), '', 'A credential was reused automatically');
    await input('#login-value', value); await script('document.querySelector(".login-form").requestSubmit();');
  }
  await until(() => script('return !document.querySelector("#login-value") && document.querySelector(".sidebar-footer").textContent.includes("Подключено") && document.querySelectorAll(".chat-button").length>0;'), 'Explicit demo login did not restore chats');
  // QR uses a non-Telegram fictional payload and explicit synthetic scan.
  await script('window.__qrExpired=false;window.__TAURI_INTERNALS__.invoke("execute",{request:{kind:"demo_expire",account:"demo-work"},connection:null}).then(()=>window.__qrExpired=true);');
  await until(() => script('return window.__qrExpired && !!document.querySelector(".qr-start") && !document.querySelector(".progress-line");'), 'QR demo did not reach the phone step');
  await click('.qr-start');
  await until(() => script('return !!document.querySelector("svg.login-qr path")?.getAttribute("d");'), 'QR modules were not rendered');
  assert.equal(await script('return document.querySelector("svg.login-qr").getBoundingClientRect().width>0 && document.documentElement.scrollWidth<=innerWidth && !document.querySelector("#login-value");'), true, 'QR image or narrow layout failed');
  await screenshot('tauri-qr-narrow.png');
  await click('.qr-cancel'); await until(() => script('return !!document.querySelector("#login-value") && !!document.querySelector(".qr-start");'), 'QR cancellation did not return to phone');
  await click('.qr-start'); await until(() => script('return !!document.querySelector("svg.login-qr path");'), 'Second QR attempt did not render');
  await script('document.querySelector(".welcome button.primary").click();');
  await until(() => script('return document.querySelector("label[for=login-value]")?.textContent==="Облачный пароль";'), 'QR scan did not transition to 2FA');
  assert.equal(await script('return document.querySelector("#login-value").value;'), '', 'QR reused a login credential');
  await input('#login-value', 'synthetic-qr-password'); await script('document.querySelector(".login-form").requestSubmit();');
  await until(() => script('return !document.querySelector("#login-value") && document.querySelector(".sidebar-footer").textContent.includes("Подключено") && document.querySelectorAll(".chat-button").length>0;'), 'QR password confirmation did not restore chats');
  // A large unread window must keep its gap until the user pages or explicitly jumps.
  await script('window.__unreadReady=false;window.__TAURI_INTERNALS__.invoke("execute",{request:{kind:"demo_unread",account:"demo-work"},connection:document.querySelector(".sidebar-footer").dataset.connection}).then(()=>window.__unreadReady=true);');
  await until(() => script('return window.__unreadReady;'), 'Unread fixture did not initialize');
  await script('const select=document.querySelector("select[aria-label=Аккаунт]");select.dispatchEvent(new Event("change",{bubbles:true}));');
  await until(() => script('return document.querySelector(".chat-button .unread")?.textContent === "230";'), 'Unread fixture counts did not load');
  await command('POST', `/session/${session}/window/rect`, { width: 1120, height: 780 });
  await command('POST', `/session/${session}/window`, { handle: await command('GET', `/session/${session}/window`) });
  await click('.chat-button');
  await script('document.querySelector(".history")?.focus();');
  await until(() => script('return document.hasFocus();'), 'Unread conversation did not receive native foreground focus');
  await until(() => script('return !!document.querySelector(".unread-boundary") && !!document.querySelector(".history-newer");'), 'Unread window did not anchor before a newer-history gap');
  await until(() => script('return Number(document.querySelector(".chat-button.selected .unread")?.textContent)<230;'), 'Visible foreground messages were not acknowledged');
  const beforeBackground = await script('return Number(document.querySelector(".chat-button.selected .unread")?.textContent);');
  assert(beforeBackground>0, 'Opening the unread window acknowledged the whole chat');
  const focus = spawn('python3', [new URL('./test-focus-probe.py', import.meta.url).pathname], { env: { ...process.env, GDK_BACKEND: process.env.WAYLAND_DISPLAY ? 'wayland' : 'x11' }, stdio: ['pipe', 'ignore', 'ignore'] });
  focus.stdin.on('error', ()=>{});
  try {
    await until(() => script('return !document.hasFocus();'), 'Synthetic focus window did not take native focus');
    await script('const history=document.querySelector(".history");history.scrollTop=history.scrollHeight;');
    await new Promise((yes) => setTimeout(yes, 450));
    assert.equal(await script('return Number(document.querySelector(".chat-button.selected .unread")?.textContent);'), beforeBackground, 'An unfocused conversation acknowledged a newly visible row');
    focus.stdin.end('close\n');
    await until(() => focus.exitCode !== null || focus.signalCode !== null, 'Synthetic focus probe did not close');
    if (process.env.GDK_BACKEND === 'x11') {
      const found = spawnSync('xdotool', ['search', '--onlyvisible', '--name', '^tgrust Preview$'], { encoding: 'utf8' }); assert.equal(found.status, 0, found.stderr);
      const focused = spawnSync('xdotool', ['windowfocus', '--sync', found.stdout.trim().split('\n')[0]], { encoding: 'utf8' }); assert.equal(focused.status, 0, focused.stderr);
    }
    await until(() => script('return document.hasFocus();'), 'Conversation did not regain native focus');
    await until(() => script('return Number(document.querySelector(".chat-button.selected .unread")?.textContent)<arguments[0];', [beforeBackground]), 'Regaining focus did not acknowledge the visible range');
  } finally { focus.kill('SIGTERM'); }
  await screenshot('tauri-unread-window.png');
  await command('POST', `/session/${session}/window/rect`, { width: 390, height: 760 });
  await until(() => script('return window.innerWidth < 680;'), 'Unread window did not resize');
  assert.equal(await script('return document.documentElement.scrollWidth > window.innerWidth;'), false, 'Unread controls overflow a narrow window');
  await screenshot('tauri-unread-narrow.png');
  await script('document.querySelector(".history-newer button").click();');
  // Model arrival precedes bounded anchor restoration; let it settle before scripted scrolling.
  await until(() => script('return Number(document.querySelector(".history").dataset.historyThrough)>60 && document.querySelector(".history").dataset.positioning==="false" && !document.querySelector(".history-newer button").disabled;'), 'Forward history page did not append to the loaded range');
  await script('const history=document.querySelector(".history");history.scrollTop+=history.clientHeight*2;');
  await until(() => script('return [...document.querySelectorAll(".message")].some(n=>Number(n.dataset.messageId)>60);'), 'Appended history could not be reached by scrolling');
  assert.equal(await script('return document.body.innerText.includes("Synthetic unread message 240");'), false, 'Forward paging skipped to the latest message');
  await click('.conversation-header .chat-read-menu summary'); await script('[...document.querySelectorAll(".conversation-header .chat-read-menu button")].find(n=>n.textContent==="Отметить непрочитанным").click();');
  await until(() => script('return document.querySelector(".chat-button.selected .unread")?.getAttribute("aria-label")?.includes("Отмечено непрочитанным");'), 'Manual unread marker was not acknowledged');
  await new Promise((yes) => setTimeout(yes, 350));
  await click('.conversation-header .chat-read-menu summary'); await script('[...document.querySelectorAll(".conversation-header .chat-read-menu button")].find(n=>n.textContent==="Прочитать весь чат…").click();');
  await until(() => script('return !!document.querySelector("#read-all-title");'), 'Read-all skipped its confirmation');
  await command('POST', `/session/${session}/window/rect`, { width: 340, height: 760 });
  await until(() => script('return window.innerWidth <= 340;'), 'Read-all confirmation did not reach the minimum width');
  assert.equal(await script('return document.documentElement.scrollWidth > window.innerWidth || [...document.querySelectorAll("dialog button")].some(n=>n.getBoundingClientRect().right>innerWidth);'), false, 'Read-all actions overflow the minimum window width');
  await screenshot('tauri-read-all-confirmation.png');
  await script('document.querySelector("dialog .primary").click();');
  await until(() => script('return !document.querySelector("#read-all-title") && !document.querySelector(".chat-button.selected .unread");'), 'Confirmed read-all failed');
  await script('document.querySelectorAll(".history-newer button")[1].click();');
  await until(() => script('return document.body.innerText.includes("Synthetic unread message 240") && !document.querySelector(".history-newer");'), 'Explicit jump to latest failed');
  await script('window.__mediaReady=false;window.__TAURI_INTERNALS__.invoke("execute",{request:{kind:"demo_media",account:"demo-work"},connection:document.querySelector(".sidebar-footer").dataset.connection}).then(()=>window.__mediaReady=true);');
  await until(()=>script('return window.__mediaReady;'),'Codec fixtures were not seeded');
  await script('const select=document.querySelector(".account-bar select");select.dispatchEvent(new Event("change",{bubbles:true}));');
  await until(()=>script('const item=[...document.querySelectorAll(".chat-button")].find(n=>n.querySelector("strong")?.textContent==="Демомедиа");return !!item?.querySelector(".chat-thumbnail");'),'Chat preview thumbnail was not projected');
  // Account refresh above returns to the list. Decode its last-message miniature.
  // Real demux/decoding/seek through the native loopback binary transport.
  await until(()=>script('const item=[...document.querySelectorAll(".chat-button")].find(n=>n.querySelector("strong")?.textContent==="Демомедиа");const image=item?.querySelector(".chat-thumbnail img");return image?.complete && image.naturalWidth>0;'),'Chat preview thumbnail was not decoded');
  await screenshot('tauri-chat-thumbnails.png');
  await script('[...document.querySelectorAll(".chat-button")].find(n=>n.querySelector("strong")?.textContent==="Демомедиа").click();');
  await until(() => script('return document.querySelectorAll(".open-playback").length===6 && !document.querySelector(".progress-line");'), 'Playback demo messages unavailable');

  for (const [id, kind] of [[1, 'audio'], [2, 'video'], [3, 'audio'], [4, 'video'], [5, 'audio'], [6, 'video']]) {
    await script('document.querySelector(arguments[0]).focus();', [`.message[data-message-id="${id}"] .open-playback`]);
    await click(`.message[data-message-id="${id}"] .open-playback`);
    await until(() => script('const m=document.querySelector(".media-modal audio, .media-modal video");return m && m.duration>1 && !document.querySelector(".playback-toggle").disabled;'), `Media metadata did not load for ${id}`);
    assert.equal(await script('return document.querySelector(".media-modal audio, .media-modal video").tagName.toLowerCase();'), kind);
    if (id === 1) assert.equal(await script('return document.querySelector("#media-title").textContent === "Пробный тон" && document.querySelector(".media-modal .audio-performer").textContent === "Демозапись";'), true, 'Audio metadata was lost');
    if (id === 5) assert.equal(await script('return document.querySelector("#media-title").textContent === "<b>Синтетический тон</b>" && !document.querySelector("#media-title b, .audio-performer script");'), true, 'Untrusted audio metadata was interpreted as markup');
    if (id === 3) assert.equal(await script('return document.querySelectorAll(".media-modal .voice-waveform rect").length === 48 && document.querySelector("#media-title").textContent === "Голосовое сообщение";'), true, 'Voice waveform was lost');
    let uri = await script('return document.querySelector(".media-modal audio, .media-modal video").src;');
    const range = await fetch(uri, { headers: { Range: 'bytes=8-23' }, signal: AbortSignal.timeout(5000) });
    assert.equal(range.status, 206); assert.equal((await range.arrayBuffer()).byteLength, 16); assert(range.headers.get('content-range')?.startsWith('bytes 8-23/'));
    assert.equal((await fetch(uri, { method: 'HEAD' })).status, 200);
    assert.equal((await fetch(uri, { headers: { Range: 'bytes=0-1,3-4' } })).status, 416);
    await click('.playback-mute'); await click('.playback-toggle');
    await until(() => script('const m=document.querySelector(".media-modal audio, .media-modal video");return !m.paused && m.currentTime>0.15;'), `Playback clock did not advance for ${id}`);
    await click('.playback-toggle');
    const initialFrame = kind === 'video' ? await frame() : null;
    await script('const slider=document.querySelector(".playback-seek");slider.value="1.5";slider.dispatchEvent(new Event("input",{bubbles:true}));');
    await until(() => script('const m=document.querySelector(".media-modal audio, .media-modal video");return !m.seeking && m.currentTime>=1.4;'), `Forward seek failed for ${id}`);
    if (kind === 'video') await until(async () => { const pixels = await frame(); return pixels !== null && pixels !== initialFrame; }, 'Video pixels did not change after a forward seek');
    await script('const slider=document.querySelector(".playback-seek");slider.value="0.5";slider.dispatchEvent(new Event("input",{bubbles:true}));');
    await until(() => script('const m=document.querySelector(".media-modal audio, .media-modal video");return !m.seeking && m.currentTime<0.7;'), `Backward seek failed for ${id}`);
    if (id === 3) {
      await script('document.querySelector(".playback-seek").focus();');
      await keys('\uE014');
      await until(()=>script('return !document.querySelector("audio").seeking && document.querySelector("audio").currentTime > .55 && document.querySelector(".wave-seek").matches(":focus-within") && document.querySelectorAll(".media-modal .voice-waveform .played").length > 0;'), 'Voice waveform keyboard seek/progress failed');
      await keys('\uE011');
      await until(()=>script('return !document.querySelector("audio").seeking && document.querySelector("audio").currentTime < .15;'), 'Voice Home seek failed');
      const slider = await command('POST', `/session/${session}/element`, {using:'css selector',value:'.playback-seek'});
      await command('POST', `/session/${session}/element/${slider['element-6066-11e4-a52e-4f735466cecf']}/click`, {});
      await until(()=>script('const a=document.querySelector("audio");return !a.seeking && a.paused && a.currentTime > a.duration*.35 && a.currentTime < a.duration*.65 && document.querySelectorAll(".media-modal .voice-waveform .played").length > 16;'), 'Voice waveform pointer seek failed');
    }
    if (id === 4) await script('const c=document.createElement("canvas"); c.width=18;c.height=32; const x=c.getContext("2d");x.translate(0,32);x.rotate(-Math.PI/2);x.drawImage(document.querySelector("video"),0,0,32,18); window.__rotatedReference=Array.from(x.getImageData(0,0,18,32).data);');
    if (id === 6) {
      await until(()=>script('const v=document.querySelector("video");const c=document.createElement("canvas");c.width=18;c.height=32;const x=c.getContext("2d");x.drawImage(v,0,0,18,32);const p=x.getImageData(0,0,18,32).data;let error=0;for(let i=0;i<p.length;i++) error+=Math.abs(p[i]-window.__rotatedReference[i]);window.__rotationError=error/p.length;return v.videoWidth===180 && v.videoHeight===320 && window.__rotationError<12;'), 'Display matrix did not rotate the decoded pixels');
      assert.equal(await script('const v=document.querySelector("video"),r=v.getBoundingClientRect();return Math.abs(r.width/r.height-180/320)<.01 && r.right<=innerWidth && r.height<=innerHeight*.61;'), true, 'Portrait video was distorted or clipped');
    }
    assert.equal(await script('return document.documentElement.scrollWidth > innerWidth;'), false, 'Media controls overflow the narrow window');
    await script('window.__mediaPainted=false;requestAnimationFrame(()=>requestAnimationFrame(()=>window.__mediaPainted=true));');
    await until(()=>script('return window.__mediaPainted;'), 'Media controls were not painted');
    await screenshot(`tauri-playback-${id}.png`);
    if (kind === 'video') assert.notEqual(await frame(), null, 'Video did not provide decoded pixels');
    if (id === 2) {
      assert.notEqual(await frame(), null, 'Video did not provide decoded pixels');
      await click('.whole-playback');
      await until(() => script('const v=document.querySelector("video");return v?.duration>1 && !document.querySelector(".whole-playback");'), 'Whole-file fallback did not load');
      await until(async () => (await fetch(uri)).status === 410, 'Replaced stream capability remained readable');
      uri = await script('return document.querySelector("video").src;');
      assert.equal(await script('return document.querySelector(".media-modal").dataset.sourceMode;'), 'file');
      await click('.playback-mute'); await click('.playback-toggle');
      await until(()=>script('return document.querySelector("video").currentTime>0.15;'),'Whole-file clock did not advance');
      await click('.playback-toggle'); const beforeFileSeek=await frame();
      await script('document.querySelector("video").currentTime=2;');
      await until(async()=>{const pixels=await frame();return pixels!==null && pixels!==beforeFileSeek && await script('const v=document.querySelector("video");return !v.seeking && v.currentTime>1.9;');},'Whole-file seek did not decode the target frame');

    }
    if (id === 1) await keys('\uE00C'); else await click('.close-playback'); await until(() => script('return !document.querySelector(".media-modal");'), 'Player did not close');
    if (id === 1) assert.equal(await script('return document.activeElement?.matches(".open-playback") && document.activeElement.closest(".message")?.dataset.messageId==="1" && document.querySelector(".conversation-header h2").textContent==="Демомедиа";'), true, 'Escape lost the playback opener or chat');
    await until(async () => (await fetch(uri)).status === 410, 'Closed playback capability remained readable');
  }
  await checkAlbums({script,click,until,screenshot,keys,command,session,frame,nativePicker,output,settledHistory});
  await checkSpoilers({script,click,until,keys,screenshot,command,session,frame,nativePicker,output,settledHistory});
  await checkReplies({script,click,until,keys,screenshot,command,session,settledHistory});
  await checkFolders({script,click,until,keys,chord,screenshot,command,session});
  await checkSearch({script,click,until,keys,chord,screenshot,command,session,settledHistory});
  await checkContacts({script,click,until,keys,screenshot,command,session,settledHistory});
  await checkProfiles({script,click,until,keys,screenshot,command,session,settledHistory});
  await checkOwnProfile({script,click,input,until,keys,screenshot,command,session,nativePicker,output,settledHistory});
  await checkPrivacy({script,click,input,until,keys,screenshot,command,session,settledHistory});
  await checkDevices({script,click,input,until,keys,screenshot,command,session,settledHistory});
  await writeFile(resolve(output, 'result.json'), JSON.stringify({ passed: true, renderedRows: rendered, scenarios: ['device metadata/flags, confirmed individual/all-other resets, fresh targets, TTL and failed-refresh retention, keyboard, account/draft isolation and retained renderer reload', 'independent privacy rules, native conflict/exception feedback, failed-refresh retention, read-only rules, keyboard and account/draft isolation', 'own-profile section drafts/conflicts/confirmation, native JPEG preview/upload, photo identity races and account isolation', 'literal source-owned profiles, native text clipboard, confirmed block/unblock, raw-offset lists, live block events and account isolation', 'contacts filtering/refresh, external chat drafts, keyboard/virtualization, unavailable rows, avatar decoding and retained-connection renderer reload', 'paged global/in-chat search, external peers, forum/timed locations, literal excerpts, keyboard focus and live-connection renderer reload', 'server folder rules, independent pins, mute/archive/read membership, account isolation and keyboard context menu', 'reply quotes, virtualized original/album navigation, missing/timed targets and cross-topic/General routing', 'startup IPC', 'automatic transport recovery', 'explicit expired-session login', 'fictional QR display/cancel/2FA', 'audio/video/voice decode and seek', 'literal audio metadata and voice waveform keyboard/pointer seek', 'rotated MP4 decoded pixels and portrait geometry', 'binary HTTP ranges and capability revocation', 'whole-file playback fallback', '2–10 item photo/video collages, keyboard, spoiler and item save', 'partial album read boundary and append/prepend anchors', 'in-place concealed photo/video/music/voice, source replacement and chat-scope races', 'narrow login/account navigation', 'account switch', 'history virtualization', 'text send', 'message menu keyboard', 'pin/unpin IPC', 'emoji reaction add/remove', 'reply draft/send', 'cancel/confirm deletion', 'Unicode formatting', 'concealed spoiler DOM', 'safe demo link IPC', 'formatted edit/cancel', 'forward/cancel IPC', 'forwarded formatting and concealed spoilers', 'forward draft isolation at 390px', 'draft isolation', 'literal untrusted text', 'binary photo protocol', 'native clipboard photo pixels', 'scoped avatars and inline/chat thumbnails', 'image revocation on reconnect', ...(process.env.GDK_BACKEND === 'x11' ? ['timed concealed attachment native save', 'photo viewer native save picker', 'native save picker', 'immutable file upload/save after reconnect', 'attachment drafts', 'photo-only upload/preview', 'two-file album', 'album reorder', 'narrow attachment draft'] : []), 'narrow layout', 'forum topic navigation and management', 'unread boundary and forward paging', 'native focus loss/restoration', 'manual unread marker', 'confirmed read all', 'explicit latest jump'] }, null, 2));
  console.log(`Tauri demo smoke passed; artifacts: ${output}`);
  }
} catch (error) {
  if (session) {
    spawnSync('import', ['-window', 'root', resolve(output, 'native-windows.png')]);
    await screenshot('failure.png').catch(() => {});
    await writeFile(resolve(output, 'failure.json'), JSON.stringify({ text: await text().catch(String), page: await script('return {url:location.href, ready:document.readyState, focus:document.hasFocus(), visibility:document.visibilityState, active:document.activeElement?.outerHTML, html:document.documentElement.outerHTML, ipc:typeof window.__TAURI_INTERNALS__};').catch(String) }, null, 2)).catch(() => {});
  }
  throw error;
} finally {
  if (session) await command('DELETE', `/session/${session}`).catch(() => {});
  driver.kill('SIGTERM'); await log.close();
}
