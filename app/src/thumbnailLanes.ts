/** A heavy native decode must not block simple, visible grid thumbnails.
 * The backend already bounds grid work to two slots; keep at most one
 * request per lane, and let its own retry/deadline machinery decide failures.
 */
export type ThumbnailLane = 'quick'|'complex';
export function thumbnailLane(path:string|undefined):ThumbnailLane {
    return /\.(jpe?g|png)$/i.test(path??'')?'quick':'complex';
}
export function thumbnailBatchLimit(lane:ThumbnailLane,retrying:boolean):number {
    return lane==='quick'?(retrying?2:4):1;
}
