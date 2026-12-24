// A reload drops every shell and leaves the backend stopped, and Tauri does not
// expose WebView2's own switch for these shortcuts.
type Key=Pick<KeyboardEvent,'key'|'code'|'ctrlKey'|'altKey'>;
export function isReloadKey(event:Key){
  return event.key==='F5'||event.key==='BrowserRefresh'||event.ctrlKey&&!event.altKey&&(event.code==='KeyR'||event.key.toLowerCase()==='r');
}
export function installReloadGuard(target:Pick<Window,'addEventListener'>){
  // Cancel without stopping propagation: the terminal still sends the key to the shell.
  target.addEventListener('keydown',event=>{if(isReloadKey(event))event.preventDefault();},true);
  // Fields and the terminal keep their menu for copy and paste.
  target.addEventListener('contextmenu',event=>{if(!(event.target as Element|null)?.closest?.('input,textarea,.terminal-view'))event.preventDefault();},true);
}
