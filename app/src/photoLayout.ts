export type PhotoTile = {
    id:string; name:string; day:string; kind:'photo'|'video'; live?:boolean;
    favorite?:boolean; readonly?:boolean; preview?:string; size?:number; label?:string;
};
export type PhotoRow = { key:string; top:number; height:number; day?:string; count?:number; tiles?:PhotoTile[] };
export type PhotoLayout = { rows:PhotoRow[]; height:number; columns:number; cell:number; gap:number };
export type PhotoGrouping='day'|'month'|'year';
export function photoGrouping(density:number):PhotoGrouping{return density<=68?'year':density<=104?'month':'day'}
function groupKey(day:string,grouping:PhotoGrouping):string{
    if(!/^\d{4}-\d{2}-\d{2}$/.test(day))return '';
    return grouping==='year'?day.slice(0,4):grouping==='month'?day.slice(0,7):day;
}
export function photoGroupLabel(key:string,grouping:PhotoGrouping):string{
    if(grouping==='year')return /^\d{4}$/.test(key)?key:'Дата неизвестна';
    if(grouping==='month'){
        if(!/^\d{4}-\d{2}$/.test(key))return 'Дата неизвестна';
        const d=new Date(key+'-01T12:00:00');
        if(!Number.isFinite(d.getTime()))return 'Дата неизвестна';
        const label=d.toLocaleDateString('ru-RU',{month:'long',year:'numeric'});
        return label.charAt(0).toUpperCase()+label.slice(1);
    }
    return localDate(key);
}
/** Keep large overview viewports bounded while leaving the normal grid unchanged. */
export function overviewCell(width:number,height:number,preferred:number):number{
    return Math.max(preferred,Math.ceil(Math.sqrt(Math.max(100,width)*(Math.max(100,height)+200)/900)));
}
export function layoutPhotos(items:PhotoTile[],width:number,preferred:number,grouping:PhotoGrouping='day'):PhotoLayout {
    const compact=grouping!=='day';
    const gap=compact?2:5;
    const usable=Math.max(100,width);
    const columns=Math.max(1,Math.floor((usable+gap)/(Math.max(compact?32:80,preferred)+gap)));
    const cell=Math.max(compact?32:50,(usable-gap*(columns-1))/columns);
    const rows:PhotoRow[]=[];
    let top=0;
    for(let i=0;i<items.length;) {
        const day=groupKey(items[i].day,grouping);
        let end=i+1;
        while(end<items.length&&groupKey(items[end].day,grouping)===day) end++;
        rows.push({key:'h:'+day+':'+items[i].id,day,count:end-i,top,height:32});
        top+=32;
        for(let j=i;j<end;j+=columns) {
            const tiles=items.slice(j,Math.min(end,j+columns));
            rows.push({key:'r:'+tiles[0].id,tiles,top,height:cell+gap});
            top+=cell+gap;
        }
        top+=compact?5:8;
        i=end;
    }
    return {rows,height:top,columns,cell,gap};
}
export function visibleRows(layout:PhotoLayout,top:number,height:number,overscan=350):PhotoRow[]{
    const a=Math.max(0,top-overscan),b=top+height+overscan,rows=layout.rows;
    let l=0,r=rows.length;
    while(l<r){const m=(l+r)>>>1;if(rows[m].top+rows[m].height<=a)l=m+1;else r=m;}
    const start=l;
    r=rows.length;
    while(l<r){const m=(l+r)>>>1;if(rows[m].top<b)l=m+1;else r=m;}
    return rows.slice(start,l);
}
function localDayKey(x:Date):string{return x.getFullYear()+"-"+String(x.getMonth()+1).padStart(2,"0")+"-"+String(x.getDate()).padStart(2,"0")}
export function localDate(day:string,now=new Date()):string {
    if(!/^\d{4}-\d{2}-\d{2}$/.test(day))return 'Дата неизвестна';
    const d=new Date(day+'T12:00:00');
    if(Number.isNaN(d.getTime()))return 'Дата неизвестна';
    const yesterday=new Date(now.getFullYear(),now.getMonth(),now.getDate()-1,12);
    if(day===localDayKey(now))return 'Сегодня';
    if(day===localDayKey(yesterday))return 'Вчера';
    return d.toLocaleDateString('ru-RU',{day:'numeric',month:'long',year:'numeric'});
}
export function byteLabel(n:number|undefined):string {
    if(n===undefined)return '';
    return n>=1e9?(n/1e9).toFixed(1)+' ГБ':n>=1e6?(n/1e6).toFixed(1)+' МБ':n>=1e3?(n/1e3).toFixed(0)+' КБ':n+' Б';
}
export type ArchiveDate = {taken_at_utc?:string|null;date_source?:'apple_capture'|'file_modified'|'icloud_asset_date'|null;tz_offset_minutes?:number|null;embedded_original_local?:string|null;embedded_original_offset_minutes?:number|null;embedded_original_source?:'exif_original'|'quicktime_creation'|null;imported_at?:string|null};
/** Only apply a captured timezone when the Apple metadata explicitly supplies it. */
export function embeddedCivilDate(item:ArchiveDate):string{
    if(item.date_source==="apple_capture"||!["exif_original","quicktime_creation"].includes(item.embedded_original_source??""))return "";
    const value=item.embedded_original_local??"";
    return /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}$/.test(value)?value:"";
}
export function archiveDay(item:ArchiveDate):string{
    const embedded=embeddedCivilDate(item);if(embedded)return embedded.slice(0,10);
    const value=item.taken_at_utc??'';
    const offset=item.tz_offset_minutes;
    if(item.date_source==='apple_capture'&&typeof offset==='number'&&Number.isInteger(offset)&&Math.abs(offset)<=1440){
        const ms=Date.parse(value);
        if(Number.isFinite(ms)){const point=new Date(ms+offset*60000);if(!Number.isNaN(point.getTime()))return point.toISOString().slice(0,10)}
    }
    if(item.date_source==="file_modified"&&value){const ms=Date.parse(value);if(Number.isFinite(ms))return localDayKey(new Date(ms))}
    return /^\d{4}-\d{2}-\d{2}/.test(value)?value.slice(0,10):'';
}
type ArchiveSortKey={day:string;time:number;rel:string};
export function archiveSortKey(item:ArchiveDate&{rel_path?:string}):ArchiveSortKey{
    const civil=embeddedCivilDate(item);
    // Sort within the recorded display day using its local clock, not an
    // invented UTC instant for an offsetless embedded timestamp.
    const clock=(value:string)=>{const m=/[T ](\d{2}):(\d{2}):(\d{2})(?:\.(\d+))?/.exec(value);return m?Number(m[1])*3600+Number(m[2])*60+Number(m[3])+(m[4]?Number("0."+m[4]):0):NaN};
    const offset=item.tz_offset_minutes,raw=item.taken_at_utc??"";
    let time=clock(civil||raw);
    if(!civil&&item.date_source==="apple_capture"&&typeof offset==="number"&&Number.isInteger(offset)&&Math.abs(offset)<=1440){
        const point=new Date(Date.parse(raw)+offset*60000);if(Number.isFinite(point.getTime()))time=clock(point.toISOString());
    }else if(!civil&&item.date_source==="file_modified"){
        const point=new Date(raw);if(Number.isFinite(point.getTime()))time=point.getHours()*3600+point.getMinutes()*60+point.getSeconds()+point.getMilliseconds()/1000;
    }
    return {day:archiveDay(item),time,rel:item.rel_path??""}
}
function compareArchiveKey(a:ArchiveSortKey,b:ArchiveSortKey,oldest=false):number{
    if(!a.day||!b.day)return a.day?-1:b.day?1:a.rel.localeCompare(b.rel);
    const day=a.day===b.day?0:a.day<b.day?-1:1;
    if(day)return oldest?day:-day;
    if(Number.isFinite(a.time)&&Number.isFinite(b.time)&&a.time!==b.time)return oldest?a.time-b.time:b.time-a.time;
    if(Number.isFinite(a.time)!==Number.isFinite(b.time))return Number.isFinite(a.time)?-1:1;
    return a.rel.localeCompare(b.rel);
}
/** Group by recorded display day and civil clock, never discovery IDs. */
export function compareArchiveDate(a:ArchiveDate&{rel_path?:string},b:ArchiveDate&{rel_path?:string},oldest=false):number{
    return compareArchiveKey(archiveSortKey(a),archiveSortKey(b),oldest);
}
/** Calculate each timestamp once rather than reparsing on O(n log n) compares. */
export function sortArchiveItems<T extends ArchiveDate&{rel_path?:string},R=T>(items:readonly T[],oldest=false,project:(item:T)=>R=(item=>item as unknown as R)):R[]{
    return items.map(item=>({key:archiveSortKey(item),item})).sort((a,b)=>compareArchiveKey(a.key,b.key,oldest)).map(row=>project(row.item));
}export function archiveDateLabel(item:ArchiveDate):string{
    if(!archiveDay(item))return 'Дата неизвестна';
    if(embeddedCivilDate(item))return item.embedded_original_offset_minutes==null?"Дата съёмки (часовой пояс неизвестен)":"Дата съёмки (метаданные файла)";
    if(item.date_source==='apple_capture')return item.tz_offset_minutes==null?'Дата съёмки (UTC)':'Дата съёмки';
    if(item.date_source==='icloud_asset_date')return 'Дата iCloud (UTC)';
    return item.date_source==='file_modified'?'Дата файла':'Дата каталога';
}
export function importedDay(item:ArchiveDate):string{
    const value=item.imported_at??'';
    return /^\d{4}-\d{2}-\d{2}/.test(value)?value.slice(0,10):'';
}
export function recentlyAdded(item:ArchiveDate,now=Date.now()):boolean{
    const value=item.imported_at;if(!value)return false;
    const ms=Date.parse(value.includes('T')?value:(value.replace(' ','T')+'Z'));
    return Number.isFinite(ms)&&ms<=now&&ms>=now-30*86400000;
}
export function isRawFile(path:string):boolean{return /\.(dng|raw|cr2|cr3|nef|arw|raf|rw2|orf|pef|srw)$/i.test(path)}
