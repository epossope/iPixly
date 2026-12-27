// The stored Apple key-photo ID is source metadata, not a locally inferred face.
export type PersonKeyAlbum={id:number;uuid:string;visible_members:number;unverified_person?:boolean;apple_key_photo_asset_id?:number|null};
type KeyItem={asset_id:number;kind:string;resource_kind:string;rel_path:string;sha256:string;hidden:boolean;live_is_motion?:boolean;verified_import?:boolean;available?:boolean;abs_path?:string;size:number;browse_session?:number|null};
const still=/\.(avif|heic|heif|jpe?g|png|dng|tiff?|webp|bmp|gif)$/i;
export function exactPersonKey<T extends KeyItem>(album:PersonKeyAlbum,items:T[]){
    const id=album.apple_key_photo_asset_id;
    if(!album.uuid.startsWith('apple-collection:person:')||album.unverified_person||album.visible_members<=0||typeof id!=='number'||!Number.isSafeInteger(id)||id<=0)return null;
    // No first member, arbitrary image or browse-only candidate. A local key
    // must be a verified catalog original; ambiguous resources fail closed.
    const matches=items.filter(i=>i.asset_id===id&&i.kind==='photo'&&i.resource_kind==='original'&&i.verified_import===true&&
        (i.available??!!i.abs_path)&&!i.hidden&&!i.live_is_motion&&i.browse_session==null&&i.size>0&&still.test(i.rel_path)&&/^[0-9a-f]{64}$/i.test(i.sha256));
    if(matches.length!==1)return null;
    const item=matches[0];
    return {item,token:JSON.stringify([album.id,album.uuid,id,item.rel_path,item.sha256,item.size])};
}
export function validPersonKeyThumbnail(data:unknown):data is string{
    return typeof data==='string'&&data.length<=700000&&/^data:image\/(?:jpeg|png);base64,[A-Za-z0-9+/=]+$/.test(data);
}
