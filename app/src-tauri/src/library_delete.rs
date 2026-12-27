// Manual, confirmed logical-asset removal, separate from automatic cleanup.
// The client sends IDs only. All paths and resources are resolved in the
// active archive, checked twice, and moved by protected Windows handles.
// Group intent precedes all renames; rollback never overwrites a collision.
use super::*;
use crate::{archive_preview::authorize_media,cleanup_trash::hash_bounded};
use std::time::{Duration,Instant,SystemTime};
use std::sync::atomic::AtomicU64;

const MAX_FILE:u64=16*1024*1024*1024;
const MAX_BATCH:u64=64*1024*1024*1024;
const PLAN_TTL:Duration=Duration::from_secs(300);
static NEXT_PLAN:AtomicU64=AtomicU64::new(1);

#[derive(Clone,Debug,PartialEq,Eq)]
struct Proof{asset_id:Option<i64>,rel:String,size:u64,sha:Option<String>,modified:SystemTime,identity:(u32,u64)}
#[derive(Clone,Debug,PartialEq,Eq)]
struct Logical{parts:Vec<Proof>,is_live:bool}
#[derive(Clone)]
struct Selection{refs:Vec<LibraryDeleteRef>,proof:Logical}
pub(crate) struct Plan{token:u64,root:PathBuf,session:u64,prepared:Instant,selection:Vec<Selection>}
#[derive(Serialize,Deserialize,Debug)]
#[serde(deny_unknown_fields)]
struct Part{asset_id:Option<i64>,rel_path:String,payload:String,size:u64,sha256:String,volume:u32,file_index:u64}
#[derive(Serialize,Deserialize,Debug)]
#[serde(deny_unknown_fields)]
struct GroupIntent{version:u32,operation_id:String,is_live:bool,parts:Vec<Part>}

struct Resolver{
    rows:Vec<LibraryItem>,
    links:HashMap<String,ipixly_core::catalog::LiveLink>,
    protected:HashSet<i64>,
}
impl Resolver{
    fn new(a:&Archive)->Result<Self,String>{
        Ok(Self{rows:a.catalog.library().map_err(|e|e.to_string())?,
            links:a.catalog.live_links().map_err(|e|e.to_string())?.into_iter().map(|l|(l.sha256.clone(),l)).collect(),
            protected:a.catalog.live_protected_assets().map_err(|e|e.to_string())?})
    }
    fn rows_for(&self,id:i64)->Vec<&LibraryItem>{self.rows.iter().filter(|r|r.asset_id==id).collect()}
    fn group(&self,id:i64)->Result<(Vec<&LibraryItem>,bool),String>{
        let rows=self.rows_for(id);
        if rows.len()==2{
            // Same catalog asset owns both explicit Live resources.
            let still=rows.iter().copied().find(|r|r.resource_kind=="original"&&!crate::state::is_video(Path::new(&r.rel_path)));
            let motion=rows.iter().copied().find(|r|r.resource_kind=="live_video"&&crate::state::is_video(Path::new(&r.rel_path)));
            if let (Some(still),Some(motion))=(still,motion){
                if self.links.get(&still.sha256).is_some_and(|l|l.companion_asset_id!=id||l.companion_rel_path!=motion.rel_path)||
                    self.links.get(&motion.sha256).is_some_and(|l|l.companion_asset_id!=id||l.companion_rel_path!=still.rel_path){
                    return Err("Неоднозначные ресурсы Live Photo. Перемещение отменено.".into())
                }
                return Ok((vec![still,motion],true))
            }
        }
        let [one]=rows.as_slice() else{return Err("Неизвестный или многокомпонентный объект. Перемещение отменено.".into())};
        if one.resource_kind!="original"{return Err("Отдельный зависимый ресурс перемещать нельзя.".into())}
        if let Some(link)=self.links.get(&one.sha256){
            if link.companion_asset_id==id{return Err("Live Photo не полностью подтверждена.".into())}
            let others=self.rows_for(link.companion_asset_id);
            let [other]=others.as_slice() else{return Err("Live Photo не полностью подтверждена.".into())};
            let reverse=self.links.get(&other.sha256).ok_or("Связь Live Photo не подтверждена")?;
            if other.resource_kind!="original"||link.companion_rel_path!=other.rel_path||reverse.companion_asset_id!=id||
                reverse.companion_rel_path!=one.rel_path||link.is_motion==reverse.is_motion||
                crate::state::is_video(Path::new(&one.rel_path))!=link.is_motion||
                crate::state::is_video(Path::new(&other.rel_path))!=reverse.is_motion{
                return Err("Неоднозначная связь Live Photo. Перемещение отменено.".into())
            }
            return Ok((if link.is_motion{vec![other,one]}else{vec![one,other]},true))
        }
        if self.protected.contains(&id)||one.kind=="live"{return Err("Не удалось подтвердить оба компонента Live Photo. Перемещение отменено.".into())}
        Ok((vec![one],false))
    }
}
fn proof_for(a:&Archive,id:i64,rel:&str,session:Option<u64>)->Result<Proof,String>{
    path_parts_media(rel)?;
    let grant=authorize_media(a,id,rel,session).ok_or("Файл больше не относится к выбранному архиву")?;
    if grant.size==0||grant.size>MAX_FILE{return Err("Файл больше 16 ГБ или пуст; безопасное перемещение не поддерживается.".into())}
    if grant.sha.as_ref().is_some_and(|s|!valid_sha(s)){return Err("Контрольная сумма объекта не подтверждена.".into())}
    let (_path,holds)=grant.open(&a.root).ok_or("Файл изменился или недоступен. Обновите медиатеку.")?;
    let f=holds.last().ok_or("Файл недоступен")?;
    let m=f.metadata().map_err(io_error)?;
    let identity=cleanup_file_identity(f).ok_or("Не удалось подтвердить идентичность файла")?;
    if id<0{
        let row=a.browse.lookup(id,rel).ok_or("Список папки изменился")?;
        if row.file_identity!=Some(identity){return Err("Файл заменён после сканирования. Обновите медиатеку.".into())}
    }
    Ok(Proof{asset_id:(id>0).then_some(id),rel:rel.into(),size:m.len(),sha:grant.sha,modified:m.modified().map_err(io_error)?,identity})
}
fn resolve(a:&Archive,r:&LibraryDeleteRef,resolver:&Resolver)->Result<Logical,String>{
    if r.asset_id==0{return Err("Объект не найден".into())}
    if r.asset_id<0{
        if r.browse_session!=Some(a.browse.session){return Err("Список папки устарел. Обновите медиатеку.".into())}
        let row=a.browse.lookup_id(r.asset_id).ok_or("Файл не найден в выбранной папке")?;
        if row.file_identity.is_none()||resolver.rows.iter().any(|v|v.rel_path.eq_ignore_ascii_case(&row.rel)){
            return Err("Неоднозначный объект. Обновите медиатеку.".into())
        }
        let proof=proof_for(a,row.id,&row.rel,r.browse_session)?;
        check_companions(&a.root,&[proof.clone()],false,false)?;
        return Ok(Logical{parts:vec![proof],is_live:false})
    }
    if r.browse_session.is_some(){return Err("Недопустимый идентификатор каталога".into())}
    let (rows,is_live)=resolver.group(r.asset_id)?;
    let mut parts=Vec::new();
    for row in rows{
        if row.hidden{return Err("Скрытый объект не входит в обычную медиатеку.".into())}
        if resolver.rows.iter().filter(|v|v.rel_path.eq_ignore_ascii_case(&row.rel_path)).count()!=1{
            return Err("Несколько записей с одним путём. Перемещение отменено.".into())
        }
        parts.push(proof_for(a,row.asset_id,&row.rel_path,None)?);
    }
    if parts.iter().map(|p|p.identity).collect::<HashSet<_>>().len()!=parts.len(){return Err("Ресурсы имеют неоднозначную идентичность".into())}
    check_companions(&a.root,&parts,is_live,false)?;
    Ok(Logical{parts,is_live})
}
fn suspicious_extension(p:&Path)->bool{
    crate::state::is_media(p)||p.extension().and_then(|e|e.to_str()).is_some_and(|e|matches!(e.to_ascii_lowercase().as_str(),"aae"|"xmp"|"thm"|"lrv"))
}
fn check_companions(root:&Path,parts:&[Proof],is_live:bool,already_held:bool)->Result<(),String>{
    let allowed=parts.iter().map(|p|root.join(&p.rel)).collect::<HashSet<_>>();
    for p in parts{
        let (dir,_parents,name)=parent_handles(root,&p.rel)?;
        let source=dir.join(name);
        let _read=if already_held{None}else{
            let f=checked_handle(&source,false).map_err(io_error)?;
            if cleanup_file_identity(&f)!=Some(p.identity){return Err("Файл изменился после выбора.".into())}
            Some(f)
        };
        let stem=source.file_stem().and_then(|s|s.to_str()).ok_or("Недопустимое имя")?;
        for (i,e) in fs::read_dir(&dir).map_err(io_error)?.enumerate(){
            if i>=100_000{return Err("Не удалось полностью проверить связанные файлы.".into())}
            let other=e.map_err(io_error)?.path();
            if allowed.contains(&other){continue}
            if suspicious_extension(&other)&&other.file_stem().and_then(|n|n.to_str()).is_some_and(|n|n.eq_ignore_ascii_case(stem)){
                return Err("Рядом есть возможный связанный фото- или видеофайл. Перемещение отменено.".into())
            }
        }
        // Unregistered or incomplete Live media must not be separated.
        if !is_live&&crate::live_identity::identify(&source,&source).is_some(){
            return Err("Обнаружена связь Live Photo, но второй компонент не подтверждён.".into())
        }
    }
    Ok(())
}
fn select(a:&Archive,refs:&[LibraryDeleteRef])->Result<Vec<Selection>,String>{
    if refs.is_empty()||refs.len()>MAX_SELECTION||refs.iter().collect::<HashSet<_>>().len()!=refs.len(){return Err("Выберите от 1 до 128 различных объектов".into())}
    let resolver=Resolver::new(a)?;
    let mut groups=Vec::<Selection>::new();
    for r in refs{
        let proof=resolve(a,r,&resolver)?;
        if let Some(existing)=groups.iter_mut().find(|g|g.proof==proof){existing.refs.push(r.clone());continue}
        if groups.iter().any(|g|g.proof.parts.iter().any(|old|proof.parts.iter().any(|p|p.rel.eq_ignore_ascii_case(&old.rel)||p.identity==old.identity))){
            return Err("Пересекающиеся или неоднозначные объекты. Обновите медиатеку.".into())
        }
        groups.push(Selection{refs:vec![r.clone()],proof});
    }
    let bytes=groups.iter().flat_map(|x|&x.proof.parts).try_fold(0u64,|sum,p|sum.checked_add(p.size)).ok_or("Слишком большой выбор")?;
    if bytes>MAX_BATCH{return Err("Выберите не более 64 ГБ за одну операцию.".into())}
    Ok(groups)
}
fn idle(a:&Archive,worker:&crate::importer::ImporterHandle,app:&AppHandle)->Result<(),String>{
    queue_idle(a,worker)?;
    if !a.browse.status().done||!cleanup_idle(&app.state::<CleanupState>(),a){return Err("Дождитесь окончания сканирования и анализа.".into())}
    Ok(())
}
pub(crate) fn prepare(app:&AppHandle,archive_path:&str,entries:&[LibraryDeleteRef])->Result<LibraryDeletePreview,String>{
    let state=app.state::<Mutex<AppState>>();let guard=state.lock().map_err(|_|"Архив недоступен")?;
    let plan_state=app.state::<LibraryDeleteState>();
    *plan_state.plan.lock().map_err(|_|"Выбор недоступен")?=None;
    let worker=guard.importer.clone().ok_or("Импортёр недоступен")?;
    let _gate=worker.gate.try_lock().map_err(|_|"Дождитесь окончания импорта.")?;
    let a=guard.archive.as_ref().filter(|a|a.root.to_string_lossy()==archive_path).ok_or("Активный архив изменён.")?;
    idle(a,&worker,app)?;
    let root_hold=checked_handle(&a.root,true).map_err(io_error)?;
    if !ntfs(&root_hold){return Err("Корзина iPixly поддерживает только локальный диск NTFS.".into())}
    let selection=select(a,entries)?;
    let token=NEXT_PLAN.fetch_add(1,Ordering::Relaxed);
    let response=LibraryDeletePreview{token,count:selection.len(),file_count:selection.iter().map(|g|g.proof.parts.len()).sum(),
        bytes:selection.iter().flat_map(|g|&g.proof.parts).map(|p|p.size).sum(),live_count:selection.iter().filter(|g|g.proof.is_live).count()};
    *plan_state.plan.lock().map_err(|_|"Выбор недоступен")?=Some(Plan{token,root:a.root.clone(),session:a.browse.session,prepared:Instant::now(),selection});
    Ok(response)
}
fn consume(state:&LibraryDeleteState,a:&Archive,token:u64)->Result<Plan,String>{
    let mut plan=state.plan.lock().map_err(|_|"Выбор недоступен")?;
    if !plan.as_ref().is_some_and(|p|p.token==token&&p.root==a.root&&p.session==a.browse.session&&p.prepared.elapsed()<=PLAN_TTL){
        return Err("Выбор устарел. Повторите подтверждение.".into())
    }
    Ok(plan.take().expect("checked plan"))
}

pub(super) fn group_id(id:&str)->bool{id.starts_with("grp-")&&(15..=80).contains(&id.len())&&id.bytes().all(|c|c.is_ascii_alphanumeric()||c==b'-')}
fn payload_name(n:usize,rel:&str)->Result<String,String>{
    let ext=Path::new(rel).extension().and_then(|e|e.to_str()).ok_or("Неподдерживаемый файл")?.to_ascii_lowercase();
    if ext.is_empty()||ext.len()>12||!ext.bytes().all(|b|b.is_ascii_alphanumeric()){return Err("Неподдерживаемый файл".into())}
    Ok(format!("part-{n:02}.{ext}"))
}
fn write_group(op:&Path,intent:&GroupIntent)->Result<(),String>{
    let bytes=serde_json::to_vec(intent).map_err(|_|"Не удалось сохранить запись корзины")?;
    if bytes.len()>MAX_JOURNAL{return Err("Слишком длинные пути".into())}
    let mut f=OpenOptions::new().write(true).create_new(true).share_mode(0).custom_flags(0x0020_0000).open(op.join("intent.json")).map_err(io_error)?;
    f.write_all(&bytes).map_err(io_error)?;f.sync_all().map_err(io_error)
}
fn read_group(op:&Path,id:&str)->Result<GroupIntent,String>{
    if !group_id(id){return Err("Запись не найдена".into())}
    let mut f=checked_handle(&op.join("intent.json"),false).map_err(io_error)?;
    let len=f.metadata().map_err(io_error)?.len();if len==0||len>MAX_JOURNAL as u64{return Err("Запись корзины повреждена".into())}
    let mut data=Vec::with_capacity(len as usize);(&mut f).take(MAX_JOURNAL as u64+1).read_to_end(&mut data).map_err(io_error)?;
    if data.len()!=len as usize{return Err("Запись корзины повреждена".into())}
    let i:GroupIntent=serde_json::from_slice(&data).map_err(|_|"Запись корзины повреждена")?;
    if i.version!=2||i.operation_id!=id||i.parts.len()!=if i.is_live{2}else{1}{return Err("Запись корзины повреждена".into())}
    let mut paths=HashSet::new();let mut identities=HashSet::new();
    for (n,p) in i.parts.iter().enumerate(){
        path_parts_media(&p.rel_path)?;
        if p.payload!=payload_name(n,&p.rel_path)?||!valid_sha(&p.sha256)||p.size==0||p.size>MAX_FILE||
            p.asset_id.is_some_and(|id|id<=0)||!paths.insert(p.rel_path.to_ascii_lowercase())||!identities.insert((p.volume,p.file_index)){
            return Err("Запись корзины повреждена".into())
        }
    }
    if i.is_live&&(i.parts.iter().any(|p|p.asset_id.is_none())||
        i.parts.iter().filter(|p|crate::state::is_video(Path::new(&p.rel_path))).count()!=1){return Err("Некорректная запись Live Photo".into())}
    Ok(i)
}
pub(super) fn purge_parts(op:&Path,id:&str)->Result<Vec<super::purge::Payload>,String>{Ok(read_group(op,id)?.parts.into_iter().map(|p|super::purge::Payload{name:p.payload,rel:p.rel_path,size:p.size,sha:p.sha256,identity:(p.volume,p.file_index)}).collect())}
fn has_payload(op:&Path,i:&GroupIntent)->bool{i.parts.iter().any(|p|!is_absent(&op.join(&p.payload)))}
fn groups(root:&Path)->Result<Vec<GroupIntent>,String>{
    if is_absent(&trash_path(root)?){return Ok(vec![])}
    let Some((trash,_root,_trash))=hold_trash(root,false)? else{return Ok(vec![])};
    let mut out=Vec::new();
    for (n,e) in fs::read_dir(&trash).map_err(io_error)?.enumerate(){
        if n>=MAX_INTENTS{return Err("Слишком много записей корзины. Проверьте папку корзины iPixly вручную.".into())}
        let Ok(e)=e else{continue};let Some(id)=e.file_name().to_str().map(str::to_owned) else{continue};
        if !group_id(&id){continue}
        let Ok(_hold)=ordinary_dir(&e.path()) else{continue};
        let Ok(i)=read_group(&e.path(),&id) else{continue};
        if has_payload(&e.path(),&i)||purge::marked(&e.path()){out.push(i)}
    }
    Ok(out)
}
pub(super) fn trash_entries(root:&Path)->Result<Vec<TrashEntry>,String>{
    let trash=trash_path(root)?;
    let mut out=groups(root)?.into_iter().filter(|g|has_payload(&trash.join(&g.operation_id),g)).map(|g|TrashEntry{purge_started:purge::marked(&trash.join(&g.operation_id)),operation_id:g.operation_id.clone(),
        rel_path:g.parts[0].rel_path.clone(),size:g.parts.iter().filter(|p|!is_absent(&trash.join(&g.operation_id).join(&p.payload))).map(|p|p.size).sum(),file_count:g.parts.iter().filter(|p|!is_absent(&trash.join(&g.operation_id).join(&p.payload))).count(),is_live:g.is_live}).collect::<Vec<_>>();
    out.sort_unstable_by(|a,b|a.rel_path.cmp(&b.rel_path));Ok(out)
}
fn missing_groups(a:&Archive)->Result<Vec<GroupIntent>,String>{
    let mut g=groups(&a.root)?;
    if g.is_empty(){return Ok(g)}
    let resources=a.catalog.all_resources().map_err(|e|e.to_string())?;
    // A group is suspended while a committed/partially committed move has
    // missing originals. Only matching current catalog grants can be hidden.
    // Re-importing every original makes the complete logical object visible.
    g.retain(|i|i.parts.iter().any(|p|parent_handles(&a.root,&p.rel_path).map_or(true,|(parent,_holds,name)|is_absent(&parent.join(name))))&&i.parts.iter().all(|p|
        p.asset_id.is_none_or(|id|resources.iter().any(|r|r.asset_id==id&&r.rel_path==p.rel_path&&r.size==p.size&&r.sha256.eq_ignore_ascii_case(&p.sha256)))));
    Ok(g)
}
pub(crate) fn missing_paths(a:&Archive)->Result<HashSet<String>,String>{
    Ok(missing_groups(a)?.into_iter().flat_map(|i|i.parts.into_iter().map(|p|p.rel_path)).collect())
}
pub(crate) fn missing_assets(a:&Archive)->Result<HashSet<i64>,String>{
    Ok(missing_groups(a)?.into_iter().flat_map(|i|i.parts.into_iter().filter_map(|p|p.asset_id)).collect())
}
struct Held{parent:Vec<File>,name:String,file:File}
fn move_group(root:&Path,logical:&Logical,trash:&Path)->Result<(),String>{
    let mut held=Vec::<Held>::new();let mut records=Vec::<Part>::new();
    for (n,p) in logical.parts.iter().enumerate(){
        let (dir,parents,name)=parent_handles(root,&p.rel)?;
        let mut f=open_rename_source(&dir.join(&name)).map_err(io_error)?;
        let m=f.metadata().map_err(io_error)?;
        if cleanup_file_identity(&f)!=Some(p.identity)||m.len()!=p.size||m.modified().map_err(io_error)?!=p.modified{
            return Err("Файл изменился после подтверждения. Обновите медиатеку.".into())
        }
        let (size,digest)=hash_bounded(&mut f,MAX_FILE).map_err(io_error)?;
        if size!=p.size||p.sha.as_ref().is_some_and(|s|!s.eq_ignore_ascii_case(&digest)){return Err("Содержимое файла изменилось. Перемещение отменено.".into())}
        records.push(Part{asset_id:p.asset_id,rel_path:p.rel.clone(),payload:payload_name(n,&p.rel)?,size,sha256:digest,volume:p.identity.0,file_index:p.identity.1});
        held.push(Held{parent:parents,name,file:f});
    }
    // Same exact read/delete handles and ancestor directories are now held.
    // Recheck for sidecar/Live companions before durable journal/rename.
    check_companions(root,&logical.parts,logical.is_live,true)?;
    let op=tempfile::Builder::new().prefix("grp-").rand_bytes(24).tempdir_in(trash).map_err(io_error)?.keep();
    let id=op.file_name().and_then(|s|s.to_str()).filter(|s|group_id(s)).ok_or("Не удалось создать корзину")?.to_owned();
    let dest=ordinary_dir(&op)?;
    let intent=GroupIntent{version:2,operation_id:id,is_live:logical.is_live,parts:records};
    write_group(&op,&intent)?;
    for (n,(h,p)) in held.iter().zip(&intent.parts).enumerate(){
        if rename_no_replace(&h.file,&dest,&p.payload).is_err(){
            let mut rollback=true;
            for old in held[..n].iter().rev(){
                rollback &= rename_no_replace(&old.file,old.parent.last().expect("held parent"),&old.name).is_ok();
            }
            return Err(if rollback{"Перемещение отменено, исходные файлы сохранены.".into()}
                else{"Операция прервана. Часть связанных файлов сохранена в корзине iPixly; восстановите объект целиком.".into()})
        }
    }
    Ok(())
}
pub(crate) fn commit(app:&AppHandle,archive_path:&str,token:u64)->Result<LibraryRemoved,String>{
    let state=app.state::<Mutex<AppState>>();let mut guard=state.lock().map_err(|_|"Архив недоступен")?;
    let worker=guard.importer.clone().ok_or("Импортёр недоступен")?;
    let _gate=worker.gate.try_lock().map_err(|_|"Дождитесь окончания импорта.")?;
    let a=guard.archive.as_mut().filter(|a|a.root.to_string_lossy()==archive_path).ok_or("Активный архив изменён.")?;
    idle(a,&worker,app)?;
    let plan=consume(&app.state::<LibraryDeleteState>(),a,token)?;
    let (trash,_root,_trash)=hold_trash(&a.root,true)?.ok_or("Корзина недоступна")?;
    let resolver=Resolver::new(a)?;
    let mut result=LibraryRemoved{removed:vec![],failed:vec![],quarantine_path:trash.to_string_lossy().into_owned()};
    for g in plan.selection{
        // Re-resolve the exact logical asset from fresh catalog/read-only
        // browse grant after confirmation. A changed group is never moved.
        let moved=(||->Result<(),String>{
            for r in &g.refs{if resolve(a,r,&resolver)?!=g.proof{return Err("Состав или содержимое объекта изменились. Повторите выбор.".into())}}
            move_group(&a.root,&g.proof,&trash)
        })();
        match moved{
            Ok(())=>result.removed.extend(g.refs),
            Err(error)=>result.failed.extend(g.refs.into_iter().map(|entry|LibraryDeleteFailure{entry,error:error.clone()})),
        }
    }
    // Failed rollback may still have left a confirmed resource in quarantine.
    // Invalidate all old ephemeral IDs and suppress incomplete groups.
    a.browse=crate::folder_browse::FolderBrowse::start_prioritized(a.root.clone(),a.catalog.latest_browse_paths(256).unwrap_or_default());
    Ok(result)
}
pub(super) fn restore_group(root:&Path,trash:&Path,id:&str)->Result<(),String>{
    let op=trash.join(id);let held_op=ordinary_dir(&op)?;if purge::marked(&op){return Err("Окончательное удаление уже начато. Восстановление недоступно.".into())}
    let intent=read_group(&op,id)?;
    let mut held=Vec::<(Held,bool)>::new();
    for p in &intent.parts{
        let (parent,parents,name)=parent_handles(root,&p.rel_path)?;
        let original=parent.join(&name);let payload=op.join(&p.payload);
        let moved=!is_absent(&payload);
        // An existing original is acceptable only for a journaled partial
        // operation with no payload and the EXACT same original identity.
        // Never overwrite an occupied name, including explicit reimports.
        if moved&&!is_absent(&original){return Err("Исходное место уже занято. Весь объект остаётся в корзине.".into())}
        let mut f=open_rename_source(if moved{&payload}else{&original}).map_err(io_error)?;
        if cleanup_file_identity(&f)!=Some((p.volume,p.file_index))||f.metadata().map_err(io_error)?.len()!=p.size{
            return Err("Один из компонентов изменён. Восстановление отменено.".into())
        }
        let (size,hash)=hash_bounded(&mut f,MAX_FILE).map_err(io_error)?;
        if size!=p.size||!hash.eq_ignore_ascii_case(&p.sha256){return Err("Один из компонентов изменён. Восстановление отменено.".into())}
        held.push((Held{parent:parents,name,file:f},moved));
    }
    if !held.iter().any(|(_,moved)|*moved){return Err("Объект уже восстановлен".into())}
    let mut restored:Vec<usize>=Vec::new();
    for (n,(h,moved)) in held.iter().enumerate(){
        if !*moved{continue}
        if rename_no_replace(&h.file,h.parent.last().expect("held parent"),&h.name).is_err(){
            let mut rollback=true;
            for old in restored.into_iter().rev(){rollback &= rename_no_replace(&held[old].0.file,&held_op,&intent.parts[old].payload).is_ok()}
            return Err(if rollback{"Восстановление отменено; файлы остались в корзине.".into()}
                else{"Восстановление прервано. Неполный объект скрыт; повторите восстановление после устранения конфликта.".into()})
        }
        restored.push(n);
    }
    Ok(())
}

#[cfg(test)]
mod tests{
    use super::*;
    use sha2::{Digest,Sha256};
    fn digest(bytes:&[u8])->String{Sha256::digest(bytes).iter().map(|b|format!("{b:02x}")).collect()}
    fn wait(a:&Archive){for _ in 0..100 {if a.browse.status().done{return}std::thread::sleep(Duration::from_millis(20));}panic!("browse did not complete")}
    fn make(a:&Archive,device:i64,uuid:&str,rel:&str,kind:&str,bytes:&[u8],favorite:bool)->i64{
        let id=a.catalog.upsert_asset(device,uuid,kind,None,None,favorite,false,false).unwrap();
        fs::write(a.root.join(rel),bytes).unwrap();
        a.catalog.record_resource(id,ipixly_core::catalog::ResourceKind::Original,rel,bytes.len() as u64,&digest(bytes)).unwrap();id
    }
    fn fixture()->(tempfile::TempDir,Archive){
        let dir=tempfile::tempdir().unwrap();let root=dir.path().canonicalize().unwrap();
        fs::create_dir_all(root.join("imported")).unwrap();let a=Archive::open(root).unwrap();wait(&a);(dir,a)
    }
    fn unmanaged_fixture()->(tempfile::TempDir,Archive){
        let dir=tempfile::tempdir().unwrap();let root=dir.path().canonicalize().unwrap();
        let a=Archive::open(root).unwrap();wait(&a);(dir,a)
    }
    fn r(id:i64)->LibraryDeleteRef{LibraryDeleteRef{asset_id:id,browse_session:None}}
    #[test]fn managed_archive_refuses_stale_catalog_id_from_nested_archive(){
        let (_dir,a)=fixture();let dev=a.catalog.device("local","fixture",None).unwrap();
        fs::create_dir_all(a.root.join("imported/imported")).unwrap();
        let id=make(&a,dev,"other","imported/imported/other.jpg","photo",b"other archive",false);
        assert!(select(&a,&[r(id)]).is_err());
        assert_eq!(fs::read(a.root.join("imported/imported/other.jpg")).unwrap(),b"other archive");
    }
    #[test]fn manual_favorite_video_and_still_preserve_catalog_and_restore(){
        let (_d,a)=fixture();let dev=a.catalog.device("local","fixture",None).unwrap();
        let still=make(&a,dev,"still","imported/favorite.jpg","photo",b"photo fixture",true);
        let video=make(&a,dev,"video","imported/video.mp4","video",b"video fixture",false);
        let album=a.catalog.create_album("Album").unwrap();a.catalog.add_album_assets(album,&[still,video]).unwrap();
        let selection=select(&a,&[r(still),r(video)]).unwrap();assert_eq!(selection.len(),2);
        let before=a.catalog.library().unwrap();let (trash,_root,_trash)=hold_trash(&a.root,true).unwrap().unwrap();
        for group in &selection{move_group(&a.root,&group.proof,&trash).unwrap()}
        assert_eq!(a.catalog.library().unwrap(),before);
        assert!(missing_assets(&a).unwrap().contains(&still));assert!(missing_assets(&a).unwrap().contains(&video));
        let list=trash_entries(&a.root).unwrap();assert_eq!(list.len(),2);
        for i in list{restore_group(&a.root,&trash,&i.operation_id).unwrap();}
        assert_eq!(fs::read(a.root.join("imported/favorite.jpg")).unwrap(),b"photo fixture");
        assert_eq!(fs::read(a.root.join("imported/video.mp4")).unwrap(),b"video fixture");
        assert_eq!(a.catalog.library().unwrap(),before);assert!(missing_assets(&a).unwrap().is_empty());
    }
    #[test]fn linked_live_one_logical_group_and_interrupted_move_recovery(){
        let (_d,mut a)=fixture();let dev=a.catalog.device("apple_usb","fixture",None).unwrap();
        let s=make(&a,dev,"still","imported/live.jpg","photo",b"still bytes",true);
        let v=make(&a,dev,"motion","imported/live.mov","video",b"motion bytes",false);
        a.catalog.record_live_identity(&digest(b"still bytes"),Some(("still",&"a".repeat(64)))).unwrap();
        a.catalog.record_live_identity(&digest(b"motion bytes"),Some(("motion",&"a".repeat(64)))).unwrap();
        let groups=select(&a,&[r(v),r(s)]).unwrap();
        assert_eq!(groups.len(),1);assert!(groups[0].proof.is_live);assert_eq!(groups[0].proof.parts.len(),2);
        let before=a.catalog.library().unwrap();let (trash,_root,_trash)=hold_trash(&a.root,true).unwrap().unwrap();
        move_group(&a.root,&groups[0].proof,&trash).unwrap();
        let entries=trash_entries(&a.root).unwrap();assert_eq!(entries.len(),1);assert_eq!(entries[0].file_count,2);assert!(entries[0].is_live);
        let id=&entries[0].operation_id;
        assert_eq!(missing_assets(&a).unwrap(),HashSet::from([s,v]));
        let op=trash.join(id);let intent=read_group(&op,id).unwrap();
        // Simulate process interruption after the first half was restored.
        let f=open_rename_source(&op.join(&intent.parts[0].payload)).unwrap();let (_dir,parents,name)=parent_handles(&a.root,&intent.parts[0].rel_path).unwrap();
        rename_no_replace(&f,parents.last().unwrap(),&name).unwrap();drop(f);drop(parents);
        assert_eq!(missing_assets(&a).unwrap(),HashSet::from([s,v]));
        assert_eq!(missing_paths(&a).unwrap().len(),2);
        // Actual gallery merge after a new browse hides the partial logical
        // pair instead of reclassifying the remaining file as unmanaged.
        a.browse=crate::folder_browse::FolderBrowse::start(a.root.clone());wait(&a);
        let rows=crate::commands::merge_browse(&a,crate::commands::to_dto(&a,a.catalog.library().unwrap()),None);
        assert!(rows.is_empty());
        assert!(a.browse.rows().iter().all(|r|!r.rel.contains(".ifoto-trash")&&!r.rel.contains(".ipixly-trash")));
        fs::write(a.root.join("imported/live.mov"),b"collision").unwrap();
        assert!(restore_group(&a.root,&trash,id).is_err());
        assert_eq!(fs::read(a.root.join("imported/live.mov")).unwrap(),b"collision");
        fs::remove_file(a.root.join("imported/live.mov")).unwrap(); // synthetic collision only
        restore_group(&a.root,&trash,id).unwrap();
        assert_eq!(fs::read(a.root.join("imported/live.jpg")).unwrap(),b"still bytes");
        assert_eq!(fs::read(a.root.join("imported/live.mov")).unwrap(),b"motion bytes");
        assert_eq!(a.catalog.library().unwrap(),before);assert!(missing_assets(&a).unwrap().is_empty());assert!(trash_entries(&a.root).unwrap().is_empty());
        a.browse=crate::folder_browse::FolderBrowse::start(a.root.clone());wait(&a);
        let rows=crate::commands::merge_browse(&a,crate::commands::to_dto(&a,a.catalog.library().unwrap()),None);
        assert_eq!(rows.iter().map(|r|r.asset_id).collect::<HashSet<_>>(),HashSet::from([s,v]));
    }
    #[test]fn unmanaged_exact_browse_identity_moves_and_restores_without_catalog_creation(){
        let (_d,mut a)=unmanaged_fixture();let original=a.root.join("direct.webp");fs::write(&original,b"direct photo").unwrap();
        a.browse=crate::folder_browse::FolderBrowse::start(a.root.clone());wait(&a);
        let row=a.browse.rows().into_iter().find(|r|r.rel=="direct.webp").unwrap();
        let selection=select(&a,&[LibraryDeleteRef{asset_id:row.id,browse_session:Some(a.browse.session)}]).unwrap();
        let (trash,_root,_trash)=hold_trash(&a.root,true).unwrap().unwrap();
        move_group(&a.root,&selection[0].proof,&trash).unwrap();
        assert!(!original.exists());assert!(a.catalog.library().unwrap().is_empty());
        let entries=trash_entries(&a.root).unwrap();assert_eq!(entries.len(),1);
        a.browse=crate::folder_browse::FolderBrowse::start(a.root.clone());wait(&a);assert!(a.browse.rows().is_empty());
        restore_group(&a.root,&trash,&entries[0].operation_id).unwrap();
        assert_eq!(fs::read(&original).unwrap(),b"direct photo");assert!(a.catalog.library().unwrap().is_empty());
    }
    #[test]fn stale_unmanaged_identity_ambiguous_live_and_stale_plan_refused(){
        let (d,mut a)=unmanaged_fixture();let path=a.root.join("direct.jpg");fs::write(&path,b"fixture").unwrap();
        a.browse=crate::folder_browse::FolderBrowse::start(a.root.clone());wait(&a);
        let row=a.browse.rows().into_iter().find(|r|r.rel=="direct.jpg").unwrap();
        let entry=LibraryDeleteRef{asset_id:row.id,browse_session:Some(a.browse.session)};
        let proof=select(&a,&[entry.clone()]).unwrap();assert_eq!(proof.len(),1);
        let state=LibraryDeleteState::default();let token=777;
        *state.plan.lock().unwrap()=Some(Plan{token,root:a.root.clone(),session:a.browse.session,prepared:Instant::now(),selection:proof.clone()});
        assert!(consume(&state,&a,token+1).is_err());assert!(consume(&state,&a,token).is_ok());assert!(consume(&state,&a,token).is_err());
        a.browse=crate::folder_browse::FolderBrowse::start(a.root.clone());wait(&a);
        assert!(select(&a,&[entry]).is_err());
        let row=a.browse.rows().into_iter().find(|r|r.rel=="direct.jpg").unwrap();
        let fresh=LibraryDeleteRef{asset_id:row.id,browse_session:Some(a.browse.session)};
        // Same name/size/mtime replacement via rename of unrelated inode.
        let m=fs::metadata(&path).unwrap().modified().unwrap();let unrelated=d.path().join("replacement.jpg");
        fs::write(&unrelated,b"changed").unwrap();
        fs::OpenOptions::new().write(true).open(&unrelated).unwrap().set_times(fs::FileTimes::new().set_modified(m)).unwrap();
        let old=d.path().join("old-synthetic.jpg");fs::rename(&path,&old).unwrap();fs::rename(&unrelated,&path).unwrap();
        assert!(select(&a,&[fresh]).is_err());assert_eq!(fs::read(&path).unwrap(),b"changed");
        // New browse and possible unmanaged same-stem partner: fail closed.
        fs::write(a.root.join("direct.mov"),b"unconfirmed").unwrap();a.browse=crate::folder_browse::FolderBrowse::start(a.root.clone());wait(&a);
        let row=a.browse.rows().into_iter().find(|r|r.rel=="direct.jpg").unwrap();
        assert!(select(&a,&[LibraryDeleteRef{asset_id:row.id,browse_session:Some(a.browse.session)}]).is_err());
        assert!(path.exists());assert!(a.root.join("direct.mov").exists());
    }
}
