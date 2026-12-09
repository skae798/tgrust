import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {resolve} from 'node:path';

/** Actual embedded IPC; every source and saved byte belongs to --demo. */
export async function checkSpoilers({script,click,until,keys,screenshot,command,session,frame,nativePicker,output,settledHistory}) {
  await script('const s=document.querySelector(".account-bar select");if(s.value!=="demo"){s.value="demo";s.dispatchEvent(new Event("change",{bubbles:true}));}');
  await until(()=>script('return document.querySelector(".account-bar select").value==="demo" && !document.querySelector(".account-bar select").disabled && document.querySelector(".sidebar-footer").textContent.includes("Подключено");'),'Spoiler account did not connect');
  async function seed(replaced) {
    await script('window.__spoilersReady=false;window.__TAURI_INTERNALS__.invoke("execute",{request:{kind:"demo_spoilers",account:"demo",replaced:arguments[0]},connection:document.querySelector(".sidebar-footer").dataset.connection}).then(()=>window.__spoilersReady=true);',[replaced]);
    await until(()=>script('return window.__spoilersReady;'),'Spoiler fixture unavailable');
  }
  async function openMediaChat() {
    await script('[...document.querySelectorAll(".chat-button")].find(n=>n.querySelector("strong")?.textContent==="Демомедиа").click();');
    await until(()=>script('const v=document.querySelector(".history");return v?.dataset.loadedCount==="6" && v.dataset.historyThrough==="6" && v.dataset.positioning==="false" && !document.querySelector(".progress-line");'),'Concealed fixture did not open');
    await settledHistory();
  }
  await seed(false);await click('.back-button');await openMediaChat();
  await command('POST',`/session/${session}/window/rect`,{width:390,height:760});await settledHistory();
  for(const id of [1,2,3,4,6])assert(await script('const n=document.querySelector(`.message[data-message-id="${arguments[0]}"] .message-media`);return n?.dataset.concealed==="true" && !n.querySelector("img,audio,video,.audio-details,.voice-waveform,.attachment");',[id]),'Concealed content reached the DOM before a gesture');
  assert(await script('const n=document.querySelector(`.message[data-message-id="5"] .message-media`);return n && !n.querySelector("img,.reveal-media,.open-photo,.open-playback") && n.querySelectorAll(".message-actions button").length===1;'),'Timed media gained a reveal or viewer action');
  await script('window.__spoilerSnapshot=false;window.__TAURI_INTERNALS__.invoke("execute",{request:{kind:"history_window",account:"demo",chat:{chat:"5",topic:null},query:{kind:"latest"}},connection:document.querySelector(".sidebar-footer").dataset.connection}).then(r=>{window.__oldSpoilerToken=r.messages.find(m=>m.id===1).spoiler_token;window.__spoilerSnapshot=true;});');
  await until(()=>script('return window.__spoilerSnapshot;'),'Spoiler reference snapshot unavailable');
  await screenshot('tauri-spoilers-concealed.png');

  // Both actions run in one JS turn, so the native reply arrives after leaving.
  await script('const b=document.querySelector(`.message[data-message-id="1"] .reveal-media`);b.scrollIntoView({block:"center"});b.click();document.querySelector(".back-button").click();');
  await until(()=>script('return !document.querySelector(".history");'),'Leaving a pending reveal did not change the conversation');
  await openMediaChat();await new Promise(yes=>setTimeout(yes,250));
  assert(await script('const n=document.querySelector(`.message[data-message-id="1"] .message-media`);return n.dataset.concealed==="true" && !n.querySelector("img") && !document.querySelector(".photo-modal,.media-modal");'),'A late reveal uncovered a new visit');
  assert.equal(await script('return document.activeElement?.id;'),'message','A late reveal stole composer focus');

  let originalPhotoUrl;
  for(let id=1;id<=4;id++) {
    await script('const n=document.querySelector(`.message[data-message-id="${arguments[0]}"] .reveal-media`);n.scrollIntoView({block:"center"});n.focus();',[id]);await settledHistory();await keys('\uE007');
    await until(()=>script('return document.querySelector(`.message[data-message-id="${arguments[0]}"] .message-media`)?.dataset.concealed==="false";',[id]),`Media ${id} did not reveal in place`);
    assert.equal(await script('return !!document.querySelector(".photo-modal,.media-modal");'),false,'Revealing media opened or played it automatically');
    assert(await script('const n=document.activeElement;return n?.closest(".message")?.dataset.messageId===String(arguments[0]) && n.matches(".open-photo,.open-playback");',[id]),'Reveal lost keyboard focus');
    if(id===1 || id===2)await until(()=>script('const i=document.querySelector(`.message[data-message-id="${arguments[0]}"] .attachment-thumbnail img`);return i?.complete && i.naturalWidth>0;',[id]),'Revealed thumbnail did not decode');
    if(id===1) {
      originalPhotoUrl=await script('return document.querySelector(`.message[data-message-id="1"] .attachment-thumbnail img`).src;');
      await screenshot('tauri-spoiler-photo-revealed.png');await keys('\uE007');
      await until(()=>script('const n=document.querySelector(".photo-modal"),i=n?.querySelector("img");return n?.dataset.photoMessage==="1" && i?.complete && i.naturalWidth>0;'),'Revealed photo opened a different message');
      await click('.close-photo');
    } else {
      if(id===3)assert(await script('const n=document.querySelector(`.message[data-message-id="3"] .audio-details`);return n?.textContent.includes("<b>Synthetic hidden track</b>") && n.textContent.includes("<script>artist</script>") && !n.querySelector("b,script,img");'),'Revealed audio metadata was parsed as markup');
      if(id===4)assert(await script('return document.querySelectorAll(`.message[data-message-id="4"] .voice-waveform rect`).length>0;'),'Revealed voice waveform missing');
      await screenshot(`tauri-spoiler-${id}-revealed.png`);await keys('\uE007');
      await until(()=>script('const n=document.querySelector(".media-modal"),v=n?.querySelector("video,audio");return n?.dataset.playbackMessage===String(arguments[0]) && v?.duration>1;',[id]),'Revealed media opened a different message');
      await click('.playback-mute');await click('.playback-toggle');await until(()=>script('return document.querySelector("video,audio").currentTime>.2;'),'Revealed media did not play');await click('.playback-toggle');
      const before=id===2 ? await frame() : null;if(id===2)assert.notEqual(before,null,'No decoded concealed-video frame');
      await script('document.querySelector("video,audio").currentTime=1.5;');
      await until(async()=>await script('const m=document.querySelector("video,audio");return !m.seeking && Math.abs(m.currentTime-1.5)<.3;') && (id!==2 || await frame()!==before),'Revealed media did not seek');
      await click('.close-playback');
    }
  }
  if(process.env.GDK_BACKEND==='x11') {
    const path=resolve(output,'chosen-timed-spoiler.png');await click('.message[data-message-id="5"] .message-actions button');await nativePicker('Сохранить вложение',[path],true);
    await until(async()=>{try{return (await readFile(path)).equals(await readFile(new URL('../data/demo-sticker.png',import.meta.url)));}catch{return false;}},'Timed attachment did not retain its separate manual-save policy');
  }
  await seed(true);await click('.conversation-header .refresh');
  await until(()=>script('return document.querySelector(`.message[data-message-id="1"] .message-text`)?.textContent.includes("Replacement concealed photo") && document.querySelector(`.message[data-message-id="1"] .message-media`)?.dataset.concealed==="true";'),'A replacement reused the old reveal');
  assert(await script('return document.querySelector(`.message[data-message-id="2"] .message-media`).dataset.concealed==="false";'),'Unchanged media lost its reveal on refresh');
  await until(()=>script('const i=document.querySelector(`.message[data-message-id="3"] .attachment-thumbnail img`);return i?.complete && i.naturalWidth>0;'),'An already revealed source did not receive its late thumbnail');
  assert(await script('const n=document.querySelector(`.message[data-message-id="6"] .message-media`);return n.dataset.concealed==="true" && !n.querySelector("img,.audio-details");'),'Late artwork revealed a source without consent');
  await script('window.__staleRevealDenied=null;window.__TAURI_INTERNALS__.invoke("execute",{request:{kind:"reveal_media",account:"demo",chat:{chat:"5",topic:null},message:1,reference:window.__oldSpoilerToken},connection:document.querySelector(".sidebar-footer").dataset.connection}).then(()=>window.__staleRevealDenied=false,()=>window.__staleRevealDenied=true);');
  await until(()=>script('return window.__staleRevealDenied!==null;'),'Old gesture did not finish');assert.equal(await script('return window.__staleRevealDenied;'),true,'Backend accepted an obsolete spoiler reference');
  await script('window.__oldSpoilerImageRevoked=null;const i=new Image();i.onload=()=>window.__oldSpoilerImageRevoked=false;i.onerror=()=>window.__oldSpoilerImageRevoked=true;i.src=arguments[0]+"?replacement-probe=1";',[originalPhotoUrl]);
  await until(()=>script('return window.__oldSpoilerImageRevoked!==null;'),'Old revealed image did not complete its revocation check');assert.equal(await script('return window.__oldSpoilerImageRevoked;'),true,'Old revealed bytes remained accessible');
  await script('const b=document.querySelector(`.message[data-message-id="1"] .reveal-media`);b.scrollIntoView({block:"center"});b.focus();');await settledHistory();await keys('\uE007');
  await until(()=>script('const i=document.querySelector(`.message[data-message-id="1"] .attachment-thumbnail img`);return i?.complete && i.naturalWidth>0;'),'Old denial revoked the replacement capability');
  await screenshot('tauri-spoiler-replacement.png');
  await click('.back-button');await openMediaChat();
  for(const id of [1,2,3,4,6])assert(await script('return document.querySelector(`.message[data-message-id="${arguments[0]}"] .message-media`).dataset.concealed==="true";',[id]),'Reopening the chat restored a concealed attachment without another gesture');
}
