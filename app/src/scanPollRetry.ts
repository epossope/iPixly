// A scan's read-only IPC poll may briefly fail while the device initializes.
// Never retry explicit terminal errors, and never extend the initial 30s window.
export function scanPollRetryDelay(startedAt:number,now:number,message:string):number|null {
    if(!Number.isFinite(startedAt)||!Number.isFinite(now)||now<startedAt)return null;
    if(/session replaced|invalid gallery|permission|access denied|not authorized|unsupported|отказано|нет доступа|не поддерживается/i.test(message))return null;
    const remaining=30_000-(now-startedAt);
    return remaining>0?Math.min(750,remaining):null;
}
