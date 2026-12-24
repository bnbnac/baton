// The backend never leaves its stopped state, so retrying cannot succeed.
export function needsRestart(error:unknown){
  return typeof error==='object'&&error!==null&&'code' in error&&(error.code==='app_closed'||error.code==='frontend_lost');
}
