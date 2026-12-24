import test from 'node:test';
import assert from 'node:assert/strict';
import {needsRestart} from '../.test-output/fatal.js';
test('only errors that no retry can clear ask for a restart',()=>{
  for(const code of ['app_closed','frontend_lost'])assert.equal(needsRestart({code}),true);
  for(const error of [{code:'capacity'},{code:'stale_view'},Error('app_closed'),null,'app_closed'])assert.equal(needsRestart(error),false);
});
