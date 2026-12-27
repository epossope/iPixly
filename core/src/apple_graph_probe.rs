//! Aggregate-only, read-only observations of Apple's social-group graph.
//! iOS 26.1 PHGraphQuery/PHSocialGroup public reverse-engineering: label 1000,
//! value codes 2000..2003. These are source candidates, not native UI cards.
//! No title, UUID, person/asset identifiers, graph payloads or media returned.
use rusqlite::Connection;
use std::{collections::{BTreeMap,BTreeSet},time::{Duration,Instant}};
use super::apple_memory_probe::{ordinary_columns,integer,exact_pk};
const MAX_ROWS:usize=500_000;
const MAX_GROUPS:usize=10_000;
fn named_entity(db:&Connection,name:&str)->Option<i64>{
    let c=ordinary_columns(db,"Z_PRIMARYKEY")?;
    if !integer(&c,"Z_ENT")||!c.contains_key("Z_NAME"){return None}
    // Z_PRIMARYKEY should be a tiny model inventory, not data. Bound even a
    // malformed schema (no unbounded WHERE scan).
    let mut s=db.prepare("SELECT Z_ENT,CASE WHEN Z_NAME=?1 THEN 1 ELSE 0 END FROM Z_PRIMARYKEY LIMIT 10001").ok()?;
    let mut rows=s.query([name]).ok()?;let mut count=0;let mut entity=None;
    while let Some(r)=rows.next().ok()?{count+=1;if count>10000{return None}if r.get::<_,i64>(1).ok()?==1{let n:i64=r.get(0).ok()?;if !(1..=99999).contains(&n)||entity.replace(n).is_some(){return None}}}
    entity
}
#[derive(Default)]
struct Node{active:bool,uuid_present:bool,values:BTreeMap<i64,Option<i64>>}
pub(super) fn social_graph_diagnostic(db:&Connection)->Option<BTreeMap<String,u64>>{
    let deadline=Instant::now()+Duration::from_secs(2);
    let nc=ordinary_columns(db,"ZGRAPHNODE")?;let vc=ordinary_columns(db,"ZGRAPHNODEVALUE")?;
    if !exact_pk(&nc)||!exact_pk(&vc)||!["Z_ENT","ZPRIMARYLABELCODE","ZCLOUDDELETESTATE"].iter().all(|c|integer(&nc,c))||!nc.contains_key("ZUUID")||!["Z_ENT","ZNODE","ZNAMECODE","ZINTEGERVALUE"].iter().all(|c|integer(&vc,c))||!vc.contains_key("ZSTRINGVALUE"){return None}
    let node_ent=named_entity(db,"GraphNode")?;let value_ent=named_entity(db,"GraphNodeValue")?;if node_ent==value_ent{return None}
    let mut stmt=db.prepare("SELECT Z_PK,Z_ENT,CASE WHEN typeof(ZPRIMARYLABELCODE)='integer' AND ZPRIMARYLABELCODE=1000 THEN 1 ELSE 0 END,CASE WHEN typeof(ZCLOUDDELETESTATE)='integer' AND ZCLOUDDELETESTATE=0 THEN 1 ELSE 0 END,CASE WHEN typeof(ZUUID)='text' AND ZUUID!='' THEN 1 ELSE 0 END FROM ZGRAPHNODE LIMIT 500001").ok()?;
    let mut rows=stmt.query([]).ok()?;let mut nodes=BTreeMap::new();let mut n=0;
    while let Some(r)=rows.next().ok()?{
        n+=1;if n>MAX_ROWS||Instant::now()>=deadline{return None}
        if r.get::<_,i64>(2).ok()?!=1{continue}
        let id:i64=r.get(0).ok()?;if id<=0||r.get::<_,i64>(1).ok()?!=node_ent||nodes.len()>=MAX_GROUPS||nodes.insert(id,Node{active:r.get::<_,i64>(3).ok()?==1,uuid_present:r.get::<_,i64>(4).ok()?==1,values:BTreeMap::new()}).is_some(){return None}
    }
    drop(rows);drop(stmt);
    let mut stmt=db.prepare("SELECT ZNODE,Z_ENT,CASE WHEN typeof(ZNAMECODE)='integer' AND ZNAMECODE BETWEEN 2000 AND 2003 THEN ZNAMECODE ELSE 0 END,CASE WHEN ZNAMECODE=2001 THEN CASE WHEN typeof(ZSTRINGVALUE)='text' AND ZSTRINGVALUE!='' THEN 1 WHEN ZSTRINGVALUE IS NULL THEN NULL ELSE 0 END WHEN typeof(ZINTEGERVALUE)='integer' THEN CASE WHEN ZNAMECODE=2000 THEN CASE WHEN ZINTEGERVALUE BETWEEN -1 AND 2 THEN ZINTEGERVALUE ELSE 3 END ELSE 1 END ELSE NULL END FROM ZGRAPHNODEVALUE LIMIT 500001").ok()?;
    let mut rows=stmt.query([]).ok()?;let mut n=0;let mut duplicate=0;let mut ambiguous=BTreeSet::new();
    while let Some(r)=rows.next().ok()?{
        n+=1;if n>MAX_ROWS||Instant::now()>=deadline{return None}
        let code:i64=r.get(2).ok()?;if code==0{continue}
        let Some(id)=r.get::<_,Option<i64>>(0).ok()? else{continue};let Some(node)=nodes.get_mut(&id)else{continue};
        if r.get::<_,i64>(1).ok()?!=value_ent{return None}
        let value:Option<i64>=r.get(3).ok()?;if node.values.insert(code,value).is_some(){duplicate+=1;ambiguous.insert(id);}
    }
    let mut report=BTreeMap::new();
    for key in ["source_label1000_nodes","active_nodes","active_uuid_present","active_verification_minus_one","active_verification_zero","active_verification_one","active_verification_two","active_verification_other","active_verification_missing_or_malformed","active_context0_type1_or2_candidates","active_context1_type1_candidates","active_custom_title_present","active_manual_order_integer","active_automatic_order_integer","nodes_with_duplicate_value_codes","duplicate_value_rows"]{report.insert(format!("social_graph.{key}"),0);}
    let mut add=|key:&str,value:u64|*report.get_mut(&format!("social_graph.{key}")).expect("fixed key")+=value;
    add("source_label1000_nodes",nodes.len() as u64);add("nodes_with_duplicate_value_codes",ambiguous.len() as u64);add("duplicate_value_rows",duplicate);
    for (id,node) in nodes{
        if !node.active{continue}add("active_nodes",1);if node.uuid_present{add("active_uuid_present",1)}
        if ambiguous.contains(&id){add("active_verification_missing_or_malformed",1);continue}
        let verification=node.values.get(&2000).copied().flatten();
        add(match verification{Some(-1)=>"active_verification_minus_one",Some(0)=>"active_verification_zero",Some(1)=>"active_verification_one",Some(2)=>"active_verification_two",Some(_)=>"active_verification_other",None=>"active_verification_missing_or_malformed"},1);
        if node.uuid_present&&matches!(verification,Some(1|2)){add("active_context0_type1_or2_candidates",1);if verification==Some(1){add("active_context1_type1_candidates",1)}}
        for (code,key) in [(2001,"active_custom_title_present"),(2002,"active_manual_order_integer"),(2003,"active_automatic_order_integer")]{if node.values.get(&code)==Some(&Some(1)){add(key,1)}}
    }
    Some(report)
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn exact_graph_schema_values_and_duplicates_only_aggregate(){
        let db=Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE Z_PRIMARYKEY(Z_ENT INTEGER PRIMARY KEY,Z_NAME TEXT);INSERT INTO Z_PRIMARYKEY VALUES(20,'GraphNode'),(21,'GraphNodeValue');
        CREATE TABLE ZGRAPHNODE(Z_PK INTEGER PRIMARY KEY,Z_ENT INTEGER,ZPRIMARYLABELCODE INTEGER,ZCLOUDDELETESTATE INTEGER,ZUUID VARCHAR);
        INSERT INTO ZGRAPHNODE VALUES(1,20,1000,0,'PRIVATE-ID-A'),(2,20,1000,0,'PRIVATE-ID-B'),(3,20,1000,0,'PRIVATE-ID-C'),(4,20,1000,1,'PRIVATE-ID-D'),(5,20,1001,0,'PRIVATE-ID-E'),(6,20,1000,0,NULL),(7,20,1000,0,'PRIVATE-ID-G');
        CREATE TABLE ZGRAPHNODEVALUE(Z_PK INTEGER PRIMARY KEY,Z_ENT INTEGER,ZNODE INTEGER,ZNAMECODE INTEGER,ZINTEGERVALUE INTEGER,ZSTRINGVALUE VARCHAR);
        INSERT INTO ZGRAPHNODEVALUE VALUES(1,21,1,2000,1,NULL),(2,21,2,2000,2,NULL),(3,21,3,2000,0,NULL),(4,21,4,2000,2,NULL),(5,21,5,2000,2,NULL),(6,21,6,2000,2,NULL),(7,21,7,2000,2,NULL),(8,21,7,2000,1,NULL),(9,21,1,2001,NULL,'PRIVATE TITLE'),(10,21,2,2002,12,NULL),(11,21,2,2003,10,NULL);").unwrap();
        let r=social_graph_diagnostic(&db).unwrap();
        assert_eq!(r["social_graph.source_label1000_nodes"],6);assert_eq!(r["social_graph.active_nodes"],5);assert_eq!(r["social_graph.active_context0_type1_or2_candidates"],2);assert_eq!(r["social_graph.active_context1_type1_candidates"],1);assert_eq!(r["social_graph.active_verification_missing_or_malformed"],1);assert_eq!(r["social_graph.active_custom_title_present"],1);assert_eq!(r["social_graph.active_manual_order_integer"],1);assert_eq!(r["social_graph.nodes_with_duplicate_value_codes"],1);assert!(!format!("{r:?}").contains("PRIVATE"));
        db.execute_batch("ALTER TABLE ZGRAPHNODEVALUE RENAME TO OLD; CREATE VIEW ZGRAPHNODEVALUE AS SELECT * FROM OLD;").unwrap();assert!(social_graph_diagnostic(&db).is_none());
    }
}
