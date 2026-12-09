import {expect,it} from 'vitest';
import type {Message} from './generated/Message';
import {replyQuote} from './replies';
const source={reply_to:20,reply_preview:null} as Message;
it('uses a redacted summary, never the original raw text or concealed filename',()=>{
  const original={sender:'<b>Synthetic</b>',text:'secret',summary:'██████',attachment:'hidden.png',spoiler:true} as Message;
  expect(replyQuote(source,original)).toEqual({sender:'<b>Synthetic</b>',text:'██████'});
  expect(replyQuote(source,{...original,summary:''}).text).toBe('Скрытое медиа');
});
it('preserves literal supplied quote text, unknown originals and unlinked quotes',()=>{
  const quote={...source,reply_preview:{sender:'Synthetic',self_authored:false,text:'<script>literal</script>'}};
  expect(replyQuote(quote).text).toBe('<script>literal</script>');
  expect(replyQuote({...quote,reply_to:null,reply_preview:{...quote.reply_preview,sender:null,self_authored:true}}).sender).toBe('Вы');
  expect(replyQuote(source)).toEqual({sender:'Исходное сообщение',text:''});
});
it('a known timed original never exposes its older quote or attachment name',()=>{
  const quote={...source,reply_preview:{sender:'Synthetic',self_authored:false,text:'Earlier private quote'}};
  expect(replyQuote(quote,{ephemeral:true,sender:'Synthetic',attachment:'timed.png',text:'private',summary:'private'} as Message).text).toBe('Самоуничтожающееся сообщение');
});
