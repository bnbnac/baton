import test from 'node:test';
import assert from 'node:assert/strict';
import {logNotice,AgentLogView} from '../.test-output/agent-log.js';
const on={enabled:true,failed:[]},off={enabled:false,failed:[]};
test('notice follows the selected shell',()=>{
  assert.equal(logNotice(off,{id:'a',state:'agent_owned'}),'');
  assert.equal(logNotice(on,{id:'a',state:'agent_owned'}),'기록 중');
  assert.equal(logNotice(on,{id:'a',state:'user_owned'}),'');
  assert.equal(logNotice(on,undefined),'');
  for(const state of ['agent_owned','user_owned','closed'])assert.equal(logNotice({enabled:true,failed:['a']},{id:'a',state}),'기록을 저장하지 못했습니다');
  assert.equal(logNotice({enabled:true,failed:['a']},{id:'b',state:'agent_owned'}),'기록 중');
});
class El{constructor(){this.children=[];this.textContent='';this.disabled=false;this.checked=false;}append(...c){this.children.push(...c);}}
function fixture(send){
  globalThis.document={createElement:tag=>Object.assign(new El(),{tag})};
  const root=new El(),errors=[],view=new AgentLogView(root,send,e=>errors.push(e));
  const all=e=>e instanceof El?[e,...e.children.flatMap(all)]:[];
  const by=tag=>all(root).find(e=>e.tag===tag);
  return {view,errors,box:by('input'),open:by('button')};
}
const tick=()=>new Promise(r=>setTimeout(r));
test('checkbox shows only what the app reported',async()=>{
  let done;const sent=[];const f=fixture((...a)=>{sent.push(a);return new Promise(r=>done=r);});
  assert.equal(f.box.disabled,true);
  f.view.update(off);assert.equal(f.box.disabled,false);
  f.box.checked=true;f.box.onchange();
  assert.deepEqual(sent,[['set_agent_log',{enabled:true}]]);
  assert.equal(f.box.disabled,true);
  f.view.update(on);done();await tick();
  assert.equal(f.box.checked,true);assert.equal(f.box.disabled,false);
});
test('a failed request restores the previous value',async()=>{
  const f=fixture(()=>Promise.reject({code:'agent_log_setting_not_saved'}));
  f.view.update(off);f.box.checked=true;f.box.onchange();await tick();
  assert.equal(f.box.checked,false);assert.equal(f.box.disabled,false);
  assert.deepEqual(f.errors,[{code:'agent_log_setting_not_saved'}]);
});
test('folder button reports a failure',async()=>{
  const sent=[];const f=fixture((...a)=>{sent.push(a);return Promise.reject('x');});
  f.open.onclick();await tick();
  assert.deepEqual(sent,[['open_log_folder',{}]]);assert.deepEqual(f.errors,['x']);
});
