export type LogStatus={enabled:boolean;failed:string[]};
export function logNotice(status:LogStatus,session:{id:string;state:string}|undefined):''|'기록 중'|'기록을 저장하지 못했습니다'{
  if(!session)return '';
  if(status.failed.includes(session.id))return '기록을 저장하지 못했습니다';
  return status.enabled&&session.state==='agent_owned'?'기록 중':'';
}
export class AgentLogView{
  private readonly box=document.createElement('input');
  private known=false;
  private enabled=false;
  private pending=false;
  constructor(root:HTMLElement,private readonly send:(name:string,request:unknown)=>Promise<unknown>,private readonly error:(e:unknown)=>void){
    const label=document.createElement('label'),text=document.createElement('span'),note=document.createElement('small'),open=document.createElement('button');
    this.box.type='checkbox';text.textContent='에이전트 작업 기록 저장';label.append(this.box,text);
    note.textContent='화면에 나온 비밀 값도 파일에 남습니다.';
    open.type='button';open.className='secondary';open.textContent='기록 폴더 열기';
    open.onclick=()=>{void this.send('open_log_folder',{}).catch(this.error);};
    this.box.onchange=()=>{void this.request(this.box.checked);};
    root.append(label,note,open);this.show();
  }
  update(status:LogStatus){this.known=true;this.enabled=status.enabled;this.show();}
  private async request(enabled:boolean){
    this.pending=true;this.show();
    try{await this.send('set_agent_log',{enabled});}catch(e){this.error(e);}
    this.pending=false;this.show();
  }
  // The app's report decides what is shown, not the click.
  private show(){this.box.checked=this.enabled;this.box.disabled=this.pending||!this.known;}
}
