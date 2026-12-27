// Server labels are deliberately fixed and contain no device identities.
export function appleServiceUnavailable(error:string):boolean{
    return error==='Apple Mobile Device Service недоступен';
}
type Coverage={visible_db_missing?:number|null;non_dcim_visible_rows?:number|null;excluded_or_unknown:number};
export function usbCoverageIncomplete(done:boolean,c:Coverage):boolean{
    return done&&((c.visible_db_missing??0)>0||(c.non_dcim_visible_rows??0)>0||c.excluded_or_unknown>0);
}
