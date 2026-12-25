import test from 'node:test';import assert from 'node:assert/strict';import xterm from '@xterm/xterm';import {QueryRenderer} from '../.test-output/terminal/queries.js';
const binding={session:'a',view:'v'};
const frame=()=>({binding,seq:1,bytes:[...Buffer.from('\x1b[6n\x1b[2;3H\x1b[6n\x1b[5n\x1b[9;9H')],queries:[{id:1,kind:'cpr',epoch:0,endOffset:3},{id:2,kind:'cpr',epoch:0,endOffset:13},{id:3,kind:'dsr',epoch:0,endOffset:17}]});
const parsed=async term=>{while(term.buffer.active.cursorY!==8)await new Promise(r=>setTimeout(r,1));};
const setup=reply=>{const term=new xterm.Terminal({cols:80,rows:24});return {term,renderer:new QueryRenderer(term,binding,{reply:(_,q,row,column)=>reply(q.id,row,column)})};};
test('a slow reply holds back later replies without delaying parsing or changing their positions',{timeout:5000},async()=>{
 let release;const gate=new Promise(r=>release=r),started=[];let done=false;
 const {term,renderer}=setup(async(...call)=>{started.push(call);if(call[0]===1)await gate;});
 const written=renderer.write(frame()).then(()=>{done=true;});await parsed(term);
 assert.deepEqual(started,[[1,1,1]]);assert.equal(done,false);
 release();await written;
 assert.deepEqual(started,[[1,1,1],[2,2,3],[3,undefined,undefined]]);
});
test('an expired query does not stop the replies after it',async()=>{
 const started=[];const {renderer}=setup(async id=>{started.push(id);if(id===1)throw {code:'QueryExpired'};});
 await renderer.write(frame());assert.deepEqual(started,[1,2,3]);
});
test('an unexpected reply failure rejects the frame',async()=>{
 const {renderer}=setup(async id=>{if(id===2)throw {code:'transport_failed'};});
 await assert.rejects(renderer.write(frame()),{code:'transport_failed'});
});
