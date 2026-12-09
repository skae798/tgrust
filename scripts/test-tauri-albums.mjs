import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { resolve } from 'node:path';
export async function checkAlbums({script,click,until,screenshot,keys,command,session,frame,nativePicker,output,settledHistory,onlyBoundary=false,onlyPrepend=false}) {
  if(!onlyPrepend) {
  await script('window.__albumsReady=false;window.__TAURI_INTERNALS__.invoke("execute",{request:{kind:"demo_albums",account:"demo-work",latest:false},connection:document.querySelector(".sidebar-footer").dataset.connection}).then(()=>window.__albumsReady=true);');
  await until(()=>script('return window.__albumsReady;'),'Album fixtures unavailable');
  await click('.back-button');
  await script('[...document.querySelectorAll(".chat-button")].find(node=>node.querySelector("strong")?.textContent==="Демомедиа").click();');
  await until(()=>script('return document.querySelector(".history")?.dataset.historyThrough==="806" && !document.querySelector(".progress-line");'),'Partial album window did not open');
  await command('POST',`/session/${session}/window/rect`,{width:1120,height:780});
  await script('const v=document.querySelector(".history");v.scrollTop=v.scrollHeight;');
  try {
  await until(()=>script('const v=document.querySelector(".history"),n=document.querySelector(`.collage-tile[data-message-id="806"]`)?.closest(".album-message"),b=v.getBoundingClientRect(),controls=document.querySelector(".history-newer").getBoundingClientRect();v.scrollTop=v.scrollHeight;return n && n.getBoundingClientRect().bottom>b.top && n.getBoundingClientRect().bottom<=controls.top+.5;'),'Partial tail album was not visible');
  } catch(error) {
    const geometry=await script('const v=document.querySelector(".history"),b=v.getBoundingClientRect(),n=document.querySelector(`.collage-tile[data-message-id="806"]`)?.closest(".album-message"),c=document.querySelector(".history-newer").getBoundingClientRect();return {viewport:{top:b.top,bottom:b.bottom,height:v.clientHeight},scroll:v.scrollTop,max:v.scrollHeight-v.clientHeight,positioning:v.dataset.positioning,virtual:document.querySelector(".virtual-history").style.height,row:n?{top:n.getBoundingClientRect().top,bottom:n.getBoundingClientRect().bottom,height:n.offsetHeight}:null,controls:{top:c.top,bottom:c.bottom}};');
    throw new Error(`${error.message}; geometry=${JSON.stringify(geometry)}`,{cause:error});
  }
  assert.equal(await script('return document.hasFocus() && document.visibilityState==="visible";'),true,'Album read check lacks native focus');
  await new Promise(yes=>setTimeout(yes,400));
  assert(await script('return Number(document.querySelector(".history").dataset.readCursor)<806;'),'Incomplete album tail was read');
  if(onlyBoundary) return;
  const anchor=await script('const v=document.querySelector(".history"),b=v.getBoundingClientRect();const n=[...v.querySelectorAll("[data-message-anchor]")].find(n=>n.getBoundingClientRect().bottom>b.top && n.getBoundingClientRect().top<b.bottom);return {id:n.dataset.messageAnchor,top:n.getBoundingClientRect().top};');
  await script('document.querySelector(".history-newer button").click();');
  await until(()=>script('return Number(document.querySelector(".history").dataset.historyThrough)>806 && document.querySelector(".history").dataset.positioning==="false" && !document.querySelector(".history-newer button:disabled");'),'Album forward page did not merge');
  await until(async()=>Math.abs(await script('return document.querySelector(`[data-message-anchor="${arguments[0]}"]`)?.getBoundingClientRect().top ?? -9999;',[anchor.id])-anchor.top)<3,'Completing an album moved the visible anchor');
  while(await script('return !!document.querySelector(".history-newer");')) {
    const through=await script('return document.querySelector(".history").dataset.historyThrough;');await script('document.querySelector(".history-newer button").click();');
    await until(()=>script('return document.querySelector(".history").dataset.historyThrough!==arguments[0] && !document.querySelector(".history-newer button:disabled");',[through]),'Album history paging stalled');
  }
  assert.equal(await script('return document.querySelector(".history").dataset.loadedCount;'),'101');
  assert(await script('return document.querySelectorAll(".message-row").length<40;'),'Album history lost virtualization');
  await command('POST',`/session/${session}/window/rect`,{width:340,height:760});
  async function seekAlbum(count) {
    const album=(9000000000000000000n+BigInt(count)).toString();
    // Completing the last page can still restore its anchor after model arrival.
    await settledHistory();
    const beforeSeek=await script('const v=document.querySelector(".history");return {scroll:v.scrollTop,positioning:v.dataset.positioning,count:v.dataset.loadedCount,through:v.dataset.historyThrough};');
    await script('document.querySelector(".history").scrollTop=0;');
    try {
      await until(()=>script('const n=document.querySelector(`[data-album="${arguments[0]}"]`);if(n){n.scrollIntoView({block:"center"});return true;}document.querySelector(".history").scrollTop+=250;return false;',[album]),`Album ${count} unavailable`);
    } catch(error) {
      const after=await script('const v=document.querySelector(".history");return {scroll:v.scrollTop,max:v.scrollHeight-v.clientHeight,positioning:v.dataset.positioning,count:v.dataset.loadedCount,through:v.dataset.historyThrough,rows:[...v.querySelectorAll(".message-row")].map(n=>n.dataset.rowKey)};');
      throw new Error(`${error.message}; history=${JSON.stringify({before:beforeSeek,after})}`,{cause:error});
    }
    await until(()=>script('const n=document.querySelector(`[data-album="${arguments[0]}"]`);return n?.querySelectorAll(".collage-tile").length===arguments[1];',[album,count]),`Album ${count} incomplete`);
    return album;
  }
  for(let count=2;count<=10;count++) {
    const album=await seekAlbum(count);
    const geometry=await script('const n=document.querySelector(`[data-album="${arguments[0]}"]`),p=n.querySelector(".media-collage").getBoundingClientRect();return {overflow:document.documentElement.scrollWidth>innerWidth,literal:n.textContent.includes("<not markup>")&&!n.querySelector("not"),tiles:[...n.querySelectorAll(".collage-tile")].map(t=>{const r=t.getBoundingClientRect();return {id:Number(t.dataset.messageId),x:r.left-p.left,y:r.top-p.top,w:r.width,h:r.height,right:r.right-p.left};}),width:p.width};',[album]);
    assert(!geometry.overflow && geometry.literal);assert.equal(geometry.tiles.length,count);
    for(const [index,a] of geometry.tiles.entries()){assert.equal(a.id,count*100+index);assert(a.w>0 && a.h>0 && a.x>=-.5 && a.right<=geometry.width+.5);for(const b of geometry.tiles.slice(index+1))assert(a.x+a.w<=b.x+.5 || b.x+b.w<=a.x+.5 || a.y+a.h<=b.y+.5 || b.y+b.h<=a.y+.5);}
    // Geometry can settle before lazy images load. Check decoded visible tiles
    // before recording evidence, while concealed tiles still have no image.
    await until(()=>script('const v=document.querySelector(".history").getBoundingClientRect(),n=document.querySelector(`[data-album="${arguments[0]}"]`);const visible=[...n.querySelectorAll(".collage-open:not(.concealed)")].filter(t=>{const r=t.getBoundingClientRect();return r.bottom>v.top && r.top<v.bottom;});return visible.length>0 && visible.every(t=>{const i=t.querySelector("img");return i?.complete && i.naturalWidth>0;});',[album]),`Album ${count} visible thumbnails did not decode`);
    await screenshot(`tauri-album-${count}.png`);
    if(count===2 || count===10) {
      const id=count*100+(count===10 ? 9 : 0);assert.equal(await script('return document.querySelectorAll(`[data-message-id="${arguments[0]}"]`).length;',[id]),1,'Album member identifier is ambiguous');await script('document.querySelector(`[data-message-id="${arguments[0]}"] .collage-open`).focus();',[id]);await keys('\uE007');
      await until(()=>script('const n=document.querySelector(".photo-modal");const i=n?.querySelector("img");return n?.dataset.photoMessage===String(arguments[0]) && i?.complete && i.naturalWidth>0;',[id]),'Album photo opened the wrong member');await click('.photo-modal .close-photo');
    }
    if(count===3) {
      assert.equal(await script('return !!document.querySelector(`.collage-tile[data-message-id="301"] img`);'),false,'Spoiled album image loaded before a gesture');
      await script('document.querySelector(`.collage-tile[data-message-id="300"] .collage-open`).focus();');await keys('\uE004','\uE004','\uE004');
      assert.equal(await script('return document.activeElement?.matches(".collage-open") && document.activeElement.closest(".collage-tile")?.dataset.messageId;'),'301','Tab order did not follow album message order');
      await keys('\uE007');await until(()=>script('const n=document.querySelector(`.collage-tile[data-message-id="301"]`),i=n?.querySelector("img");return i?.complete && i.naturalWidth>0 && !n.querySelector(".concealed");'),'Album spoiler did not reveal in place');
      assert.equal(await script('return !!document.querySelector(".photo-modal,.media-modal");'),false,'Album reveal opened media automatically');
      assert.equal(await script('return document.activeElement?.closest(".collage-tile")?.dataset.messageId;'),'301','Album reveal lost focus');
      await keys('\uE007');await until(()=>script('return document.querySelector(".photo-modal")?.dataset.photoMessage==="301";'),'Revealed album gesture opened the wrong member');await click('.photo-modal .close-photo');
    }
    if(count===5) {
      await click('.collage-tile[data-message-id="504"] .collage-open');await until(()=>script('return document.querySelector(".media-modal")?.dataset.playbackMessage==="504" && document.querySelector("video")?.duration>1;'),'Album video opened the wrong member');
      await click('.playback-mute');await click('.playback-toggle');await until(()=>script('return document.querySelector("video").currentTime>.2;'),'Album video did not play');await click('.playback-toggle');const before=await frame();await script('document.querySelector("video").currentTime=2;');await until(async()=>await frame()!==before && await script('return !document.querySelector("video").seeking;'),'Album video did not seek');await click('.close-playback');
      if(process.env.GDK_BACKEND==='x11') {const path=resolve(output,'chosen-album-video.mp4');await click('.collage-tile[data-message-id="504"] .collage-save');await nativePicker('Сохранить вложение',[path],true);await until(async()=>{try{return (await readFile(path)).equals(await readFile(new URL('../data/demo-h264.mp4',import.meta.url)));}catch{return false;}},'Album save did not preserve its selected video');}
    }
  }
  await seekAlbum(2);
  const removeFirst=()=>script('const n=document.querySelector(`.collage-tile[data-message-id="200"]`),summary=n.querySelector("summary");summary.focus();summary.click();[...n.querySelectorAll(".message-menu button")].find(n=>n.textContent.includes("Удалить")).click();');
  await removeFirst();await until(()=>script('return !!document.querySelector("#delete-title");'),'Album deletion confirmation missing');
  await script('[...document.querySelectorAll("dialog button")].find(n=>n.textContent==="Отмена").click();');
  assert.equal(await script('return !!document.querySelector(`.collage-tile[data-message-id="200"]`);'),true,'Cancel removed an album member');
  await removeFirst();await script('[...document.querySelectorAll("dialog button")].find(n=>n.textContent==="Удалить для всех").click();');
  await until(()=>script('return !document.querySelector("#delete-title") && !document.querySelector(`.collage-tile[data-message-id="200"]`) && !!document.querySelector(`.message[data-message-id="201"]`);'),'Deleting one album member removed or hid its neighbour');
  assert.equal(await script('return document.activeElement?.id;'),'message','Album deletion lost keyboard focus');
  await screenshot('tauri-album-single-after-delete.png');
  }
  // A later window starts with the last two members of album 9. Prepending adds
  // the portrait member to this same stable row and must retain its pixel anchor.
  await command('POST',`/session/${session}/window/rect`,{width:1120,height:780});
  await script('const select=document.querySelector(".account-bar select");select.value="demo";select.dispatchEvent(new Event("change",{bubbles:true}));');
  await until(()=>script('return document.querySelector(".sidebar-footer")?.textContent.includes("Подключено") && !document.querySelector(".account-bar select").disabled && !document.querySelector(".progress-line");'),'Second album account did not connect');
  await script('window.__albumLatestReady=false;window.__TAURI_INTERNALS__.invoke("execute",{request:{kind:"demo_albums",account:"demo",latest:true},connection:document.querySelector(".sidebar-footer").dataset.connection}).then(()=>window.__albumLatestReady=true);');
  await until(()=>script('return window.__albumLatestReady;'),'Leading album fixture unavailable');
  await script('[...document.querySelectorAll(".chat-button")].find(node=>node.querySelector("strong")?.textContent==="Демомедиа").click();');
  await until(()=>script('const h=document.querySelector(".history");return h?.dataset.loadedCount==="40" && h.dataset.positioning==="false" && !!document.querySelector(".history-toolbar button") && !document.querySelector(".progress-line");'),'Latest album boundary window unavailable');
  await script('document.querySelector(".history").scrollTop=181;');
  await until(()=>script('return !!document.querySelector(`.collage-tile[data-message-id="907"]`);'),'Partial leading album unavailable');
  const prepended=await script('const n=document.querySelector(`.collage-tile[data-message-id="907"]`);return {top:n.getBoundingClientRect().top,key:n.closest(".message-row").dataset.rowKey};');
  await script('document.querySelector(".history-toolbar button").click();');
  await until(()=>script('return !!document.querySelector(`.collage-tile[data-message-id="900"]`);'),'Earlier album members were not merged');
  try {
  await until(()=>script('const n=document.querySelector(`.collage-tile[data-message-id="907"]`);return n?.closest(".message-row").dataset.rowKey===arguments[0] && document.querySelector(".history").dataset.positioning==="false" && Math.abs(n.getBoundingClientRect().top-arguments[1])<3;',[prepended.key,prepended.top]),'Prepending an album moved its visible tile');
  } catch(error) { const actual=await script('const n=document.querySelector(`.collage-tile[data-message-id="907"]`),v=document.querySelector(".history");return {top:n?.getBoundingClientRect().top,key:n?.closest(".message-row").dataset.rowKey,scroll:v.scrollTop,positioning:v.dataset.positioning};');throw new Error(`${error.message}; anchors=${JSON.stringify({desired:prepended,actual})}`,{cause:error}); }


}
