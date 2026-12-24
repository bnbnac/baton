import test from 'node:test';
import assert from 'node:assert/strict';
import {TerminalFocus,canTakeFocus} from '../.test-output/sessions/focus.js';
const s=(id,state)=>({id,state});
test('login completion focuses the selected terminal once its view exists',()=>{
  const focus=new TerminalFocus();
  focus.update([s('a','connecting')],'a');assert.equal(focus.take('a',true),false);
  focus.update([s('a','user_owned')],'a');assert.equal(focus.take('a',true),true);
  focus.update([s('a','user_owned')],'a');assert.equal(focus.take('a',true),false,'output notifications must not steal focus again');
});
test('reclaiming control focuses the terminal, agent control never does',()=>{
  const focus=new TerminalFocus();
  focus.update([s('a','user_owned')],'a');focus.take('a',true);
  focus.update([s('a','agent_owned')],'a');assert.equal(focus.take('a',true),false);
  focus.request('a');assert.equal(focus.take('a',true),false);
  focus.update([s('a','user_owned')],'a');assert.equal(focus.take('a',true),true);
});
test('choosing a shell focuses it, an automatic selection change does not',()=>{
  const focus=new TerminalFocus(),both=[s('a','user_owned'),s('b','user_owned')];
  focus.update(both,'a');focus.take('a',true);
  focus.update(both,'b');assert.equal(focus.take('b',true),false,'typing meant for one server must not reach another');
  focus.request('a');focus.update(both,'a');assert.equal(focus.take('a',true),true);
});
test('a background login does not take focus later',()=>{
  const focus=new TerminalFocus();
  focus.update([s('a','user_owned'),s('b','connecting')],'a');focus.take('a',true);
  focus.update([s('a','user_owned'),s('b','user_owned')],'a');assert.equal(focus.take('b',true),false);
  focus.update([s('a','user_owned'),s('b','user_owned')],'b');assert.equal(focus.take('b',true),false);
});
test('a user typing elsewhere keeps focus and is not interrupted afterwards',()=>{
  const focus=new TerminalFocus();
  focus.update([s('a','user_owned')],'a');assert.equal(focus.take('a',false),false);assert.equal(focus.take('a',true),false);
});
test('only form fields hold on to focus; a terminal input does not count as one',()=>{
  const el=(field,terminal=false)=>({matches:()=>field,closest:()=>terminal?{}:null});
  assert.equal(canTakeFocus(null),true);assert.equal(canTakeFocus(el(false)),true);assert.equal(canTakeFocus(el(true)),false);assert.equal(canTakeFocus(el(true,true)),true);
});
