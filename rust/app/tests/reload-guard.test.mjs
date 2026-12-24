import test from 'node:test';
import assert from 'node:assert/strict';
import {isReloadKey,installReloadGuard} from '../.test-output/reload-guard.js';
const key=(key,code,modifiers={})=>({key,code,ctrlKey:false,shiftKey:false,altKey:false,metaKey:false,...modifiers});
test('every browser reload shortcut is recognised, including with a Korean layout',()=>{
  for(const event of [key('F5','F5'),key('F5','F5',{ctrlKey:true}),key('F5','F5',{shiftKey:true}),key('r','KeyR',{ctrlKey:true}),key('R','KeyR',{ctrlKey:true,shiftKey:true}),key('ㄱ','KeyR',{ctrlKey:true}),key('BrowserRefresh','BrowserRefresh')])assert.equal(isReloadKey(event),true,JSON.stringify(event));
});
test('ordinary typing and other shortcuts are left alone',()=>{
  for(const event of [key('r','KeyR'),key('R','KeyR',{shiftKey:true}),key('r','KeyR',{altKey:true}),key('c','KeyC',{ctrlKey:true}),key('F4','F4')])assert.equal(isReloadKey(event),false,JSON.stringify(event));
});
function guard(){const handlers={};installReloadGuard({addEventListener:(name,handler,capture)=>{handlers[name]={handler,capture};}});return handlers;}
const event=extra=>({prevented:false,stopped:false,preventDefault(){this.prevented=true;},stopPropagation(){this.stopped=true;},...extra});
test('a reload key is cancelled before focus matters but still reaches the terminal',()=>{
  const {keydown}=guard(),reload=event(key('r','KeyR',{ctrlKey:true})),typing=event(key('a','KeyA'));
  keydown.handler(reload);keydown.handler(typing);
  assert.equal(keydown.capture,true);assert.equal(reload.prevented,true);assert.equal(reload.stopped,false);assert.equal(typing.prevented,false);
});
test('the browser menu with its reload item is kept only where copy and paste need it',()=>{
  const {contextmenu}=guard(),open=editable=>{const e=event({target:{closest:()=>editable?{}:null}});contextmenu.handler(e);return e.prevented;};
  assert.equal(open(false),true);assert.equal(open(true),false);
});
