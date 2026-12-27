// The grid ID is only a UI selection key, never thumbnail identity.
type ThumbResource={asset_id:number;asset_uuid?:string;rel_path:string;sha256:string;size:number;
    resource_kind:string;kind:string;available?:boolean;abs_path?:string;browse_session?:number|null;
    verified_import?:boolean;live_is_motion?:boolean};
export function collectionThumbnailIdentity(archive:string,item:ThumbResource):string{
    return JSON.stringify([archive,item.asset_id,item.asset_uuid??null,item.rel_path,item.sha256,item.size,
        item.resource_kind,item.kind,item.available??!!item.abs_path,item.browse_session??null,
        item.verified_import??null,item.live_is_motion??false]);
}
export type ThumbRequestStamp={archive:string;sequence:number;generation:number;token:string};
export function isCurrentThumbnailReply(stamp:ThumbRequestStamp,current:ThumbRequestStamp):boolean{
    return stamp.archive===current.archive&&stamp.sequence===current.sequence&&stamp.generation===current.generation&&stamp.token===current.token;
}
