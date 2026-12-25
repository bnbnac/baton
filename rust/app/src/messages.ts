const closeNotices:Record<string,string>={
  output_overload:'출력이 처리하지 못할 만큼 밀려 셸을 닫았습니다. 다시 연결하세요.',
};
export function closeNotice(session:{state:string;close_reason:string|null}|undefined){
  return session?.state==='closed'&&session.close_reason?closeNotices[session.close_reason]??'':'';
}
const errors=new Map([
  ['OutputBacklog','사용자 제어 중에 나온 출력이 아직 밀려 있어 전달하지 않았습니다. 출력이 멈추고 2초쯤 뒤에 다시 전달하세요.'],
]);
export function errorText(error:unknown){
  if(typeof error!=='object'||error===null||!('code' in error))return '요청을 처리하지 못했습니다.';
  const code=String(error.code);
  return errors.get(code)??code;
}
