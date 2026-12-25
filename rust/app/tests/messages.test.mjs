import test from 'node:test';
import assert from 'node:assert/strict';
import {closeNotice,errorText} from '../.test-output/messages.js';
test('a shell closed because the screen fell behind says so, other shells say nothing',()=>{
  assert.match(closeNotice({state:'closed',close_reason:'output_overload'}),/출력/);
  assert.equal(closeNotice({state:'closed',close_reason:null}),'');
  assert.equal(closeNotice({state:'user_owned',close_reason:null}),'');
  assert.equal(closeNotice(undefined),'');
});
test('a refused handoff explains the wait instead of showing a code',()=>{
  assert.match(errorText({code:'OutputBacklog'}),/전달/);
  assert.doesNotMatch(errorText({code:'OutputBacklog'}),/OutputBacklog/);
});
test('other errors keep their code and unknown ones a general message',()=>{
  assert.equal(errorText({code:'busy'}),'busy');
  assert.equal(errorText(Error('x')),'요청을 처리하지 못했습니다.');
  assert.equal(errorText({code:'constructor'}),'constructor');
});
