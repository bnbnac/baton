type Shell={id:string;state:string};
export class TerminalFocus {
  private states=new Map<string,string>();
  private pending:string|null=null;
  // Only an explicit choice moves focus between shells. An automatic selection
  // change must not redirect typing to a different server.
  request(id:string){this.pending=id;}
  update(sessions:Shell[],selected:string|null){
    if(this.pending!==selected)this.pending=null;
    for(const s of sessions)if(s.id===selected&&s.state==='user_owned'&&this.states.has(s.id)&&this.states.get(s.id)!=='user_owned')this.pending=s.id;
    this.states=new Map(sessions.map(s=>[s.id,s.state]));
  }
  take(id:string,available:boolean){
    if(this.pending!==id||this.states.get(id)!=='user_owned')return false;
    this.pending=null;return available;
  }
}
export function canTakeFocus(active:Pick<Element,'matches'|'closest'>|null){
  return !active||!active.matches('input,select,textarea')||active.closest('.terminal-view')!==null;
}
